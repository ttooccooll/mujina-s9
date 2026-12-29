//! Per-chip clock tuning.
//!
//! Every chip on an S9 hashboard leaves the factory a little different.
//! One clock for the whole board has to suit its weakest chip, which
//! leaves the rest idling below what they can do. The tuner moves each
//! chip's clock on its own, from what that chip reports:
//!
//! - A chip returns good nonces at a rate set by its clock, the ticket
//!   difficulty and how many of its cores work (the factory test records
//!   the bad ones in the PIC). Fewer than that, or too many nonces
//!   that fail the ticket check, means it is clocked past what it can do,
//!   and it steps down. The clock it failed at becomes its ceiling.
//! - A chip that is clean steps up, one step at a time, up to its ceiling
//!   and the chain's limit.
//!
//! A chip is judged against its own chain as well. When the chain as a
//! whole returns less than half of what its clocks should give, the cause
//! is upstream (no work from the pool, a stalled link), not the chips, and
//! nothing moves. Without this a pool outage would walk every chip down.
//!
//! A failed clock is not a life sentence: after a run of clean judgements
//! at its ceiling, a chip may try one step higher again, since a single
//! step-down can come from bad luck or a hot afternoon.
//!
//! A chip is judged only once it has had time to return enough nonces
//! for the count to mean something: at 400 expected nonces, one standard
//! deviation of a working chip's count is 5%, so the 85% yield floor sits
//! three deviations down and a healthy chip is rarely stepped down by bad
//! luck. Counts start over after every judgement and every clock change.
//!
//! The tuner only decides. The monitor applies its clocks and holds back
//! step-ups while the board is hot.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use crate::asic::bm1387::thread::ChipCounts;
use crate::asic::bm1387::{CORES_PER_CHIP, nominal_chain_hashrate};

/// How the tuner moves clocks.
#[derive(Clone, Debug, PartialEq)]
pub struct TuneSettings {
    /// No chip goes below this.
    pub min_hz: u64,
    /// No chip goes above this.
    pub max_hz: u64,
    /// One step up or down.
    pub step_hz: u64,
    /// Ticket difficulty the chips report nonces at.
    pub ticket_difficulty: u32,
    /// Good nonces a chip must be expected to have returned before it is
    /// judged.
    pub min_expected: f64,
    /// A chip returning fewer good nonces than this share of what is
    /// expected steps down.
    pub min_yield: f64,
    /// A chip whose nonces fail the ticket check more often than this
    /// steps down.
    pub max_error_ratio: f64,
    /// A chip steps up only if it returns at least this share of what is
    /// expected...
    pub clean_yield: f64,
    /// ...and fails no more often than this.
    pub clean_error_ratio: f64,
    /// Below this share of its expected nonces, the whole chain is held
    /// and no chip is judged.
    pub min_chain_yield: f64,
    /// Clean judgements at its ceiling before a chip may try above it.
    pub retry_after: u32,
}

impl Default for TuneSettings {
    fn default() -> Self {
        Self {
            min_hz: 500_000_000,
            max_hz: 750_000_000,
            step_hz: 12_500_000,
            ticket_difficulty: 64,
            min_expected: 400.0,
            min_yield: 0.85,
            max_error_ratio: 0.02,
            clean_yield: 0.93,
            clean_error_ratio: 0.005,
            min_chain_yield: 0.5,
            retry_after: 12,
        }
    }
}

/// What the tuner made of one chip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// Not enough nonces yet, or nothing to change.
    Hold,
    Up,
    Down,
}

#[derive(Clone, Debug)]
struct Chip {
    clock: u64,
    /// Highest clock the chip may try again.
    ceiling: u64,
    /// Counts at the start of the current judgement.
    base: ChipCounts,
    /// Good nonces expected since then.
    expected: f64,
    /// Clean judgements in a row while held at the ceiling.
    clean_at_ceiling: u32,
    /// Share of the chip's cores that work, from the factory test.
    working: f64,
}

/// Tunes the chips of one chain.
#[derive(Clone, Debug)]
pub struct ChainTuner {
    settings: TuneSettings,
    chips: Vec<Chip>,
}

impl ChainTuner {
    /// Starts from the chain's clocks and its counts so far.
    pub fn new(settings: TuneSettings, clocks: &[u64], counts: &[ChipCounts]) -> Self {
        let chips = clocks
            .iter()
            .enumerate()
            .map(|(i, &clock)| Chip {
                clock,
                ceiling: settings.max_hz,
                base: counts.get(i).copied().unwrap_or_default(),
                expected: 0.0,
                clean_at_ceiling: 0,
                working: 1.0,
            })
            .collect();
        Self { settings, chips }
    }

    /// Lowers each chip's expected rate by the cores the factory test
    /// found bad, so a chip with dead cores is not stepped down for them.
    pub fn with_bad_cores(mut self, bad: &[u8]) -> Self {
        for (chip, &bad) in self.chips.iter_mut().zip(bad) {
            let bad = usize::from(bad).min(CORES_PER_CHIP);
            chip.working = (CORES_PER_CHIP - bad) as f64 / CORES_PER_CHIP as f64;
        }
        self
    }

    pub fn clocks(&self) -> Vec<u64> {
        self.chips.iter().map(|c| c.clock).collect()
    }

    /// Each chip's highest clock to try, lowered when it fails.
    pub fn ceilings(&self) -> Vec<u64> {
        self.chips.iter().map(|c| c.ceiling).collect()
    }

    /// Good nonces chip `i` returns in `dt` from its working cores.
    fn chip_expected(&self, i: usize, dt: Duration) -> f64 {
        let chip = &self.chips[i];
        self.expected_nonces(chip.clock, dt) * chip.working
    }

    /// Good nonces a chip at `clock` returns in `dt` with every core
    /// working.
    fn expected_nonces(&self, clock: u64, dt: Duration) -> f64 {
        let hashes = nominal_chain_hashrate(1, clock) * dt.as_secs_f64();
        hashes / (f64::from(self.settings.ticket_difficulty) * 4_294_967_296.0)
    }

    /// Takes the chain's counts after `dt` more mining and returns new
    /// clocks if any chip should move. Step-ups only happen with
    /// `allow_up`. The clocks returned are requests; pass what the chain
    /// actually set to [`ChainTuner::applied`].
    pub fn update(
        &mut self,
        counts: &[ChipCounts],
        dt: Duration,
        allow_up: bool,
    ) -> Option<Vec<u64>> {
        for i in 0..self.chips.len() {
            let expected = self.chip_expected(i, dt);
            self.chips[i].expected += expected;
        }

        // Chips due for judgement, and whether their chain is getting work.
        let due: Vec<usize> = (0..self.chips.len())
            .filter(|&i| {
                counts.get(i).is_some() && self.chips[i].expected >= self.settings.min_expected
            })
            .collect();
        if due.is_empty() {
            return None;
        }
        let (good, expected) = due.iter().fold((0.0, 0.0), |(g, e), &i| {
            let chip = &self.chips[i];
            (
                g + counts[i].good.saturating_sub(chip.base.good) as f64,
                e + chip.expected,
            )
        });
        let starved = good < expected * self.settings.min_chain_yield;

        let mut changed = false;
        for i in due {
            let s = &self.settings;
            let chip = &mut self.chips[i];
            let now = counts[i];
            let good = now.good.saturating_sub(chip.base.good) as f64;
            let bad = now.bad.saturating_sub(chip.base.bad) as f64;
            let verdict = if starved {
                Verdict::Hold
            } else {
                judge(s, good, bad, chip.expected)
            };
            chip.base = now;
            chip.expected = 0.0;

            match verdict {
                Verdict::Down => {
                    chip.clean_at_ceiling = 0;
                    let lower = chip.clock.saturating_sub(s.step_hz).max(s.min_hz);
                    chip.ceiling = chip.ceiling.min(lower);
                    if lower != chip.clock {
                        chip.clock = lower;
                        changed = true;
                    }
                }
                Verdict::Up if allow_up => {
                    let higher = chip.clock + s.step_hz;
                    if higher > s.max_hz {
                        continue;
                    }
                    if higher > chip.ceiling {
                        chip.clean_at_ceiling += 1;
                        if chip.clean_at_ceiling < s.retry_after {
                            continue;
                        }
                        chip.ceiling = higher;
                    }
                    chip.clean_at_ceiling = 0;
                    chip.clock = higher;
                    changed = true;
                }
                Verdict::Up | Verdict::Hold => {}
            }
        }
        changed.then(|| self.clocks())
    }

    /// Starts every judgement over after the chain was brought up again:
    /// its counts are back at zero and its chips at their starting clocks.
    /// Ceilings stay, since a power cycle does not make a chip any better.
    pub fn restarted(&mut self, clocks: &[u64], counts: &[ChipCounts]) {
        self.applied(clocks);
        for (i, chip) in self.chips.iter_mut().enumerate() {
            chip.base = counts.get(i).copied().unwrap_or_default();
            chip.expected = 0.0;
            chip.clean_at_ceiling = 0;
        }
    }

    /// Records the clocks the chain set, which can differ from the ones
    /// asked for by the PLL's rounding.
    pub fn applied(&mut self, clocks: &[u64]) {
        for (chip, &clock) in self.chips.iter_mut().zip(clocks) {
            chip.clock = clock;
        }
    }
}

/// Clocks per chain, by connector.
pub type SavedClocks = BTreeMap<u8, Vec<u64>>;

/// Reads clocks saved by [`save_clocks`]. One line per chain: the
/// connector, then each chip's clock in kHz.
pub fn load_clocks(path: &Path) -> Result<SavedClocks> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut saved = SavedClocks::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut fields = line.split_whitespace();
        let chain = fields
            .next()
            .and_then(|c| c.parse::<u8>().ok())
            .with_context(|| format!("{}:{}: no connector", path.display(), n + 1))?;
        let clocks = fields
            .map(|f| f.parse::<u64>().map(|khz| khz * 1000))
            .collect::<std::result::Result<Vec<_>, _>>()
            .with_context(|| format!("{}:{}: bad clock", path.display(), n + 1))?;
        if clocks.is_empty() {
            bail!("{}:{}: no clocks", path.display(), n + 1);
        }
        saved.insert(chain, clocks);
    }
    Ok(saved)
}

/// Writes clocks so a restart picks up where tuning left off. The file is
/// replaced whole, so a crash leaves the old one or the new one.
pub fn save_clocks(path: &Path, saved: &SavedClocks) -> Result<()> {
    let mut text = String::from("# mujina S9 chip clocks: connector, then kHz per chip\n");
    for (chain, clocks) in saved {
        text.push_str(&chain.to_string());
        for hz in clocks {
            text.push(' ');
            text.push_str(&(hz / 1000).to_string());
        }
        text.push('\n');
    }
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    std::fs::rename(&tmp, path).with_context(|| format!("replacing {}", path.display()))?;
    Ok(())
}

/// Judges one chip from its nonces since the last judgement.
pub fn judge(settings: &TuneSettings, good: f64, bad: f64, expected: f64) -> Verdict {
    let error_ratio = if good + bad > 0.0 {
        bad / (good + bad)
    } else {
        0.0
    };
    let yield_ = good / expected;
    if error_ratio > settings.max_error_ratio || yield_ < settings.min_yield {
        Verdict::Down
    } else if error_ratio <= settings.clean_error_ratio && yield_ >= settings.clean_yield {
        Verdict::Up
    } else {
        Verdict::Hold
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MHZ: u64 = 1_000_000;

    fn settings() -> TuneSettings {
        TuneSettings {
            min_hz: 600 * MHZ,
            max_hz: 700 * MHZ,
            ..TuneSettings::default()
        }
    }

    /// Seconds a chip at `clock` needs to be judged.
    fn window(tuner: &ChainTuner, clock: u64) -> Duration {
        let per_second = tuner.expected_nonces(clock, Duration::from_secs(1));
        Duration::from_secs_f64(tuner.settings.min_expected / per_second + 1.0)
    }

    #[test]
    fn stock_chip_expects_a_quarter_nonce_a_second() {
        let tuner = ChainTuner::new(TuneSettings::default(), &[650 * MHZ], &[]);
        let rate = tuner.expected_nonces(650 * MHZ, Duration::from_secs(1));
        assert!((0.26..0.28).contains(&rate), "{rate}");
    }

    #[test]
    fn judges_yield_and_errors() {
        let s = TuneSettings::default();
        assert_eq!(judge(&s, 400.0, 0.0, 400.0), Verdict::Up);
        assert_eq!(judge(&s, 380.0, 1.0, 400.0), Verdict::Up);
        assert_eq!(judge(&s, 360.0, 0.0, 400.0), Verdict::Hold);
        assert_eq!(judge(&s, 300.0, 0.0, 400.0), Verdict::Down);
        assert_eq!(judge(&s, 400.0, 20.0, 400.0), Verdict::Down);
        assert_eq!(judge(&s, 0.0, 0.0, 400.0), Verdict::Down);
    }

    #[test]
    fn waits_for_enough_nonces() {
        let mut tuner = ChainTuner::new(settings(), &[650 * MHZ], &[ChipCounts::default()]);
        // A short window with nothing back is too little to judge.
        let counts = [ChipCounts::default()];
        assert_eq!(tuner.update(&counts, Duration::from_secs(60), true), None);
        assert_eq!(tuner.clocks(), vec![650 * MHZ]);
    }

    #[test]
    fn healthy_chips_climb_and_weak_ones_back_off() {
        let start = 650 * MHZ;
        let mut tuner = ChainTuner::new(settings(), &[start, start], &[ChipCounts::default(); 2]);
        // Chip 0 works at any clock; chip 1 starts failing above 662.5 MHz.
        let limit_1 = 662_500_000;
        let mut counts = [ChipCounts::default(); 2];
        for _ in 0..20 {
            let clocks = tuner.clocks();
            let dt = window(&tuner, *clocks.iter().max().unwrap());
            for (i, &clock) in clocks.iter().enumerate() {
                let expected = tuner.expected_nonces(clock, dt).round() as u64;
                if i == 1 && clock > limit_1 {
                    counts[i].good += expected / 2;
                    counts[i].bad += expected / 10;
                } else {
                    counts[i].good += expected;
                }
            }
            if let Some(new) = tuner.update(&counts, dt, true) {
                tuner.applied(&new);
            }
        }
        assert_eq!(tuner.clocks(), vec![700 * MHZ, limit_1]);
        assert_eq!(tuner.ceilings()[1], limit_1);
    }

    #[test]
    fn bad_cores_lower_what_a_chip_owes() {
        let start = 650 * MHZ;
        // Chip 1 has 14 of its 114 cores dead from the factory.
        let mut tuner = ChainTuner::new(settings(), &[start, start], &[ChipCounts::default(); 2])
            .with_bad_cores(&[0, 14]);
        // Chip 1 owes less, so it needs longer to be judged.
        let dt = window(&tuner, start).mul_f64(1.2);
        let full = tuner.expected_nonces(start, dt).round() as u64;
        let counts = [
            ChipCounts { good: full, bad: 0 },
            ChipCounts {
                good: full * 100 / 114,
                bad: 0,
            },
        ];
        // Without the factory data chip 1 would sit at 88 % and hold;
        // with it, it is clean and steps up with chip 0.
        let new = tuner.update(&counts, dt, true).unwrap();
        assert_eq!(new, vec![662_500_000, 662_500_000]);
    }

    #[test]
    fn a_chain_without_work_is_left_alone() {
        let mut tuner = ChainTuner::new(settings(), &[650 * MHZ; 3], &[ChipCounts::default(); 3]);
        let dt = window(&tuner, 650 * MHZ);
        // No chip returned anything: the pool, not the chips.
        assert_eq!(tuner.update(&[ChipCounts::default(); 3], dt, true), None);
        assert_eq!(tuner.clocks(), vec![650 * MHZ; 3]);
    }

    #[test]
    fn a_failed_clock_is_tried_again_after_a_clean_run() {
        let s = TuneSettings {
            retry_after: 3,
            ..settings()
        };
        let mut tuner = ChainTuner::new(s, &[650 * MHZ, 650 * MHZ], &[ChipCounts::default(); 2]);
        let mut counts = [ChipCounts::default(); 2];
        let mut run = |tuner: &mut ChainTuner, fail_1: bool| {
            let clocks = tuner.clocks();
            let dt = window(tuner, *clocks.iter().max().unwrap());
            for (i, &clock) in clocks.iter().enumerate() {
                let expected = tuner.expected_nonces(clock, dt).round() as u64;
                counts[i].good += if i == 1 && fail_1 {
                    expected / 2
                } else {
                    expected
                };
            }
            if let Some(new) = tuner.update(&counts, dt, true) {
                tuner.applied(&new);
            }
            tuner.clocks()[1]
        };
        // One unlucky window sends chip 1 down and caps it there.
        assert_eq!(run(&mut tuner, true), 637_500_000);
        // It stays under its ceiling for a while, then tries again.
        let mut seen = vec![];
        for _ in 0..6 {
            seen.push(run(&mut tuner, false));
        }
        assert_eq!(seen[0], 637_500_000);
        assert!(seen.contains(&(650 * MHZ)), "{seen:?}");
    }

    #[test]
    fn holds_back_step_ups_when_told() {
        let mut tuner = ChainTuner::new(settings(), &[650 * MHZ], &[ChipCounts::default()]);
        let dt = window(&tuner, 650 * MHZ);
        let good = tuner.expected_nonces(650 * MHZ, dt).round() as u64;
        let counts = [ChipCounts { good, bad: 0 }];
        assert_eq!(tuner.update(&counts, dt, false), None);
        assert_eq!(tuner.clocks(), vec![650 * MHZ]);
    }

    #[test]
    fn a_restarted_chain_is_judged_on_its_new_counts() {
        let start = 650 * MHZ;
        let before = [ChipCounts { good: 900, bad: 3 }; 2];
        let mut tuner = ChainTuner::new(settings(), &[start; 2], &before);
        // Most of a judgement has passed when the chain is brought up
        // again, which sets its counts back to zero.
        let dt = window(&tuner, start);
        assert_eq!(tuner.update(&before, dt.mul_f64(0.9), true), None);
        let lower = 637_500_000;
        tuner.restarted(&[lower; 2], &[ChipCounts::default(); 2]);
        assert_eq!(tuner.clocks(), vec![lower; 2]);

        // The time before the restart no longer counts.
        let part = dt.mul_f64(0.5);
        let good = tuner.expected_nonces(lower, part).round() as u64;
        let counts = [ChipCounts { good, bad: 0 }; 2];
        assert_eq!(tuner.update(&counts, part, true), None);

        // A clean chip steps up from the clock the chain came up with.
        let good = tuner.expected_nonces(lower, part + dt).round() as u64;
        let counts = [ChipCounts { good, bad: 0 }; 2];
        assert_eq!(tuner.update(&counts, dt, true), Some(vec![start; 2]));
    }

    #[test]
    fn saved_clocks_round_trip() {
        let dir = std::env::temp_dir().join(format!("s9-clocks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("clocks");
        let mut saved = SavedClocks::new();
        saved.insert(6, vec![650 * MHZ, 662_500_000]);
        saved.insert(8, vec![700 * MHZ]);
        save_clocks(&path, &saved).unwrap();
        assert_eq!(load_clocks(&path).unwrap(), saved);
        std::fs::write(&path, "6 650000 x\n").unwrap();
        assert!(load_clocks(&path).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn never_leaves_the_limits() {
        let mut tuner = ChainTuner::new(settings(), &[600 * MHZ], &[ChipCounts::default()]);
        let dt = window(&tuner, 600 * MHZ);
        // A dead chip steps down only as far as the floor.
        assert_eq!(tuner.update(&[ChipCounts::default()], dt, true), None);
        assert_eq!(tuner.clocks(), vec![600 * MHZ]);
    }
}
