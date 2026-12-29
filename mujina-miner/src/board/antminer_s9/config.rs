//! S9 settings from `MUJINA_S9_*` environment variables.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result, bail};

use super::fans::ThermalLimits;
use super::tuner::TuneSettings;
use crate::asic::bm1387::MidstateCount;
use crate::asic::bm1387::thread::ChainSettings;
use crate::types::Voltage;

/// Everything the S9 board needs to know beyond its hardware.
#[derive(Clone, Debug)]
pub struct S9Config {
    /// Hashboard connectors to use; boards not plugged in are skipped.
    pub chains: Vec<u8>,
    pub chain: ChainSettings,
    pub limits: ThermalLimits,
    /// A fixed fan duty instead of temperature control.
    pub fan_percent: Option<u8>,
    /// I2C bus of the hashboards' voltage controllers.
    pub i2c_bus: PathBuf,
    /// Root of the sysfs GPIO tree.
    pub gpio_root: PathBuf,
    /// Per-chip clock tuning, if on.
    pub tune: Option<TuneSettings>,
    /// Where tuned clocks are kept between runs.
    pub tune_file: Option<PathBuf>,
    /// Start tuning each chip from the clock its factory test recorded in
    /// the PIC, when there are no saved clocks.
    pub tune_from_factory: bool,
}

impl Default for S9Config {
    fn default() -> Self {
        Self {
            chains: vec![6, 7, 8],
            chain: ChainSettings::default(),
            limits: ThermalLimits::default(),
            fan_percent: None,
            i2c_bus: PathBuf::from("/dev/i2c-0"),
            gpio_root: PathBuf::from("/sys/class/gpio"),
            tune: None,
            tune_file: None,
            tune_from_factory: true,
        }
    }
}

impl S9Config {
    pub fn from_env() -> Result<Self> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    /// Reads the settings through `get`, so tests need no environment.
    pub fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self> {
        let mut config = Self::default();
        let parse = |name: &str| -> Result<Option<f64>> {
            get(name)
                .map(|v| {
                    v.trim()
                        .parse::<f64>()
                        .with_context(|| format!("{name}={v:?} is not a number"))
                })
                .transpose()
        };

        if let Some(list) = get("MUJINA_S9_CHAINS") {
            config.chains = list
                .split(',')
                .map(|c| {
                    let c = c.trim();
                    match c.parse::<u8>() {
                        Ok(n @ 1..=8) => Ok(n),
                        _ => bail!("MUJINA_S9_CHAINS: {c:?} is not a connector from 1 to 8"),
                    }
                })
                .collect::<Result<_>>()?;
        }

        let c = &mut config.chain;
        if let Some(mhz) = parse("MUJINA_S9_FREQ_MHZ")? {
            if !(100.0..=1200.0).contains(&mhz) {
                bail!("MUJINA_S9_FREQ_MHZ={mhz} is outside 100 to 1200");
            }
            c.frequency_hz = (mhz * 1e6) as u64;
        }
        if let Some(v) = parse("MUJINA_S9_VOLTAGE")? {
            c.voltage = volts("MUJINA_S9_VOLTAGE", v)?;
        }
        if let Some(v) = parse("MUJINA_S9_OPEN_CORE_VOLTAGE")? {
            c.open_core_voltage = volts("MUJINA_S9_OPEN_CORE_VOLTAGE", v)?;
        }
        if let Some(n) = parse("MUJINA_S9_MIDSTATES")? {
            c.midstates = match n as u32 {
                1 => MidstateCount::One,
                2 => MidstateCount::Two,
                4 => MidstateCount::Four,
                _ => bail!("MUJINA_S9_MIDSTATES must be 1, 2 or 4"),
            };
        }
        if let Some(d) = parse("MUJINA_S9_TICKET_DIFF")? {
            let d = d as u32;
            if !d.is_power_of_two() {
                bail!("MUJINA_S9_TICKET_DIFF={d} is not a power of two");
            }
            c.ticket_difficulty = d;
        }
        if let Some(n) = parse("MUJINA_S9_QUEUE_JOBS")? {
            c.queue_jobs = (n as u32).clamp(1, 64);
        }
        if let Some(v) = get("MUJINA_S9_ACCEPT_FEWER_CHIPS") {
            c.accept_fewer_chips = matches!(v.trim(), "1" | "true" | "yes");
        }
        if let Some(gap) = parse("MUJINA_S9_HOT_GAP_C")? {
            // A healthy chain reads 12 to 16 C at 550 MHz, so a gap much
            // below that would restart every chain.
            if gap != 0.0 && !(10.0..=50.0).contains(&gap) {
                bail!("MUJINA_S9_HOT_GAP_C={gap} is neither 0 nor within 10 to 50");
            }
            c.hot_gap_c = Some(gap as f32);
        }
        if let Some(n) = parse("MUJINA_S9_HOT_BRINGUP_TRIES")? {
            if !(0.0..=10.0).contains(&n) || n.fract() != 0.0 {
                bail!("MUJINA_S9_HOT_BRINGUP_TRIES={n} is not a whole number from 0 to 10");
            }
            c.hot_bring_up_tries = n as u32;
        }

        let l = &mut config.limits;
        if let Some(t) = parse("MUJINA_S9_TARGET_TEMP")? {
            l.target = t as f32;
        }
        if let Some(t) = parse("MUJINA_S9_HOT_TEMP")? {
            l.hot = t as f32;
        }
        if let Some(t) = parse("MUJINA_S9_DANGEROUS_TEMP")? {
            l.dangerous = t as f32;
        }
        if !(l.target < l.hot && l.hot < l.dangerous) {
            bail!(
                "temperatures must rise from target ({}) to hot ({}) to dangerous ({})",
                l.target,
                l.hot,
                l.dangerous
            );
        }
        if let Some(n) = parse("MUJINA_S9_MIN_FANS")? {
            l.min_fans = n as usize;
        }
        if let Some(p) = parse("MUJINA_S9_FAN_MIN_PERCENT")? {
            l.min_percent = (p as u8).min(100);
        }
        if let Some(p) = parse("MUJINA_S9_FAN_PERCENT")? {
            config.fan_percent = Some((p as u8).min(100));
        }

        if let Some(v) = get("MUJINA_S9_TUNE")
            && matches!(v.trim(), "1" | "true" | "yes")
        {
            let mut t = TuneSettings {
                ticket_difficulty: config.chain.ticket_difficulty,
                ..TuneSettings::default()
            };
            let mhz = |name: &str| -> Result<Option<u64>> {
                Ok(match parse(name)? {
                    // BM1387s on an S9 top out well under 900 MHz; the
                    // PLL would go to 1.2 GHz, the chips would not.
                    Some(m) if (100.0..=900.0).contains(&m) => Some((m * 1e6) as u64),
                    Some(m) => bail!("{name}={m} is outside 100 to 900"),
                    None => None,
                })
            };
            if let Some(hz) = mhz("MUJINA_S9_TUNE_MIN_MHZ")? {
                t.min_hz = hz;
            }
            if let Some(hz) = mhz("MUJINA_S9_TUNE_MAX_MHZ")? {
                t.max_hz = hz;
            }
            if let Some(step) = parse("MUJINA_S9_TUNE_STEP_MHZ")? {
                if !(1.0..=100.0).contains(&step) {
                    bail!("MUJINA_S9_TUNE_STEP_MHZ={step} is outside 1 to 100");
                }
                t.step_hz = (step * 1e6) as u64;
            }
            if t.min_hz > t.max_hz {
                bail!("MUJINA_S9_TUNE_MIN_MHZ is above MUJINA_S9_TUNE_MAX_MHZ");
            }
            config.tune = Some(t);
        }
        if let Some(path) = get("MUJINA_S9_TUNE_FILE") {
            config.tune_file = Some(path.into());
        }
        if let Some(v) = get("MUJINA_S9_TUNE_FACTORY") {
            config.tune_from_factory = !matches!(v.trim(), "0" | "false" | "no");
        }

        if let Some(path) = get("MUJINA_S9_I2C") {
            config.i2c_bus = path.into();
        }
        if let Some(path) = get("MUJINA_S9_GPIO_ROOT") {
            config.gpio_root = path.into();
        }
        Ok(config)
    }

    /// How long the sensor of a board may stay silent once it has spoken.
    pub fn sensor_silence_limit(&self) -> Duration {
        self.chain.temperature_interval * 6
    }
}

fn volts(name: &str, v: f64) -> Result<Voltage> {
    // The hashboard's converter range, as the PIC can set it.
    if !(7.95..=9.43).contains(&v) {
        bail!("{name}={v} is outside the hashboard's 7.95 to 9.43 V");
    }
    Ok(Voltage::from_mv((v * 1000.0).round() as i32))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    fn config(vars: &[(&str, &str)]) -> Result<S9Config> {
        let vars: HashMap<String, String> = vars
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        S9Config::from_lookup(|name| vars.get(name).cloned())
    }

    #[test]
    fn defaults_are_stock() {
        let c = config(&[]).unwrap();
        assert_eq!(c.chains, vec![6, 7, 8]);
        assert_eq!(c.chain.frequency_hz, 650_000_000);
        assert_eq!(c.chain.voltage, Voltage::from_mv(8800));
        assert_eq!(c.fan_percent, None);
        assert_eq!(c.chain.hot_gap_c, None);
        assert_eq!(c.chain.hot_bring_up_tries, 3);
    }

    #[test]
    fn reads_overrides() {
        let c = config(&[
            ("MUJINA_S9_CHAINS", "6, 8"),
            ("MUJINA_S9_FREQ_MHZ", "700"),
            ("MUJINA_S9_VOLTAGE", "8.9"),
            ("MUJINA_S9_MIDSTATES", "2"),
            ("MUJINA_S9_TARGET_TEMP", "75"),
            ("MUJINA_S9_FAN_PERCENT", "60"),
            ("MUJINA_S9_ACCEPT_FEWER_CHIPS", "1"),
            ("MUJINA_S9_HOT_GAP_C", "19.5"),
            ("MUJINA_S9_HOT_BRINGUP_TRIES", "5"),
        ])
        .unwrap();
        assert_eq!(c.chains, vec![6, 8]);
        assert_eq!(c.chain.frequency_hz, 700_000_000);
        assert_eq!(c.chain.voltage, Voltage::from_mv(8900));
        assert_eq!(c.chain.midstates, MidstateCount::Two);
        assert_eq!(c.limits.target, 75.0);
        assert_eq!(c.fan_percent, Some(60));
        assert!(c.chain.accept_fewer_chips);
        assert_eq!(c.chain.hot_gap_c, Some(19.5));
        assert_eq!(c.chain.hot_bring_up_tries, 5);
    }

    #[test]
    fn a_zero_gap_turns_the_hot_check_off() {
        let c = config(&[("MUJINA_S9_HOT_GAP_C", "0")]).unwrap();
        assert_eq!(c.chain.hot_gap_c, Some(0.0));
    }

    #[test]
    fn tuning_is_off_unless_asked() {
        assert_eq!(config(&[]).unwrap().tune, None);
        let c = config(&[
            ("MUJINA_S9_TUNE", "1"),
            ("MUJINA_S9_TICKET_DIFF", "16"),
            ("MUJINA_S9_TUNE_MAX_MHZ", "725"),
            ("MUJINA_S9_TUNE_STEP_MHZ", "6.25"),
            ("MUJINA_S9_TUNE_FILE", "/tmp/clocks"),
        ])
        .unwrap();
        let t = c.tune.unwrap();
        assert_eq!(t.max_hz, 725_000_000);
        assert_eq!(t.step_hz, 6_250_000);
        assert_eq!(t.ticket_difficulty, 16);
        assert_eq!(c.tune_file, Some(PathBuf::from("/tmp/clocks")));
        assert!(c.tune_from_factory);
        assert!(
            !config(&[("MUJINA_S9_TUNE_FACTORY", "0")])
                .unwrap()
                .tune_from_factory
        );
        assert!(config(&[("MUJINA_S9_TUNE", "1"), ("MUJINA_S9_TUNE_MIN_MHZ", "800")]).is_err());
    }

    #[test]
    fn rejects_unsafe_or_bad_values() {
        assert!(config(&[("MUJINA_S9_VOLTAGE", "9.6")]).is_err());
        assert!(config(&[("MUJINA_S9_VOLTAGE", "abc")]).is_err());
        assert!(config(&[("MUJINA_S9_FREQ_MHZ", "2000")]).is_err());
        assert!(config(&[("MUJINA_S9_CHAINS", "9")]).is_err());
        assert!(config(&[("MUJINA_S9_TICKET_DIFF", "100")]).is_err());
        assert!(config(&[("MUJINA_S9_HOT_TEMP", "70")]).is_err());
        assert!(config(&[("MUJINA_S9_HOT_GAP_C", "5")]).is_err());
        assert!(config(&[("MUJINA_S9_HOT_GAP_C", "-18")]).is_err());
        assert!(config(&[("MUJINA_S9_HOT_GAP_C", "nan")]).is_err());
        assert!(config(&[("MUJINA_S9_HOT_BRINGUP_TRIES", "11")]).is_err());
        assert!(config(&[("MUJINA_S9_HOT_BRINGUP_TRIES", "1.5")]).is_err());
    }
}
