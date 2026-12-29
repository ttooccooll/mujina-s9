//! Hash thread for one S9 hashboard: 63 BM1387 chips behind the s9-io
//! FPGA core.
//!
//! The chips cannot roll anything themselves, so the host makes every job:
//! one job per [`job_period_secs`](super::job_period_secs), about 344 a
//! second per board at 650 MHz with four midstates. The core paces them
//! out of its FIFO; this thread keeps the FIFO topped up, turns the nonces
//! that come back into shares, and keeps per-chip counts of good and bad
//! nonces for tuning.
//!
//! Bring-up follows Braiins OS: power the board at the open-core voltage,
//! release reset, enumerate, address the chips, set the PLL, switch the
//! link to 1.5625 Mbaud, set the ticket mask, send one open-core job per
//! core, then drop to the working voltage.
//!
//! The board's temperature sensor hangs off the I2C master of one chip,
//! so the thread reads it, through that chip's registers, and publishes
//! the result with [`Bm1387Thread::temperature`]. The job queue is kept
//! fed while it waits for register replies.

use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Result, anyhow, bail};
use async_trait::async_trait;
use bitcoin::pow::{Target, Work as ChainWork};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{self, Instant, MissedTickBehavior};

use super::command::{ChipAddress, Command, Destination};
use super::fpga::{self, FpgaChain, FpgaNonce, Mmio};
use super::register::{
    CHIP_ADDRESS, ChipAddressRegister, GENERAL_I2C_COMMAND, MISC_CONTROL, MiscControl,
    PLL_PARAMETER, Pll, TICKET_MASK, TicketMask,
};
use super::response::NonceOrigin;
use super::sensor::{
    self, BoardTemperature, REG_DEVICE_ID, REG_MANUFACTURER_ID, SENSOR_ADDRESSES,
    SENSOR_CHIP_INDEX, SensorKind,
};
use super::work::{MidstateCount, Work, WorkBuilder};
use super::{CHIP_ID, CORES_PER_CHIP, nominal_chain_hashrate};
use crate::asic::bm13xx::peripherals::BoardPeripherals;
use crate::asic::hash_thread::{
    HashTask, HashThread, HashThreadCapabilities, HashThreadEvent, HashThreadStatus, Share,
};
use crate::tracing::prelude::*;
use crate::types::{Difficulty, HashRate, HashrateEstimator, Voltage};

/// How one chain is run.
#[derive(Clone, Debug)]
pub struct ChainSettings {
    /// Chip clock.
    pub frequency_hz: u64,
    /// Clocks for single chips, by position on the chain, set after the
    /// whole chain is at `frequency_hz`. A chip past the end of the list
    /// keeps `frequency_hz`.
    pub chip_frequency_hz: Vec<u64>,
    /// Midstates per job: four turns on AsicBoost.
    pub midstates: MidstateCount,
    /// Ticket mask difficulty, a power of two.
    pub ticket_difficulty: u32,
    /// Target a nonce's hash must meet to count as good. `None` uses the
    /// ticket mask's. Only a simulated chain, which cannot search a whole
    /// nonce range, needs an easier one.
    pub nonce_check_target: Option<Target>,
    /// Voltage while the cores are opened.
    pub open_core_voltage: Voltage,
    /// Voltage while mining.
    pub voltage: Voltage,
    /// Link speed after bring-up.
    pub baud: u32,
    /// Jobs kept waiting in the FPGA FIFO.
    pub queue_jobs: u32,
    /// Chips a full board has.
    pub expected_chips: usize,
    /// Mine with fewer chips than expected instead of failing bring-up.
    pub accept_fewer_chips: bool,
    /// Wait after each power or reset step.
    pub power_delay: Duration,
    /// Time to wait for register replies.
    pub reply_timeout: Duration,
    /// How often the FIFOs are polled.
    pub poll_interval: Duration,
    /// How often status goes to the scheduler.
    pub status_interval: Duration,
    /// How often the board's sensor is read. The first read waits this
    /// long after bring-up too, so the reply FIFO is past the open-core
    /// burst.
    pub temperature_interval: Duration,
    /// A chain fed work that returns no good nonce for this long is
    /// brought up again.
    pub nonce_watchdog: Duration,
    /// A chain whose sensor chip reads at least this many degrees C above
    /// its board came up hot and is brought up again. Zero turns the
    /// check off. `None` uses [`DEFAULT_HOT_GAP_C`], and only while the
    /// chain's mean clock is within [`DEFAULT_HOT_GAP_MAX_HZ`].
    pub hot_gap_c: Option<f32>,
    /// Most times the thread brings its chain up again for running hot.
    /// Counted over the thread's life, so a chain that always comes up
    /// hot is left mining in the end.
    pub hot_bring_up_tries: u32,
    /// The hot check starts this long after bring-up, once the
    /// temperatures have settled.
    pub hot_gap_after: Duration,
    /// The hot check ends this long after bring-up. A chain that comes up
    /// hot shows it from the first readings, so a gap that opens later has
    /// another cause.
    pub hot_gap_until: Duration,
    /// After a chain fails every bring-up try, it stays off this long
    /// before it is tried again.
    pub retry_after: Duration,
}

impl Default for ChainSettings {
    /// Stock S9 settings as Braiins OS runs them.
    fn default() -> Self {
        Self {
            frequency_hz: 650_000_000,
            chip_frequency_hz: Vec::new(),
            midstates: MidstateCount::Four,
            ticket_difficulty: 64,
            nonce_check_target: None,
            open_core_voltage: Voltage::from_mv(9400),
            voltage: Voltage::from_mv(8800),
            baud: 1_562_500,
            queue_jobs: 8,
            expected_chips: super::CHIPS_PER_CHAIN,
            accept_fewer_chips: false,
            power_delay: Duration::from_secs(1),
            reply_timeout: Duration::from_millis(200),
            poll_interval: Duration::from_millis(2),
            status_interval: Duration::from_secs(5),
            temperature_interval: Duration::from_secs(5),
            // A chain returns about 17 good nonces a second at 650 MHz,
            // and still several at the lowest clock the S9 runs.
            nonce_watchdog: Duration::from_secs(90),
            hot_gap_c: None,
            hot_bring_up_tries: 3,
            hot_gap_after: Duration::from_secs(45),
            hot_gap_until: Duration::from_secs(180),
            retry_after: Duration::from_secs(300),
        }
    }
}

/// Gap between sensor chip and board that marks a hot chain, unless set.
/// Measured at 550 MHz: up to 15.6 C on a healthy chain, 21 C or more on
/// a hot one.
pub const DEFAULT_HOT_GAP_C: f32 = 18.0;

/// Highest mean clock [`DEFAULT_HOT_GAP_C`] is used at. The gap grows
/// with the clock: at 600 MHz a chain that was not hot read 17.4 C,
/// within 1 C of the limit, and at 650 MHz such chains read up to 24 C,
/// so the default would restart them for nothing.
pub const DEFAULT_HOT_GAP_MAX_HZ: u64 = 575_000_000;

/// Good and bad nonces from one chip since bring-up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChipCounts {
    pub good: u64,
    pub bad: u64,
}

/// Per-chip counts, shared with the board for tuning and display.
pub type ChipStats = Arc<RwLock<Vec<ChipCounts>>>;

/// Per-chip clocks as last set, by position on the chain. Empty until
/// the chain is up.
pub type ChipClocks = Arc<RwLock<Vec<u64>>>;

/// Which bring-up the chain is running on, counted from 1. `None` while
/// the chain is off or being brought up.
type CurrentBringUp = Arc<RwLock<Option<u64>>>;

/// Changes a running chain's clocks. The board keeps one to tune the
/// chips while the scheduler owns the thread.
#[derive(Clone)]
pub struct ChainControl {
    command_tx: mpsc::Sender<ThreadCommand>,
    clocks: ChipClocks,
    bring_up: CurrentBringUp,
}

impl ChainControl {
    /// Which bring-up the chain is running on, counted from 1. Each one
    /// starts the chips' counts and clocks over. `None` until the chain
    /// is fully up: while its clocks are still being raised,
    /// [`Self::clocks`] gives the clock of the moment.
    pub fn bring_up(&self) -> Option<u64> {
        *self.bring_up.read().unwrap()
    }

    /// Each chip's clock as last set. Empty until the chain is up.
    pub fn clocks(&self) -> Vec<u64> {
        self.clocks.read().unwrap().clone()
    }

    /// Sets each chip's clock, by position on the chain, and returns the
    /// clocks the PLL could make. `hz` needs one entry per chip.
    pub async fn set_clocks(&self, hz: Vec<u64>) -> Result<Vec<u64>> {
        let (reply, rx) = oneshot::channel();
        self.command_tx
            .send(ThreadCommand::SetClocks { hz, reply })
            .await
            .map_err(|_| anyhow!("chain thread has stopped"))?;
        rx.await.map_err(|_| anyhow!("chain thread has stopped"))?
    }
}

/// A hash thread for one S9 chain.
pub struct Bm1387Thread {
    name: String,
    command_tx: mpsc::Sender<ThreadCommand>,
    event_rx: Option<mpsc::Receiver<HashThreadEvent>>,
    capabilities: HashThreadCapabilities,
    status: Arc<RwLock<HashThreadStatus>>,
    chip_stats: ChipStats,
    clocks: ChipClocks,
    bring_up: CurrentBringUp,
    temperature: watch::Receiver<Option<BoardTemperature>>,
}

impl Bm1387Thread {
    pub fn new<M: Mmio + 'static>(
        name: String,
        settings: ChainSettings,
        fpga: FpgaChain<M>,
        peripherals: BoardPeripherals,
        shutdown_rx: watch::Receiver<()>,
    ) -> Self {
        let (command_tx, command_rx) = mpsc::channel(10);
        let (event_tx, event_rx) = mpsc::channel(100);
        let status = Arc::new(RwLock::new(HashThreadStatus::default()));
        let chip_stats = ChipStats::default();
        let clocks = ChipClocks::default();
        let bring_up = CurrentBringUp::default();
        let (temperature_tx, temperature) = watch::channel(None);

        let outputs = Outputs {
            event_tx,
            status: status.clone(),
            chip_stats: chip_stats.clone(),
            clocks: clocks.clone(),
            bring_up: bring_up.clone(),
            temperature_tx,
        };
        let actor = Actor::new(name.clone(), settings, fpga, peripherals, outputs);
        tokio::spawn(actor.run(command_rx, shutdown_rx));

        Self {
            name,
            command_tx,
            event_rx: Some(event_rx),
            capabilities: HashThreadCapabilities::default(),
            status,
            chip_stats,
            clocks,
            bring_up,
            temperature,
        }
    }

    /// A handle for changing the chain's clocks while it mines.
    pub fn control(&self) -> ChainControl {
        ChainControl {
            command_tx: self.command_tx.clone(),
            clocks: self.clocks.clone(),
            bring_up: self.bring_up.clone(),
        }
    }

    /// Per-chip nonce counts, indexed by chip position on the chain.
    pub fn chip_stats(&self) -> ChipStats {
        self.chip_stats.clone()
    }

    /// The thread's status, shared, for board telemetry.
    pub fn status_handle(&self) -> Arc<RwLock<HashThreadStatus>> {
        self.status.clone()
    }

    /// The board's latest temperature reading. `None` until the sensor
    /// has been read, and again whenever a read fails.
    pub fn temperature(&self) -> watch::Receiver<Option<BoardTemperature>> {
        self.temperature.clone()
    }

    async fn ask(&self, make: impl FnOnce(Reply) -> ThreadCommand) -> Result<Option<HashTask>> {
        let (tx, rx) = oneshot::channel();
        self.command_tx
            .send(make(tx))
            .await
            .map_err(|_| anyhow!("command channel closed"))?;
        rx.await.map_err(|_| anyhow!("no response from thread"))?
    }
}

#[async_trait]
impl HashThread for Bm1387Thread {
    fn name(&self) -> &str {
        &self.name
    }

    fn capabilities(&self) -> &HashThreadCapabilities {
        &self.capabilities
    }

    async fn configure(&mut self) -> Result<()> {
        self.command_tx
            .send(ThreadCommand::Configure)
            .await
            .map_err(|_| anyhow!("command channel closed"))
    }

    async fn update_task(&mut self, new_task: HashTask) -> Result<Option<HashTask>> {
        self.ask(|reply| ThreadCommand::Assign {
            task: new_task,
            replace: false,
            reply,
        })
        .await
    }

    async fn replace_task(&mut self, new_task: HashTask) -> Result<Option<HashTask>> {
        self.ask(|reply| ThreadCommand::Assign {
            task: new_task,
            replace: true,
            reply,
        })
        .await
    }

    async fn go_idle(&mut self) -> Result<Option<HashTask>> {
        self.ask(|reply| ThreadCommand::GoIdle { reply }).await
    }

    fn take_event_receiver(&mut self) -> Option<mpsc::Receiver<HashThreadEvent>> {
        self.event_rx.take()
    }

    fn status(&self) -> HashThreadStatus {
        self.status.read().unwrap().clone()
    }
}

type Reply = oneshot::Sender<Result<Option<HashTask>>>;

enum ThreadCommand {
    Configure,
    Assign {
        task: HashTask,
        replace: bool,
        reply: Reply,
    },
    GoIdle {
        reply: Reply,
    },
    SetClocks {
        hz: Vec<u64>,
        reply: oneshot::Sender<Result<Vec<u64>>>,
    },
}

/// What a work id was last used for.
enum Slot {
    Empty,
    OpenCore,
    Job { work: Work, task: Arc<TaskInfo> },
}

/// What a nonce needs from the task its job came from.
struct TaskInfo {
    generation: u64,
    share_target: Target,
    share_tx: mpsc::Sender<Share>,
}

/// Where the thread is with the board's sensor.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sensor {
    /// Not found yet, after this many tries.
    Unprobed { tries: u32 },
    /// Found at a 7-bit address.
    Found { address: u8, kind: SensorKind },
    /// The chain has no chip to carry a sensor.
    Absent,
}

/// Probes made one temperature interval apart before the thread warns
/// and slows down. On a live S9i the first probes of a board could fail
/// while the other chains were still coming up, and the same sensor
/// answered later, so the thread never gives up on a sensor for good.
const SENSOR_PROBE_TRIES: u32 = 3;

/// After [`SENSOR_PROBE_TRIES`], probe once every this many intervals.
const SENSOR_RETRY_EVERY: u32 = 6;

/// Longest wait for queued command frames to go out. At one frame per
/// 4 ms job period, the slowest the S9 runs, 64 frames take 256 ms.
const COMMAND_DRAIN_TIMEOUT: Duration = Duration::from_secs(2);

/// Tries at bringing a chain up, each from a power cycle, before giving up.
const BRING_UP_TRIES: u32 = 3;

/// Clock the bring-up ramp starts from: stock bosminer starts its chips at
/// 336 MHz.
const PLL_RAMP_START_HZ: u64 = 300_000_000;

/// Largest clock step of the bring-up ramp.
const PLL_RAMP_STEP_HZ: u64 = 25_000_000;

/// Wait after a PLL write before the next command. Bitmain's cgminer
/// waits 10 ms after each chip's PLL write.
const PLL_SETTLE: Duration = Duration::from_millis(20);

/// Why a sensor probe found nothing.
#[derive(Debug)]
enum ProbeError {
    /// The chain is too short to have the sensor chip; no point retrying.
    NoSensorChip(anyhow::Error),
    /// Anything else, which may clear up.
    Failed(anyhow::Error),
}

impl From<anyhow::Error> for ProbeError {
    fn from(e: anyhow::Error) -> Self {
        Self::Failed(e)
    }
}

struct Actor<M> {
    name: String,
    settings: ChainSettings,
    fpga: FpgaChain<M>,
    peripherals: BoardPeripherals,
    event_tx: mpsc::Sender<HashThreadEvent>,
    status: Arc<RwLock<HashThreadStatus>>,
    chip_stats: ChipStats,
    clocks: ChipClocks,
    bring_up: CurrentBringUp,
    /// Times the chain came up.
    bring_ups: u64,
    temperature_tx: watch::Sender<Option<BoardTemperature>>,
    sensor: Sensor,
    up_since: Option<Instant>,
    /// When the chain last returned a good nonce, or was brought up.
    last_good: Instant,
    /// Set when bring-up failed every try: the chain stays off until then.
    down_until: Option<Instant>,
    /// Times the chain was brought up again for running hot. Never reset,
    /// so the restarts cannot go on forever.
    hot_restarts: u32,
    /// Set once the log says that a hot chain is being left up.
    hot_reported: bool,
    /// Shares dropped because the scheduler was not taking them.
    shares_dropped: u64,

    chips: usize,
    initialized: bool,
    ticket_target: Target,
    ticket_work: ChainWork,

    task: Option<HashTask>,
    task_info: Option<Arc<TaskInfo>>,
    builder: Option<WorkBuilder>,
    generation: u64,
    exhausted_sent: bool,
    extranonces_used: u64,

    slots: Vec<Slot>,
    next_work_id: u16,
    estimator: HashrateEstimator,
}

/// Where the actor reports to.
struct Outputs {
    event_tx: mpsc::Sender<HashThreadEvent>,
    status: Arc<RwLock<HashThreadStatus>>,
    chip_stats: ChipStats,
    clocks: ChipClocks,
    bring_up: CurrentBringUp,
    temperature_tx: watch::Sender<Option<BoardTemperature>>,
}

impl<M: Mmio> Actor<M> {
    fn new(
        name: String,
        settings: ChainSettings,
        fpga: FpgaChain<M>,
        peripherals: BoardPeripherals,
        outputs: Outputs,
    ) -> Self {
        let Outputs {
            event_tx,
            status,
            chip_stats,
            clocks,
            bring_up,
            temperature_tx,
        } = outputs;
        let ticket_target = settings
            .nonce_check_target
            .unwrap_or_else(|| Difficulty::from(settings.ticket_difficulty as u64).to_target());
        let id_count = fpga::work_id_count(settings.midstates);
        Self {
            name,
            fpga,
            peripherals,
            event_tx,
            status,
            chip_stats,
            clocks,
            bring_up,
            bring_ups: 0,
            temperature_tx,
            sensor: Sensor::Unprobed { tries: 0 },
            up_since: None,
            last_good: Instant::now(),
            down_until: None,
            hot_restarts: 0,
            hot_reported: false,
            shares_dropped: 0,
            chips: 0,
            initialized: false,
            ticket_target,
            ticket_work: ticket_target.to_work(),
            task: None,
            task_info: None,
            builder: None,
            generation: 0,
            exhausted_sent: false,
            extranonces_used: 0,
            slots: (0..id_count).map(|_| Slot::Empty).collect(),
            next_work_id: 0,
            estimator: HashrateEstimator::new(Duration::from_secs(60)),
            settings,
        }
    }

    async fn run(
        mut self,
        mut command_rx: mpsc::Receiver<ThreadCommand>,
        mut shutdown_rx: watch::Receiver<()>,
    ) {
        if let Err(e) = self.peripherals.reset_line.assert().await {
            warn!(chain = %self.name, error = %e, "Failed to assert reset on startup");
        }

        let mut poll = time::interval(self.settings.poll_interval);
        poll.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut status_tick = time::interval(self.settings.status_interval);
        status_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut temperature_tick = time::interval(self.settings.temperature_interval);
        temperature_tick.set_missed_tick_behavior(MissedTickBehavior::Skip);

        loop {
            tokio::select! {
                _ = shutdown_rx.changed() => break,

                cmd = command_rx.recv() => {
                    let Some(cmd) = cmd else { break };
                    match cmd {
                        ThreadCommand::Configure => self.configure().await,
                        ThreadCommand::Assign { task, replace, reply } => {
                            let result = tokio::select! {
                                r = self.assign(task, replace) => r,
                                _ = shutdown_rx.changed() => {
                                    reply.send(Err(anyhow!("shut down during bring-up"))).ok();
                                    break;
                                }
                            };
                            reply.send(result).ok();
                        }
                        ThreadCommand::GoIdle { reply } => {
                            reply.send(Ok(self.go_idle())).ok();
                        }
                        ThreadCommand::SetClocks { hz, reply } => {
                            let result = if self.initialized {
                                self.set_clocks(&hz).await
                            } else {
                                Err(anyhow!("chain is not up"))
                            };
                            reply.send(result).ok();
                        }
                    }
                }

                // Both can bring the chain up again, which takes longer
                // than the monitor waits for this thread to stop. Going on
                // with it would power a board that was just shut down.
                _ = poll.tick(), if self.initialized => {
                    tokio::select! {
                        _ = self.poll() => {}
                        _ = shutdown_rx.changed() => break,
                    }
                }

                _ = status_tick.tick(), if self.initialized => self.report_status().await,

                _ = temperature_tick.tick(), if self.initialized => {
                    tokio::select! {
                        _ = self.update_temperature() => {}
                        _ = shutdown_rx.changed() => break,
                    }
                }
            }
        }

        self.shut_down().await;
        debug!(chain = %self.name, "BM1387 thread exiting");
    }

    async fn configure(&mut self) {
        let chips = if self.chips > 0 {
            self.chips
        } else {
            self.settings.expected_chips
        };
        let expected = self.nominal_hashrate(chips);
        self.event_tx
            .send(HashThreadEvent::ExpectedHashRate(HashRate(expected as u64)))
            .await
            .ok();
    }

    async fn assign(&mut self, task: HashTask, replace: bool) -> Result<Option<HashTask>> {
        if !self.initialized {
            self.start_chain().await?;
        }

        let builder = WorkBuilder::new(&task, self.settings.midstates)?;

        if replace {
            // Old shares are void: drop queued jobs so the chips move to
            // the new block within one job period.
            self.generation += 1;
            self.fpga.flush_jobs();
        }
        self.task_info = Some(Arc::new(TaskInfo {
            generation: self.generation,
            share_target: task.share_target,
            share_tx: task.share_tx.clone(),
        }));
        self.builder = Some(builder);
        // The watchdog counts from when the chain was last given work.
        if self.last_good.elapsed() >= self.settings.nonce_watchdog / 2 {
            self.last_good = Instant::now();
        }
        self.exhausted_sent = false;
        self.extranonces_used = 1;
        self.set_active(true);

        // Fill the queue now rather than on the next tick.
        self.feed().await;
        Ok(self.task.replace(task))
    }

    fn go_idle(&mut self) -> Option<HashTask> {
        self.builder = None;
        self.task_info = None;
        self.generation += 1;
        if self.initialized {
            self.fpga.flush_jobs();
        }
        self.set_active(false);
        self.task.take()
    }

    async fn shut_down(&mut self) {
        self.set_active(false);
        self.fpga.disable();
        if let Err(e) = self.peripherals.reset_line.assert().await {
            warn!(chain = %self.name, error = %e, "Failed to assert reset on exit");
        }
        if let Err(e) = self.peripherals.voltage_regulator.disable().await {
            warn!(chain = %self.name, error = %e, "Failed to disable voltage on exit");
        }
    }

    fn set_active(&self, active: bool) {
        self.status.write().unwrap().is_active = active;
    }

    /// Brings the chain up, power cycling it and starting over when a
    /// try leaves chips that no longer answer.
    async fn bring_up(&mut self) -> Result<()> {
        let mut attempt = 1;
        loop {
            match self.bring_up_once().await {
                Ok(()) => return Ok(()),
                Err(e) if attempt < BRING_UP_TRIES => {
                    warn!(chain = %self.name, attempt, error = %e, "Bring-up failed, starting over");
                    attempt += 1;
                }
                Err(e) => return Err(e),
            }
        }
    }

    async fn bring_up_once(&mut self) -> Result<()> {
        let s = self.settings.clone();
        info!(chain = %self.name, "Bringing up chain");
        // No clocks until the chain is up, so the board does not take an
        // old temperature, or the sensor's silence, as current.
        self.clocks.write().unwrap().clear();
        *self.bring_up.write().unwrap() = None;
        self.temperature_tx.send_replace(None);
        // The reset below also takes the sensor chip's pins off its I2C
        // master. Only a probe puts them back, and without them the sensor
        // can read as zeros.
        self.sensor = Sensor::Unprobed { tries: 0 };

        // Power cycle into reset at the open-core voltage.
        self.fpga.disable();
        self.peripherals.reset_line.assert().await?;
        self.peripherals.voltage_regulator.disable().await?;
        time::sleep(s.power_delay).await;
        self.peripherals
            .voltage_regulator
            .set_voltage(s.open_core_voltage)
            .await?;
        self.peripherals.voltage_regulator.enable().await?;
        time::sleep(s.power_delay * 2).await;

        let version = self.fpga.init()?;
        info!(chain = %self.name, fpga = %version, "FPGA core ready");
        let (div, _) = fpga::baud_divisor(MiscControl::baud_rate(MiscControl::RESET_BAUD_DIVISOR));
        self.fpga.set_baud_divisor(div);
        // The core sends a command frame only on its WORK_TIME pulse, so
        // with the mining value 63 set-address frames take 63 job periods
        // to leave. Keep the pulse fast, as bosminer does, until the clock
        // is set.
        self.fpga.set_work_time(1);

        // Stock bosminer waits about four seconds after the reset before
        // it counts the chips. One second is not always enough.
        self.peripherals.reset_line.release().await?;
        time::sleep(s.power_delay * 4).await;

        self.enumerate().await?;

        // Change the link speed while the chips still run at their reset
        // clock, and only then raise the clock, in steps. A chip busy
        // re-locking its PLL can miss a command: when the PLL write and
        // the link change went out back to back, a chip that missed the
        // second stayed at the slow link and went silent, and so did
        // every chip behind it. Stock bosminer also sets a low clock, then
        // the link, and raises the clock later.
        self.set_baud(s.baud).await?;
        self.check_chips("after the link speed change").await?;
        self.ramp_pll(s.frequency_hz).await?;
        if !s.chip_frequency_hz.is_empty() {
            // Each chip moves to its own clock in steps too: a factory or
            // saved clock can be 100 MHz or more from the common one.
            let mut target = self.clocks.read().unwrap().clone();
            for (clock, &hz) in target.iter_mut().zip(&s.chip_frequency_hz) {
                *clock = hz;
            }
            loop {
                let current = self.clocks.read().unwrap().clone();
                if current == target {
                    break;
                }
                let next: Vec<u64> = current
                    .iter()
                    .zip(&target)
                    .map(|(&now, &goal)| {
                        if goal > now {
                            (now + PLL_RAMP_STEP_HZ).min(goal)
                        } else {
                            now.saturating_sub(PLL_RAMP_STEP_HZ).max(goal)
                        }
                    })
                    .collect();
                let actual = self.apply_clocks(&next)?;
                self.drain_commands().await?;
                time::sleep(self.pll_settle()).await;
                // A clock the PLL cannot make exactly counts as reached.
                if actual == current {
                    break;
                }
            }
        }
        self.check_chips("after setting the clock").await?;

        let mask = TicketMask::new(s.ticket_difficulty).ok_or_else(|| {
            anyhow!(
                "ticket difficulty {} is not a power of two",
                s.ticket_difficulty
            )
        })?;
        self.fpga.send_command(&Command::WriteRegister {
            destination: Destination::All,
            register: TICKET_MASK,
            value: mask.to_register(),
        })?;

        self.fpga.set_job_queue_depth(s.queue_jobs);
        self.open_cores().await;

        self.peripherals
            .voltage_regulator
            .set_voltage(s.voltage)
            .await?;
        info!(
            chain = %self.name,
            chips = self.chips,
            mhz = self.mean_clock() / 1_000_000,
            volts = s.voltage.volts(),
            "Chain up"
        );
        Ok(())
    }

    /// Counts the chips, then gives each an address.
    async fn enumerate(&mut self) -> Result<()> {
        self.fpga.send_command(&Command::ReadRegister {
            destination: Destination::All,
            register: CHIP_ADDRESS,
        })?;
        let replies = self.collect_replies().await?;
        let mut chips = 0;
        for value in replies {
            let reg = ChipAddressRegister::from_register(value);
            if reg.chip_id != CHIP_ID {
                bail!(
                    "chip {chips} answered with id {:#06x}, not BM1387",
                    reg.chip_id
                );
            }
            chips += 1;
        }
        if chips == 0 {
            bail!("no chips answered");
        }
        if chips < self.settings.expected_chips && !self.settings.accept_fewer_chips {
            bail!(
                "found {chips} chips, expected {}",
                self.settings.expected_chips
            );
        }
        self.chips = chips;
        *self.chip_stats.write().unwrap() = vec![ChipCounts::default(); chips];

        // Every chip forgets its address and passes the next set-address
        // along, so the chips take addresses in chain order. Three times,
        // as Braiins OS does, in case one is missed.
        for _ in 0..3 {
            self.fpga.send_command(&Command::ChainInactive)?;
            time::sleep(Duration::from_millis(100).min(self.settings.power_delay)).await;
        }
        for i in 0..chips {
            self.fpga
                .send_command(&Command::SetAddress(ChipAddress::from_index(i)))?;
        }
        self.drain_commands().await?;
        info!(chain = %self.name, chips, "Chips addressed");
        Ok(())
    }

    /// Reads register replies until none has come for `reply_timeout`.
    async fn collect_replies(&mut self) -> Result<Vec<u32>> {
        let mut replies = Vec::new();
        let mut deadline = Instant::now() + self.settings.reply_timeout;
        while Instant::now() < deadline {
            match self.fpga.try_recv_register()? {
                Some(value) => {
                    replies.push(value);
                    deadline = Instant::now() + self.settings.reply_timeout;
                }
                None => time::sleep(Duration::from_millis(1)).await,
            }
        }
        Ok(replies)
    }

    /// Waits until every queued command frame has left the wire.
    async fn drain_commands(&mut self) -> Result<()> {
        let deadline = Instant::now() + COMMAND_DRAIN_TIMEOUT;
        while !self.fpga.commands_sent() {
            if Instant::now() >= deadline {
                bail!("command frames still queued after {COMMAND_DRAIN_TIMEOUT:?}");
            }
            time::sleep(Duration::from_millis(1)).await;
        }
        // An empty FIFO only says the last word left the FIFO, not that
        // its bytes have left the wire. Nine bytes at 115,740 baud take
        // under a millisecond.
        time::sleep(Duration::from_millis(2)).await;
        Ok(())
    }

    /// Broadcast read of every chip's address register: fails unless all
    /// the chips found by `enumerate` still answer.
    async fn check_chips(&mut self, stage: &str) -> Result<()> {
        self.fpga.send_command(&Command::ReadRegister {
            destination: Destination::All,
            register: CHIP_ADDRESS,
        })?;
        self.drain_commands().await?;
        let answered = self.collect_replies().await?.len();
        if answered < self.chips {
            bail!("{answered} of {} chips answer {stage}", self.chips);
        }
        debug!(chain = %self.name, chips = answered, stage, "All chips answer");
        Ok(())
    }

    /// Time a chip's PLL gets to lock before the next command.
    fn pll_settle(&self) -> Duration {
        PLL_SETTLE.min(self.settings.power_delay)
    }

    /// Raises every chip's clock to `hz` from a low start, a step at a
    /// time, waiting for the PLLs to lock after each step.
    async fn ramp_pll(&mut self, hz: u64) -> Result<()> {
        let mut step = hz.min(PLL_RAMP_START_HZ);
        loop {
            self.set_pll(step, step == hz)?;
            self.drain_commands().await?;
            time::sleep(self.pll_settle()).await;
            if step == hz {
                return Ok(());
            }
            step = (step + PLL_RAMP_STEP_HZ).min(hz);
        }
    }

    fn set_pll(&mut self, hz: u64, last: bool) -> Result<()> {
        let pll = Pll::for_frequency(hz).ok_or_else(|| anyhow!("no PLL setting for {hz} Hz"))?;
        if last {
            info!(chain = %self.name, requested = hz, actual = pll.frequency_hz(), "Setting PLL");
        } else {
            debug!(chain = %self.name, mhz = pll.frequency_hz() / 1_000_000, "Raising PLL");
        }
        self.fpga.send_command(&Command::WriteRegister {
            destination: Destination::All,
            register: PLL_PARAMETER,
            value: pll.to_register(),
        })?;
        *self.clocks.write().unwrap() = vec![pll.frequency_hz(); self.chips];
        self.fpga.set_work_time(fpga::work_time_ticks(
            self.settings.midstates,
            pll.frequency_hz(),
        ));
        Ok(())
    }

    /// Writes the PLL of each chip whose clock changes, then times work
    /// for the fastest chip so none of them runs out of nonces. Slower
    /// chips get new work before they finish a range, which costs them
    /// nothing, since a nonce range has no value once it is replaced.
    fn apply_clocks(&mut self, hz: &[u64]) -> Result<Vec<u64>> {
        if hz.len() != self.chips {
            bail!("{} clocks given for {} chips", hz.len(), self.chips);
        }
        let plls = hz
            .iter()
            .map(|&f| Pll::for_frequency(f).ok_or_else(|| anyhow!("no PLL setting for {f} Hz")))
            .collect::<Result<Vec<_>>>()?;
        let current = self.clocks.read().unwrap().clone();
        let actual: Vec<u64> = plls.iter().map(|p| p.frequency_hz()).collect();

        if plls.iter().all(|p| *p == plls[0]) && current.iter().any(|&f| f != actual[0]) {
            self.fpga.send_command(&Command::WriteRegister {
                destination: Destination::All,
                register: PLL_PARAMETER,
                value: plls[0].to_register(),
            })?;
        } else {
            for (i, pll) in plls.iter().enumerate() {
                if current.get(i) != Some(&pll.frequency_hz()) {
                    self.fpga.send_command(&Command::WriteRegister {
                        destination: Destination::Chip(ChipAddress::from_index(i)),
                        register: PLL_PARAMETER,
                        value: pll.to_register(),
                    })?;
                }
            }
        }

        let fastest = actual
            .iter()
            .copied()
            .max()
            .unwrap_or(self.settings.frequency_hz);
        self.fpga
            .set_work_time(fpga::work_time_ticks(self.settings.midstates, fastest));
        *self.clocks.write().unwrap() = actual.clone();
        Ok(actual)
    }

    async fn set_clocks(&mut self, hz: &[u64]) -> Result<Vec<u64>> {
        let actual = self.apply_clocks(hz)?;
        let min = actual.iter().min().copied().unwrap_or(0);
        let max = actual.iter().max().copied().unwrap_or(0);
        debug!(
            chain = %self.name,
            min_mhz = min / 1_000_000,
            max_mhz = max / 1_000_000,
            mean_mhz = self.mean_clock() / 1_000_000,
            "Clocks set"
        );
        let expected = self.nominal_hashrate(self.chips);
        self.event_tx
            .send(HashThreadEvent::ExpectedHashRate(HashRate(expected as u64)))
            .await
            .ok();
        Ok(actual)
    }

    fn mean_clock(&self) -> u64 {
        let clocks = self.clocks.read().unwrap();
        if clocks.is_empty() {
            return self.settings.frequency_hz;
        }
        clocks.iter().sum::<u64>() / clocks.len() as u64
    }

    /// Hashrate the chips would make with every core working.
    fn nominal_hashrate(&self, chips: usize) -> f64 {
        let clocks = self.clocks.read().unwrap();
        if clocks.is_empty() {
            return nominal_chain_hashrate(chips, self.settings.frequency_hz);
        }
        clocks.iter().map(|&f| nominal_chain_hashrate(1, f)).sum()
    }

    /// Moves chips and core to `baud`. The chips switch as soon as the
    /// write lands, so the core follows once the command is out.
    async fn set_baud(&mut self, baud: u32) -> Result<()> {
        let misc = MiscControl {
            baud_divisor: MiscControl::baud_divisor_for(baud),
            multi_midstate: self.settings.midstates != MidstateCount::One,
            ..MiscControl::operating()
        };
        self.fpga.send_command(&Command::WriteRegister {
            destination: Destination::All,
            register: MISC_CONTROL,
            value: misc.to_register(),
        })?;
        // Switching the core's divisor with frames still queued would send
        // them, the link change among them, at a speed the chips are not
        // listening at yet.
        self.drain_commands().await?;
        let actual = MiscControl::baud_rate(misc.baud_divisor);
        let (div, _) = fpga::baud_divisor(actual);
        self.fpga.set_baud_divisor(div);
        info!(chain = %self.name, baud = actual, "Link speed set");
        Ok(())
    }

    /// Sends one open-core job per core.
    async fn open_cores(&mut self) {
        for _ in 0..CORES_PER_CHIP {
            let deadline = Instant::now() + self.settings.reply_timeout * 5;
            while !self.fpga.has_room_for_job() && Instant::now() < deadline {
                time::sleep(Duration::from_millis(1)).await;
            }
            let id = self.take_work_id();
            self.slots[id as usize] = Slot::OpenCore;
            self.fpga.send_open_core_job(id);
        }
        // Let the queue drain and discard what the chips answer.
        let deadline = Instant::now() + self.settings.reply_timeout * 5;
        while !self.fpga.job_fifo_empty() && Instant::now() < deadline {
            time::sleep(Duration::from_millis(1)).await;
        }
        while self.fpga.try_recv_nonce().is_some() {}
    }

    fn take_work_id(&mut self) -> u16 {
        let id = self.next_work_id;
        self.next_work_id = ((id as usize + 1) % self.slots.len()) as u16;
        id
    }

    async fn poll(&mut self) {
        while let Some(nonce) = self.fpga.try_recv_nonce() {
            self.handle_nonce(nonce).await;
        }
        if self.builder.is_some() && self.last_good.elapsed() >= self.settings.nonce_watchdog {
            self.restart_silent_chain().await;
            return;
        }
        self.feed().await;
    }

    /// Brings the chain up, or, if that fails every try, powers it off
    /// and keeps it off for `retry_after`.
    async fn start_chain(&mut self) -> Result<()> {
        if let Some(until) = self.down_until {
            let now = Instant::now();
            if now < until {
                bail!(
                    "chain is off after a failed bring-up, next try in {} s",
                    (until - now).as_secs()
                );
            }
        }
        match self.bring_up().await {
            Ok(()) => {
                self.initialized = true;
                self.down_until = None;
                self.up_since = Some(Instant::now());
                self.last_good = Instant::now();
                self.bring_ups += 1;
                *self.bring_up.write().unwrap() = Some(self.bring_ups);
                Ok(())
            }
            Err(e) => {
                self.initialized = false;
                self.down_until = Some(Instant::now() + self.settings.retry_after);
                self.power_off().await;
                error!(
                    chain = %self.name,
                    error = %e,
                    retry_in_s = self.settings.retry_after.as_secs(),
                    "Chain failed to come up; powered off"
                );
                Err(e)
            }
        }
    }

    /// Restarts a chain that is fed work but returns no good nonces, as
    /// a board does after it loses power or its chips lock up.
    async fn restart_silent_chain(&mut self) {
        warn!(
            chain = %self.name,
            silent_s = self.last_good.elapsed().as_secs(),
            "No good nonces from the chain; bringing it up again"
        );
        self.restart_chain().await;
    }

    /// Restarts a chain that came up hot: the chip its sensor watches runs
    /// far above the board and the chain makes 5 to 7 % less hashrate.
    /// Nothing done to a running chain has cleared that state, only a
    /// power cycle.
    async fn restart_if_hot(&mut self, reading: BoardTemperature) {
        let s = &self.settings;
        let limit = match s.hot_gap_c {
            Some(gap) => gap,
            None if self.mean_clock() <= DEFAULT_HOT_GAP_MAX_HZ => DEFAULT_HOT_GAP_C,
            None => return,
        };
        // An idle chain is cool however it came up.
        if limit <= 0.0 || self.task_info.is_none() {
            return;
        }
        let in_window = self
            .up_since
            .is_some_and(|t| (s.hot_gap_after..s.hot_gap_until).contains(&t.elapsed()));
        if !in_window {
            return;
        }
        let Some(gap_c) = reading.chip_over_board().filter(|&gap| gap >= limit) else {
            return;
        };
        let tries = s.hot_bring_up_tries;
        if self.hot_restarts >= tries {
            if !self.hot_reported {
                self.hot_reported = true;
                warn!(
                    chain = %self.name,
                    gap_c = format!("{gap_c:.1}"),
                    restarts = self.hot_restarts,
                    "Chain came up hot and is left up: no tries remain"
                );
            }
            return;
        }
        self.hot_restarts += 1;
        warn!(
            chain = %self.name,
            gap_c = format!("{gap_c:.1}"),
            attempt = self.hot_restarts,
            tries,
            "Chain came up hot; bringing it up again"
        );
        self.restart_chain().await;
    }

    /// Power cycles a chain that is up and goes on with its task. If the
    /// chain does not come back, the task is dropped.
    async fn restart_chain(&mut self) {
        self.fpga.flush_jobs();
        self.initialized = false;
        if self.start_chain().await.is_ok() {
            self.feed().await;
        } else {
            self.builder = None;
            self.task_info = None;
            self.set_active(false);
        }
    }

    async fn power_off(&mut self) {
        self.clocks.write().unwrap().clear();
        self.temperature_tx.send_replace(None);
        self.fpga.disable();
        if let Err(e) = self.peripherals.reset_line.assert().await {
            warn!(chain = %self.name, error = %e, "Failed to assert reset");
        }
        if let Err(e) = self.peripherals.voltage_regulator.disable().await {
            warn!(chain = %self.name, error = %e, "Failed to switch the board off");
        }
    }

    /// Tops up the job FIFO from the current task.
    async fn feed(&mut self) {
        let Some(info) = self.task_info.clone() else {
            return;
        };
        // A bounded batch, so a FIFO that drains as fast as it fills cannot
        // keep the actor from its other work.
        for _ in 0..self.settings.queue_jobs.max(1) * 2 {
            if !self.fpga.has_room_for_job() {
                return;
            }
            let Some(builder) = self.builder.as_mut() else {
                return;
            };
            let before = builder.current_extranonce();
            let Some(work) = builder.next_work() else {
                self.builder = None;
                if !self.exhausted_sent {
                    self.exhausted_sent = true;
                    self.event_tx
                        .send(HashThreadEvent::WorkExhausted {
                            extranonce_searched: self.extranonces_used,
                        })
                        .await
                        .ok();
                }
                return;
            };
            if work.extranonce.is_some() && work.extranonce != before {
                self.extranonces_used += 1;
            }
            let id = self.take_work_id();
            if let Err(e) = self.fpga.send_job(&work, id) {
                error!(chain = %self.name, error = %e, "Failed to queue job");
                return;
            }
            self.slots[id as usize] = Slot::Job {
                work,
                task: info.clone(),
            };
        }
    }

    async fn handle_nonce(&mut self, nonce: FpgaNonce) {
        let chip = NonceOrigin::of(nonce.nonce).chip_index;
        let found = match &self.slots[nonce.work_id as usize] {
            // Late nonces for open-core work or for jobs voided by a new
            // block say nothing about the chip, so they are not counted.
            Slot::OpenCore | Slot::Empty => return,
            Slot::Job { work, task } => work
                .header(nonce.midstate_index as usize, nonce.nonce)
                .map(|header| (header, work.extranonce, task.clone())),
        };
        let Some((header, extranonce, task)) = found else {
            self.count(chip, false);
            return;
        };
        let hash = header.block_hash();
        if !self.ticket_target.is_met_by(hash) {
            self.count(chip, false);
            return;
        }
        self.count(chip, true);
        self.estimator.record(self.ticket_work);

        if task.generation != self.generation || !task.share_target.is_met_by(hash) {
            return;
        }
        let share = Share {
            nonce: nonce.nonce,
            hash,
            version: header.version,
            ntime: header.time,
            extranonce,
            expected_work: std::cmp::max(self.ticket_work, task.share_target.to_work()),
        };
        // Never wait on the scheduler here: if it is busy with another
        // chain, it may next wait on this one, and neither would move.
        match task.share_tx.try_send(share) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.shares_dropped += 1;
                warn!(
                    chain = %self.name,
                    dropped = self.shares_dropped,
                    "Share dropped: the scheduler is not taking shares"
                );
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {
                debug!(chain = %self.name, "Share channel closed");
            }
        }
    }

    fn count(&mut self, chip: usize, good: bool) {
        if good {
            self.last_good = Instant::now();
        }
        {
            let mut status = self.status.write().unwrap();
            if good {
                status.chip_shares_found += 1;
            } else {
                status.hardware_errors += 1;
            }
        }
        if let Some(counts) = self.chip_stats.write().unwrap().get_mut(chip) {
            if good {
                counts.good += 1;
            } else {
                counts.bad += 1;
            }
        }
    }

    /// Reads the board's sensor, finding it first if need be.
    async fn update_temperature(&mut self) {
        let settled = self
            .up_since
            .is_some_and(|t| t.elapsed() >= self.settings.temperature_interval);
        if !settled {
            return;
        }
        let reading = match self.sensor {
            Sensor::Absent => return,
            Sensor::Unprobed { tries } => {
                self.sensor = Sensor::Unprobed { tries: tries + 1 };
                let due = tries < SENSOR_PROBE_TRIES
                    || (tries - SENSOR_PROBE_TRIES) % SENSOR_RETRY_EVERY == SENSOR_RETRY_EVERY - 1;
                if !due {
                    return;
                }
                match self.probe_sensor().await {
                    Ok((address, kind)) => {
                        info!(chain = %self.name, ?kind, address, "Temperature sensor found");
                        self.sensor = Sensor::Found { address, kind };
                    }
                    Err(ProbeError::NoSensorChip(e)) => {
                        warn!(chain = %self.name, error = %e, "No temperature sensor");
                        self.sensor = Sensor::Absent;
                    }
                    Err(ProbeError::Failed(e)) if tries + 1 == SENSOR_PROBE_TRIES => {
                        warn!(
                            chain = %self.name,
                            error = %e,
                            "Temperature sensor not found yet, still trying"
                        );
                    }
                    Err(ProbeError::Failed(e)) => {
                        debug!(chain = %self.name, error = %e, "Temperature sensor probe failed");
                    }
                }
                return;
            }
            Sensor::Found { address, kind } => self.read_sensor(address, kind).await,
        };
        let reading = match reading {
            Ok(t) => Some(t),
            Err(e) => {
                warn!(chain = %self.name, error = %e, "Temperature read failed");
                None
            }
        };
        self.status.write().unwrap().temperature_c = reading.and_then(|t| t.chip());
        self.temperature_tx.send_replace(reading);
        if let Some(reading) = reading {
            self.restart_if_hot(reading).await;
        }
    }

    async fn probe_sensor(&mut self) -> Result<(u8, SensorKind), ProbeError> {
        if self.chips <= SENSOR_CHIP_INDEX {
            return Err(ProbeError::NoSensorChip(anyhow!(
                "chain has no chip {SENSOR_CHIP_INDEX}, which carries the sensor"
            )));
        }
        let chip = ChipAddress::from_index(SENSOR_CHIP_INDEX);
        self.enable_i2c(chip).await?;
        for address in SENSOR_ADDRESSES {
            let Ok(manufacturer) = self.i2c_read(chip, address, REG_MANUFACTURER_ID).await else {
                continue;
            };
            let device = self.i2c_read(chip, address, REG_DEVICE_ID).await?;
            if let Some(kind) = SensorKind::identify(manufacturer, device) {
                return Ok((address, kind));
            }
        }
        Err(anyhow!("no known sensor answered").into())
    }

    async fn read_sensor(&mut self, address: u8, kind: SensorKind) -> Result<BoardTemperature> {
        let chip = ChipAddress::from_index(SENSOR_CHIP_INDEX);
        let config = self.i2c_read(chip, address, kind.config_register()).await?;
        let mut bytes = Vec::with_capacity(5);
        for &register in kind.reading_registers() {
            bytes.push(self.i2c_read(chip, address, register).await?);
        }
        kind.decode(sensor::is_extended_range(config), &bytes)
            .ok_or_else(|| anyhow!("sensor returned a malformed reading"))
    }

    /// Points a chip's TF and RF pins at its I2C master, leaving the rest
    /// of MISC_CONTROL (baud rate, AsicBoost) as it is.
    async fn enable_i2c(&mut self, chip: ChipAddress) -> Result<()> {
        let misc =
            MiscControl::from_register(self.read_register_retrying(chip, MISC_CONTROL).await?);
        let misc = MiscControl {
            not_set_baud: true,
            gate_block: false,
            i2c_bus: false,
            rf_as_sda: true,
            tf_function: 3,
            ..misc
        };
        self.write_register(chip, MISC_CONTROL, misc.to_register())?;
        let back = self.read_register_retrying(chip, MISC_CONTROL).await?;
        if back != misc.to_register() {
            bail!(
                "chip {chip} MISC_CONTROL reads back {back:#010x}, wrote {:#010x}",
                misc.to_register()
            );
        }
        self.i2c_wait_idle(chip).await?;
        Ok(())
    }

    /// Reads one byte register of an I2C device behind `chip`.
    async fn i2c_read(&mut self, chip: ChipAddress, address: u8, register: u8) -> Result<u8> {
        const TRIES: u32 = 3;
        const DO_COMMAND: u32 = 1 << 24;
        let request = DO_COMMAND | ((address as u32) << 1) << 16 | (register as u32) << 8;
        for _ in 0..TRIES {
            self.i2c_wait_idle(chip).await?;
            self.write_register(chip, GENERAL_I2C_COMMAND, request)?;
            let reply = self.i2c_wait_idle(chip).await?;
            // The controller sometimes reports another transaction's
            // result; Braiins OS checks the echo too.
            if reply & 0x00ff_ff00 == request & 0x00ff_ff00 {
                return Ok(reply as u8);
            }
            self.wait_mining(Duration::from_millis(50)).await;
        }
        bail!("I2C read of {address:#04x}/{register:#04x} through chip {chip} kept failing")
    }

    /// Waits for a chip's I2C master to finish, returning its register.
    async fn i2c_wait_idle(&mut self, chip: ChipAddress) -> Result<u32> {
        const TRIES: u32 = 50;
        const BUSY: u32 = 1 << 31;
        for _ in 0..TRIES {
            let value = self.read_register(chip, GENERAL_I2C_COMMAND).await?;
            if value & BUSY == 0 {
                return Ok(value);
            }
            self.wait_mining(Duration::from_millis(1)).await;
        }
        bail!("I2C master of chip {chip} stayed busy")
    }

    fn write_register(&mut self, chip: ChipAddress, register: u8, value: u32) -> Result<()> {
        self.fpga.send_command(&Command::WriteRegister {
            destination: Destination::Chip(chip),
            register,
            value,
        })?;
        Ok(())
    }

    /// Reads a register, trying again a few times 50 ms apart. A single
    /// reply can go missing on a busy link; the sensor path is not worth
    /// losing for that.
    async fn read_register_retrying(&mut self, chip: ChipAddress, register: u8) -> Result<u32> {
        const TRIES: u32 = 3;
        let mut last = None;
        for attempt in 0..TRIES {
            if attempt > 0 {
                self.wait_mining(Duration::from_millis(50)).await;
            }
            match self.read_register(chip, register).await {
                Ok(value) => return Ok(value),
                Err(e) => last = Some(e),
            }
        }
        Err(last.expect("at least one try"))
    }

    /// Reads one register of one chip, mining on while the reply comes.
    async fn read_register(&mut self, chip: ChipAddress, register: u8) -> Result<u32> {
        // A reply that came after an earlier read gave up would be taken
        // for this one.
        while self.fpga.try_recv_register()?.is_some() {}
        self.fpga.send_command(&Command::ReadRegister {
            destination: Destination::Chip(chip),
            register,
        })?;
        let deadline = Instant::now() + self.settings.reply_timeout;
        loop {
            if let Some(value) = self.fpga.try_recv_register()? {
                return Ok(value);
            }
            if Instant::now() >= deadline {
                bail!("chip {chip} did not answer a read of register {register:#04x}");
            }
            self.wait_mining(self.settings.poll_interval).await;
        }
    }

    /// Sleeps for about `period` while keeping the job queue fed.
    async fn wait_mining(&mut self, period: Duration) {
        let end = Instant::now() + period;
        loop {
            if self.initialized {
                self.poll().await;
            }
            let now = Instant::now();
            if now >= end {
                return;
            }
            time::sleep((end - now).min(self.settings.poll_interval)).await;
        }
    }

    async fn report_status(&mut self) {
        let hashrate = self.estimator.hashrate();
        let status = {
            let mut status = self.status.write().unwrap();
            status.hashrate = hashrate;
            status.clone()
        };
        self.event_tx
            .send(HashThreadEvent::StatusUpdate(status))
            .await
            .ok();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;
    use crate::asic::bm13xx::peripherals::ResetLine;
    use crate::asic::bm1387::fpga::fake::FakeFpga;
    use crate::asic::bm1387::register::MISC_CONTROL;
    use crate::asic::bm1387::sim::{SimChain, SimI2cDevice};
    use crate::asic::bm1387::work::tests::{fixed_template, task_for};
    use crate::job_source::GeneralPurposeBits;
    use crate::peripheral::regulator::VoltageRegulator;

    #[derive(Default)]
    struct Log(Mutex<Vec<String>>);

    /// Holding the chips in reset puts them back to their reset state.
    struct FakeReset(Arc<Log>, FakeFpga);
    #[async_trait]
    impl ResetLine for FakeReset {
        async fn assert(&mut self) -> Result<()> {
            self.0.0.lock().unwrap().push("reset".into());
            self.1.state().sim.reset();
            Ok(())
        }
        async fn release(&mut self) -> Result<()> {
            self.0.0.lock().unwrap().push("release".into());
            Ok(())
        }
    }

    struct FakeRegulator(Arc<Log>, Voltage, bool);
    #[async_trait]
    impl VoltageRegulator for FakeRegulator {
        async fn enable(&mut self) -> Result<()> {
            self.2 = true;
            self.0.0.lock().unwrap().push("on".into());
            Ok(())
        }
        async fn disable(&mut self) -> Result<()> {
            self.2 = false;
            self.0.0.lock().unwrap().push("off".into());
            Ok(())
        }
        async fn is_enabled(&mut self) -> Result<bool> {
            Ok(self.2)
        }
        async fn set_voltage(&mut self, voltage: Voltage) -> Result<()> {
            self.1 = voltage;
            self.0.0.lock().unwrap().push(format!("{}mV", voltage.mv()));
            Ok(())
        }
        async fn get_voltage(&mut self) -> Result<Voltage> {
            Ok(self.1)
        }
    }

    fn settings(chips: usize) -> ChainSettings {
        ChainSettings {
            expected_chips: chips,
            power_delay: Duration::from_millis(1),
            reply_timeout: Duration::from_millis(20),
            poll_interval: Duration::from_millis(1),
            status_interval: Duration::from_millis(50),
            ..ChainSettings::default()
        }
    }

    fn thread(
        chips: usize,
        settings: ChainSettings,
    ) -> (Bm1387Thread, FakeFpga, Arc<Log>, watch::Sender<()>) {
        let mut sim = SimChain::new(chips);
        sim.zero_bits = 4;
        sim.nonce_window = 0..256;
        let fake = FakeFpga::new(sim);
        fake.state().job_period = Some(Duration::from_micros(100));
        let log = Arc::new(Log::default());
        let peripherals = BoardPeripherals {
            reset_line: Box::new(FakeReset(log.clone(), fake.clone())),
            voltage_regulator: Box::new(FakeRegulator(log.clone(), Voltage::from_mv(0), false)),
        };
        let fpga = FpgaChain::new(fake.windows(), settings.midstates);
        let (shutdown_tx, shutdown_rx) = watch::channel(());
        let thread = Bm1387Thread::new("chain6".into(), settings, fpga, peripherals, shutdown_rx);
        (thread, fake, log, shutdown_tx)
    }

    #[tokio::test]
    async fn brings_up_the_chain_like_braiins_os() {
        let (mut thread, fake, log, _shutdown) = thread(3, settings(3));
        let (tx, _rx) = mpsc::channel(100);
        let mut task = task_for(fixed_template(GeneralPurposeBits::full()));
        task.share_tx = tx;
        thread.update_task(task).await.unwrap();

        let s = fake.state();
        // Addresses in chain order.
        for i in 0..3 {
            assert_eq!(s.sim.address_of(i), Some(ChipAddress::from_index(i)));
            assert_eq!(
                s.sim.register(i, PLL_PARAMETER),
                Some(Pll::for_frequency(650_000_000).unwrap().to_register())
            );
            assert_eq!(
                s.sim.register(i, TICKET_MASK),
                Some(TicketMask::new(64).unwrap().to_register())
            );
            let misc = MiscControl::from_register(s.sim.register(i, MISC_CONTROL).unwrap());
            assert_eq!(MiscControl::baud_rate(misc.baud_divisor), 1_562_500);
            assert!(misc.multi_midstate);
        }
        assert_eq!(s.sim.bad_frames, 0);
        // Core at the fast link speed and the 650 MHz job period.
        assert_eq!(s.baud, 0x07);
        assert_eq!(
            s.work_time,
            fpga::work_time_ticks(MidstateCount::Four, 650_000_000)
        );
        // One open-core job per core went out before any real work.
        assert!(s.jobs_sent > CORES_PER_CHIP as u64);
        drop(s);

        let log = log.0.lock().unwrap().clone();
        let at = |what: &str| log.iter().position(|e| e == what).unwrap();
        assert!(at("9400mV") < at("on"));
        assert!(at("on") < at("release"));
        assert!(at("release") < at("8800mV"));
    }

    #[tokio::test]
    async fn changes_the_link_speed_before_raising_the_clock() {
        let (mut thread, fake, _log, _shutdown) = thread(3, settings(3));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();

        let s = fake.state();
        let writes = &s.sim.broadcast_writes;
        let baud_change = writes.iter().position(|&(r, _)| r == MISC_CONTROL).unwrap();
        let plls: Vec<(usize, u64)> = writes
            .iter()
            .enumerate()
            .filter(|(_, (r, _))| *r == PLL_PARAMETER)
            .map(|(i, &(_, v))| (i, Pll::from_register(v).frequency_hz()))
            .collect();
        assert!(plls.iter().all(|&(i, _)| i > baud_change));
        // From a low clock up to 650 MHz in small steps.
        assert!(plls[0].1 <= PLL_RAMP_START_HZ);
        assert_eq!(
            plls.last().unwrap().1,
            Pll::for_frequency(650_000_000).unwrap().frequency_hz()
        );
        for pair in plls.windows(2) {
            assert!(pair[1].1 > pair[0].1);
            assert!(pair[1].1 - pair[0].1 <= PLL_RAMP_STEP_HZ + 1_000_000);
        }
    }

    #[tokio::test]
    async fn a_low_clock_still_gets_every_command_out_before_the_link_changes() {
        // On a live S9 the core sends one command frame per WORK_TIME
        // pulse. Below about 595 MHz the 63 set-address frames took longer
        // than the 200 ms bring-up then waited, the core changed speed with
        // frames still queued, and no chip answered.
        let settings = ChainSettings {
            frequency_hz: 483_000_000,
            ..settings(63)
        };
        let (mut thread, fake, _log, _shutdown) = thread(63, settings);
        {
            let mut s = fake.state();
            s.pace_commands = true;
            s.work_time = fpga::work_time_ticks(MidstateCount::Four, 483_000_000);
        }
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();

        let s = fake.state();
        assert_eq!(s.garbled_frames, 0);
        for i in [0, 62] {
            let misc = MiscControl::from_register(s.sim.register(i, MISC_CONTROL).unwrap());
            assert_eq!(MiscControl::baud_rate(misc.baud_divisor), 1_562_500);
        }
    }

    #[tokio::test]
    async fn chips_that_miss_the_link_change_send_the_chain_back_through_reset() {
        let (mut thread, fake, log, _shutdown) = thread(4, settings(4));
        {
            let mut s = fake.state();
            s.sim.baud_change_misses = 1;
            s.sim.miss_baud_change_from = 2;
        }
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();

        let s = fake.state();
        for i in 0..4 {
            let misc = MiscControl::from_register(s.sim.register(i, MISC_CONTROL).unwrap());
            assert_eq!(MiscControl::baud_rate(misc.baud_divisor), 1_562_500);
        }
        drop(s);
        let releases = log
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| *e == "release")
            .count();
        assert_eq!(releases, 2, "one failed bring-up, then a good one");
    }

    #[tokio::test]
    async fn a_chain_that_keeps_losing_chips_fails_after_a_few_tries() {
        let (mut thread, fake, log, _shutdown) = thread(4, settings(4));
        {
            let mut s = fake.state();
            s.sim.baud_change_misses = u32::MAX;
            s.sim.miss_baud_change_from = 3;
        }
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        let error = thread.update_task(task).await.unwrap_err();
        assert!(
            error
                .to_string()
                .contains("3 of 4 chips answer after the link speed change"),
            "{error}"
        );
        let releases = log
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| *e == "release")
            .count();
        assert_eq!(releases, BRING_UP_TRIES as usize);
        // The board is left off, and is not tried again straight away.
        assert_eq!(
            log.0.lock().unwrap().last().map(String::as_str),
            Some("off")
        );
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        let error = thread.update_task(task).await.unwrap_err();
        assert!(error.to_string().contains("next try in"), "{error}");
        let count = log
            .0
            .lock()
            .unwrap()
            .iter()
            .filter(|e| *e == "release")
            .count();
        assert_eq!(count, BRING_UP_TRIES as usize);
    }

    async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn a_chain_that_goes_silent_is_brought_up_again() {
        let settings = ChainSettings {
            nonce_watchdog: Duration::from_millis(300),
            // The simulator reports hashes with four leading zero bits.
            nonce_check_target: Some(Target::from_be_bytes({
                let mut t = [0xff; 32];
                t[0] = 0x0f;
                t
            })),
            ..settings(3)
        };
        let (mut thread, fake, log, _shutdown) = thread(3, settings);
        let status = thread.status_handle();
        let good = || status.read().unwrap().chip_shares_found;
        let releases = || {
            log.0
                .lock()
                .unwrap()
                .iter()
                .filter(|e| *e == "release")
                .count()
        };
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        wait_until("no nonces at first", || good() > 0).await;

        // The chips stop returning nonces, as when a board loses power.
        fake.state().sim.zero_bits = 256;
        wait_until("the chain was not restarted", || releases() >= 2).await;
        fake.state().sim.zero_bits = 4;
        let before = good();
        wait_until("no nonces after the restart", || good() > before).await;
    }

    /// Settings for the hot check with its times cut short. The check
    /// starts late enough for a test to change the sensor after a restart.
    fn hot_check_settings() -> ChainSettings {
        ChainSettings {
            frequency_hz: 550_000_000,
            temperature_interval: Duration::from_millis(20),
            hot_gap_after: Duration::from_millis(200),
            hot_gap_until: Duration::from_secs(60),
            ..settings(62)
        }
    }

    /// A TMP451 in the standard range on a 45 C board, with the chip's
    /// diode `gap` degrees above it.
    fn sensor_with_gap(gap: u8) -> SimI2cDevice {
        SimI2cDevice::new(
            0x4c,
            &[
                (0xfe, 0x55),
                (0xff, 0x13),
                (0x03, 0x00),
                (0x02, 0x00),
                (0x00, 45),
                (0x15, 0x00),
                (0x01, 45 + gap),
                (0x10, 0x00),
            ],
        )
    }

    fn release_count(log: &Log) -> usize {
        let log = log.0.lock().unwrap();
        log.iter().filter(|e| *e == "release").count()
    }

    /// Runs a chain with `sensor` until the hot check has seen several
    /// readings, and checks that it was brought up only once.
    async fn assert_not_restarted(settings: ChainSettings, sensor: SimI2cDevice) {
        let (mut thread, fake, log, _shutdown) = thread(62, settings);
        fake.state().sim.nonce_window = 0..16;
        fake.state().sim.attach_i2c(SENSOR_CHIP_INDEX, sensor);
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        let temperature = thread.temperature();
        wait_until("no reading", || temperature.borrow().is_some()).await;
        time::sleep(Duration::from_millis(800)).await;
        assert!(temperature.borrow().is_some());
        assert_eq!(release_count(&log), 1);
    }

    #[tokio::test]
    async fn a_chain_that_comes_up_hot_is_brought_up_again() {
        let (mut thread, fake, log, _shutdown) = thread(62, hot_check_settings());
        // Few nonces per job, so the second bring-up is quick in a debug build.
        fake.state().sim.nonce_window = 0..16;
        fake.state()
            .sim
            .attach_i2c(SENSOR_CHIP_INDEX, sensor_with_gap(22));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        let control = thread.control();
        assert_eq!(control.bring_up(), Some(1));
        wait_until("the hot chain was not restarted", || {
            release_count(&log) >= 2
        })
        .await;

        // This time the chain comes up healthy, and stays up.
        fake.state()
            .sim
            .attach_i2c(SENSOR_CHIP_INDEX, sensor_with_gap(14));
        let temperature = thread.temperature();
        wait_until("the sensor was not read after the restart", || {
            temperature.borrow().is_some()
        })
        .await;
        let sent = fake.state().jobs_sent;
        time::sleep(Duration::from_millis(800)).await;
        assert_eq!(release_count(&log), 2);
        assert_eq!(control.bring_up(), Some(2));
        assert!(fake.state().jobs_sent > sent, "the chain went back to work");
        // The restart left the sensor readable, not returning zeros.
        assert_eq!(
            *temperature.borrow(),
            Some(BoardTemperature {
                local: Some(45.0),
                remote: Some(59.0),
            })
        );
    }

    #[tokio::test]
    async fn a_healthy_gap_does_not_restart_the_chain() {
        assert_not_restarted(hot_check_settings(), sensor_with_gap(14)).await;
    }

    #[tokio::test]
    async fn the_default_gap_is_not_used_at_650_mhz() {
        // Chain 8 of a plain S9 read 24 C at this clock without being hot.
        let settings = ChainSettings {
            frequency_hz: 650_000_000,
            ..hot_check_settings()
        };
        assert_not_restarted(settings, sensor_with_gap(24)).await;
    }

    #[tokio::test]
    async fn a_gap_that_was_set_is_used_at_any_clock() {
        let settings = ChainSettings {
            frequency_hz: 650_000_000,
            hot_gap_c: Some(26.0),
            ..hot_check_settings()
        };
        let (mut thread, fake, log, _shutdown) = thread(62, settings);
        fake.state().sim.nonce_window = 0..16;
        fake.state()
            .sim
            .attach_i2c(SENSOR_CHIP_INDEX, sensor_with_gap(30));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        wait_until("the hot chain was not restarted", || {
            release_count(&log) >= 2
        })
        .await;
    }

    #[tokio::test]
    async fn a_shutdown_cuts_a_hot_restart_short() {
        // Slow enough that the restart is far from done when the shutdown
        // comes.
        let settings = ChainSettings {
            power_delay: Duration::from_millis(200),
            ..hot_check_settings()
        };
        let (mut thread, fake, log, shutdown) = thread(62, settings);
        fake.state().sim.nonce_window = 0..16;
        fake.state()
            .sim
            .attach_i2c(SENSOR_CHIP_INDEX, sensor_with_gap(22));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        // Each bring-up starts by switching the board off.
        wait_until("the hot chain was not restarted", || {
            let log = log.0.lock().unwrap();
            log.iter().filter(|e| *e == "off").count() >= 2
        })
        .await;
        shutdown.send(()).unwrap();
        time::timeout(Duration::from_millis(500), shutdown.closed())
            .await
            .expect("the thread went on with the restart");
        assert_eq!(release_count(&log), 1);
        let log = log.0.lock().unwrap();
        assert_eq!(log.last().map(String::as_str), Some("off"));
    }

    #[tokio::test]
    async fn the_hot_check_can_be_turned_off() {
        let settings = ChainSettings {
            hot_gap_c: Some(0.0),
            ..hot_check_settings()
        };
        assert_not_restarted(settings, sensor_with_gap(22)).await;
    }

    #[tokio::test]
    async fn a_board_without_a_diode_reading_is_never_hot() {
        // With an open diode the chip temperature is only an estimate, so
        // even a threshold below that estimate must not restart the chain.
        let settings = ChainSettings {
            hot_gap_c: Some(10.0),
            ..hot_check_settings()
        };
        let mut sensor = sensor_with_gap(22);
        sensor.registers.insert(0x02, 0x04);
        assert_not_restarted(settings, sensor).await;
    }

    #[tokio::test]
    async fn a_chain_that_stays_hot_is_left_up_in_the_end() {
        let settings = ChainSettings {
            hot_bring_up_tries: 2,
            ..hot_check_settings()
        };
        let (mut thread, fake, log, _shutdown) = thread(62, settings);
        // Few nonces per job, so the second bring-up is quick in a debug build.
        fake.state().sim.nonce_window = 0..16;
        fake.state()
            .sim
            .attach_i2c(SENSOR_CHIP_INDEX, sensor_with_gap(22));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        wait_until("no first restart", || release_count(&log) >= 2).await;
        wait_until("no second restart", || release_count(&log) >= 3).await;
        let temperature = thread.temperature();
        wait_until("no reading after the last restart", || {
            temperature.borrow().is_some()
        })
        .await;
        let sent = fake.state().jobs_sent;
        time::sleep(Duration::from_millis(800)).await;
        assert_eq!(release_count(&log), 3, "the first bring-up and two more");
        assert!(fake.state().jobs_sent > sent, "the hot chain still mines");
        assert!(thread.status().is_active);
    }

    #[tokio::test]
    async fn a_chip_moves_to_its_own_clock_in_steps() {
        let settings = ChainSettings {
            chip_frequency_hz: vec![500_000_000],
            ..settings(3)
        };
        let (mut thread, fake, _log, _shutdown) = thread(3, settings);
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();

        let s = fake.state();
        let steps: Vec<u64> = s
            .sim
            .chip_writes
            .iter()
            .filter(|&&(chip, r, _)| chip == 0 && r == PLL_PARAMETER)
            .map(|&(_, _, v)| Pll::from_register(v).frequency_hz())
            .collect();
        assert!(steps.len() >= 6, "{steps:?}");
        assert_eq!(
            *steps.last().unwrap(),
            Pll::for_frequency(500_000_000).unwrap().frequency_hz()
        );
        let mut previous = Pll::for_frequency(650_000_000).unwrap().frequency_hz();
        for hz in steps {
            assert!(
                previous.abs_diff(hz) <= PLL_RAMP_STEP_HZ + 1_000_000,
                "{previous} to {hz}"
            );
            previous = hz;
        }
    }

    #[tokio::test]
    async fn clocks_can_differ_per_chip() {
        let settings = ChainSettings {
            chip_frequency_hz: vec![600_000_000],
            ..settings(3)
        };
        let (mut thread, fake, _log, _shutdown) = thread(3, settings);
        let control = thread.control();
        assert!(control.set_clocks(vec![650_000_000; 3]).await.is_err());

        let (tx, _rx) = mpsc::channel(100);
        let mut task = task_for(fixed_template(GeneralPurposeBits::full()));
        task.share_tx = tx;
        thread.update_task(task).await.unwrap();

        let pll = |mhz: u64| Pll::for_frequency(mhz * 1_000_000).unwrap();
        // The start list covers chip 0; the others keep the chain clock.
        assert_eq!(
            control.clocks(),
            vec![600_000_000, 650_000_000, 650_000_000]
        );
        assert_eq!(
            fake.state().sim.register(0, PLL_PARAMETER),
            Some(pll(600).to_register())
        );

        let actual = control
            .set_clocks(vec![700_000_000, 550_000_000, 650_000_000])
            .await
            .unwrap();
        assert_eq!(
            actual,
            vec![
                pll(700).frequency_hz(),
                pll(550).frequency_hz(),
                pll(650).frequency_hz()
            ]
        );
        {
            let s = fake.state();
            assert_eq!(
                s.sim.register(0, PLL_PARAMETER),
                Some(pll(700).to_register())
            );
            assert_eq!(
                s.sim.register(1, PLL_PARAMETER),
                Some(pll(550).to_register())
            );
            assert_eq!(
                s.sim.register(2, PLL_PARAMETER),
                Some(pll(650).to_register())
            );
            // Work is timed for the fastest chip.
            assert_eq!(
                s.work_time,
                fpga::work_time_ticks(MidstateCount::Four, pll(700).frequency_hz())
            );
        }

        // One clock for all goes out as a single broadcast.
        control.set_clocks(vec![625_000_000; 3]).await.unwrap();
        for i in 0..3 {
            assert_eq!(
                fake.state().sim.register(i, PLL_PARAMETER),
                Some(pll(625).to_register())
            );
        }

        assert!(control.set_clocks(vec![650_000_000; 2]).await.is_err());
        assert!(control.set_clocks(vec![50_000_000; 3]).await.is_err());
        // A refused change leaves the clocks alone.
        assert_eq!(control.clocks(), vec![pll(625).frequency_hz(); 3]);
    }

    #[tokio::test]
    async fn reads_the_board_sensor_through_chip_61() {
        let settings = ChainSettings {
            temperature_interval: Duration::from_millis(30),
            ..settings(62)
        };
        let (mut thread, fake, _log, _shutdown) = thread(62, settings);
        // A TMP451 in the extended range, as Braiins OS leaves it, slow
        // enough to show busy for two reads after each transaction.
        let mut sensor = SimI2cDevice::new(
            0x4c,
            &[
                (0xfe, 0x55),
                (0xff, 0x13),
                (0x03, 0x04),
                (0x02, 0x00),
                (0x00, 64 + 45),
                (0x15, 0x80),
                (0x01, 64 + 71),
                (0x10, 0x40),
            ],
        );
        sensor.busy_reads = 2;
        fake.state().sim.attach_i2c(SENSOR_CHIP_INDEX, sensor);

        let (tx, _rx) = mpsc::channel(10_000);
        let mut task = task_for(fixed_template(GeneralPurposeBits::full()));
        task.share_tx = tx;
        thread.update_task(task).await.unwrap();

        let mut temperature = thread.temperature();
        let reading = time::timeout(Duration::from_secs(5), async {
            loop {
                temperature.changed().await.unwrap();
                if let Some(t) = *temperature.borrow() {
                    return t;
                }
            }
        })
        .await
        .expect("no temperature reading");
        assert_eq!(reading.local, Some(45.5));
        assert_eq!(reading.remote, Some(71.25));
        assert_eq!(thread.status().temperature_c, Some(71.25));

        let s = fake.state();
        // Mining went on while the sensor was read, and only chip 61
        // had its pins switched to I2C.
        assert!(s.jobs_sent > CORES_PER_CHIP as u64 + 10);
        let misc = |i| MiscControl::from_register(s.sim.register(i, MISC_CONTROL).unwrap());
        assert_eq!(misc(SENSOR_CHIP_INDEX).tf_function, 3);
        assert!(misc(SENSOR_CHIP_INDEX).multi_midstate);
        assert_eq!(misc(SENSOR_CHIP_INDEX).baud_divisor, misc(0).baud_divisor);
        assert_eq!(misc(0).tf_function, 0);
        assert_eq!(s.sim.bad_frames, 0);
    }

    #[tokio::test]
    async fn a_sensor_that_answers_late_is_still_found() {
        let settings = ChainSettings {
            temperature_interval: Duration::from_millis(10),
            ..settings(62)
        };
        let (mut thread, fake, _log, _shutdown) = thread(62, settings);
        let sensor = SimI2cDevice::new(
            0x4c,
            &[
                (0xfe, 0x55),
                (0xff, 0x13),
                (0x03, 0x04),
                (0x02, 0x00),
                (0x00, 64 + 45),
                (0x15, 0x00),
                (0x01, 64 + 60),
                (0x10, 0x00),
            ],
        );
        fake.state().sim.attach_i2c(SENSOR_CHIP_INDEX, sensor);
        let (tx, _rx) = mpsc::channel(10_000);
        let mut task = task_for(fixed_template(GeneralPurposeBits::full()));
        task.share_tx = tx;
        thread.update_task(task).await.unwrap();
        // Enough lost replies to fail the first four probes, each of
        // which tries its first read three times; the fifth gets through.
        fake.state().sim.deaf_reads = 12;

        let mut temperature = thread.temperature();
        let reading = time::timeout(Duration::from_secs(5), async {
            loop {
                temperature.changed().await.unwrap();
                if let Some(t) = *temperature.borrow() {
                    return t;
                }
            }
        })
        .await
        .expect("the sensor was given up on");
        assert_eq!(reading.remote, Some(60.0));
        assert_eq!(fake.state().sim.deaf_reads, 0);
    }

    #[tokio::test]
    async fn a_board_without_a_sensor_keeps_mining() {
        let settings = ChainSettings {
            temperature_interval: Duration::from_millis(20),
            ..settings(62)
        };
        let (mut thread, fake, _log, _shutdown) = thread(62, settings);
        let (tx, _rx) = mpsc::channel(10_000);
        let mut task = task_for(fixed_template(GeneralPurposeBits::full()));
        task.share_tx = tx;
        thread.update_task(task).await.unwrap();
        let sent = fake.state().jobs_sent;

        // Three probes of three addresses each time out in this window.
        time::sleep(Duration::from_millis(600)).await;
        assert!(fake.state().jobs_sent > sent + 100);
        assert_eq!(*thread.temperature().borrow(), None);
        assert_eq!(fake.state().sim.bad_frames, 0);
    }

    #[tokio::test]
    async fn too_few_chips_fails_bring_up() {
        let (mut thread, _fake, _log, _shutdown) = thread(2, settings(3));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        let err = thread.update_task(task).await.unwrap_err();
        assert!(err.to_string().contains("found 2 chips"), "{err}");
    }

    #[tokio::test]
    async fn nonces_become_valid_shares() {
        let (mut thread, _fake, _log, _shutdown) = thread(
            1,
            ChainSettings {
                // The simulator reports hashes with four leading zero bits.
                nonce_check_target: Some(Target::from_be_bytes({
                    let mut t = [0xff; 32];
                    t[0] = 0x0f;
                    t
                })),
                ..settings(1)
            },
        );
        let mut events = thread.take_event_receiver().unwrap();
        let (tx, mut rx) = mpsc::channel(1000);
        // Two rolling bits: one four-midstate job per second of ntime, so
        // the task runs out after 61 jobs.
        let mut task = task_for(fixed_template(GeneralPurposeBits::new(0b11)));
        task.share_tx = tx;
        // Accept everything the chips report.
        let anything = Target::from_be_bytes([0xff; 32]);
        task.share_target = anything;
        thread.update_task(task).await.unwrap();

        let share = time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap_or_else(|_| {
                panic!(
                    "no share in time: {:?} {:?}",
                    thread.status(),
                    thread.chip_stats()
                )
            })
            .unwrap();
        // The thread hashed it itself, so it must hash.
        assert!(anything.is_met_by(share.hash));

        let stats = thread.chip_stats();
        assert!(stats.read().unwrap()[0].good > 0);

        // Keep taking shares, as the scheduler would.
        tokio::spawn(async move { while rx.recv().await.is_some() {} });

        // A fixed-root task runs out after a minute of ntime rolling.
        let mut exhausted = false;
        while let Ok(Some(ev)) = time::timeout(Duration::from_secs(5), events.recv()).await {
            if matches!(ev, HashThreadEvent::WorkExhausted { .. }) {
                exhausted = true;
                break;
            }
        }
        assert!(exhausted);
    }

    #[tokio::test]
    async fn replace_voids_old_jobs_and_idle_returns_task() {
        let (mut thread, fake, _log, _shutdown) = thread(1, settings(1));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        assert!(thread.update_task(task).await.unwrap().is_none());
        let sent = fake.state().jobs_sent;
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        assert!(thread.replace_task(task).await.unwrap().is_some());
        assert!(fake.state().jobs_sent > sent);
        assert!(thread.status().is_active);
        assert!(thread.go_idle().await.unwrap().is_some());
        assert!(!thread.status().is_active);
    }

    #[tokio::test]
    async fn shutdown_powers_the_board_off() {
        let (mut thread, _fake, log, shutdown) = thread(1, settings(1));
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        thread.update_task(task).await.unwrap();
        drop(shutdown);
        time::sleep(Duration::from_millis(50)).await;
        let log = log.0.lock().unwrap();
        assert_eq!(log.last().map(String::as_str), Some("off"));
    }
}
