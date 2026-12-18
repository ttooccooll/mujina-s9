//! Fans and the thermal policy of the S9.
//!
//! The S9's fans hang off the FPGA: one PWM output drives all of them and
//! four tachometer inputs count revolutions per second. The policy is the
//! one Braiins OS ships, with its decision table kept in one function so
//! it can be tested on its own:
//!
//! 1. A temperature at or past the danger line, or a sensor that has gone
//!    quiet, shuts the boards down.
//! 2. Until every working sensor has reported, the fans run flat out.
//! 3. Past the hot line the fans run flat out.
//! 4. Otherwise a PID loop holds the hottest chip at the target.
//! 5. Whatever the decision, fewer spinning fans than required shuts the
//!    boards down.

use std::time::Duration;

use crate::asic::bm1387::fpga::Mmio;

/// Register map of the `fan-control` UIO window.
pub mod regs {
    /// Revolutions per second of fan `n` (0 to 3), read only.
    pub const fn rps(n: usize) -> usize {
        n * 4
    }
    /// PWM duty cycle in percent, lower eight bits.
    pub const PWM: usize = 0x10;
    pub const FANS: usize = 4;
}

/// The fan block of the s9-io FPGA.
pub struct FanControl {
    window: Box<dyn Mmio>,
}

impl FanControl {
    pub fn new(window: Box<dyn Mmio>) -> Self {
        Self { window }
    }

    /// Tachometer readings, one per input.
    pub fn rpm(&mut self) -> [u32; regs::FANS] {
        std::array::from_fn(|n| self.window.read32(regs::rps(n)) * 60)
    }

    pub fn set_percent(&mut self, percent: u8) {
        self.window.write32(regs::PWM, u32::from(percent.min(100)));
    }

    pub fn percent(&mut self) -> u8 {
        (self.window.read32(regs::PWM) & 0xff) as u8
    }
}

/// Thermal limits, in degrees Celsius of the hottest chip.
#[derive(Clone, Debug)]
pub struct ThermalLimits {
    pub target: f32,
    pub hot: f32,
    pub dangerous: f32,
    /// Fans that must be spinning while the fans are commanded on.
    pub min_fans: usize,
    /// Lowest duty the loop may pick once the boards are warm.
    pub min_percent: u8,
}

impl Default for ThermalLimits {
    fn default() -> Self {
        Self {
            target: 80.0,
            hot: 95.0,
            dangerous: 105.0,
            min_fans: 1,
            min_percent: 10,
        }
    }
}

/// What the boards' sensors say, folded into one reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    /// No sensor has reported yet, or none exists.
    Unknown,
    /// A sensor that used to report has stopped.
    Failed,
    /// The hottest chip.
    Celsius(f32),
}

impl Reading {
    /// Folds the readings of several boards: a failure beats everything,
    /// and otherwise the hottest board counts.
    pub fn hottest(readings: impl IntoIterator<Item = Reading>) -> Reading {
        let mut hottest: Option<f32> = None;
        for reading in readings {
            match reading {
                Reading::Failed => return Reading::Failed,
                Reading::Unknown => {}
                Reading::Celsius(t) => hottest = Some(hottest.map_or(t, |h| h.max(t))),
            }
        }
        hottest.map_or(Reading::Unknown, Reading::Celsius)
    }
}

/// What the monitor does with the fans this tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Decision {
    Shutdown(&'static str),
    FixedPercent(u8, &'static str),
    Regulate { temperature: f32 },
}

/// The decision table, see the module documentation.
pub fn decide(limits: &ThermalLimits, reading: Reading, fans_spinning: usize) -> Decision {
    let decision = match reading {
        Reading::Failed => return Decision::Shutdown("a temperature sensor stopped reporting"),
        Reading::Celsius(t) if t >= limits.dangerous => {
            return Decision::Shutdown("temperature past the danger line");
        }
        Reading::Unknown => Decision::FixedPercent(100, "temperature not known yet"),
        Reading::Celsius(t) if t >= limits.hot => Decision::FixedPercent(100, "temperature hot"),
        Reading::Celsius(t) => Decision::Regulate { temperature: t },
    };
    if fans_spinning < limits.min_fans {
        return Decision::Shutdown("not enough fans spinning");
    }
    decision
}

/// PID loop from temperature to fan duty.
///
/// The gains are Braiins OS's: the output sits at 70 % with no error and
/// moves 5 % per degree, with a slow integral and a little damping on the
/// rate of change. While the boards warm up the output is held at 60 % or
/// more, so a cold start does not let the chips overshoot before the loop
/// has caught up.
#[derive(Clone, Debug)]
pub struct FanPid {
    kp: f32,
    ki: f32,
    kd: f32,
    offset: f32,
    integral: f32,
    last: Option<f32>,
}

impl Default for FanPid {
    fn default() -> Self {
        Self {
            kp: -5.0,
            ki: -0.03,
            kd: -0.15,
            offset: 70.0,
            integral: 0.0,
            last: None,
        }
    }
}

impl FanPid {
    /// Duty after the chip reached `temperature`, `dt` since the last
    /// update, kept within `min..=max` percent.
    pub fn update(&mut self, target: f32, temperature: f32, dt: Duration, min: u8, max: u8) -> u8 {
        let dt = dt.as_secs_f32().max(1e-3);
        let (min, max) = (f32::from(min), f32::from(max.max(min)));
        let error = target - temperature;

        // Clamping the integral to the output range keeps it from
        // winding up while the output is pinned.
        self.integral =
            (self.integral + self.ki * error * dt).clamp(min - self.offset, max - self.offset);
        let derivative = self.last.map_or(0.0, |last| -(temperature - last) / dt);
        self.last = Some(temperature);

        let out = self.offset + self.kp * error + self.integral + self.kd * derivative;
        out.clamp(min, max).round() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use super::super::FakeFanWindow;

    #[test]
    fn reads_tachometers_and_sets_duty() {
        let window = FakeFanWindow::default();
        window.set_rps([100, 98, 0, 0]);
        let mut fans = FanControl::new(Box::new(window.clone()));
        assert_eq!(fans.rpm(), [6000, 5880, 0, 0]);
        fans.set_percent(150);
        assert_eq!(fans.percent(), 100);
        fans.set_percent(42);
        assert_eq!(window.percent(), 42);
    }

    #[test]
    fn decision_table() {
        let l = ThermalLimits::default();
        use Decision::*;
        assert!(matches!(decide(&l, Reading::Failed, 2), Shutdown(_)));
        assert!(matches!(
            decide(&l, Reading::Celsius(105.0), 2),
            Shutdown(_)
        ));
        assert!(matches!(
            decide(&l, Reading::Unknown, 2),
            FixedPercent(100, _)
        ));
        assert!(matches!(
            decide(&l, Reading::Celsius(96.0), 2),
            FixedPercent(100, _)
        ));
        assert_eq!(
            decide(&l, Reading::Celsius(70.0), 2),
            Regulate { temperature: 70.0 }
        );
        assert!(matches!(decide(&l, Reading::Celsius(70.0), 0), Shutdown(_)));
        assert!(matches!(decide(&l, Reading::Unknown, 0), Shutdown(_)));
    }

    #[test]
    fn hottest_reading_wins_and_failure_beats_all() {
        use Reading::*;
        assert_eq!(Reading::hottest([]), Unknown);
        assert_eq!(
            Reading::hottest([Unknown, Celsius(60.0), Celsius(71.0)]),
            Celsius(71.0)
        );
        assert_eq!(Reading::hottest([Celsius(60.0), Failed]), Failed);
    }

    #[test]
    fn pid_moves_toward_the_target() {
        let mut pid = FanPid::default();
        let s = Duration::from_secs(1);
        assert_eq!(pid.update(80.0, 80.0, s, 10, 100), 70);

        let mut pid = FanPid::default();
        let hot = pid.update(80.0, 84.0, s, 10, 100);
        assert!(hot > 85, "{hot}");

        let mut pid = FanPid::default();
        let cool = pid.update(80.0, 70.0, s, 10, 100);
        assert_eq!(cool, 20);

        // Held up while warming.
        let mut pid = FanPid::default();
        assert_eq!(pid.update(80.0, 40.0, s, 60, 100), 60);
    }

    #[test]
    fn integral_settles_a_steady_offset() {
        // A plant that runs one degree cooler for every 4 % of fan above 50 %.
        let mut pid = FanPid::default();
        let s = Duration::from_secs(1);
        let mut temperature = 90.0;
        let mut duty = 100;
        for _ in 0..2000 {
            duty = pid.update(80.0, temperature, s, 10, 100);
            let settled = 92.0 - (f32::from(duty) - 50.0) / 4.0;
            temperature += (settled - temperature) * 0.2;
        }
        assert!(
            (temperature - 80.0).abs() < 0.5,
            "{temperature} at {duty} %"
        );
    }

    #[test]
    fn integral_does_not_wind_up() {
        let mut pid = FanPid::default();
        let s = Duration::from_secs(1);
        for _ in 0..10_000 {
            pid.update(80.0, 30.0, s, 10, 100);
        }
        // One step to target: the output leaves the floor at once.
        assert!(pid.update(80.0, 80.0, s, 10, 100) >= 10);
        assert!(pid.integral >= 10.0 - 70.0);
    }
}
