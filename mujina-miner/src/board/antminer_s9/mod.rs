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
use super::{BackplaneConnector, BoardInfo, VirtualBoardDescriptor};
use crate::api_client::types::{
    BoardTelemetry, Fan, PowerMeasurement, TemperatureSensor, ThreadTelemetry,
};
use crate::asic::bm13xx::peripherals::{BoardPeripherals, ResetLine};
use crate::asic::bm1387::fpga::{ChainWindows, FpgaChain, Mmio};
use crate::asic::bm1387::sensor::BoardTemperature;
use crate::asic::bm1387::thread::Bm1387Thread;
use crate::asic::hash_thread::{HashThread, HashThreadStatus};
use crate::peripheral::s9_pic::{PicRegulator, PicTiming, S9Pic, SharedI2c, SharedPic};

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
}

impl Default for S9Timing {
    fn default() -> Self {
        Self {
            pic: PicTiming::default(),
            tick: Duration::from_secs(1),
            fan_spin_up: Duration::from_secs(20),
            warm_up: Duration::from_secs(120),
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

/// Builds the board from its parts: starts each voltage controller, makes
/// a hash thread per chain that started, and sets the monitor going.
pub async fn create_board<M: Mmio + 'static>(
    config: S9Config,
    parts: S9Parts<M>,
    timing: S9Timing,
) -> Result<BackplaneConnector> {
    let (thread_shutdown_tx, thread_shutdown_rx) = watch::channel(());
    let mut threads: Vec<Box<dyn HashThread>> = Vec::new();
    let mut chains = Vec::new();

    for part in parts.chains {
        let mut pic = S9Pic::new(parts.pic_bus.clone(), part.index, timing.pic.clone());
        match pic.start().await {
            Ok(factory) => {
                if let Some(bad) = &factory.bad_cores {
                    let total: u32 = bad.iter().map(|&b| u32::from(b)).sum();
                    info!(chain = part.index, bad_cores = total, "Factory test data");
                }
            }
            Err(e) => {
                error!(chain = part.index, error = %e, "Voltage controller did not start; chain left off");
                continue;
            }
        }
        let pic: SharedPic = Arc::new(Mutex::new(pic));

        let peripherals = BoardPeripherals {
            reset_line: part.reset,
            voltage_regulator: Box::new(PicRegulator(pic.clone())),
        };
        let fpga = FpgaChain::new(part.windows, config.chain.midstates);
        let name = format!("S9 chain {}", part.index);
        let thread = Bm1387Thread::new(
            name.clone(),
            config.chain.clone(),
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
            last: None,
            heartbeat_misses: 0,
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
    /// The last good reading and when it came.
    last: Option<(Instant, BoardTemperature)>,
    heartbeat_misses: u32,
}

impl ChainWatch {
    fn reading(&mut self, now: Instant, silence_limit: Duration) -> Reading {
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

        let decision = fans::decide(&self.config.limits, hottest, spinning);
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

        let telemetry = self.telemetry(&readings, rpm).await;
        if now - *last_log >= Duration::from_secs(30) {
            *last_log = now;
            info!(
                board = %self.name,
                hottest = ?hottest,
                fan_percent = ?self.commanded_percent,
                fan_rpm = ?rpm,
                "Board status"
            );
        }
        let _ = telemetry_tx.send(telemetry);
        None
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

    async fn telemetry(&mut self, readings: &[Reading], rpm: [u32; 4]) -> BoardTelemetry {
        let mut temperatures = Vec::new();
        let mut powers = Vec::new();
        let mut threads = Vec::new();
        for (chain, reading) in self.chains.iter().zip(readings) {
            let last = chain.last.map(|(_, t)| t);
            temperatures.push(TemperatureSensor {
                name: format!("chain{}-board", chain.index),
                temperature: last.and_then(|t| t.local).map(Temperature::from_celsius),
            });
            temperatures.push(TemperatureSensor {
                name: format!("chain{}-chip", chain.index),
                temperature: match reading {
                    Reading::Celsius(t) => Some(Temperature::from_celsius(*t)),
                    _ => None,
                },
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
            threads.push(ThreadTelemetry {
                name: chain.name.clone(),
                hashrate: status.hashrate.0,
                is_active: status.is_active,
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
        }
    }

    /// Chain 6 has 62 chips and the sensor, chain 7 three chips and none,
    /// chain 8 a voltage controller with firmware the driver does not know.
    async fn rig() -> Rig {
        let config = S9Config {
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
        for (index, chips) in [(6u8, 62), (7, 3), (8, 3)] {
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

    async fn wait_for(what: &str, mut check: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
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
