use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use anyhow::Result;
use serde_json::json;
use tokio::sync::{Mutex, watch};
use tokio_util::sync::CancellationToken;

use super::pic::{Pic, tests::SimPic};
use super::{
    FAN_TARGET, FAN_TARGET_RANGE, FanCheck, FanLoop, FanOutputs, MODEL, PCB_FAULT, PCB_THROTTLE,
    PCB_THROTTLE_MIN, S19jProAttributes, S19jProMonitor, SENSORS, Sensor, Throttle, below,
    check_fans, fixed_rail, judge_pass, next_ceiling,
};
use crate::asic::bm13xx::{chip_config, peripherals::RunSignal};
use crate::asic::hash_thread::ThreadAttributes;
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

    /// Sets both outputs as another program would.
    fn set_behind_our_back(&self, percent: u8) {
        *self.outputs.lock().unwrap() = vec![Some(percent); 2];
    }

    fn last_write(&self) -> Option<u8> {
        self.writes.lock().unwrap().last().copied()
    }

    fn write_count(&self) -> usize {
        self.writes.lock().unwrap().len()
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
    ceiling: watch::Receiver<f32>,
    thread: ThreadAttributes,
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
        let (ceiling_tx, ceiling) = watch::channel(1.0);
        let thread = ThreadAttributes::attach(&tree.board.cursor().child("threads").child("0"));
        let monitor = S19jProMonitor::new(
            pic,
            regulator.clone(),
            fans.clone(),
            attrs,
            latch,
            Throttle {
                running: thread.power_fraction.clone(),
                ceiling: ceiling_tx,
            },
        );
        Self {
            tree,
            sim,
            fans,
            regulator,
            monitor,
            run_signal,
            ceiling,
            thread,
        }
    }

    /// Reports the share of full power the thread runs at, as the
    /// thread does.
    fn thread_runs_at(&self, fraction: f32) {
        let mut guard = self.thread.write();
        guard.set(&self.thread.power_fraction, fraction);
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

#[test]
fn fans_start_at_sixty_and_slow_down_gently() {
    let mut f = FanLoop::new();
    assert_eq!(f.percent(), 60);
    let first = f.update(Some(celsius(41.0)), FAN_TARGET);
    assert_eq!(first, 58, "at most 2% a pass");
    let mut last = first;
    for _ in 0..200 {
        let p = f.update(Some(celsius(41.0)), FAN_TARGET);
        assert!(p <= last && last - p <= 2);
        last = p;
    }
    assert_eq!(last, 30);
}

#[test]
fn fans_hold_at_target() {
    let mut f = FanLoop::new();
    for _ in 0..50 {
        assert_eq!(f.update(Some(FAN_TARGET), FAN_TARGET), 60);
    }
}

#[test]
fn fans_rise_gently_when_a_little_warm() {
    let mut f = FanLoop::new();
    assert_eq!(f.update(Some(celsius(50.0)), FAN_TARGET), 62);
    assert_eq!(f.update(Some(celsius(50.0)), FAN_TARGET), 64);
}

#[test]
fn fans_jump_when_well_over_target() {
    let mut f = FanLoop::new();
    assert_eq!(f.update(Some(celsius(55.0)), FAN_TARGET), 70);
    assert_eq!(f.update(Some(celsius(55.0)), FAN_TARGET), 80);
}

#[test]
fn fans_stay_within_limits() {
    let mut f = FanLoop::new();
    for _ in 0..500 {
        f.update(Some(celsius(20.0)), FAN_TARGET);
    }
    assert_eq!(f.percent(), 30);
    for _ in 0..50 {
        f.update(Some(celsius(80.0)), FAN_TARGET);
    }
    assert_eq!(f.percent(), 100);
}

#[test]
fn fans_go_full_speed_without_readings() {
    let mut f = FanLoop::new();
    assert_eq!(f.update(None, FAN_TARGET), 100);
}

#[test]
fn fans_carry_on_from_a_duty_the_loop_did_not_choose() {
    let mut f = FanLoop::new();
    f.hold(100);
    // Cool board: the loop winds down from 100, not from 60.
    assert_eq!(f.update(Some(celsius(40.0)), FAN_TARGET), 98);
}

/// Board model: the sensors lag the heat by two stages and the
/// reading arrives late, which made an earlier loop hunt between
/// about 30% and 100%. Checks the duty settles instead of swinging.
#[test]
fn fans_settle_on_a_lagging_board() {
    let target = 42.0f32;
    for (delay, k) in [(2usize, 900.0f32), (4, 1100.0), (8, 1300.0), (12, 1000.0)] {
        let mut f = FanLoop::new();
        let (mut t1, mut t2) = (44.0f32, 44.0f32);
        let mut seen = std::collections::VecDeque::from(vec![44.0f32; delay + 1]);
        let mut late = Vec::new();
        for pass in 0..720 {
            let reading = seen.pop_front().unwrap();
            let duty = f32::from(f.update(Some(celsius(reading)), celsius(target)));
            let equilibrium = 22.0 + k / duty;
            t1 += (equilibrium - t1) * (1.0 - (-5.0f32 / 40.0).exp());
            t2 += (t1 - t2) * (1.0 - (-5.0f32 / 20.0).exp());
            seen.push_back(t2);
            if pass >= 360 {
                late.push((duty, t2));
            }
        }
        let dmin = late.iter().map(|x| x.0).fold(f32::MAX, f32::min);
        let dmax = late.iter().map(|x| x.0).fold(f32::MIN, f32::max);
        let tmax = late.iter().map(|x| x.1).fold(f32::MIN, f32::max);
        assert!(
            dmax - dmin <= 5.0,
            "delay {delay}: duty swings {dmin}-{dmax}"
        );
        assert!(tmax < target + 2.0, "delay {delay}: board reaches {tmax}");
    }
}

#[test]
fn fans_put_back_after_something_else_sets_them_to_100() {
    // Settled at 30%, outputs agree: nothing to do.
    assert_eq!(
        check_fans(30, Some(30), &[Some(30), Some(30)]),
        FanCheck {
            write: false,
            overridden: false
        }
    );
    // The monitor still wants 30%, but the outputs were set to 100%
    // behind its back.
    assert_eq!(
        check_fans(30, Some(30), &[Some(100), Some(100)]),
        FanCheck {
            write: true,
            overridden: true
        }
    );
    // One channel changed, or disabled, counts too.
    assert_eq!(
        check_fans(30, Some(30), &[Some(30), None]),
        FanCheck {
            write: true,
            overridden: true
        }
    );
    // The monitor's own change of duty is not an override.
    assert_eq!(
        check_fans(29, Some(30), &[Some(30), Some(30)]),
        FanCheck {
            write: true,
            overridden: false
        }
    );
    // Rounding on read-back is tolerated.
    assert_eq!(
        check_fans(57, Some(57), &[Some(56), Some(58)]),
        FanCheck {
            write: false,
            overridden: false
        }
    );
    // After a failed write, keep trying without calling it an override.
    assert_eq!(
        check_fans(30, None, &[Some(100), Some(100)]),
        FanCheck {
            write: true,
            overridden: false
        }
    );
    // Outputs unreadable: write, so the fans are at least asked.
    assert_eq!(
        check_fans(30, Some(30), &[]),
        FanCheck {
            write: true,
            overridden: true
        }
    );
}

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

#[test]
fn the_ceiling_creeps_down_when_hot_and_back_up_when_cool() {
    let throttle = PCB_THROTTLE;
    let down = next_ceiling(1.0, celsius(54.0), throttle);
    assert!((down - 0.99).abs() < 1e-6, "{down}");
    let up = next_ceiling(0.5, celsius(42.0), throttle);
    assert!((up - 0.55).abs() < 1e-6, "{up}");
    assert_eq!(next_ceiling(1.0, celsius(30.0), throttle), 1.0);
    assert_eq!(next_ceiling(0.01, celsius(80.0), throttle), 0.0);
}

#[test]
fn limits_in_effect_keep_their_margins() {
    // Settings under the margin stand.
    assert_eq!(below(celsius(48.0), celsius(52.0), 2.0), celsius(48.0));
    // A setting too near the limit gives way.
    assert_eq!(below(celsius(52.0), celsius(45.0), 3.0), celsius(42.0));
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

#[test]
fn the_throttle_stays_under_the_fault_temperature() {
    let (tree, _attrs) = settings();
    let setting = "pcb_temperature_throttle_c";
    assert!(takes(&tree, setting, PCB_THROTTLE_MIN.as_degrees_c()));
    assert!(takes(&tree, setting, PCB_THROTTLE.as_degrees_c()));
    assert!(!takes(
        &tree,
        setting,
        PCB_THROTTLE_MIN.as_degrees_c() - 1.0
    ));
    assert!(!takes(&tree, setting, PCB_FAULT.as_degrees_c()));
}

#[test]
fn the_fan_target_stays_in_its_range() {
    let (tree, _attrs) = settings();
    let setting = "target_pcb_temperature_c";
    let (lowest, highest) = (FAN_TARGET_RANGE.start(), FAN_TARGET_RANGE.end());
    assert!(takes(&tree, setting, lowest.as_degrees_c()));
    assert!(takes(&tree, setting, highest.as_degrees_c()));
    assert!(!takes(&tree, setting, highest.as_degrees_c() + 1.0));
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
    // The hottest sensor, at 47.5 C, sits just under the 48 C target.
    assert_eq!(m.tree.read("fans/0/duty_percent"), json!(59.0));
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
    // The loop carries on from 45% and the board is cool, so it slows.
    assert_eq!(m.fans.last_write(), Some(43));
}

#[tokio::test(start_paused = true)]
async fn the_fans_go_back_after_another_program_changes_them() {
    let mut m = Monitored::new();
    m.tree
        .store(&[("fans/0/target_duty_percent", json!(35))])
        .unwrap();
    m.passes(2).await;
    let writes = m.fans.write_count();

    m.fans.set_behind_our_back(100);
    m.passes(1).await;
    assert_eq!(m.fans.write_count(), writes + 1);
    assert_eq!(m.fans.output_percents(), vec![Some(35), Some(35)]);
}

#[tokio::test(start_paused = true)]
async fn the_fans_hold_the_target_they_are_given() {
    let mut m = Monitored::new();
    m.tree
        .store(&[("target_pcb_temperature_c", json!(40))])
        .unwrap();
    m.sim.set_all_sensors(Some(41.0));
    m.passes(1).await;
    // One degree over the new target: the fans speed up.
    assert_eq!(m.fans.last_write(), Some(62));
}

#[tokio::test(start_paused = true)]
async fn a_board_over_its_throttle_temperature_caps_the_thread() {
    let mut m = Monitored::new();
    let _thread = m.power_on().await;
    m.thread_runs_at(0.383);
    // Over the 52 C throttle, under the 55 C fault.
    m.sim.set_all_sensors(Some(54.0));
    m.passes(1).await;
    // The ceiling starts from where the thread runs, so the first pass
    // already takes a step of the clock away.
    let capped = *m.ceiling.borrow();
    assert!((capped - 0.373).abs() < 1e-4, "{capped}");
    m.passes(3).await;
    let lower = *m.ceiling.borrow();
    assert!((lower - 0.343).abs() < 1e-4, "{lower}");
    assert_eq!(*m.run_signal.borrow(), RunSignal::Run);

    m.sim.set_all_sensors(Some(40.0));
    m.passes(20).await;
    assert_eq!(*m.ceiling.borrow(), 1.0);
}

#[tokio::test(start_paused = true)]
async fn a_cool_board_sends_no_ceiling() {
    let mut m = Monitored::new();
    let _thread = m.power_on().await;
    m.thread_runs_at(0.383);
    m.sim.set_all_sensors(Some(45.0));
    let mut ceiling = m.ceiling.clone();
    ceiling.borrow_and_update();
    m.passes(20).await;
    assert!(!ceiling.has_changed().unwrap());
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

    // The fans wind down from full rather than dropping at once.
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert_eq!(fans.last_write(), Some(98));

    cancel.cancel();
    task.await.unwrap();
}
