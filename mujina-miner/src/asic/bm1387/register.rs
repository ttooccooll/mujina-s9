//! BM1387 registers and their encodings.

use std::fmt;

use super::OSCILLATOR_HZ;

/// CHIP_ADDRESS: chip id, a reserved byte and the chip's address.
pub const CHIP_ADDRESS: u8 = 0x00;
/// Hash counter, in units of 2^24 hashes (Braiins OS reads it as hashrate).
pub const HASHRATE: u8 = 0x08;
/// PLL dividers that set the core clock.
pub const PLL_PARAMETER: u8 = 0x0c;
/// Filter that decides which nonces the chip reports.
pub const TICKET_MASK: u8 = 0x18;
/// Baud divisor, pin functions and the multi-midstate switch.
pub const MISC_CONTROL: u8 = 0x1c;
/// Master for the chip's I2C pins, used to reach the board's temperature
/// sensor.
pub const GENERAL_I2C_COMMAND: u8 = 0x20;

/// PLL dividers for the core clock.
///
/// `f = 25 MHz * fbdiv / (refdiv * postdiv1 * postdiv2)`. The register
/// holds fbdiv in bits 23:16, refdiv in 11:8, postdiv1 in 7:4 and postdiv2
/// in 3:0.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Pll {
    pub fbdiv: u8,
    pub refdiv: u8,
    pub postdiv1: u8,
    pub postdiv2: u8,
}

impl Pll {
    /// Lowest core frequency the PLL table covers.
    pub const MIN_HZ: u64 = 100_000_000;
    /// Highest core frequency the PLL table covers.
    pub const MAX_HZ: u64 = 1_200_000_000;

    const FBDIV_RANGE: std::ops::RangeInclusive<u16> = 32..=128;

    /// Dividers that come closest to `target_hz`.
    ///
    /// Follows Bitmain's table for the BM1387: refdiv 2, postdiv2 1, and
    /// postdiv1 4, 2 or 1, whichever keeps fbdiv in range first. Postdiv1
    /// 3 fills in only where it comes strictly closer. Steps are 6.25 MHz
    /// with postdiv1 2 and 12.5 MHz with postdiv1 1. Returns `None` outside
    /// 100 MHz to 1.2 GHz.
    pub fn for_frequency(target_hz: u64) -> Option<Self> {
        if !(Self::MIN_HZ..=Self::MAX_HZ).contains(&target_hz) {
            return None;
        }

        const REFDIV: u8 = 2;
        let mut best: Option<(u64, Pll)> = None;
        for postdiv1 in [4u8, 2, 1, 3] {
            let divisor = REFDIV as u64 * postdiv1 as u64;
            let ideal = target_hz * divisor;
            // Nearest fbdiv, rounding half up.
            let fbdiv = (ideal + OSCILLATOR_HZ / 2) / OSCILLATOR_HZ;
            if !Self::FBDIV_RANGE.contains(&(fbdiv as u16)) {
                continue;
            }
            let pll = Pll {
                fbdiv: fbdiv as u8,
                refdiv: REFDIV,
                postdiv1,
                postdiv2: 1,
            };
            let error = pll.frequency_hz().abs_diff(target_hz);
            if best.is_none_or(|(best_error, _)| error < best_error) {
                best = Some((error, pll));
            }
        }
        best.map(|(_, pll)| pll)
    }

    /// Core frequency these dividers give.
    pub fn frequency_hz(&self) -> u64 {
        OSCILLATOR_HZ * self.fbdiv as u64
            / (self.refdiv as u64 * self.postdiv1 as u64 * self.postdiv2 as u64)
    }

    pub fn to_register(self) -> u32 {
        (self.fbdiv as u32) << 16
            | (self.refdiv as u32 & 0xf) << 8
            | (self.postdiv1 as u32 & 0xf) << 4
            | (self.postdiv2 as u32 & 0xf)
    }

    /// Decodes a read-back value. The chip sets bit 31 on reads, which is
    /// ignored here.
    pub fn from_register(value: u32) -> Self {
        Self {
            fbdiv: (value >> 16) as u8,
            refdiv: ((value >> 8) & 0xf) as u8,
            postdiv1: ((value >> 4) & 0xf) as u8,
            postdiv2: (value & 0xf) as u8,
        }
    }
}

impl fmt::Debug for Pll {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "Pll({:#010x}, {} Hz)",
            self.to_register(),
            self.frequency_hz()
        )
    }
}

/// TICKET_MASK: the chip reports a nonce only if its hash meets this
/// difficulty.
///
/// The register holds `difficulty - 1` with the bits of each byte
/// reversed, the form Braiins OS uses. With it, every reported nonce is a
/// true share at the chip difficulty, which lets the host check each one.
/// Bitmain's driver writes a different form that filters as often but not
/// on the same bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TicketMask {
    difficulty: u32,
}

impl TicketMask {
    /// Mask for a chip difficulty, which must be a power of two.
    pub fn new(difficulty: u32) -> Option<Self> {
        difficulty.is_power_of_two().then_some(Self { difficulty })
    }

    pub fn difficulty(&self) -> u32 {
        self.difficulty
    }

    pub fn to_register(self) -> u32 {
        let mask = self.difficulty - 1;
        u32::from_be_bytes(mask.to_be_bytes().map(u8::reverse_bits))
    }
}

/// MISC_CONTROL: baud divisor, pin functions and the multi-midstate switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MiscControl {
    /// Bit 30. Braiins OS sets it while bringing a chain up and clears it
    /// when setting the working baud rate; its exact meaning is unknown.
    pub not_set_baud: bool,
    /// Bit 21: invert the clock passed to the next chip. Always set on S9.
    pub invert_clock: bool,
    /// Bit 16: which I2C bus the chip's master drives.
    pub i2c_bus: bool,
    /// Bit 15: blocks ignore work until a job with work id bit 0 set.
    pub gate_block: bool,
    /// Bit 14: RF pin as SDA, needed for I2C.
    pub rf_as_sda: bool,
    /// Bits 12:8: baud divisor, `baud = 25 MHz / (8 * (div + 1))`.
    pub baud_divisor: u8,
    /// Bit 7: hash up to four midstates per job (AsicBoost).
    pub multi_midstate: bool,
    /// Bits 6:5: TF pin function, 3 for SCL, needed for I2C.
    pub tf_function: u8,
}

impl MiscControl {
    /// Divisor at reset: 115,740 baud.
    pub const RESET_BAUD_DIVISOR: u8 = 26;

    /// Value Braiins OS runs with: 1.5625 Mbaud, AsicBoost on.
    pub const fn operating() -> Self {
        Self {
            not_set_baud: false,
            invert_clock: true,
            i2c_bus: false,
            gate_block: true,
            rf_as_sda: false,
            baud_divisor: 1,
            multi_midstate: true,
            tf_function: 0,
        }
    }

    /// Divisor for the nearest baud rate the chips can make.
    pub fn baud_divisor_for(baud: u32) -> u8 {
        let div = (OSCILLATOR_HZ as f64 / (8.0 * baud as f64)).round() as i64 - 1;
        div.clamp(0, 31) as u8
    }

    pub fn baud_rate(divisor: u8) -> u32 {
        (OSCILLATOR_HZ / (8 * (divisor as u64 + 1))) as u32
    }

    pub fn to_register(self) -> u32 {
        (self.not_set_baud as u32) << 30
            | (self.invert_clock as u32) << 21
            | (self.i2c_bus as u32) << 16
            | (self.gate_block as u32) << 15
            | (self.rf_as_sda as u32) << 14
            | ((self.baud_divisor & 0x1f) as u32) << 8
            | (self.multi_midstate as u32) << 7
            | ((self.tf_function & 0x3) as u32) << 5
    }

    pub fn from_register(value: u32) -> Self {
        Self {
            not_set_baud: value & 1 << 30 != 0,
            invert_clock: value & 1 << 21 != 0,
            i2c_bus: value & 1 << 16 != 0,
            gate_block: value & 1 << 15 != 0,
            rf_as_sda: value & 1 << 14 != 0,
            baud_divisor: ((value >> 8) & 0x1f) as u8,
            multi_midstate: value & 1 << 7 != 0,
            tf_function: ((value >> 5) & 0x3) as u8,
        }
    }
}

/// Fields of a CHIP_ADDRESS read-back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChipAddressRegister {
    pub chip_id: u16,
    pub address: u8,
}

impl ChipAddressRegister {
    pub fn from_register(value: u32) -> Self {
        Self {
            chip_id: (value >> 16) as u16,
            address: value as u8,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_case::test_case;

    // Register values from Bitmain's freq_pll_1385 table (driver-btm-c5.h)
    // and the Braiins OS PLL test.
    #[test_case(100_000_000, 0x0020_0241; "100 MHz")]
    #[test_case(375_000_000, 0x0078_0241; "375 MHz")]
    #[test_case(404_000_000, 0x0061_0231; "404 MHz")]
    #[test_case(500_000_000, 0x0050_0221; "500 MHz")]
    #[test_case(650_000_000, 0x0068_0221; "650 MHz")]
    #[test_case(718_750_000, 0x0073_0221; "718.75 MHz")]
    #[test_case(800_000_000, 0x0080_0221; "800 MHz")]
    #[test_case(1_000_000_000, 0x0050_0211; "1 GHz")]
    #[test_case(1_175_000_000, 0x005e_0211; "1.175 GHz")]
    fn pll_matches_reference_table(hz: u64, register: u32) {
        let pll = Pll::for_frequency(hz).unwrap();
        assert_eq!(pll.to_register(), register, "{pll:?}");
    }

    #[test]
    fn pll_rejects_out_of_range() {
        assert_eq!(Pll::for_frequency(50_000_000), None);
        assert_eq!(Pll::for_frequency(1_300_000_000), None);
    }

    #[test]
    fn pll_read_back_ignores_bit_31() {
        let pll = Pll::from_register(0x8068_0221);
        assert_eq!(pll.frequency_hz(), 650_000_000);
    }

    #[test_case(64, 0x0000_00fc; "difficulty 64")]
    #[test_case(256, 0x0000_00ff; "difficulty 256")]
    #[test_case(512, 0x0000_80ff; "difficulty 512")]
    fn ticket_mask_encoding(difficulty: u32, register: u32) {
        assert_eq!(TicketMask::new(difficulty).unwrap().to_register(), register);
    }

    #[test]
    fn ticket_mask_needs_power_of_two() {
        assert_eq!(TicketMask::new(100), None);
    }

    #[test]
    fn misc_control_operating_value() {
        // Derived from Braiins OS configure_hash_chain(1_562_500, false, true).
        assert_eq!(MiscControl::operating().to_register(), 0x0020_8180);
    }

    #[test]
    fn misc_control_round_trip() {
        // Value from the Braiins OS bm1387 misc control test.
        let value = 0x4020_9a80;
        let misc = MiscControl::from_register(value);
        assert_eq!(misc.baud_divisor, 26);
        assert!(misc.not_set_baud && misc.gate_block && misc.multi_midstate);
        assert_eq!(misc.to_register(), value);
    }

    #[test]
    fn baud_divisors() {
        assert_eq!(MiscControl::baud_divisor_for(115_740), 26);
        assert_eq!(MiscControl::baud_divisor_for(1_562_500), 1);
        assert_eq!(MiscControl::baud_rate(1), 1_562_500);
    }

    #[test]
    fn chip_address_register() {
        let reg = ChipAddressRegister::from_register(0x1387_90f4);
        assert_eq!(reg.chip_id, 0x1387);
        assert_eq!(reg.address, 0xf4);
    }
}
