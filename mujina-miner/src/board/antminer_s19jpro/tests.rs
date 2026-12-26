use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use super::pic::{Pic, tests::SimPic};
use super::{
    FanOutputs, MODEL, PCB_FAULT, S19jProAttributes, S19jProMonitor, SENSORS, Sensor, fixed_rail,
    judge_pass,
};
use crate::asic::bm13xx::{chip_config, peripherals::RunSignal};
use crate::board::fault::{BadPasses, BoardFault, FaultLatch};
use crate::board::testing::BoardInTree;
use crate::regulator::{Error as RegulatorError, Regulator};
use crate::types::{Frequency, Temperature, Voltage};

fn celsius(degrees: f32) -> Temperature {
    Temperature::from_celsius(degrees)
}

/// Readings with every sensor at `degrees`, or silent for `None`.
fn readings(degrees: Option<f32>) -> Vec<(Sensor, Option<Temperature>)> {
    SENSORS
        .iter()
        .map(|sensor| (*sensor, degrees.map(celsius)))
        .collect()
}

/// Fan outputs in memory that record each write.
#[derive(Clone, Default)]
struct FakeFans {
    outputs: Arc<StdMutex<Vec<Option<u8>>>>,
    writes: Arc<StdMutex<Vec<u8>>>,
}

impl FakeFans {
    fn new() -> Self {
        let fans = Self::default();
        *fans.outputs.lock().unwrap() = vec![None, None];
        fans
    }

    fn last_write(&self) -> Option<u8> {
        self.writes.lock().unwrap().last().copied()
    }
}

impl FanOutputs for FakeFans {
    fn set_percent(&self, percent: u8) -> Result<()> {
        self.writes.lock().unwrap().push(percent);
        *self.outputs.lock().unwrap() = vec![Some(percent); 2];
        Ok(())
    }

    fn output_percents(&self) -> Vec<Option<u8>> {
        self.outputs.lock().unwrap().clone()
    }
}

/// A board's monitor on a simulated PIC, with handles to watch it.
struct Monitored {
    tree: BoardInTree,
    sim: SimPic,
    fans: FakeFans,
    regulator: Regulator,
    monitor: S19jProMonitor<SimPic, FakeFans>,
    run_signal: watch::Receiver<RunSignal>,
}

impl Monitored {
    fn new() -> Self {
        let tree = BoardInTree::attach(MODEL);
        let sim = SimPic::default();
        let pic = Arc::new(Mutex::new(Pic::new(sim.clone())));
        let regulator = fixed_rail(&pic, Voltage::from_volts(12.06));
        let fans = FakeFans::new();
        let attrs = S19jProAttributes::attach(tree.board.clone(), "0x89".to_string());
        let (latch, run_signal) = FaultLatch::new(tree.board.clone(), attrs.fault.clone());
        let monitor = S19jProMonitor::new(pic, regulator.clone(), fans.clone(), attrs, latch);
        Self {
            tree,
            sim,
            fans,
            regulator,
            monitor,
            run_signal,
        }
    }

    fn powered(&self) -> bool {
        *self.sim.powered.lock().unwrap()
    }

    async fn passes(&mut self, count: usize) {
        for _ in 0..count {
            self.monitor.pass().await;
        }
    }

    /// Powers the chain as the hash thread does and returns the
    /// thread's consumer.
    async fn power_on(&self) -> crate::regulator::Consumer {
        let mut thread = self.regulator.consumer("hash thread");
        thread.enable().await.unwrap();
        thread
    }

    fn heartbeats(&self) -> u32 {
        *self.sim.heartbeats.lock().unwrap()
    }
}

/// Board model: the sensors lag the heat by two stages and the
/// reading arrives late, which made an earlier loop hunt between
/// about 30% and 100%. Checks the duty settles instead of swinging.
#[test]
fn a_hot_board_stops_after_three_passes_in_a_row() {
    let mut bad = BadPasses::default();
    let hot = readings(Some(55.0));
    assert_eq!(judge_pass(&mut bad, true, &hot, PCB_FAULT), None);
    assert_eq!(judge_pass(&mut bad, true, &hot, PCB_FAULT), None);
    let stop = judge_pass(&mut bad, true, &hot, PCB_FAULT).expect("a stop");
    assert_eq!(stop.reason, BoardFault::OverTemperature);
    assert_eq!(stop.reading, Some(celsius(55.0)));
}

#[test]
fn one_good_pass_between_bad_ones_starts_the_count_again() {
    let mut bad = BadPasses::default();
    let hot = readings(Some(56.0));
    let fine = readings(Some(45.0));
    for _ in 0..5 {
        assert_eq!(judge_pass(&mut bad, true, &hot, PCB_FAULT), None);
        assert_eq!(judge_pass(&mut bad, true, &hot, PCB_FAULT), None);
        assert_eq!(judge_pass(&mut bad, true, &fine, PCB_FAULT), None);
    }
}

#[test]
fn the_hottest_sensor_is_the_one_judged() {
    let mut bad = BadPasses::default();
    let mut mixed = readings(Some(40.0));
    mixed[2].1 = Some(celsius(57.5));
    mixed[1].1 = None;
    let stop = (0..3)
        .find_map(|_| judge_pass(&mut bad, true, &mixed, PCB_FAULT))
        .expect("a stop");
    assert_eq!(stop.sensor, "pcb outlet 1");
}

#[test]
fn no_readings_stop_a_powered_board_but_not_an_idle_one() {
    let blind = readings(None);
    let mut bad = BadPasses::default();
    for _ in 0..10 {
        assert_eq!(judge_pass(&mut bad, false, &blind, PCB_FAULT), None);
    }
    let stop = (0..3)
        .find_map(|_| judge_pass(&mut bad, true, &blind, PCB_FAULT))
        .expect("a stop");
    assert_eq!(stop.reason, BoardFault::TemperatureUnknown);
}

#[test]
fn two_sensors_answering_are_enough() {
    let mut bad = BadPasses::default();
    let mut two = readings(None);
    two[1].1 = Some(celsius(44.0));
    two[3].1 = Some(celsius(45.0));
    for _ in 0..10 {
        assert_eq!(judge_pass(&mut bad, true, &two, PCB_FAULT), None);
    }
}

#[test]
fn one_sensor_alone_stops_a_powered_board() {
    let mut bad = BadPasses::default();
    let mut one = readings(None);
    one[0].1 = Some(celsius(41.0));
    let stop = (0..3)
        .find_map(|_| judge_pass(&mut bad, true, &one, PCB_FAULT))
        .expect("a stop");
    assert_eq!(stop.reason, BoardFault::TemperatureUnknown);
}

/// Returns a test board's attributes and a check of whether a setting
/// takes a temperature.
fn settings() -> (BoardInTree, S19jProAttributes) {
    let tree = BoardInTree::attach(MODEL);
    let attrs = S19jProAttributes::attach(tree.board.clone(), "0x89".to_string());
    (tree, attrs)
}

fn takes(tree: &BoardInTree, name: &str, degrees: f32) -> bool {
    tree.store(&[(name, json!(degrees))]).is_ok()
}

#[test]
fn the_fault_temperature_can_only_go_down() {
    let (tree, _attrs) = settings();
    assert!(takes(&tree, "pcb_temperature_fault_c", 50.0));
    assert!(!takes(&tree, "pcb_temperature_fault_c", 56.0));
}

#[tokio::test(start_paused = true)]
async fn the_rail_gives_the_supply_voltage_and_refuses_more() {
    let sim = SimPic::default();
    let pic = Arc::new(Mutex::new(Pic::new(sim.clone())));
    let regulator = fixed_rail(&pic, Voltage::from_volts(12.06));
    let mut thread = regulator.consumer("hash thread");

    let given = thread
        .set_voltage(Voltage::from_volts(10.8)..=Voltage::from_volts(13.44))
        .await
        .unwrap();
    assert_eq!(given, Voltage::from_volts(12.06));
    assert!(matches!(
        thread
            .set_voltage(Voltage::from_volts(12.3)..=Voltage::from_volts(13.44))
            .await,
        Err(RegulatorError::Refused { .. })
    ));

    thread.enable().await.unwrap();
    assert!(*sim.powered.lock().unwrap());
    thread.disable().await.unwrap();
    assert!(!*sim.powered.lock().unwrap());
}

/// The clocks a client picks with `target_power_fraction` on a 12.06 V
/// supply, as the hash thread computes them.
#[test]
fn power_fractions_pick_these_clocks_on_a_twelve_volt_supply() {
    let chip = chip_config::bm1362();
    let floor = Some(Voltage::from_uv(Voltage::from_volts(12.06).uv() / 42));
    let clock = |fraction: f32| {
        chip.frequency_for_power_fraction(fraction, floor)
            .map(|f| f.mhz())
    };
    assert_eq!(clock(0.307), Some(200.0));
    assert_eq!(clock(0.345), Some(225.0));
    assert_eq!(clock(0.383), Some(250.0));
    assert_eq!(clock(0.422), Some(275.0));
    // At full power the thread asks for more voltage than the supply
    // gives and stops short where the curve meets 12.06 V.
    assert_eq!(clock(1.0), Some(525.0));
    let need = |mhz: f32| {
        chip.core_voltage
            .unwrap()
            .voltage_at(Frequency::from_mhz(mhz))
            .volts()
            * 42.0
    };
    assert!(need(281.25) <= 12.06 && need(287.5) > 12.06);
}

#[tokio::test(start_paused = true)]
async fn the_watchdog_is_fed_only_while_the_chain_is_powered() {
    let mut m = Monitored::new();
    m.passes(3).await;
    assert_eq!(m.heartbeats(), 0);

    let _thread = m.power_on().await;
    let after_power_on = m.heartbeats();
    m.passes(3).await;
    assert_eq!(m.heartbeats(), after_power_on + 3);
}

#[tokio::test(start_paused = true)]
async fn the_monitor_publishes_its_readings() {
    let mut m = Monitored::new();
    m.sim.set_sensor(0x4b, Some(47.5));
    m.sim.set_sensor(0x49, None);
    m.passes(1).await;

    assert_eq!(m.tree.read("pcb_inlet_1_temperature_c"), json!(41.375));
    assert_eq!(m.tree.read("pcb_inlet_2_temperature_c"), json!(null));
    assert_eq!(m.tree.read("pcb_outlet_2_temperature_c"), json!(47.5));
    let volts = m.tree.read("input_voltage_v").as_f64().unwrap();
    assert!((volts - 12.06).abs() < 0.01, "{volts}");
    assert_eq!(m.tree.read("pic_firmware"), json!("0x89"));
    assert_eq!(m.tree.read("fans/0/duty_percent"), json!(100.0));
}

#[tokio::test(start_paused = true)]
async fn a_hot_board_stops_the_chain_and_runs_the_fans_at_full() {
    let mut m = Monitored::new();
    let _thread = m.power_on().await;
    m.sim.set_all_sensors(Some(56.0));
    m.passes(2).await;
    assert_eq!(*m.run_signal.borrow(), RunSignal::Run);

    m.passes(1).await;
    assert_eq!(*m.run_signal.borrow(), RunSignal::Stop);
    assert_eq!(m.tree.read("fault"), json!("over_temperature"));
    assert_eq!(m.tree.read("status"), json!("faulted"));
    assert_eq!(m.fans.last_write(), Some(100));

    // A client's duty does not slow the fans while faulted.
    m.tree
        .store(&[("fans/0/target_duty_percent", json!(40))])
        .unwrap();
    m.passes(2).await;
    assert_eq!(m.fans.last_write(), Some(100));
}

#[tokio::test(start_paused = true)]
async fn a_fault_clears_only_once_the_board_cools() {
    let mut m = Monitored::new();
    m.sim.set_all_sensors(Some(57.0));
    m.passes(3).await;
    assert_eq!(m.tree.read("fault"), json!("over_temperature"));

    let refused = m.tree.clear().expect_err("too hot to clear");
    assert!(refused.contains("pcb inlet 1"), "{refused}");

    m.sim.set_all_sensors(Some(44.0));
    m.passes(1).await;
    m.tree.clear().unwrap();
    assert_eq!(m.tree.read("status"), json!("present"));
}

#[tokio::test(start_paused = true)]
async fn a_board_hot_at_startup_stays_stopped_from_the_start() {
    let mut m = Monitored::new();
    let mut hot = readings(Some(40.0));
    hot[0].1 = Some(celsius(58.0));
    m.monitor.stop_if_hot(&hot).await;
    assert_eq!(*m.run_signal.borrow(), RunSignal::Stop);
    assert_eq!(m.tree.read("fault"), json!("over_temperature"));

    let mut m = Monitored::new();
    m.monitor.stop_if_hot(&readings(Some(45.0))).await;
    assert_eq!(*m.run_signal.borrow(), RunSignal::Run);
}

#[tokio::test(start_paused = true)]
async fn silent_sensors_stop_a_powered_chain() {
    let mut m = Monitored::new();
    m.sim.set_all_sensors(None);
    m.passes(5).await;
    assert_eq!(
        *m.run_signal.borrow(),
        RunSignal::Run,
        "nothing powered yet"
    );

    let _thread = m.power_on().await;
    m.passes(3).await;
    assert_eq!(*m.run_signal.borrow(), RunSignal::Stop);
    assert_eq!(m.tree.read("fault"), json!("temperature_unknown"));
    assert_eq!(m.fans.last_write(), Some(100));
}

#[tokio::test(start_paused = true)]
async fn a_client_duty_drives_the_fans_and_null_hands_them_back() {
    let mut m = Monitored::new();
    m.tree
        .store(&[("fans/0/target_duty_percent", json!(45))])
        .unwrap();
    m.passes(1).await;
    assert_eq!(m.fans.last_write(), Some(45));
    assert_eq!(m.tree.read("fans/0/duty_percent"), json!(45.0));

    m.tree
        .store(&[("fans/0/target_duty_percent", json!(null))])
        .unwrap();
    m.passes(1).await;
    assert_eq!(m.fans.last_write(), Some(100));
}

#[tokio::test(start_paused = true)]
async fn a_stop_switches_the_chips_off_and_starves_the_watchdog() {
    let mut m = Monitored::new();
    let _thread = m.power_on().await;
    m.sim.set_all_sensors(Some(56.0));
    m.passes(3).await;
    assert!(!m.powered(), "the monitor switched the power off itself");
    let beats = m.heartbeats();
    m.passes(5).await;
    assert_eq!(m.heartbeats(), beats);
}

#[tokio::test(start_paused = true)]
async fn the_fans_keep_their_floor_while_the_chips_run() {
    let mut m = Monitored::new();
    m.tree
        .store(&[("fans/0/target_duty_percent", json!(0))])
        .unwrap();
    m.passes(1).await;
    assert_eq!(m.fans.last_write(), Some(0), "nothing powered");

    let _thread = m.power_on().await;
    m.passes(1).await;
    assert_eq!(m.fans.last_write(), Some(30));
}

#[tokio::test(start_paused = true)]
async fn a_cleared_fault_lets_the_chain_run_again() {
    let m = Monitored::new();
    let Monitored {
        tree,
        sim,
        monitor,
        run_signal,
        fans,
        ..
    } = m;
    let cancel = CancellationToken::new();
    let task = tokio::spawn(monitor.run(cancel.clone()));

    sim.set_all_sensors(Some(57.0));
    tokio::time::sleep(Duration::from_secs(16)).await;
    assert_eq!(*run_signal.borrow(), RunSignal::Stop);
    assert_eq!(fans.last_write(), Some(100));

    sim.set_all_sensors(Some(43.0));
    tokio::time::sleep(Duration::from_secs(6)).await;
    tree.clear().unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(*run_signal.borrow(), RunSignal::Run);

    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(fans.last_write(), Some(100));

    cancel.cancel();
    task.await.unwrap();
}
