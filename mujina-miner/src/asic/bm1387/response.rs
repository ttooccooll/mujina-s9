//! Responses from BM1387 chips.
//!
//! Every response is seven bytes with no preamble. Bit 7 of the last byte
//! says which kind it is: set for a nonce, clear for a register read. The
//! low five bits of the last byte are a CRC5 over the 51 bits before them,
//! so a standard CRC5 over all seven bytes comes out zero.

use thiserror::Error;

use crate::asic::bm13xx::crc::crc5_is_valid;

/// Length of every response frame.
pub const RESPONSE_LEN: usize = 7;

const NONCE_FLAG: u8 = 1 << 7;

/// A decoded response.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Response {
    /// Value of a register. The response does not say which register or
    /// chip it came from, so replies are matched to requests by order.
    Register { value: u32 },

    /// A nonce whose hash met the ticket mask.
    Nonce {
        /// Nonce as it goes in the block header.
        nonce: u32,
        /// Seven-bit work id of the job, plus the index of the midstate
        /// that produced the nonce in its low bits.
        work_id: u8,
        /// Byte 4 of the frame, which the Braiins FPGA calls the solution
        /// number. Its meaning on the chip is not documented.
        solution: u8,
    },
}

impl Response {
    /// Decodes a response frame, checking its CRC.
    pub fn decode(frame: &[u8; RESPONSE_LEN]) -> Result<Self, ResponseError> {
        if !crc5_is_valid(frame) {
            return Err(ResponseError::Crc(*frame));
        }

        if frame[6] & NONCE_FLAG != 0 {
            Ok(Response::Nonce {
                nonce: u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]),
                solution: frame[4],
                work_id: frame[5] & 0x7f,
            })
        } else {
            Ok(Response::Register {
                value: u32::from_be_bytes([frame[0], frame[1], frame[2], frame[3]]),
            })
        }
    }

    /// Encodes a response as a chip would send it. Used by the simulator.
    pub fn encode(&self) -> [u8; RESPONSE_LEN] {
        let mut frame = [0; RESPONSE_LEN];
        match *self {
            Response::Register { value } => {
                frame[..4].copy_from_slice(&value.to_be_bytes());
            }
            Response::Nonce {
                nonce,
                work_id,
                solution,
            } => {
                frame[..4].copy_from_slice(&nonce.to_le_bytes());
                frame[4] = solution;
                frame[5] = work_id & 0x7f;
                frame[6] = NONCE_FLAG;
            }
        }
        frame[6] |= response_crc(&frame);
        frame
    }
}

/// CRC5 over the first 51 bits of a response, the six data bytes and the
/// top three bits of the last byte.
fn response_crc(frame: &[u8; RESPONSE_LEN]) -> u8 {
    let mut crc: u8 = 0x1f;
    for bit in 0..51 {
        let byte = frame[bit / 8];
        let value = (byte >> (7 - bit % 8)) & 1;
        let top = (crc >> 4) & 1;
        crc = ((crc << 1) & 0x1f) ^ if top ^ value != 0 { 0x05 } else { 0 };
    }
    crc
}

/// Which chip and core found a nonce.
///
/// The chip's address fixes bits 7:2 of the nonce and the core fixes bits
/// 30:24, so both can be read back from any nonce the chain reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NonceOrigin {
    pub chip_index: usize,
    pub core: u8,
}

impl NonceOrigin {
    pub fn of(nonce: u32) -> Self {
        Self {
            chip_index: ((nonce >> 2) & 0x3f) as usize,
            core: ((nonce >> 24) & 0x7f) as u8,
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ResponseError {
    #[error("bad CRC in response {}", hex::encode(.0))]
    Crc([u8; RESPONSE_LEN]),
}

#[cfg(test)]
mod tests {
    use super::*;

    // Frames from the Braiins S9 FPGA README.
    const CHIP_ADDRESS_FRAME: [u8; 7] = [0x13, 0x87, 0x90, 0xf4, 0x00, 0x00, 0x1c];
    const NONCE_FRAME: [u8; 7] = [0x72, 0x03, 0xea, 0x83, 0x00, 0x03, 0x98];

    #[test]
    fn decodes_register_read() {
        assert_eq!(
            Response::decode(&CHIP_ADDRESS_FRAME),
            Ok(Response::Register { value: 0x1387_90f4 })
        );
    }

    #[test]
    fn decodes_nonce() {
        assert_eq!(
            Response::decode(&NONCE_FRAME),
            Ok(Response::Nonce {
                nonce: 0x83ea_0372,
                work_id: 3,
                solution: 0,
            })
        );
    }

    #[test]
    fn encode_reproduces_reference_frames() {
        for frame in [CHIP_ADDRESS_FRAME, NONCE_FRAME] {
            let response = Response::decode(&frame).unwrap();
            assert_eq!(response.encode(), frame);
        }
    }

    #[test]
    fn rejects_corrupt_frame() {
        let mut frame = NONCE_FRAME;
        frame[2] ^= 0x10;
        assert!(matches!(
            Response::decode(&frame),
            Err(ResponseError::Crc(_))
        ));
    }

    #[test]
    fn nonce_origin() {
        // Braiins OS reads chip 28, core 3 from this nonce.
        let origin = NonceOrigin::of(0x83ea_0372);
        assert_eq!(
            origin,
            NonceOrigin {
                chip_index: 28,
                core: 3
            }
        );
    }
}
