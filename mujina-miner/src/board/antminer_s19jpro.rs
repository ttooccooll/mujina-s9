//! Antminer S19j Pro hashboard on the Amlogic A113D control board.
//!
//! The S19j Pro's BHB42601 hashboard carries 126 BM1362 chips in 42
//! voltage domains of three. It is wired straight to the control
//! board: the chain UART is a host serial port, the chain reset is a
//! GPIO, the fans are PWM outputs, and the board's power controller
//! (PIC) and its four LM75A sensors sit on an I2C bus. Declare the
//! board with `MUJINA_PLATFORM_BOARD=s19jpro-amlogic` and run the
//! daemon on the control board in place of the stock miner.
//!
//! Only a board in slot 2, the middle connector, has been verified.
//!
//! # Power
//!
//! The PIC switches the chips' power but cannot set its voltage, so
//! the rail is whatever the power supply gives. The board registers a
//! regulator fixed at the input voltage the PIC measures at startup.
//! The hash thread's clock stops where the chips' voltage curve needs
//! more than that, at about 281 MHz on a 12.06 V supply, and a client
//! picks a lower clock with the thread's `target_power_fraction`.
//! A single voltage leaves no room for the thread's
//! `chip_voltage_offset`, which refuses any value but zero.
//!
//! # Cooling
//!
//! The four board sensors read the PCB, which runs about 17 C cooler
//! than the chips. While the fan's `target_duty_percent` is unset, the
//! fans hold the hottest sensor at `target_pcb_temperature_c`. Above
//! `pcb_temperature_throttle_c` the board lowers the thread's power
//! ceiling. At `pcb_temperature_fault_c`, or with fewer than two
//! sensors answering, it stops the chain and runs the fans at full
//! until a client clears the fault.

mod linux;
mod pic;

#[cfg(test)]
mod tests;

use std::{path::Path, sync::Arc, time::Duration};

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use tokio::{
    sync::{Mutex, watch},
    task::JoinHandle,
    time::{self, Instant, MissedTickBehavior},
};
use tokio_util::{
    codec::{FramedRead, FramedWrite},
    sync::CancellationToken,
};

use super::{
    BackplaneConnector, BoardAttributes, BoardInfo, BoardModel, BoardShutdown, ShutdownReason,
    VirtualBoardDescriptor,
    attributes::fault_temperature,
    fault::{BadPasses, BoardFault, FaultLatch, ThermalStop, cool_enough},
    shutdown::ChainShutdown,
};
use crate::{
    asic::{
        bm13xx::{
            self, chip_config, peripherals::BoardPeripherals, register::ChipModel,
            thread::BM13xxThread, topology::TopologySpec,
        },
        hash_thread::{HashThread, ThreadAttributes},
    },
    peripheral::fan::FanAttributes,
    regulator::{Constraints, Driver, DriverError, RampRate, Regulator},
    systree::{Cursor, Fault, Report, Setting, WriteGuard, in_range},
    tracing::prelude::*,
    transport::serial::{SerialStream, TracingReader},
    types::{Ratio, Temperature, Voltage},
};
use pic::{ByteBus, Pic, PicError};

/// Board model reported by the S19j Pro hashboard.
const MODEL: BoardModel = BoardModel {
    name: "Antminer S19j Pro",
    key: "antminer-s19jpro",
};

/// Board type that `MUJINA_PLATFORM_BOARD` names.
const BOARD_TYPE: &str = "s19jpro-amlogic";

/// Wiring of slot 2 on the Amlogic control board.
mod slot2 {
    /// Identity of the board in the systree key.
    ///
    /// The hashboard's serial number sits in an EEPROM this driver
    /// does not read, so the slot identifies the board.
    pub const ID: &str = "slot-2";
    pub const UART: &str = "/dev/ttyS2";
    pub const RESET_GPIO: u32 = 455;
    pub const I2C_BUS: &str = "/dev/i2c-1";
    pub const PIC_ADDR: u8 = 0x21;
}

const GPIO_ROOT: &str = "/sys/class/gpio";
const PWM_CHIP: &str = "/sys/class/pwm/pwmchip0";
const FAN_CHANNELS: [u32; 2] = [0, 1];

/// Voltage domains on the chain, three chips each.
///
/// Stock firmware configures no domain boundaries on this board, and
/// the chain runs without them.
const DOMAINS: usize = 42;
const CHIPS_PER_DOMAIN: usize = 3;

/// Baud rate of the chain UART.
///
/// The chain answers at the chips' reset rate, and the daemon keeps
/// it there.
const CHAIN_BAUD: u32 = 115_200;

/// Input voltages the board accepts at startup.
///
/// The S19j Pro's own supply gives 12--15 V. Outside this range the
/// supply is off, failing, or not one this board runs on.
const INPUT_VOLTAGE: std::ops::RangeInclusive<f32> = 11.0..=15.5;

/// The board's LM75A sensors behind the PIC, by I2C address.
///
/// The stock firmware names two of them for the side of the board
/// where air comes in and two for the side where it leaves.
const SENSORS: [Sensor; 4] = [
    Sensor {
        addr: 0x48,
        label: "pcb inlet 1",
        attribute: "pcb_inlet_1_temperature",
    },
    Sensor {
        addr: 0x49,
        label: "pcb inlet 2",
        attribute: "pcb_inlet_2_temperature",
    },
    Sensor {
        addr: 0x4a,
        label: "pcb outlet 1",
        attribute: "pcb_outlet_1_temperature",
    },
    Sensor {
        addr: 0x4b,
        label: "pcb outlet 2",
        attribute: "pcb_outlet_2_temperature",
    },
];

/// Sensor label for a pass on which too few board sensors answered.
const ALL_SENSORS: &str = "pcb sensors";

/// Board sensors that must answer while the chips are powered.
///
/// The sensors sit at different places on the board and read several
/// degrees apart, so one alone may miss the hottest part of it.
const MIN_SENSORS: usize = 2;

/// Default PCB fault temperature, also the client upper bound.
///
/// The chips run about 17 C above the PCB, so this is about 72 C at
/// the chips.
const PCB_FAULT: Temperature = Temperature::from_celsius(55.0);

/// Default PCB temperature above which the board throttles power.
const PCB_THROTTLE: Temperature = Temperature::from_celsius(52.0);

/// Lowest PCB throttle temperature a client may configure.
const PCB_THROTTLE_MIN: Temperature = Temperature::from_celsius(35.0);

/// Least margin in degrees C between the throttle and fault
/// temperatures, so throttling can settle before a fault.
const PCB_THROTTLE_HEADROOM_C: f32 = 3.0;

/// Default PCB temperature the fans hold.
const FAN_TARGET: Temperature = Temperature::from_celsius(48.0);

/// Range of PCB temperatures a client may ask the fans to hold.
const FAN_TARGET_RANGE: std::ops::RangeInclusive<Temperature> =
    Temperature::from_celsius(30.0)..=Temperature::from_celsius(50.0);

/// Least margin in degrees C between the fans' target and the
/// throttle temperature, so the fans and the throttle do not fight.
const FAN_TARGET_HEADROOM_C: f32 = 2.0;

/// Lowest fan duty while the chips are powered, in percent.
///
/// The S19j Pro's fans stall well below this.
const FAN_FLOOR_PERCENT: u8 = 30;

/// Time between monitor passes.
///
/// A pass reads four sensors through the PIC, each read a write and a
/// read with a 50 ms wait after each, so the bus is slow. The fan loop
/// is tuned for this interval.
const MONITOR_INTERVAL: Duration = Duration::from_secs(5);

/// Power ceiling change per pass for each degree C the hottest sensor
/// sits from the throttle temperature.
///
/// The PCB lags the chips by tens of seconds, so the ceiling creeps
/// rather than jumps.
const CEILING_GAIN_PER_C: f32 = 0.005;

/// Least power ceiling change before the hash thread is told.
///
/// On a 12 V rail one ramp step of the clock is about 0.01 of full
/// power, so the ceiling moves the clock a step at a time.
const CEILING_DEADBAND: f32 = 0.01;

/// Consecutive failures between repeated warnings about one fault, so a
/// dead sensor warns every 10 minutes rather than every pass.
const REPEAT_WARNING: u32 = 120;

inventory::submit! {
    VirtualBoardDescriptor {
        device_type: BOARD_TYPE,
        name: MODEL.name,
        create_fn: |boards| Box::pin(create(boards)),
    }
}

/// One of the board's temperature sensors.
#[derive(Clone, Copy, Debug)]
struct Sensor {
    addr: u8,
    label: &'static str,
    attribute: &'static str,
}

/// The fan outputs the monitor drives.
trait FanOutputs: Send + 'static {
    /// Sets every fan output to `percent` duty.
    fn set_percent(&self, percent: u8) -> Result<()>;

    /// Reads back each output's duty in percent, `None` where it is
    /// off or unreadable.
    fn output_percents(&self) -> Vec<Option<u8>>;
}

type SharedPic<B> = Arc<Mutex<Pic<B>>>;

async fn create(boards: Cursor) -> Result<BackplaneConnector> {
    let i2c = linux::I2cDevice::open(Path::new(slot2::I2C_BUS), slot2::PIC_ADDR)?;
    let mut pic = Pic::new(i2c);
    let firmware = pic.start().await.context("PIC start-up")?;
    let (volts, _) = pic.input_voltage().await.context("PIC input voltage")?;
    info!(
        firmware = format!("{firmware:#04x}"),
        volts, "Hashboard PIC running"
    );
    if !INPUT_VOLTAGE.contains(&volts) {
        bail!(
            "the board's input reads {volts:.2} V, outside {:.1}--{:.1} V; is the supply on?",
            INPUT_VOLTAGE.start(),
            INPUT_VOLTAGE.end()
        );
    }
    let pic: SharedPic<_> = Arc::new(Mutex::new(pic));

    let (board, claim) = BoardAttributes::attach(&boards, MODEL, slot2::ID);
    let attrs = S19jProAttributes::attach(board.clone(), format!("{firmware:#04x}"));

    let readings = read_sensors(&pic).await;
    for (sensor, reading) in &readings {
        if let Err(e) = reading {
            warn!(sensor = sensor.label, error = %e, "Board temperature read failed");
        }
    }
    let readings: Vec<_> = readings.into_iter().map(|(s, r)| (s, r.ok())).collect();
    let readable = readings.iter().filter(|(_, r)| r.is_some()).count();
    if readable < MIN_SENSORS {
        bail!("only {readable} of 4 board temperature sensors answer");
    }

    let fans = linux::SysfsFans::open(Path::new(PWM_CHIP), &FAN_CHANNELS)?;
    // Opening the reset GPIO drives it low, and the hash thread
    // releases it after powering the chain.
    let reset = linux::SysfsReset::open(Path::new(GPIO_ROOT), slot2::RESET_GPIO)?;

    let stream = SerialStream::new(slot2::UART, CHAIN_BAUD).context("open chain UART")?;
    let (reader, writer, _control) = stream.split();
    let reader = FramedRead::new(
        TracingReader::new(reader, "Data"),
        bm13xx::FrameCodec::new(ChipModel::BM1362),
    );
    let writer = FramedWrite::new(writer, bm13xx::FrameCodec::new(ChipModel::BM1362));

    let regulator = fixed_rail(&pic, Voltage::from_volts(volts));

    let info = BoardInfo {
        model: MODEL.name.to_string(),
        key: board.key().to_string(),
        serial_number: None,
    };

    let thread_attrs = ThreadAttributes::attach(&board.cursor().child("threads").child("0"));
    let (latch, run_signal) = FaultLatch::new(board.clone(), attrs.fault.clone());
    let (power_ceiling_tx, power_ceiling_rx) = watch::channel(1.0);
    let mut monitor = S19jProMonitor::new(
        pic,
        regulator.clone(),
        fans,
        attrs,
        latch,
        Throttle {
            running: thread_attrs.power_fraction.clone(),
            ceiling: power_ceiling_tx,
        },
    );
    // A board still hot from an earlier run stays stopped from the
    // start rather than after the passes it takes to judge.
    monitor.stop_if_hot(&readings).await;
    monitor.publish(&readings, Some(Voltage::from_volts(volts)), None);
    let cancel = CancellationToken::new();
    let monitor_task = tokio::spawn(monitor.run(cancel.clone()));

    let (thread_shutdown_tx, thread_shutdown_rx) = watch::channel(());
    let thread = BM13xxThread::new(
        board.thread_name("S19jPro"),
        thread_attrs,
        chip_config::bm1362(),
        TopologySpec::uniform_domains(DOMAINS, CHIPS_PER_DOMAIN, false),
        reader,
        writer,
        BoardPeripherals {
            reset_line: Box::new(reset.clone()),
            regulator: regulator.consumer("hash thread"),
            power_ceiling: power_ceiling_rx,
            run_signal,
        },
        thread_shutdown_rx,
    );
    let threads: Vec<Box<dyn HashThread>> = vec![Box::new(thread)];

    let hardware = S19jPro {
        chain: ChainShutdown::new(thread_shutdown_tx, Box::new(reset), regulator),
        monitor_cancel: cancel,
        monitor_task,
    };
    let shutdown: BoardShutdown =
        Box::new(move |reason| Box::pin(async move { hardware.shutdown(reason).await }));

    Ok(BackplaneConnector {
        info,
        claim,
        threads,
        shutdown: Some(shutdown),
    })
}

/// Returns a regulator for the chips' rail, fixed at `volts`.
///
/// The PIC only switches the rail, so the regulator takes any request
/// that includes `volts` and refuses the rest.
fn fixed_rail<B: ByteBus + 'static>(pic: &SharedPic<B>, volts: Voltage) -> Regulator {
    Regulator::new(
        Box::new(PicSwitch {
            pic: Arc::clone(pic),
        }),
        Constraints {
            voltage: volts..=volts,
            ramp_rate: RampRate::INSTANT,
            // The hash thread waits for the chips after enabling the
            // rail.
            turn_on_time: Duration::ZERO,
        },
    )
}

/// Reads every board sensor.
async fn read_sensors<B: ByteBus>(
    pic: &SharedPic<B>,
) -> Vec<(Sensor, Result<Temperature, PicError>)> {
    let mut readings = Vec::with_capacity(SENSORS.len());
    for sensor in SENSORS {
        let reading = pic.lock().await.lm75a(sensor.addr).await;
        readings.push((sensor, reading.map(Temperature::from_celsius)));
    }
    readings
}

/// The chips' power switch in the PIC, as a regulator driver.
struct PicSwitch<B: ByteBus> {
    pic: SharedPic<B>,
}

#[async_trait]
impl<B: ByteBus + 'static> Driver for PicSwitch<B> {
    async fn set_voltage(&mut self, voltage: Voltage) -> Result<(), DriverError> {
        // The regulator's constraints allow only the supply's voltage.
        trace!(%voltage, "Fixed rail; nothing to set");
        Ok(())
    }

    async fn enable(&mut self) -> Result<(), DriverError> {
        let mut pic = self.pic.lock().await;
        pic.set_power(true).await.context("PIC power on")?;
        // Satisfy the PIC's watchdog at once rather than at the
        // monitor's next pass.
        pic.heartbeat().await.context("PIC heartbeat")?;
        info!("Hashboard power on");
        Ok(())
    }

    async fn disable(&mut self) -> Result<(), DriverError> {
        self.pic
            .lock()
            .await
            .set_power(false)
            .await
            .context("PIC power off")?;
        info!("Hashboard power off");
        Ok(())
    }
}

/// Systree attributes owned by an S19j Pro hashboard.
///
/// Thermal limit settings omit the `target_` prefix because nothing
/// regulates temperature toward them. The fans regulate toward
/// `target_pcb_temperature`.
struct S19jProAttributes {
    board: BoardAttributes,

    /// One report per entry of [`SENSORS`], in the same order.
    pcb_temperatures: Vec<Report<Option<Temperature>>>,

    /// Board input voltage, which is also the chips' rail.
    input_voltage: Report<Option<Voltage>>,

    pcb_fault: Setting<Temperature>,
    pcb_throttle: Setting<Temperature>,
    target_pcb_temperature: Setting<Temperature>,
    fan: FanAttributes,
    fault: Fault<BoardFault>,
}

impl S19jProAttributes {
    /// Attaches the board's attributes under `board`'s cursor.
    ///
    /// Fault clears are refused while any readable sensor is at or
    /// above the fault temperature. The sensors stay readable with the
    /// chain off, so the check works after a thermal stop.
    fn attach(board: BoardAttributes, pic_firmware: String) -> Self {
        let sys = board.cursor().clone();
        sys.report("pic_firmware", pic_firmware);
        let pcb_temperatures: Vec<_> = SENSORS
            .iter()
            .map(|sensor| sys.report(sensor.attribute, None))
            .collect();
        let pcb_fault = fault_temperature(&sys, "pcb_temperature_fault", PCB_FAULT);
        let fault = sys.fault_checked("fault", &board.status, {
            let temperatures = pcb_temperatures.clone();
            let pcb_fault = pcb_fault.clone();
            move || {
                SENSORS
                    .iter()
                    .zip(&temperatures)
                    .try_for_each(|(sensor, t)| cool_enough(sensor.label, t.get(), pcb_fault.get()))
            }
        });
        Self {
            input_voltage: sys.report("input_voltage", None),
            pcb_throttle: sys.setting_checked(
                "pcb_temperature_throttle",
                PCB_THROTTLE,
                in_range(
                    PCB_THROTTLE_MIN
                        ..=Temperature::from_celsius(
                            PCB_FAULT.as_degrees_c() - PCB_THROTTLE_HEADROOM_C,
                        ),
                ),
            ),
            target_pcb_temperature: sys.setting_checked(
                "target_pcb_temperature",
                FAN_TARGET,
                in_range(FAN_TARGET_RANGE),
            ),
            fan: FanAttributes::attach(&sys.child("fans").child("0")),
            pcb_temperatures,
            pcb_fault,
            fault,
            board,
        }
    }

    /// Acquires a write guard on the systree.
    fn write(&self) -> WriteGuard<'_> {
        self.board.write()
    }

    /// Returns the throttle temperature in effect.
    ///
    /// Clamps the setting to [`PCB_THROTTLE_HEADROOM_C`] under the
    /// fault temperature, so the board throttles before it stops even
    /// when a client lowers the fault temperature alone.
    fn throttle_in_effect(&self) -> Temperature {
        below(
            self.pcb_throttle.get(),
            self.pcb_fault.get(),
            PCB_THROTTLE_HEADROOM_C,
        )
    }

    /// Returns the PCB temperature the fans hold.
    ///
    /// Clamps the setting to [`FAN_TARGET_HEADROOM_C`] under the
    /// throttle temperature in effect, so the fans cool the board
    /// before the throttle takes power away.
    fn fan_target_in_effect(&self) -> Temperature {
        below(
            self.target_pcb_temperature.get(),
            self.throttle_in_effect(),
            FAN_TARGET_HEADROOM_C,
        )
    }
}

/// Returns `setting`, or `margin_c` under `limit` where that is lower.
fn below(setting: Temperature, limit: Temperature, margin_c: f32) -> Temperature {
    let highest = Temperature::from_celsius(limit.as_degrees_c() - margin_c);
    if setting < highest { setting } else { highest }
}

/// Background task that reads the sensors, keeps the PIC's watchdog
/// fed, drives the fans, and enforces thermal limits.
struct S19jProMonitor<B: ByteBus + 'static, F: FanOutputs> {
    pic: SharedPic<B>,
    regulator: Regulator,
    fans: F,
    attrs: S19jProAttributes,
    latch: FaultLatch,
    bad_passes: BadPasses,
    fan_loop: FanLoop,

    /// Duty the monitor last wrote to the fans, or `None` after a
    /// failed write.
    written: Option<u8>,

    /// Passes on which something other than the monitor had changed
    /// the fans.
    overrides: u32,

    /// Consecutive failed reads of each entry of [`SENSORS`].
    sensor_failures: [u32; SENSORS.len()],

    /// Consecutive failed heartbeats.
    heartbeat_failures: u32,

    /// Current thermal power ceiling in `0.0..=1.0`.
    ceiling: f32,
    throttle: Throttle,
    last_log: Instant,
}

/// What the monitor needs to throttle the hash thread.
struct Throttle {
    /// Share of full power the thread runs at.
    running: Report<f32>,

    /// Ceiling sent to the thread.
    ceiling: watch::Sender<f32>,
}

impl<B: ByteBus + 'static, F: FanOutputs> S19jProMonitor<B, F> {
    fn new(
        pic: SharedPic<B>,
        regulator: Regulator,
        fans: F,
        attrs: S19jProAttributes,
        latch: FaultLatch,
        throttle: Throttle,
    ) -> Self {
        Self {
            pic,
            regulator,
            fans,
            attrs,
            latch,
            bad_passes: BadPasses::default(),
            fan_loop: FanLoop::new(),
            written: None,
            overrides: 0,
            sensor_failures: [0; SENSORS.len()],
            heartbeat_failures: 0,
            ceiling: 1.0,
            throttle,
            last_log: Instant::now(),
        }
    }

    async fn run(mut self, cancel: CancellationToken) {
        let mut ticker = time::interval(MONITOR_INTERVAL);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                _ = cancel.cancelled() => break,
                _ = ticker.tick() => self.pass().await,
                _ = self.latch.cleared() => {
                    self.bad_passes.reset();
                    // Carry on from full speed rather than dropping
                    // the fans at once.
                    self.fan_loop.hold(100);
                }
            }
        }
    }

    /// Runs one monitor pass.
    ///
    /// Monitoring continues while faulted, so the readings stay current
    /// with the chain off.
    async fn pass(&mut self) {
        // Sample before the reads so a rail enabled mid-pass does not
        // count a missing reading against an unpowered board.
        let powered = self.regulator.is_enabled();
        // While faulted the chips should be off. Starving the PIC's
        // watchdog makes sure, should switching them off have failed.
        if powered && !self.latch.is_faulted() {
            self.heartbeat().await;
        }

        let readings = self.read_sensors().await;
        let input_voltage = match self.pic.lock().await.input_voltage().await {
            Ok((volts, _)) => Some(Voltage::from_volts(volts)),
            Err(e) => {
                warn!(error = %e, "Board input voltage read failed");
                None
            }
        };
        let hottest = hottest(&readings).map(|(_, t)| t);

        let duty = self.drive_fans(hottest, powered);
        self.publish(&readings, input_voltage, duty);
        self.cap_power(hottest);

        const LOG_INTERVAL: Duration = Duration::from_secs(30);
        if self.last_log.elapsed() >= LOG_INTERVAL {
            self.last_log = Instant::now();
            let degrees = |i: usize| readings[i].1.map(Temperature::as_degrees_c);
            info!(
                board = %self.attrs.board.key(),
                inlet_1_c = ?degrees(0),
                inlet_2_c = ?degrees(1),
                outlet_1_c = ?degrees(2),
                outlet_2_c = ?degrees(3),
                fan_percent = ?duty,
                vin_v = ?input_voltage.map(|v| v.volts()),
                ceiling = self.ceiling,
                "Board status"
            );
        }

        if !self.latch.is_faulted()
            && let Some(stop) = judge_pass(
                &mut self.bad_passes,
                powered,
                &readings,
                self.attrs.pcb_fault.get(),
            )
        {
            self.stop(stop).await;
        }
    }

    /// Feeds the PIC's watchdog, warning on the first failure and
    /// then every [`REPEAT_WARNING`] in a row.
    async fn heartbeat(&mut self) {
        match self.pic.lock().await.heartbeat().await {
            Ok(()) => self.heartbeat_failures = 0,
            Err(e) => {
                self.heartbeat_failures += 1;
                if (self.heartbeat_failures - 1).is_multiple_of(REPEAT_WARNING) {
                    warn!(
                        error = %e,
                        times = self.heartbeat_failures,
                        "PIC heartbeat failed; the PIC switches the chips off if heartbeats stop"
                    );
                }
            }
        }
    }

    /// Reads every board sensor, `None` for each one that fails.
    ///
    /// Warns on a sensor's first failure and then every
    /// [`REPEAT_WARNING`] in a row, and says when it answers again.
    async fn read_sensors(&mut self) -> Vec<(Sensor, Option<Temperature>)> {
        let readings = read_sensors(&self.pic).await;
        readings
            .into_iter()
            .zip(&mut self.sensor_failures)
            .map(|((sensor, reading), failures)| match reading {
                Ok(t) => {
                    if *failures > 0 {
                        info!(
                            sensor = sensor.label,
                            failures = *failures,
                            "Board sensor answers again"
                        );
                    }
                    *failures = 0;
                    (sensor, Some(t))
                }
                Err(e) => {
                    *failures += 1;
                    if (*failures - 1).is_multiple_of(REPEAT_WARNING) {
                        warn!(
                            sensor = sensor.label,
                            error = %e,
                            times = *failures,
                            "Board temperature read failed"
                        );
                    }
                    (sensor, None)
                }
            })
            .collect()
    }

    /// Raises the fault at once when a readable sensor is at or above
    /// the fault temperature.
    async fn stop_if_hot(&mut self, readings: &[(Sensor, Option<Temperature>)]) {
        let fault = self.attrs.pcb_fault.get();
        if let Some((sensor, t)) = hottest(readings)
            && t >= fault
        {
            self.stop(ThermalStop::over(sensor.label, t, fault)).await;
        }
    }

    /// Stops the chain, switches the chips' power off, and runs the
    /// fans at full.
    ///
    /// The latch tells the hash thread to stop the chain, which also
    /// switches the power off. The monitor switches it off as well
    /// rather than wait for the thread.
    async fn stop(&mut self, stop: ThermalStop) {
        self.latch.stop(stop);
        self.write_fans(100);
        if let Err(e) = self.regulator.force_disable().await {
            error!(
                error = %e,
                "Failed to switch the chips off; the PIC does once its heartbeats stop"
            );
        }
    }

    /// Chooses the fan duty for this pass, writes it, and returns the
    /// duty read back from the outputs.
    ///
    /// A client's duty stands, but never below [`FAN_FLOOR_PERCENT`]
    /// while the chips are powered.
    fn drive_fans(&mut self, hottest: Option<Temperature>, powered: bool) -> Option<u8> {
        let want = if self.latch.is_faulted() {
            self.fan_loop.hold(100);
            100
        } else if let Some(asked) = self.attrs.fan.target_duty.get() {
            let mut percent = asked.percent().round().clamp(0.0, 100.0) as u8;
            if powered {
                percent = percent.max(FAN_FLOOR_PERCENT);
            }
            self.fan_loop.hold(percent);
            percent
        } else {
            self.fan_loop
                .update(hottest, self.attrs.fan_target_in_effect())
        };

        // Check the outputs on every pass, not only when the duty
        // changes: another program (the stock miner on its way out,
        // for one) can set them after the monitor has settled.
        let outputs = self.fans.output_percents();
        let check = check_fans(want, self.written, &outputs);
        if check.overridden {
            self.overrides += 1;
            if (self.overrides - 1).is_multiple_of(REPEAT_WARNING) {
                warn!(
                    wanted = ?self.written,
                    found = ?outputs,
                    times = self.overrides,
                    "Fan duty was changed outside Mujina; setting it back"
                );
            }
        }
        if check.write {
            self.write_fans(want);
        }
        self.fans.output_percents().into_iter().flatten().max()
    }

    fn write_fans(&mut self, percent: u8) {
        match self.fans.set_percent(percent) {
            Ok(()) => self.written = Some(percent),
            Err(e) => {
                warn!(percent, error = %e, "Failed to set the fan duty");
                self.written = None;
            }
        }
    }

    /// Publishes one pass's readings under one write guard.
    ///
    /// Failed reads publish `None` instead of leaving stale values.
    fn publish(
        &self,
        readings: &[(Sensor, Option<Temperature>)],
        input_voltage: Option<Voltage>,
        fan_duty: Option<u8>,
    ) {
        let attrs = &self.attrs;
        let mut published = attrs.write();
        for (report, (_, reading)) in attrs.pcb_temperatures.iter().zip(readings) {
            published.set(report, *reading);
        }
        published.set(&attrs.input_voltage, input_voltage);
        published.set(
            &attrs.fan.duty,
            fan_duty.map(|p| Ratio::from_percent(f32::from(p))),
        );
    }

    /// Steps the thermal power ceiling and tells the hash thread when
    /// it has moved by [`CEILING_DEADBAND`] or reached an end.
    ///
    /// A ceiling above the share the thread runs at caps nothing, so a
    /// board that runs hot starts the ceiling from that share. Moves
    /// that stay above it are not sent, except the last one to 1.0.
    /// Leaves the ceiling where it is without a reading, since missing
    /// readings stop the chain on their own.
    fn cap_power(&mut self, hottest: Option<Temperature>) {
        let running = self.throttle.running.get();
        if let Some(t) = hottest {
            let throttle = self.attrs.throttle_in_effect();
            let from = if t > throttle {
                self.ceiling.min(running)
            } else {
                self.ceiling
            };
            self.ceiling = next_ceiling(from, t, throttle);
        }
        let ceiling = self.ceiling;
        let last = *self.throttle.ceiling.borrow();
        // A step of exactly the deadband counts, whatever the rounding.
        let moved = (ceiling - last).abs() >= CEILING_DEADBAND - 1e-6
            || (ceiling == 0.0 && last != 0.0)
            || (ceiling == 1.0 && last != 1.0);
        let caps = |c: f32| c < running;
        if moved && (caps(ceiling) || caps(last) || ceiling == 1.0) {
            if caps(ceiling) {
                warn!(
                    hottest_c = ?hottest.map(Temperature::as_degrees_c),
                    ceiling,
                    running,
                    "Board over its throttle temperature; capping the thread's power"
                );
            } else {
                info!(ceiling, "Board cap lifted");
            }
            // The hash thread may have exited.
            let _ = self.throttle.ceiling.send(ceiling);
        }
    }
}

/// Returns the hottest readable sensor.
fn hottest(readings: &[(Sensor, Option<Temperature>)]) -> Option<(Sensor, Temperature)> {
    readings
        .iter()
        .filter_map(|(sensor, t)| t.map(|t| (*sensor, t)))
        .max_by(|a, b| a.1.as_degrees_c().total_cmp(&b.1.as_degrees_c()))
}

/// Evaluates one monitor pass for a thermal stop.
///
/// Over-temperature counts with the chain on or off. A pass on which
/// fewer than [`MIN_SENSORS`] sensors answer counts only while the
/// chain is powered, since unpowered chips make no heat. Either needs
/// [`BadPasses`] consecutive passes, which rides out a single bad read
/// on the slow PIC bus.
fn judge_pass(
    bad_passes: &mut BadPasses,
    powered: bool,
    readings: &[(Sensor, Option<Temperature>)],
    pcb_fault: Temperature,
) -> Option<ThermalStop> {
    let hot = hottest(readings)
        .filter(|(_, t)| *t >= pcb_fault)
        .map(|(sensor, t)| ThermalStop::over(sensor.label, t, pcb_fault));
    let readable = readings.iter().filter(|(_, t)| t.is_some()).count();
    let blind =
        (powered && readable < MIN_SENSORS).then(|| ThermalStop::unknown(ALL_SENSORS, pcb_fault));
    bad_passes.count(hot.or(blind))
}

/// Computes the next power ceiling in `0.0..=1.0` after one pass.
fn next_ceiling(current: f32, hottest: Temperature, throttle: Temperature) -> f32 {
    let over = hottest.as_degrees_c() - throttle.as_degrees_c();
    (current - CEILING_GAIN_PER_C * over).clamp(0.0, 1.0)
}

/// Fan duty that holds the hottest board sensor at a target.
///
/// A PI loop with a rate limit. The board sensors answer the fans with
/// a lag, and a loop that jumps on every overshoot makes the fans hunt
/// up and down. This one moves at most [`Self::MAX_STEP`] per pass and
/// only jumps when the board is well over target.
#[derive(Debug)]
struct FanLoop {
    /// Duty in percent, kept fractional between passes.
    duty: f32,
    /// Integral term, in percent.
    integral: f32,
}

impl FanLoop {
    /// Duty before the first reading.
    const START_PERCENT: u8 = 60;
    /// Proportional gain, percent per degree over target.
    const KP: f32 = 2.0;
    /// Integral gain, percent per degree over target per pass.
    const KI: f32 = 0.1;
    /// Largest change per pass in normal operation, in percent.
    const MAX_STEP: f32 = 2.0;
    /// Degrees over target at which the fans speed up quickly.
    const HOT_C: f32 = 6.0;
    /// Increase per pass when that hot, in percent.
    const HOT_STEP: f32 = 10.0;

    fn new() -> Self {
        let start = f32::from(Self::START_PERCENT);
        Self {
            duty: start,
            integral: start,
        }
    }

    /// Returns the duty for the next pass, given the hottest reading
    /// and the temperature to hold. No reading means full speed.
    fn update(&mut self, hottest: Option<Temperature>, target: Temperature) -> u8 {
        let min = f32::from(FAN_FLOOR_PERCENT);
        let next = match hottest {
            None => 100.0,
            Some(t) => {
                let err = t.as_degrees_c() - target.as_degrees_c();
                if err > Self::HOT_C {
                    self.duty + Self::HOT_STEP
                } else {
                    self.integral = (self.integral + Self::KI * err).clamp(min, 100.0);
                    let want = (self.integral + Self::KP * err).clamp(min, 100.0);
                    want.clamp(self.duty - Self::MAX_STEP, self.duty + Self::MAX_STEP)
                }
            }
        };
        self.duty = next.clamp(min, 100.0);
        // After a jump, carry on from the new duty rather than winding
        // back.
        if self.duty > self.integral + Self::KP * Self::HOT_C {
            self.integral = self.duty;
        }
        self.percent()
    }

    /// Carries on from `percent`, a duty the loop did not choose.
    ///
    /// Taking over from a client's duty or a thermal stop then starts
    /// where the fans are rather than where the loop last was.
    fn hold(&mut self, percent: u8) {
        let percent = f32::from(percent);
        self.duty = percent;
        self.integral = percent;
    }

    fn percent(&self) -> u8 {
        self.duty.round() as u8
    }
}

/// What the monitor should do about the fan outputs this pass.
#[derive(Debug, PartialEq)]
struct FanCheck {
    /// Write the wanted duty to the fans.
    write: bool,

    /// The outputs no longer match what the monitor last wrote, so
    /// something else changed them.
    overridden: bool,
}

/// Compares the fan outputs read back from the hardware (`outputs`,
/// one per channel) with what the monitor last wrote and with what it
/// wants now.
///
/// Within 1% counts as a match, since the duty is rounded when read
/// back.
fn check_fans(want: u8, written: Option<u8>, outputs: &[Option<u8>]) -> FanCheck {
    let all_at = |p: u8| {
        !outputs.is_empty()
            && outputs
                .iter()
                .all(|o| o.is_some_and(|a| a.abs_diff(p) <= 1))
    };
    FanCheck {
        write: written != Some(want) || !all_at(want),
        overridden: written.is_some_and(|w| !all_at(w)),
    }
}

/// Hardware handles and tasks owned by an S19j Pro board.
///
/// Moved into the shutdown callback returned by the board factory.
struct S19jPro {
    chain: ChainShutdown,
    monitor_cancel: CancellationToken,
    monitor_task: JoinHandle<()>,
}

impl S19jPro {
    /// Stops the monitor, then the chain, and switches the chips' power
    /// off.
    ///
    /// The fans keep their last duty. The PIC also switches the power
    /// off by itself once its heartbeats stop.
    async fn shutdown(self, reason: ShutdownReason) {
        self.monitor_cancel.cancel();
        let _ = self.monitor_task.await;
        self.chain.run(reason).await;
    }
}
