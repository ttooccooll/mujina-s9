//! BM1387 chip support (Antminer S9).
//!
//! The BM1387 is an older member of the BM13xx family, and its protocol
//! differs from the chips in [`super::bm13xx`] in ways that matter to every
//! layer: frames have no preamble, command numbers differ, responses are
//! seven bytes, and the chip rolls neither versions nor midstates by itself.
//! The host sends one to four precomputed SHA-256 midstates per job and
//! must send a fresh job every few milliseconds. See `REFERENCE.md` in this
//! directory for the protocol and its sources.
//!
//! This module holds the protocol and the pure logic around it. It knows
//! nothing about how bytes reach the chips; on an S9 they go through the
//! FPGA cores of the control board (see `transport::uio`), and in tests
//! through the chain simulator in [`sim`].

pub mod command;
pub mod fpga;
pub mod register;
pub mod response;
pub mod sensor;
pub mod sim;
pub mod thread;
pub mod work;

pub use command::{ChipAddress, Command, Destination};
pub use register::{MiscControl, Pll, TicketMask};
pub use response::{Response, ResponseError};
pub use work::{MidstateCount, Work, WorkBuilder};

/// Value of the chip id field in the CHIP_ADDRESS register.
pub const CHIP_ID: u16 = 0x1387;

/// Chips on one S9 hashboard.
pub const CHIPS_PER_CHAIN: usize = 63;

/// Hashing cores in one chip.
///
/// Core numbers are spread over a 7-bit space, so 14 of the 128 core
/// slots in the nonce space are never searched.
pub const CORES_PER_CHIP: usize = 114;

/// Frequency of the crystal that clocks every chip on the board.
pub const OSCILLATOR_HZ: u64 = 25_000_000;

/// Nonces each core searches per midstate per job.
///
/// The nonce carries six bits of chip address and seven of core address,
/// leaving 19 bits to sweep, at one hash per clock.
pub const NONCES_PER_CORE: u64 = 1 << 19;

/// Ideal hashrate of a chain in hashes per second at a core frequency.
pub fn nominal_chain_hashrate(chips: usize, frequency_hz: u64) -> f64 {
    chips as f64 * CORES_PER_CHIP as f64 * frequency_hz as f64
}

/// Time between jobs that keeps every core busy.
///
/// A job lasts `midstates * 2^19 / f` seconds before the cores run out of
/// nonces. Like Braiins OS, send work 10% sooner than that to cover jitter
/// in the path to the chips.
pub fn job_period_secs(midstates: MidstateCount, frequency_hz: u64) -> f64 {
    0.9 * (midstates.count() as u64 * NONCES_PER_CORE) as f64 / frequency_hz as f64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stock_s9_board_hashrate() {
        // 63 chips * 114 cores * 650 MHz = 4.668 TH/s per board, three
        // boards for the S9's nameplate 14 TH/s.
        let hashrate = nominal_chain_hashrate(CHIPS_PER_CHAIN, 650_000_000);
        assert!((hashrate - 4.668e12).abs() < 1e9);
    }

    #[test]
    fn job_period_at_stock_frequency() {
        // Braiins OS sends a four-midstate job every 2.9 ms at 650 MHz.
        let period = job_period_secs(MidstateCount::Four, 650_000_000);
        assert!((period - 2.9038e-3).abs() < 1e-6, "{period}");
    }
}
