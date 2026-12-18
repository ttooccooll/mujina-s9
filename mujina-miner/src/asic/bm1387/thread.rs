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
    CHIP_ADDRESS, ChipAddressRegister, MISC_CONTROL, MiscControl, PLL_PARAMETER, Pll, TICKET_MASK,
    TicketMask,
};
use super::response::NonceOrigin;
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
}

impl Default for ChainSettings {
    /// Stock S9 settings as Braiins OS runs them.
    fn default() -> Self {
        Self {
            frequency_hz: 650_000_000,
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
        }
    }
}

/// Good and bad nonces from one chip since bring-up.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChipCounts {
    pub good: u64,
    pub bad: u64,
}

/// Per-chip counts, shared with the board for tuning and display.
pub type ChipStats = Arc<RwLock<Vec<ChipCounts>>>;

/// A hash thread for one S9 chain.
pub struct Bm1387Thread {
    name: String,
    command_tx: mpsc::Sender<ThreadCommand>,
    event_rx: Option<mpsc::Receiver<HashThreadEvent>>,
    capabilities: HashThreadCapabilities,
    status: Arc<RwLock<HashThreadStatus>>,
    chip_stats: ChipStats,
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

        let actor = Actor::new(
            name.clone(),
            settings,
            fpga,
            peripherals,
            event_tx,
            status.clone(),
            chip_stats.clone(),
        );
        tokio::spawn(actor.run(command_rx, shutdown_rx));

        Self {
            name,
            command_tx,
            event_rx: Some(event_rx),
            capabilities: HashThreadCapabilities::default(),
            status,
            chip_stats,
        }
    }

    /// Per-chip nonce counts, indexed by chip position on the chain.
    pub fn chip_stats(&self) -> ChipStats {
        self.chip_stats.clone()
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

struct Actor<M> {
    name: String,
    settings: ChainSettings,
    fpga: FpgaChain<M>,
    peripherals: BoardPeripherals,
    event_tx: mpsc::Sender<HashThreadEvent>,
    status: Arc<RwLock<HashThreadStatus>>,
    chip_stats: ChipStats,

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

impl<M: Mmio> Actor<M> {
    fn new(
        name: String,
        settings: ChainSettings,
        fpga: FpgaChain<M>,
        peripherals: BoardPeripherals,
        event_tx: mpsc::Sender<HashThreadEvent>,
        status: Arc<RwLock<HashThreadStatus>>,
        chip_stats: ChipStats,
    ) -> Self {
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
                    }
                }

                _ = poll.tick(), if self.initialized => self.poll().await,

                _ = status_tick.tick(), if self.initialized => self.report_status().await,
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
        let expected = nominal_chain_hashrate(chips, self.settings.frequency_hz);
        self.event_tx
            .send(HashThreadEvent::ExpectedHashRate(HashRate(expected as u64)))
            .await
            .ok();
    }

    async fn assign(&mut self, task: HashTask, replace: bool) -> Result<Option<HashTask>> {
        if !self.initialized {
            self.bring_up().await?;
            self.initialized = true;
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

    async fn bring_up(&mut self) -> Result<()> {
        let s = self.settings.clone();
        info!(chain = %self.name, "Bringing up chain");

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
        self.fpga
            .set_work_time(fpga::work_time_ticks(s.midstates, s.frequency_hz));

        self.peripherals.reset_line.release().await?;
        time::sleep(s.power_delay).await;

        self.enumerate().await?;
        self.set_pll(s.frequency_hz)?;
        self.set_baud(s.baud).await?;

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
            mhz = s.frequency_hz / 1_000_000,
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

    fn set_pll(&mut self, hz: u64) -> Result<()> {
        let pll = Pll::for_frequency(hz).ok_or_else(|| anyhow!("no PLL setting for {hz} Hz"))?;
        info!(chain = %self.name, requested = hz, actual = pll.frequency_hz(), "Setting PLL");
        self.fpga.send_command(&Command::WriteRegister {
            destination: Destination::All,
            register: PLL_PARAMETER,
            value: pll.to_register(),
        })?;
        self.fpga.set_work_time(fpga::work_time_ticks(
            self.settings.midstates,
            pll.frequency_hz(),
        ));
        Ok(())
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
        let deadline = Instant::now() + self.settings.reply_timeout;
        while !self.fpga.commands_sent() && Instant::now() < deadline {
            time::sleep(Duration::from_millis(1)).await;
        }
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
        self.feed().await;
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
            Slot::OpenCore => return,
            Slot::Empty => None,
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
        if task.share_tx.send(share).await.is_err() {
            debug!(chain = %self.name, "Share channel closed");
        }
    }

    fn count(&mut self, chip: usize, good: bool) {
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
    use crate::asic::bm1387::sim::SimChain;
    use crate::asic::bm1387::work::tests::{fixed_template, task_for};
    use crate::job_source::GeneralPurposeBits;
    use crate::peripheral::regulator::VoltageRegulator;

    #[derive(Default)]
    struct Log(Mutex<Vec<String>>);

    struct FakeReset(Arc<Log>);
    #[async_trait]
    impl ResetLine for FakeReset {
        async fn assert(&mut self) -> Result<()> {
            self.0.0.lock().unwrap().push("reset".into());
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
            reset_line: Box::new(FakeReset(log.clone())),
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
        assert_eq!(s.baud, 3);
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
