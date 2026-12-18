//! Commands from the host to BM1387 chips.
//!
//! A command frame is a type byte, a length byte, the payload and a CRC5
//! byte. There is no preamble, unlike the newer chips. The type byte holds
//! the frame kind in bits 7:5 (2 for commands), a broadcast flag in bit 4
//! and the command code in bits 3:0.

use std::fmt;

use crate::asic::bm13xx::crc::crc5;

/// Frame kind for register and addressing commands.
const KIND_COMMAND: u8 = 0b010 << 5;

/// Broadcast flag: the command goes to every chip on the chain.
const BROADCAST: u8 = 1 << 4;

const CODE_SET_ADDRESS: u8 = 0x1;
const CODE_READ_REGISTER: u8 = 0x4;
const CODE_CHAIN_INACTIVE: u8 = 0x5;
const CODE_WRITE_REGISTER: u8 = 0x8;

/// Hardware address of a chip on the chain.
///
/// Chips are addressed in steps of four, so chip `i` has address `4 * i`
/// and 63 chips fill addresses 0x00 to 0xf8. The address also fixes the
/// part of the nonce space the chip searches.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ChipAddress(u8);

impl ChipAddress {
    /// Distance between the addresses of neighbouring chips.
    pub const STEP: u8 = 4;

    /// Address of the chip at `index` along the chain.
    ///
    /// # Panics
    ///
    /// If `index` is 64 or more, which no S9 chain has.
    pub const fn from_index(index: usize) -> Self {
        assert!(index < 64, "BM1387 chains hold at most 64 chips");
        Self(index as u8 * Self::STEP)
    }

    /// Address as written in the CHIP_ADDRESS register.
    pub const fn from_raw(raw: u8) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u8 {
        self.0
    }

    /// Position of the chip along the chain.
    pub const fn index(self) -> usize {
        (self.0 / Self::STEP) as usize
    }
}

impl fmt::Debug for ChipAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ChipAddress({:#04x})", self.0)
    }
}

impl fmt::Display for ChipAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:#04x}", self.0)
    }
}

/// Which chips a command reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Destination {
    /// Only the chip at this address.
    Chip(ChipAddress),
    /// Every chip on the chain.
    All,
}

/// A command for BM1387 chips.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Gives the first chip that has no address yet the address given.
    ///
    /// Chips take addresses in chain order after [`Command::ChainInactive`].
    SetAddress(ChipAddress),

    /// Reads a register. Each chip addressed answers with one
    /// [`crate::asic::bm1387::Response::Register`].
    ReadRegister {
        destination: Destination,
        register: u8,
    },

    /// Stops every chip from forwarding commands to its neighbour until it
    /// has an address, so that addresses are handed out in order.
    ChainInactive,

    /// Writes a register.
    WriteRegister {
        destination: Destination,
        register: u8,
        value: u32,
    },
}

/// Bytes of one command frame, up to nine.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct CommandBytes {
    bytes: [u8; Self::CAPACITY],
    len: usize,
}

impl CommandBytes {
    const CAPACITY: usize = 9;

    fn new(payload: &[u8]) -> Self {
        let mut bytes = [0; Self::CAPACITY];
        bytes[..payload.len()].copy_from_slice(payload);
        Self {
            bytes,
            len: payload.len(),
        }
    }

    fn push(&mut self, byte: u8) {
        self.bytes[self.len] = byte;
        self.len += 1;
    }

    pub fn as_slice(&self) -> &[u8] {
        &self.bytes[..self.len]
    }
}

impl fmt::Debug for CommandBytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", hex::encode(self.as_slice()))
    }
}

impl Command {
    /// The frame without its CRC byte.
    ///
    /// The control board's FPGA takes commands in this form and appends
    /// the CRC itself.
    pub fn payload(&self) -> CommandBytes {
        match *self {
            Command::SetAddress(address) => {
                CommandBytes::new(&[KIND_COMMAND | CODE_SET_ADDRESS, 5, address.raw(), 0])
            }
            Command::ReadRegister {
                destination,
                register,
            } => {
                let (flags, address) = split_destination(destination);
                CommandBytes::new(&[
                    KIND_COMMAND | flags | CODE_READ_REGISTER,
                    5,
                    address,
                    register,
                ])
            }
            Command::ChainInactive => {
                CommandBytes::new(&[KIND_COMMAND | BROADCAST | CODE_CHAIN_INACTIVE, 5, 0, 0])
            }
            Command::WriteRegister {
                destination,
                register,
                value,
            } => {
                let (flags, address) = split_destination(destination);
                let [v0, v1, v2, v3] = value.to_be_bytes();
                CommandBytes::new(&[
                    KIND_COMMAND | flags | CODE_WRITE_REGISTER,
                    9,
                    address,
                    register,
                    v0,
                    v1,
                    v2,
                    v3,
                ])
            }
        }
    }

    /// The whole frame as it goes over the wire, CRC included.
    pub fn frame(&self) -> CommandBytes {
        let mut bytes = self.payload();
        let crc = crc5(bytes.as_slice());
        bytes.push(crc);
        bytes
    }
}

fn split_destination(destination: Destination) -> (u8, u8) {
    match destination {
        Destination::Chip(address) => (0, address.raw()),
        Destination::All => (BROADCAST, 0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use test_case::test_case;

    fn hex(bytes: &CommandBytes) -> String {
        hex::encode(bytes.as_slice())
    }

    // Frames from the Braiins S9 FPGA README and the Braiins OS bm1387.rs
    // tests, which carry their CRCs.
    #[test_case(Command::SetAddress(ChipAddress::from_raw(0xfc)), "4105fc000b"; "set address 0xfc")]
    #[test_case(
        Command::WriteRegister {
            destination: Destination::Chip(ChipAddress::from_index(0)),
            register: 0x0c,
            value: 0x0068_0221,
        },
        "4809000c0068022102";
        "write pll 650 MHz to chip 0"
    )]
    #[test_case(
        Command::WriteRegister { destination: Destination::All, register: 0x18, value: 0xfc },
        "58090018000000fc06";
        "broadcast ticket mask diff 64"
    )]
    #[test_case(
        Command::ReadRegister { destination: Destination::All, register: 0x00 },
        "5405000019";
        "enumerate chips"
    )]
    #[test_case(Command::ChainInactive, "5505000010"; "chain inactive")]
    fn frame_matches_reference(command: Command, expected: &str) {
        assert_eq!(hex(&command.frame()), expected);
    }

    #[test]
    fn payload_omits_crc() {
        let command = Command::SetAddress(ChipAddress::from_index(1));
        assert_eq!(hex(&command.payload()), "41050400");
    }

    #[test]
    fn chip_address_round_trip() {
        let address = ChipAddress::from_index(61);
        assert_eq!(address.raw(), 0xf4);
        assert_eq!(address.index(), 61);
    }
}
