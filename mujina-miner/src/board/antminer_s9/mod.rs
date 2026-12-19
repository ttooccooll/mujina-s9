//! Antminer S9, run from its own control board.
//!
//! Mujina runs on the S9's Zynq control board in place of the stock miner,
//! under the Braiins OS kernel and FPGA bitstream. Each hashboard is one
//! [`Bm1387Thread`] talking to its chain through the s9-io core. The board
//! itself looks after what the chains share or cannot do alone:
//!
//! - starting each hashboard's voltage controller and sending it a
//!   heartbeat every second, without which it powers the board down;
//! - the fans, run by the policy in [`fans`];
//! - shutting everything down on a thermal or fan fault.
//!
//! Hashboards are found by their plug pins at start. The board takes its
//! settings from `MUJINA_S9_*` variables, see [`config`].

pub mod config;
pub mod fans;
pub mod tuner;

use std::sync::{Arc, Mutex as StdMutex, RwLock};
use std::time::Duration;

use anyhow::{Result, bail};
use async_trait::async_trait;
use tokio::sync::{Mutex, watch};
use tokio::task::JoinHandle;
use tokio::time::{self, Instant, MissedTickBehavior};
use tokio_util::sync::CancellationToken;

use self::config::S9Config;
use self::fans::{Decision, FanControl, FanPid, Reading};
use self::tuner::{ChainTuner, SavedClocks, TuneSettings};
use super::{BackplaneConnector, BoardInfo, VirtualBoardDescriptor};
use crate::api_client::types::{
    BoardTelemetry, Fan, PowerMeasurement, TemperatureSensor, ThreadTelemetry,
};
use crate::asic::bm13xx::peripherals::{BoardPeripherals, ResetLine};
use crate::asic::bm1387::CORES_PER_CHIP;
use crate::asic::bm1387::fpga::{ChainWindows, FpgaChain, Mmio};
use crate::asic::bm1387::sensor::{BoardTemperature, SENSOR_CHIP_INDEX};
use crate::asic::bm1387::thread::{Bm1387Thread, ChainControl, ChipStats};
use crate::asic::hash_thread::{HashThread, HashThreadStatus};
use crate::peripheral::s9_pic::{
    FactoryData, PicRegulator, PicTiming, S9Pic, SharedI2c, SharedPic,
};

use crate::tracing::prelude::*;
use crate::types::Temperature;

/// Device type the backplane looks this board up by.
pub const DEVICE_TYPE: &str = "antminer_s9";

inventory::submit! {
    VirtualBoardDescriptor {
        device_type: DEVICE_TYPE,
        name: "Antminer S9",
        create_fn: || Box::pin(create_from_env()),
    }
}

/// First reset line, for connector 1; connector `n` uses `+ n - 1`.
const RESET_GPIO_BASE: u32 = 888;
/// First plug-detect line; high when a hashboard is plugged in.
const PLUG_GPIO_BASE: u32 = 897;

/// Fan floor while the boards warm up.
const WARM_UP_PERCENT: u8 = 60;
/// Fan duty left behind on an orderly exit, with the boards off.
const EXIT_PERCENT: u8 = 50;
/// Heartbeats a voltage controller may miss in a row before it is
/// reported; it powers its board down by itself soon after.
const HEARTBEAT_MISSES: u32 = 3;
const THREAD_EXIT_TIMEOUT: Duration = Duration::from_secs(5);
/// How far back the API's count of working chips looks. At the default
/// ticket difficulty a working chip returns several results a minute.
const CENSUS_WINDOW: Duration = Duration::from_secs(120);

/// Is this a control board with the s9-io FPGA core loaded?
pub fn detect() -> bool {
    std::path::Path::new("/sys/class/uio").exists()
        && std::fs::read_dir("/sys/class/uio")
            .map(|entries| {
                entries.flatten().any(|e| {
                    std::fs::read_to_string(e.path().join("name"))
                        .is_ok_and(|name| name.trim() == "fan-control")
                })
            })
            .unwrap_or(false)
}

/// Timing of the board's own work. Tests shrink it.
#[derive(Clone, Debug)]
pub struct S9Timing {
    pub pic: PicTiming,
    /// Monitor period. The voltage controllers want a heartbeat at least
    /// this often.
    pub tick: Duration,
    /// After start, the fans get this long to spin up before they count.
    pub fan_spin_up: Duration,
    /// After start, the fan loop keeps at least 60 % this long, so a cold
    /// start does not overshoot.
    pub warm_up: Duration,
    /// How often the tuner looks at the chips' counts.
    pub tune_interval: Duration,
    /// A running board with no temperature reading for this long shuts
    /// the machine down: nothing else would catch it overheating.
    pub unread_limit: Duration,
    /// Longest wait for a hash thread to take tuned clocks, so a busy
    /// thread cannot hold up the heartbeats.
    pub set_clocks_timeout: Duration,
}

impl Default for S9Timing {
    fn default() -> Self {
        Self {
            pic: PicTiming::default(),
            tick: Duration::from_secs(1),
            fan_spin_up: Duration::from_secs(20),
            warm_up: Duration::from_secs(120),
            tune_interval: Duration::from_secs(30),
            unread_limit: Duration::from_secs(600),
            set_clocks_timeout: Duration::from_secs(3),
        }
    }
}

/// One hashboard connector's hardware.
pub struct ChainParts<M> {
    pub index: u8,
    pub windows: ChainWindows<M>,
    pub reset: Box<dyn ResetLine>,
}

/// The control board's hardware, as the board needs it.
pub struct S9Parts<M> {
    /// Connectors with a hashboard plugged in.
    pub chains: Vec<ChainParts<M>>,
    pub pic_bus: SharedI2c,
    pub fans: Box<dyn Mmio>,
}

#[cfg(target_os = "linux")]
async fn create_from_env() -> Result<BackplaneConnector> {
    let config = S9Config::from_env()?;
    let parts = linux_parts(&config)?;
    create_board(config, parts, S9Timing::default()).await
}

#[cfg(not(target_os = "linux"))]
async fn create_from_env() -> Result<BackplaneConnector> {
    bail!("the Antminer S9 control board runs Linux")
}

#[cfg(target_os = "linux")]
fn linux_parts(config: &S9Config) -> Result<S9Parts<crate::asic::bm1387::fpga::uio::UioMapping>> {
    use anyhow::Context;

    use crate::asic::bm1387::fpga::uio::UioMapping;
    use crate::hw_trait::PinValue;
    use crate::hw_trait::linux::{LinuxI2c, SysfsGpio};

    let gpio = SysfsGpio::new(&config.gpio_root);
    let mut chains = Vec::new();
    for &index in &config.chains {
        let line = PLUG_GPIO_BASE + u32::from(index) - 1;
        let plug = gpio
            .pin(line)
            .with_context(|| format!("plug pin of chain {index} (gpio {line})"))?;
        if plug.read_value()? != PinValue::High {
            info!(chain = index, "No hashboard plugged in");
            continue;
        }
        let windows =
            ChainWindows::open(index).with_context(|| format!("FPGA windows of chain {index}"))?;
        let mut reset = gpio.pin(RESET_GPIO_BASE + u32::from(index) - 1)?;
        reset.set_output(PinValue::Low)?;
        chains.push(ChainParts {
            index,
            windows,
            reset: Box::new(GpioReset(reset)),
        });
    }
    if chains.is_empty() {
        bail!("no hashboards plugged in on chains {:?}", config.chains);
    }

    let bus = LinuxI2c::open(&config.i2c_bus)
        .with_context(|| format!("opening {}", config.i2c_bus.display()))?;
    let fans = UioMapping::open_by_name("fan-control").context("fan control window")?;

    Ok(S9Parts {
        chains,
        pic_bus: Arc::new(Mutex::new(Box::new(bus))),
        fans: Box::new(fans),
    })
}

/// A hashboard's reset line: low holds the chips in reset.
#[cfg(target_os = "linux")]
struct GpioReset(crate::hw_trait::linux::SysfsPin);

#[cfg(target_os = "linux")]
#[async_trait]
impl ResetLine for GpioReset {
    async fn assert(&mut self) -> Result<()> {
        use crate::hw_trait::{GpioPin, PinValue};
        Ok(self.0.write(PinValue::Low).await?)
    }

    async fn release(&mut self) -> Result<()> {
        use crate::hw_trait::{GpioPin, PinValue};
        Ok(self.0.write(PinValue::High).await?)
    }
}

/// Each chip's factory clock, kept within the tuner's limits, as the
/// place to start tuning from.
fn factory_start(factory: &FactoryData, tune: &TuneSettings) -> Option<Vec<u64>> {
    let clocks = factory.chip_clocks_hz()?;
    Some(
        clocks
            .iter()
            .map(|&hz| hz.clamp(tune.min_hz, tune.max_hz))
            .collect(),
    )
}

/// Builds the board from its parts: starts each voltage controller, makes
/// a hash thread per chain that started, and sets the monitor going.
pub async fn create_board<M: Mmio + 'static>(
    config: S9Config,
    parts: S9Parts<M>,
    timing: S9Timing,
) -> Result<BackplaneConnector> {
    let saved = match (&config.tune, &config.tune_file) {
        (Some(_), Some(path)) if path.exists() => match tuner::load_clocks(path) {
            Ok(saved) => {
                info!(file = %path.display(), chains = saved.len(), "Starting from saved clocks");
                saved
            }
            Err(e) => {
                warn!(error = format!("{e:#}"), "Ignoring saved clocks");
                SavedClocks::new()
            }
        },
        _ => SavedClocks::new(),
    };

    let (thread_shutdown_tx, thread_shutdown_rx) = watch::channel(());
    let mut threads: Vec<Box<dyn HashThread>> = Vec::new();
    let mut chains = Vec::new();

    for part in parts.chains {
        let mut pic = S9Pic::new(parts.pic_bus.clone(), part.index, timing.pic.clone());
        let factory = match pic.start().await {
            Ok(factory) => {
                if let Some(bad) = &factory.bad_cores {
                    let total: u32 = bad.iter().map(|&b| u32::from(b)).sum();
                    info!(chain = part.index, bad_cores = total, "Factory test data");
                }
                factory
            }
            Err(e) => {
                error!(chain = part.index, error = %e, "Voltage controller did not start; chain left off");
                continue;
            }
        };
        let pic: SharedPic = Arc::new(Mutex::new(pic));

        let peripherals = BoardPeripherals {
            reset_line: part.reset,
            voltage_regulator: Box::new(PicRegulator(pic.clone())),
        };
        let fpga = FpgaChain::new(part.windows, config.chain.midstates);
        let name = format!("S9 chain {}", part.index);
        let mut settings = config.chain.clone();
        if let Some(clocks) = saved.get(&part.index) {
            // A saved file is only as good as whatever wrote it, so its
            // clocks are held to the tuner's limits too.
            let (min, max) = config
                .tune
                .as_ref()
                .map_or((100_000_000, 900_000_000), |t| (t.min_hz, t.max_hz));
            settings.chip_frequency_hz = clocks.iter().map(|&hz| hz.clamp(min, max)).collect();
        } else if let Some(tune) = &config.tune
            && config.tune_from_factory
            && let Some(clocks) = factory_start(&factory, tune)
        {
            let mean = clocks.iter().sum::<u64>() / clocks.len().max(1) as u64;
            info!(
                chain = part.index,
                mean_mhz = mean / 1_000_000,
                "Starting from the factory clocks"
            );
            settings.chip_frequency_hz = clocks;
        }
        let expected_chips = settings.expected_chips;
        let thread = Bm1387Thread::new(
            name.clone(),
            settings,
            fpga,
            peripherals,
            thread_shutdown_rx.clone(),
        );
        chains.push(ChainWatch {
            index: part.index,
            name,
            pic,
            temperature: thread.temperature(),
            status: thread.status_handle(),
            control: thread.control(),
            chip_stats: thread.chip_stats(),
            tuner: None,
            bad_cores: factory.bad_cores,
            last_tuned: None,
            last: None,
            heartbeat_misses: 0,
            expected_chips,
            census: None,
            active_chips: 0,
            census_first: true,
        });
        threads.push(Box::new(thread));
    }
    drop(thread_shutdown_rx);
    if threads.is_empty() {
        bail!("no hashboard's voltage controller started");
    }

    let board_name = "antminer-s9".to_string();
    let (telemetry_tx, telemetry_rx) = watch::channel(BoardTelemetry {
        name: board_name.clone(),
        model: "Antminer S9".into(),
        ..Default::default()
    });

    let cancel = CancellationToken::new();
    let monitor = Monitor {
        name: board_name,
        config,
        chains,
        fans: FanControl::new(parts.fans),
        pid: FanPid::default(),
        thread_shutdown: thread_shutdown_tx,
        timing,
        started: Instant::now(),
        last_regulated: None,
        commanded_percent: None,
        last_tune: None,
        unread_since: None,
    };
    let handle: JoinHandle<()> = tokio::spawn(monitor.run(telemetry_tx, cancel.clone()));

    Ok(BackplaneConnector {
        info: BoardInfo {
            model: "Antminer S9".into(),
            firmware_version: None,
            serial_number: None,
        },
        threads,
        telemetry_rx,
        shutdown: Some(Box::pin(async move {
            cancel.cancel();
            let _ = handle.await;
        })),
    })
}

/// What the monitor follows of one chain.
struct ChainWatch {
    index: u8,
    name: String,
    pic: SharedPic,
    temperature: watch::Receiver<Option<BoardTemperature>>,
    status: Arc<RwLock<HashThreadStatus>>,
    control: ChainControl,
    chip_stats: ChipStats,
    tuner: Option<ChainTuner>,
    /// Bad cores per chip from the factory test, for the tuner.
    bad_cores: Option<Vec<u8>>,
    last_tuned: Option<Instant>,
    /// The last good reading and when it came.
    last: Option<(Instant, BoardTemperature)>,
    heartbeat_misses: u32,
    /// Chips the board was built with.
    expected_chips: usize,
    /// Good results per chip at the start of the current census window.
    census: Option<(Instant, Vec<u64>)>,
    /// Chips that returned good work in the last census window.
    active_chips: usize,
    /// Whether the census is still in its first window.
    census_first: bool,
}

impl ChainWatch {
    /// Counts the chips that returned good work over the last
    /// [`CENSUS_WINDOW`], from the counts the chain already keeps. A
    /// chip whose count went down was brought up again; any work since
    /// counts.
    fn census(&mut self, now: Instant) -> usize {
        let good: Vec<u64> = self
            .chip_stats
            .read()
            .unwrap()
            .iter()
            .map(|c| c.good)
            .collect();
        match &self.census {
            // Until a whole window has passed, count every chip that
            // has answered since bring-up.
            Some((at, _)) if now - *at < CENSUS_WINDOW => {
                if self.census_first {
                    self.active_chips = good.iter().filter(|&&g| g > 0).count();
                }
            }
            Some((_, before)) if before.len() == good.len() => {
                self.census_first = false;
                self.active_chips = good
                    .iter()
                    .zip(before)
                    .filter(|&(now, before)| now > before || (now < before && *now > 0))
                    .count();
                self.census = Some((now, good));
            }
            _ => {
                // First look, or the chain came up with another chip
                // count: credit what has answered so far.
                self.active_chips = good.iter().filter(|&&g| g > 0).count();
                self.census = Some((now, good));
                self.census_first = true;
            }
        }
        self.active_chips
    }

    fn reading(&mut self, now: Instant, silence_limit: Duration) -> Reading {
        // A chain that is off or being brought up again has no clocks.
        // Its old reading says nothing, and its sensor is not read until
        // it is up, so that silence is not a sensor failure.
        if self.control.clocks().is_empty() {
            self.last = None;
            self.temperature.mark_unchanged();
            return Reading::Unknown;
        }
        if let Some(t) = *self.temperature.borrow_and_update()
            && t.chip().is_some()
        {
            self.last = Some((now, t));
        }
        match self.last {
            None => Reading::Unknown,
            Some((at, _)) if now - at > silence_limit => Reading::Failed,
            Some((_, t)) => t.chip().map_or(Reading::Unknown, Reading::Celsius),
        }
    }
}

struct Monitor {
    name: String,
    config: S9Config,
    chains: Vec<ChainWatch>,
    fans: FanControl,
    pid: FanPid,
    thread_shutdown: watch::Sender<()>,
    timing: S9Timing,
    started: Instant,
    last_regulated: Option<Instant>,
    commanded_percent: Option<u8>,
    last_tune: Option<Instant>,
    /// Since when a running board has had no temperature reading.
    unread_since: Option<Instant>,
}

impl Monitor {
    async fn run(mut self, telemetry_tx: watch::Sender<BoardTelemetry>, cancel: CancellationToken) {
        // Full cooling until the boards' temperatures are known.
        self.set_fans(100);
        let mut tick = time::interval(self.timing.tick);
        tick.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let mut last_log = Instant::now();

        loop {
            tokio::select! {
                _ = tick.tick() => {
                    if let Some(reason) = self.tick(&telemetry_tx, &mut last_log).await {
                        error!(board = %self.name, reason, "Shutting the hashboards down");
                        self.set_fans(100);
                        self.power_down().await;
                        // Fans stay at full speed and the controllers,
                        // without heartbeats, keep the boards off.
                        cancel.cancelled().await;
                        return;
                    }
                }
                _ = cancel.cancelled() => {
                    self.power_down().await;
                    self.set_fans(EXIT_PERCENT);
                    return;
                }
            }
        }
    }

    /// One monitor period. Returns a reason to shut down, if any.
    async fn tick(
        &mut self,
        telemetry_tx: &watch::Sender<BoardTelemetry>,
        last_log: &mut Instant,
    ) -> Option<&'static str> {
        let now = Instant::now();
        self.heartbeats().await;

        let silence = self.config.sensor_silence_limit();
        let readings: Vec<Reading> = self
            .chains
            .iter_mut()
            .map(|c| c.reading(now, silence))
            .collect();
        let hottest = Reading::hottest(readings.iter().copied());

        let rpm = self.fans.rpm();
        let spinning = if now - self.started < self.timing.fan_spin_up {
            usize::MAX
        } else {
            rpm.iter().filter(|&&r| r > 0).count()
        };

        // A board long enough to carry a sensor but without a reading may
        // be the hottest one, so it holds the fans at full speed (the
        // shutdown checks on the other boards still apply).
        let unread =
            self.chains.iter().zip(&readings).any(|(c, r)| {
                *r == Reading::Unknown && c.control.clocks().len() > SENSOR_CHIP_INDEX
            });
        if !unread {
            self.unread_since = None;
        } else if now - *self.unread_since.get_or_insert(now) > self.timing.unread_limit {
            return Some("a board's temperature could not be read");
        }
        let decision = match fans::decide(&self.config.limits, hottest, spinning) {
            Decision::Regulate { .. } if unread => {
                Decision::FixedPercent(100, "a board's temperature is not known")
            }
            decision => decision,
        };
        match decision {
            Decision::Shutdown(reason) => return Some(reason),
            Decision::FixedPercent(p, _) => {
                self.last_regulated = None;
                self.set_fans(p);
            }
            Decision::Regulate { temperature } => {
                let percent = match self.config.fan_percent {
                    Some(p) => p,
                    None => {
                        let dt = self.last_regulated.map_or(self.timing.tick, |at| now - at);
                        self.last_regulated = Some(now);
                        let min = if now - self.started < self.timing.warm_up {
                            WARM_UP_PERCENT.max(self.config.limits.min_percent)
                        } else {
                            self.config.limits.min_percent
                        };
                        self.pid
                            .update(self.config.limits.target, temperature, dt, min, 100)
                    }
                };
                self.set_fans(percent);
            }
        }

        // Step-ups wait while the fans are near their limit or the
        // hottest chip nears the hot mark: more clock means more heat.
        let cool = !unread
            && matches!(hottest, Reading::Celsius(t) if t < self.config.limits.hot - 5.0)
            && self.commanded_percent.is_some_and(|p| p < 90);
        self.tune(now, cool).await;

        let telemetry = self.telemetry(now, &readings, rpm).await;
        if now - *last_log >= Duration::from_secs(30) {
            *last_log = now;
            let mean_mhz: Vec<u64> = self
                .chains
                .iter()
                .map(|c| {
                    let clocks = c.control.clocks();
                    clocks.iter().sum::<u64>() / clocks.len().max(1) as u64 / 1_000_000
                })
                .collect();
            // Nonces that fail the chip's ticket check, per chain since
            // bring-up: the chips' own error rate, whatever the pool sees.
            let error_pct: Vec<String> = self
                .chains
                .iter()
                .map(|c| {
                    let st = c.status.read().unwrap();
                    let all = st.chip_shares_found + st.hardware_errors;
                    if all == 0 {
                        "-".to_string()
                    } else {
                        format!("{:.2}", 100.0 * st.hardware_errors as f64 / all as f64)
                    }
                })
                .collect();
            info!(
                board = %self.name,
                hottest = ?hottest,
                fan_percent = ?self.commanded_percent,
                fan_rpm = ?rpm,
                mean_mhz = ?mean_mhz,
                error_pct = ?error_pct,
                "Board status"
            );
        }
        let _ = telemetry_tx.send(telemetry);
        None
    }

    /// Lets each chain's tuner judge its chips and applies what it asks.
    async fn tune(&mut self, now: Instant, allow_up: bool) {
        let Some(settings) = self.config.tune.clone() else {
            return;
        };
        if self
            .last_tune
            .is_some_and(|at| now - at < self.timing.tune_interval)
        {
            return;
        }
        self.last_tune = Some(now);

        let mut changed = false;
        for chain in &mut self.chains {
            let clocks = chain.control.clocks();
            if clocks.is_empty() {
                continue;
            }
            let counts = chain.chip_stats.read().unwrap().clone();
            let Some(tuner) = chain.tuner.as_mut() else {
                let mut tuner = ChainTuner::new(settings.clone(), &clocks, &counts);
                if let Some(bad) = &chain.bad_cores {
                    tuner = tuner.with_bad_cores(bad);
                }
                chain.tuner = Some(tuner);
                chain.last_tuned = Some(now);
                continue;
            };
            let dt = chain.last_tuned.map_or(Duration::ZERO, |at| now - at);
            chain.last_tuned = Some(now);
            let Some(wanted) = tuner.update(&counts, dt, allow_up) else {
                continue;
            };
            let set = time::timeout(
                self.timing.set_clocks_timeout,
                chain.control.set_clocks(wanted),
            );
            let Ok(result) = set.await else {
                // The clocks may still land; start the tuner afresh from
                // whatever the chain reports next round.
                warn!(
                    chain = chain.index,
                    "Hash thread busy; tuning skipped this round"
                );
                chain.tuner = None;
                continue;
            };
            match result {
                Ok(actual) => {
                    tuner.applied(&actual);
                    changed = true;
                    let mean = actual.iter().sum::<u64>() / actual.len().max(1) as u64;
                    let min = actual.iter().min().copied().unwrap_or(0);
                    let max = actual.iter().max().copied().unwrap_or(0);
                    info!(
                        chain = chain.index,
                        mean_mhz = mean / 1_000_000,
                        min_mhz = min / 1_000_000,
                        max_mhz = max / 1_000_000,
                        "Clocks tuned"
                    );
                }
                Err(e) => warn!(chain = chain.index, error = %e, "Could not set tuned clocks"),
            }
        }

        if changed && let Some(path) = &self.config.tune_file {
            let saved: SavedClocks = self
                .chains
                .iter()
                .filter_map(|c| c.tuner.as_ref().map(|t| (c.index, t.clocks())))
                .collect();
            if let Err(e) = tuner::save_clocks(path, &saved) {
                warn!(error = format!("{e:#}"), "Could not save tuned clocks");
            }
        }
    }

    async fn heartbeats(&mut self) {
        for chain in &mut self.chains {
            let result = chain.pic.lock().await.heartbeat().await;
            match result {
                Ok(()) => chain.heartbeat_misses = 0,
                Err(e) => {
                    chain.heartbeat_misses += 1;
                    if chain.heartbeat_misses == HEARTBEAT_MISSES {
                        error!(
                            chain = chain.index,
                            error = %e,
                            "Voltage controller is not taking heartbeats; it will power the board down"
                        );
                    }
                }
            }
        }
    }

    fn set_fans(&mut self, percent: u8) {
        if self.commanded_percent != Some(percent) {
            self.fans.set_percent(percent);
            self.commanded_percent = Some(percent);
        }
    }

    /// Stops the hash threads, which power their boards off, then makes
    /// sure every board is off whatever the threads managed.
    async fn power_down(&mut self) {
        let _ = self.thread_shutdown.send(());
        if time::timeout(THREAD_EXIT_TIMEOUT, self.thread_shutdown.closed())
            .await
            .is_err()
        {
            warn!(board = %self.name, "Timed out waiting for the chains to stop");
        }
        for chain in &self.chains {
            if let Err(e) = chain.pic.lock().await.enable(false).await {
                warn!(chain = chain.index, error = %e, "Could not switch the board off; it will switch itself off without heartbeats");
            }
        }
    }

    async fn telemetry(
        &mut self,
        now: Instant,
        readings: &[Reading],
        rpm: [u32; 4],
    ) -> BoardTelemetry {
        let mut temperatures = Vec::new();
        let mut powers = Vec::new();
        let mut threads = Vec::new();
        for (chain, reading) in self.chains.iter_mut().zip(readings) {
            let last = chain.last.map(|(_, t)| t);
            let board_c = last.and_then(|t| t.local);
            let chip_c = match reading {
                Reading::Celsius(t) => Some(*t),
                _ => None,
            };
            temperatures.push(TemperatureSensor {
                name: format!("chain{}-board", chain.index),
                temperature: board_c.map(Temperature::from_celsius),
            });
            temperatures.push(TemperatureSensor {
                name: format!("chain{}-chip", chain.index),
                temperature: chip_c.map(Temperature::from_celsius),
            });
            let mut pic = chain.pic.lock().await;
            let enabled = pic.is_enabled();
            let volts = if enabled {
                pic.voltage().await.ok().map(|v| v.volts())
            } else {
                Some(0.0)
            };
            drop(pic);
            powers.push(PowerMeasurement {
                name: format!("chain{}", chain.index),
                voltage_v: volts,
                current_a: None,
                power_w: None,
            });
            let status = chain.status.read().unwrap().clone();
            let clocks = chain.control.clocks();
            let clock_sum: u64 = clocks.iter().sum();
            let active_chips = if clocks.is_empty() {
                chain.census = None;
                0
            } else {
                chain.census(now)
            };
            threads.push(ThreadTelemetry {
                name: chain.name.clone(),
                hashrate: status.hashrate.0,
                is_active: status.is_active,
                expected_hashrate: clock_sum * CORES_PER_CHIP as u64,
                expected_chips: chain.expected_chips as u16,
                active_chips: active_chips as u16,
                frequency_mhz: if clocks.is_empty() {
                    0.0
                } else {
                    clock_sum as f32 / clocks.len() as f32 / 1e6
                },
                hardware_errors: status.hardware_errors,
                chip_temperature_c: chip_c,
                board_temperature_c: board_c,
                voltage_v: volts,
            });
        }
        let percent = self.commanded_percent;
        BoardTelemetry {
            name: self.name.clone(),
            model: "Antminer S9".into(),
            serial: None,
            fans: rpm
                .iter()
                .enumerate()
                .map(|(n, &rpm)| Fan {
                    name: format!("fan{}", n + 1),
                    rpm: Some(rpm),
                    percent,
                    target_percent: self.config.fan_percent,
                })
                .collect(),
            temperatures,
            powers,
            threads,
        }
    }
}

/// A fan window for tests and simulation: tachometers you set, a PWM
/// register you can read back.
#[derive(Clone, Default)]
pub struct FakeFanWindow(Arc<StdMutex<[u32; 5]>>);

impl FakeFanWindow {
    pub fn set_rps(&self, rps: [u32; 4]) {
        self.0.lock().unwrap()[..4].copy_from_slice(&rps);
    }

    pub fn percent(&self) -> u8 {
        self.0.lock().unwrap()[4] as u8
    }
}

impl Mmio for FakeFanWindow {
    fn read32(&mut self, offset: usize) -> u32 {
        self.0.lock().unwrap()[offset / 4]
    }

    fn write32(&mut self, offset: usize, value: u32) {
        self.0.lock().unwrap()[offset / 4] = value;
    }
}

#[cfg(test)]
mod tests {
    use tokio::sync::mpsc;

    use super::*;
    use crate::asic::bm1387::fpga::fake::{FakeFpga, FakeWindow};
    use crate::asic::bm1387::sensor::SENSOR_CHIP_INDEX;
    use crate::asic::bm1387::sim::{SimChain, SimI2cDevice};
    use crate::asic::bm1387::thread::ChainSettings;
    use crate::asic::bm1387::work::tests::{fixed_template, task_for};
    use crate::job_source::GeneralPurposeBits;
    use crate::peripheral::s9_pic::EXPECTED_VERSION;
    use crate::peripheral::s9_pic::fake::{FakePicBus, FakePicHandle};

    struct NoReset;
    #[async_trait]
    impl ResetLine for NoReset {
        async fn assert(&mut self) -> Result<()> {
            Ok(())
        }
        async fn release(&mut self) -> Result<()> {
            Ok(())
        }
    }

    struct Rig {
        connector: BackplaneConnector,
        fpgas: Vec<FakeFpga>,
        pics: Vec<FakePicHandle>,
        fans: FakeFanWindow,
        _shares: Vec<mpsc::Receiver<crate::asic::hash_thread::Share>>,
    }

    fn sensor(remote: u8) -> SimI2cDevice {
        // A TMP451 in extended range: local 45.5 C, remote `remote - 64`.
        SimI2cDevice::new(
            0x4c,
            &[
                (0xfe, 0x55),
                (0xff, 0x13),
                (0x03, 0x04),
                (0x02, 0x00),
                (0x00, 64 + 45),
                (0x15, 0x80),
                (0x01, remote),
                (0x10, 0x00),
            ],
        )
    }

    fn timing() -> S9Timing {
        S9Timing {
            pic: PicTiming {
                byte_tries: 3,
                retry_delay: Duration::from_millis(1),
                reset_delay: Duration::from_millis(5),
                command_delay: Duration::from_millis(1),
            },
            tick: Duration::from_millis(20),
            fan_spin_up: Duration::from_millis(100),
            warm_up: Duration::ZERO,
            tune_interval: Duration::from_millis(50),
            // Longer than a 62-chip bring-up takes in a debug build.
            unread_limit: Duration::from_secs(20),
            set_clocks_timeout: Duration::from_millis(500),
        }
    }

    /// Chain 6 has 62 chips and the sensor, chain 7 three chips and none,
    /// chain 8 a voltage controller with firmware the driver does not know.
    async fn rig() -> Rig {
        rig_with(|_| {}).await
    }

    async fn rig_with(adjust: impl FnOnce(&mut S9Config)) -> Rig {
        rig_on([(6, 62), (7, 3), (8, 3)], adjust).await
    }

    /// A rig with these chip counts per chain; only chain 6 has a sensor.
    async fn rig_on(layout: [(u8, usize); 3], adjust: impl FnOnce(&mut S9Config)) -> Rig {
        let mut config = S9Config {
            chain: ChainSettings {
                accept_fewer_chips: true,
                power_delay: Duration::from_millis(1),
                reply_timeout: Duration::from_millis(20),
                poll_interval: Duration::from_millis(1),
                status_interval: Duration::from_millis(50),
                temperature_interval: Duration::from_millis(30),
                ..ChainSettings::default()
            },
            ..S9Config::default()
        };
        adjust(&mut config);

        let mut bus = FakePicBus::new();
        let pics = vec![
            bus.add(6, EXPECTED_VERSION),
            bus.add(7, EXPECTED_VERSION),
            bus.add(8, 0x04),
        ];
        for pic in &pics {
            // The fake's reset takes as long as the driver waits.
            pic.lock().unwrap().reset_time = Duration::from_millis(2);
        }

        let mut fpgas = Vec::new();
        let mut chains = Vec::new();
        for (index, chips) in layout {
            let mut sim = SimChain::new(chips);
            sim.zero_bits = 4;
            sim.nonce_window = 0..256;
            if index == 6 {
                sim.attach_i2c(SENSOR_CHIP_INDEX, sensor(64 + 71));
            }
            let fake = FakeFpga::new(sim);
            fake.state().job_period = Some(Duration::from_micros(200));
            chains.push(ChainParts::<FakeWindow> {
                index,
                windows: fake.windows(),
                reset: Box::new(NoReset),
            });
            fpgas.push(fake);
        }

        let fans = FakeFanWindow::default();
        fans.set_rps([80, 82, 0, 0]);
        let parts = S9Parts {
            chains,
            pic_bus: Arc::new(Mutex::new(Box::new(bus))),
            fans: Box::new(fans.clone()),
        };
        let mut connector = create_board(config, parts, timing()).await.unwrap();

        let mut shares = Vec::new();
        for thread in &mut connector.threads {
            let (tx, rx) = mpsc::channel(100_000);
            let mut task = task_for(fixed_template(GeneralPurposeBits::full()));
            task.share_tx = tx;
            thread.update_task(task).await.unwrap();
            shares.push(rx);
        }
        Rig {
            connector,
            fpgas,
            pics,
            fans,
            _shares: shares,
        }
    }

    async fn wait_for(what: &str, check: impl FnMut() -> bool) {
        wait_within(Duration::from_secs(10), what, check).await;
    }

    async fn wait_within(limit: Duration, what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + limit;
        while !check() {
            assert!(Instant::now() < deadline, "timed out waiting for {what}");
            time::sleep(Duration::from_millis(10)).await;
        }
    }

    fn chip_temperature(telemetry: &BoardTelemetry, chain: u8) -> Option<f32> {
        telemetry
            .temperatures
            .iter()
            .find(|t| t.name == format!("chain{chain}-chip"))
            .and_then(|t| t.temperature)
            .map(|t| t.as_degrees_c())
    }

    #[tokio::test]
    async fn a_full_board_without_a_reading_keeps_the_fans_at_full_speed() {
        // Chain 7 is long enough to carry a sensor but none answers.
        let mut rig = rig_on([(6, 62), (7, 62), (8, 3)], |_| {}).await;
        let telemetry = rig.connector.telemetry_rx.clone();
        wait_for("a chip temperature", || {
            chip_temperature(&telemetry.borrow(), 6) == Some(71.0)
        })
        .await;
        // Chain 6 alone would let the fans slow, as in the test above.
        time::sleep(Duration::from_millis(500)).await;
        assert_eq!(rig.fans.percent(), 100);
        assert!(rig.pics[0].lock().unwrap().powered());
        assert!(rig.pics[1].lock().unwrap().powered());
        rig.connector.shutdown.take().unwrap().await;
    }

    #[tokio::test]
    async fn a_board_never_read_shuts_the_machine_down() {
        // Chain 7's sensor never answers, so nothing would see it overheat.
        let mut rig = rig_on([(6, 62), (7, 62), (8, 3)], |_| {}).await;
        let pics = rig.pics.clone();
        let limit = timing().unread_limit + Duration::from_secs(10);
        wait_within(limit, "the boards to be switched off", || {
            !pics[0].lock().unwrap().powered() && !pics[1].lock().unwrap().powered()
        })
        .await;
        assert_eq!(rig.fans.percent(), 100);
        rig.connector.shutdown.take().unwrap().await;
    }

    #[tokio::test]
    async fn runs_the_boards_and_cools_them() {
        let mut rig = rig().await;
        // Chain 8's controller was refused, so it has no thread.
        assert_eq!(rig.connector.threads.len(), 2);

        let telemetry = rig.connector.telemetry_rx.clone();
        wait_for("a chip temperature", || {
            chip_temperature(&telemetry.borrow(), 6) == Some(71.0)
        })
        .await;
        // At 71 C against an 80 C target the loop slows the fans down.
        wait_for("the fans to slow", || rig.fans.percent() < 60).await;

        {
            let t = telemetry.borrow();
            assert_eq!(chip_temperature(&t, 7), None);
            assert_eq!(t.fans[0].rpm, Some(4800));
            let chain6 = t.powers.iter().find(|p| p.name == "chain6").unwrap();
            assert!((chain6.voltage_v.unwrap() - 8.8).abs() < 0.01);

            // The same chain as the API's per-thread view shows it.
            let thread = t.threads.iter().find(|t| t.name == "S9 chain 6").unwrap();
            assert_eq!(thread.chip_temperature_c, Some(71.0));
            assert!((thread.voltage_v.unwrap() - 8.8).abs() < 0.01);
            assert!(thread.expected_chips > 0);
            assert!(thread.active_chips <= thread.expected_chips);
            assert!(thread.frequency_mhz > 0.0);
            // Clocks times cores, over the chips that came up.
            let full_chain = thread.frequency_mhz as f64
                * 1e6
                * crate::asic::bm1387::CORES_PER_CHIP as f64
                * thread.expected_chips as f64;
            let ratio = thread.expected_hashrate as f64 / full_chain;
            assert!(
                (0.9..1.001).contains(&ratio),
                "expected hashrate {} vs a full chain's {full_chain}",
                thread.expected_hashrate
            );
        }
        for pic in &rig.pics[..2] {
            let mut p = pic.lock().unwrap();
            assert!(p.powered());
            assert!(p.heartbeats > 3);
        }
        assert!(!rig.pics[2].lock().unwrap().powered());
        assert!(rig.fpgas[0].state().jobs_sent > 100);

        rig.connector.shutdown.take().unwrap().await;
        for pic in &rig.pics {
            let mut p = pic.lock().unwrap();
            assert!(!p.powered());
            assert_eq!(p.flash_writes, 0);
        }
        assert_eq!(rig.fans.percent(), EXIT_PERCENT);
    }

    #[tokio::test]
    async fn tunes_clean_chips_up_and_saves_their_clocks() {
        let dir = std::env::temp_dir().join(format!("s9-tune-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("clocks");
        let file_for_config = file.clone();
        let mut rig = rig_with(move |c| {
            // The simulator's hashes have four leading zero bits.
            let mut t = [0xff; 32];
            t[0] = 0x0f;
            c.chain.nonce_check_target = Some(crate::types::Target::from_be_bytes(t));
            c.tune = Some(tuner::TuneSettings {
                min_hz: 600_000_000,
                max_hz: 700_000_000,
                // The simulator returns far more nonces than real chips,
                // so a tiny sample is plenty.
                min_expected: 0.01,
                ..tuner::TuneSettings::default()
            });
            c.tune_file = Some(file_for_config);
        })
        .await;
        // Cool enough for step-ups: 71 C, fans well under 90 %.
        wait_for("the fans to slow", || rig.fans.percent() < 60).await;

        // Chips whose results pass the check count as working.
        let telemetry = rig.connector.telemetry_rx.clone();
        wait_for("chips counted as working", || {
            telemetry
                .borrow()
                .threads
                .iter()
                .any(|t| t.active_chips > 0 && t.active_chips <= t.expected_chips)
        })
        .await;

        wait_for("the clock file", || {
            tuner::load_clocks(&file).is_ok_and(|saved| {
                saved
                    .get(&7)
                    .is_some_and(|c| c.iter().all(|&hz| hz == 700_000_000))
            })
        })
        .await;
        let saved = tuner::load_clocks(&file).unwrap();
        assert_eq!(saved[&6].len(), 62);
        assert!(saved[&6].iter().all(|&hz| hz > 650_000_000));
        assert!(!saved.contains_key(&8));

        rig.connector.shutdown.take().unwrap().await;
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tuning_starts_from_factory_clocks_within_limits() {
        let tune = tuner::TuneSettings {
            min_hz: 600_000_000,
            max_hz: 700_000_000,
            ..tuner::TuneSettings::default()
        };
        // Bitmain table indexes for 675, 800 and 518 MHz.
        let factory = FactoryData {
            frequency_index: Some(vec![78, 98, 50]),
            ..Default::default()
        };
        assert_eq!(
            factory_start(&factory, &tune),
            Some(vec![675_000_000, 700_000_000, 600_000_000])
        );
        assert_eq!(factory_start(&FactoryData::default(), &tune), None);
    }

    #[tokio::test]
    async fn shuts_down_when_a_chip_runs_too_hot() {
        let mut rig = rig().await;
        let telemetry = rig.connector.telemetry_rx.clone();
        wait_for("a chip temperature", || {
            chip_temperature(&telemetry.borrow(), 6).is_some()
        })
        .await;

        rig.fpgas[0]
            .state()
            .sim
            .i2c_mut(SENSOR_CHIP_INDEX)
            .unwrap()
            .registers
            .insert(0x01, 64 + 110);

        let pics = rig.pics.clone();
        wait_for("the boards to switch off", || {
            pics.iter().all(|p| !p.lock().unwrap().powered())
        })
        .await;
        assert_eq!(rig.fans.percent(), 100);

        // Without heartbeats the controllers stay off.
        let beats = rig.pics[0].lock().unwrap().heartbeats;
        time::sleep(Duration::from_millis(100)).await;
        assert_eq!(rig.pics[0].lock().unwrap().heartbeats, beats);
        rig.connector.shutdown.take().unwrap().await;
    }

    #[tokio::test]
    async fn shuts_down_when_the_fans_stop() {
        let mut rig = rig().await;
        time::sleep(Duration::from_millis(150)).await;
        assert!(rig.pics[0].lock().unwrap().powered());

        rig.fans.set_rps([0, 0, 0, 0]);
        let pics = rig.pics.clone();
        wait_for("the boards to switch off", || {
            pics.iter().all(|p| !p.lock().unwrap().powered())
        })
        .await;
        rig.connector.shutdown.take().unwrap().await;
    }
}
