//! Temperature sensors on S9 hashboards.
//!
//! An S9 board has one dual-channel sensor on the I2C bus of chip 61.
//! The host cannot reach that bus directly: it writes I2C transactions
//! into the chip's GENERAL_I2C_COMMAND register and reads the result
//! back from the same register (see the hash thread). Boards came with
//! several sensor parts over the years. All of them put a local reading
//! (the board) and, except for the NCT218, a remote reading (a diode in
//! the chip) at the same register numbers, and all can run in either
//! the standard or the extended (-64 C offset) range.
//!
//! Braiins OS and bmminer switch the sensor to the extended range. The
//! readings here look at the range bit instead of setting it, so reading
//! a board never writes to the sensor.

/// Chip whose I2C master carries the board's sensor.
pub const SENSOR_CHIP_INDEX: usize = 61;

/// 7-bit I2C addresses where a sensor may answer, in probe order.
pub const SENSOR_ADDRESSES: [u8; 3] = [0x4c, 0x4d, 0x4e];

/// Manufacturer ID register, common to all supported parts.
pub const REG_MANUFACTURER_ID: u8 = 0xfe;
/// Device ID register, common to all supported parts.
pub const REG_DEVICE_ID: u8 = 0xff;

const REG_LOCAL_HIGH: u8 = 0x00;
const REG_REMOTE_HIGH: u8 = 0x01;
const REG_STATUS: u8 = 0x02;
const REG_CONFIG: u8 = 0x03;
const REG_REMOTE_LOW: u8 = 0x10;
const REG_LOCAL_LOW: u8 = 0x15;
const TMP42X_REG_CONFIG_1: u8 = 0x09;
const TMP42X_REG_LOW_BASE: u8 = 0x10;

const STATUS_REMOTE_OPEN: u8 = 0x04;
const CONFIG_EXTENDED_RANGE: u8 = 0x04;

/// Offset between the extended-range code and degrees Celsius.
const EXTENDED_OFFSET_C: f32 = 64.0;

/// How far the chips run above the board when only the board can be read.
/// Braiins OS adds the same amount.
pub const LOCAL_TO_CHIP_OFFSET_C: f32 = 15.0;

/// Sensor parts found on S9 hashboards.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SensorKind {
    /// TI TMP451.
    Tmp451,
    /// TI TMP421/422/423.
    Tmp42x,
    /// ADI ADT7461, no fractional bits.
    Adt7461,
    /// Nuvoton NCT218, local channel only.
    Nct218,
}

impl SensorKind {
    /// Identifies a part from its ID registers.
    pub fn identify(manufacturer: u8, device: u8) -> Option<Self> {
        match (manufacturer, device) {
            (0x55, 0x21..=0x23) => Some(Self::Tmp42x),
            (0x55, _) => Some(Self::Tmp451),
            (0x41, _) => Some(Self::Adt7461),
            (0x1a, _) => Some(Self::Nct218),
            _ => None,
        }
    }

    /// Register holding the extended-range bit.
    pub fn config_register(self) -> u8 {
        match self {
            Self::Tmp42x => TMP42X_REG_CONFIG_1,
            _ => REG_CONFIG,
        }
    }

    /// Registers to read for one measurement, in order.
    pub fn reading_registers(self) -> &'static [u8] {
        match self {
            Self::Tmp451 => &[
                REG_STATUS,
                REG_LOCAL_HIGH,
                REG_LOCAL_LOW,
                REG_REMOTE_HIGH,
                REG_REMOTE_LOW,
            ],
            Self::Adt7461 => &[REG_STATUS, REG_LOCAL_HIGH, REG_REMOTE_HIGH],
            Self::Tmp42x => &[
                REG_LOCAL_HIGH,
                TMP42X_REG_LOW_BASE,
                REG_REMOTE_HIGH,
                TMP42X_REG_LOW_BASE + 1,
            ],
            Self::Nct218 => &[REG_LOCAL_HIGH],
        }
    }

    /// Decodes the bytes read from [`Self::reading_registers`].
    ///
    /// `extended` is whether the range bit was set in the config register.
    pub fn decode(self, extended: bool, bytes: &[u8]) -> Option<BoardTemperature> {
        let offset = if extended { EXTENDED_OFFSET_C } else { 0.0 };
        let temp = |high: u8, low: u8| high as f32 - offset + (low >> 4) as f32 / 16.0;
        let reading = match (self, bytes) {
            (Self::Tmp451, &[status, lh, ll, rh, rl]) => BoardTemperature {
                local: Some(temp(lh, ll)),
                remote: remote_ok(status, rh).then(|| temp(rh, rl)),
            },
            (Self::Adt7461, &[status, lh, rh]) => BoardTemperature {
                local: Some(temp(lh, 0)),
                remote: remote_ok(status, rh).then(|| temp(rh, 0)),
            },
            (Self::Tmp42x, &[lh, ll, rh, rl]) => {
                // Low bytes carry their own flags: bit 1 invalid, bit 0 open.
                let valid = |high: u8, low: u8| low & 0x03 == 0 && high != 0;
                BoardTemperature {
                    local: valid(lh, ll).then(|| temp(lh, ll)),
                    remote: valid(rh, rl).then(|| temp(rh, rl)),
                }
            }
            (Self::Nct218, &[lh]) => BoardTemperature {
                local: Some(temp(lh, 0)),
                remote: None,
            },
            _ => return None,
        };
        Some(reading)
    }
}

/// An open diode sets the status bit; a shorted one reads as zero.
fn remote_ok(status: u8, high: u8) -> bool {
    status & STATUS_REMOTE_OPEN == 0 && high != 0
}

/// Whether a config register value has the extended range on.
pub fn is_extended_range(config: u8) -> bool {
    config & CONFIG_EXTENDED_RANGE != 0
}

/// One reading from a board's sensor, in degrees Celsius.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct BoardTemperature {
    /// The sensor's own die, on the board.
    pub local: Option<f32>,
    /// The diode in the chip the sensor watches.
    pub remote: Option<f32>,
}

impl BoardTemperature {
    /// Best estimate of chip temperature: the diode if it reads, else the
    /// board plus [`LOCAL_TO_CHIP_OFFSET_C`].
    pub fn chip(&self) -> Option<f32> {
        self.remote
            .or_else(|| self.local.map(|t| t + LOCAL_TO_CHIP_OFFSET_C))
    }

    /// How far the chip's diode reads above the board.
    ///
    /// `None` unless both were measured: the estimate in [`Self::chip`]
    /// says nothing about the chip itself.
    pub fn chip_over_board(&self) -> Option<f32> {
        Some(self.remote? - self.local?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_parts_like_braiins_os() {
        assert_eq!(SensorKind::identify(0x55, 0x13), Some(SensorKind::Tmp451));
        assert_eq!(SensorKind::identify(0x55, 0x21), Some(SensorKind::Tmp42x));
        assert_eq!(SensorKind::identify(0x41, 0x12), Some(SensorKind::Adt7461));
        assert_eq!(SensorKind::identify(0x1a, 0x37), Some(SensorKind::Nct218));
        assert_eq!(SensorKind::identify(0x37, 0x21), None);
    }

    #[test]
    fn tmp451_reads_in_either_range() {
        // Braiins OS test values: 23.1875 C local, 41.25 C remote, extended.
        let bytes = [0x00, 0x57, 0x30, 0x69, 0x40];
        let t = SensorKind::Tmp451.decode(true, &bytes).unwrap();
        assert_eq!(t.local, Some(23.1875));
        assert_eq!(t.remote, Some(41.25));

        let bytes = [0x00, 23, 0x30, 41, 0x40];
        let t = SensorKind::Tmp451.decode(false, &bytes).unwrap();
        assert_eq!(t.local, Some(23.1875));
        assert_eq!(t.remote, Some(41.25));
        assert_eq!(t.chip_over_board(), Some(18.0625));
    }

    #[test]
    fn open_or_shorted_diode_falls_back_to_board() {
        let open = SensorKind::Tmp451
            .decode(true, &[STATUS_REMOTE_OPEN, 0x6a, 0, 0x90, 0])
            .unwrap();
        assert_eq!(open.remote, None);
        assert_eq!(open.chip(), Some(42.0 + LOCAL_TO_CHIP_OFFSET_C));
        assert_eq!(open.chip_over_board(), None);

        let shorted = SensorKind::Adt7461.decode(true, &[0, 0x6a, 0]).unwrap();
        assert_eq!(shorted.remote, None);
    }

    #[test]
    fn tmp42x_flags_live_in_the_low_byte() {
        let t = SensorKind::Tmp42x
            .decode(true, &[0x57, 0x30, 0x69, 0x01])
            .unwrap();
        assert_eq!(t.local, Some(23.1875));
        assert_eq!(t.remote, None);
    }

    #[test]
    fn nct218_has_no_remote() {
        let t = SensorKind::Nct218.decode(true, &[0x6a]).unwrap();
        assert_eq!(
            t,
            BoardTemperature {
                local: Some(42.0),
                remote: None
            }
        );
    }

    #[test]
    fn wrong_byte_count_is_rejected() {
        assert_eq!(SensorKind::Tmp451.decode(true, &[0, 1]), None);
    }
}
