//! A software model of a BM1387 chain, for tests.
//!
//! The model takes the same frames a real chain takes and answers the way
//! a chain does: it hands out addresses in order, keeps registers, answers
//! reads, and hashes jobs. It cannot search 2^32 nonces per job, so it
//! scans a small window of nonces and reports those whose hash beats an
//! easy target of its own. Because it parses the wire frames and hashes
//! from the midstates it was sent, a test that gets a valid share out of
//! it has checked the job layout end to end.

use std::collections::{HashMap, VecDeque};
use std::ops::Range;

use bitcoin::hashes::{Hash, HashEngine, sha256, sha256d};

use super::CHIP_ID;
use super::command::ChipAddress;
use super::register::{
    CHIP_ADDRESS, GENERAL_I2C_COMMAND, MISC_CONTROL, MiscControl, PLL_PARAMETER,
};
use super::response::{RESPONSE_LEN, Response};
use crate::asic::bm13xx::crc::{crc5, crc16};

/// Leading zero bits a simulated nonce's hash must have to be reported.
pub const DEFAULT_SIM_ZERO_BITS: u32 = 8;

#[derive(Clone, Debug, Default)]
struct SimChip {
    address: Option<u8>,
    registers: HashMap<u8, u32>,
    i2c: Option<SimI2cDevice>,
}

/// A device on a chip's I2C bus, such as a board's temperature sensor.
#[derive(Clone, Debug, Default)]
pub struct SimI2cDevice {
    /// 7-bit address.
    pub address: u8,
    /// Byte registers.
    pub registers: HashMap<u8, u8>,
    /// Reads of GENERAL_I2C_COMMAND after each transaction that still
    /// show it busy.
    pub busy_reads: u32,
    busy_left: u32,
    /// Transactions carried out, writes included.
    pub transactions: u64,
    /// Writes carried out.
    pub writes: u64,
}

impl SimI2cDevice {
    pub fn new(address: u8, registers: &[(u8, u8)]) -> Self {
        Self {
            address,
            registers: registers.iter().copied().collect(),
            ..Self::default()
        }
    }
}

/// A simulated chain of BM1387 chips.
pub struct SimChain {
    chips: Vec<SimChip>,
    responses: VecDeque<[u8; RESPONSE_LEN]>,
    /// Nonces scanned per midstate of each job.
    pub nonce_window: Range<u32>,
    /// Leading zero bits a hash needs to be reported.
    pub zero_bits: u32,
    /// Jobs received, for tests to inspect.
    pub jobs_received: u64,
    /// Frames rejected for a bad CRC or shape.
    pub bad_frames: u64,
    /// Reads of one chip's register to leave unanswered, as when a reply
    /// is lost on the link.
    pub deaf_reads: u32,
    /// Baud the core talks at, when the test harness sets it. A frame
    /// reaches a chip only through the chips before it, so only the
    /// chips up to the first one at another baud hear it or answer.
    pub link_baud: Option<u32>,
    /// Broadcast link speed changes that the chips from
    /// [`Self::miss_baud_change_from`] on miss, as a chip busy re-locking
    /// its PLL can.
    pub baud_change_misses: u32,
    pub miss_baud_change_from: usize,
    /// Broadcast register writes, oldest first, for tests to check order.
    pub broadcast_writes: Vec<(u8, u32)>,
    /// Writes to one chip, as (chip index, register, value), oldest first.
    pub chip_writes: Vec<(usize, u8, u32)>,
}

impl SimChain {
    pub fn new(chip_count: usize) -> Self {
        Self {
            chips: vec![SimChip::default(); chip_count],
            responses: VecDeque::new(),
            nonce_window: 0..2048,
            zero_bits: DEFAULT_SIM_ZERO_BITS,
            jobs_received: 0,
            bad_frames: 0,
            deaf_reads: 0,
            link_baud: None,
            baud_change_misses: 0,
            miss_baud_change_from: 0,
            broadcast_writes: Vec::new(),
            chip_writes: Vec::new(),
        }
    }

    /// Puts every chip back to its reset state: no address, no registers
    /// written, the reset link speed. I2C devices stay attached.
    pub fn reset(&mut self) {
        for chip in &mut self.chips {
            chip.address = None;
            chip.registers.clear();
        }
        self.responses.clear();
    }

    fn chip_baud(&self, index: usize) -> u32 {
        let divisor = self.chips[index]
            .registers
            .get(&MISC_CONTROL)
            .map(|&value| MiscControl::from_register(value).baud_divisor)
            .unwrap_or(MiscControl::RESET_BAUD_DIVISOR);
        MiscControl::baud_rate(divisor)
    }

    /// Chips the core can reach: all of them, up to the first at a baud
    /// more than 5% from the core's.
    fn reachable(&self) -> usize {
        let Some(link) = self.link_baud else {
            return self.chips.len();
        };
        (0..self.chips.len())
            .position(|i| self.chip_baud(i).abs_diff(link) * 20 > link)
            .unwrap_or(self.chips.len())
    }

    pub fn chip_count(&self) -> usize {
        self.chips.len()
    }

    /// Value of a register in the chip at `index`, as last written.
    pub fn register(&self, index: usize, register: u8) -> Option<u32> {
        self.chips[index].registers.get(&register).copied()
    }

    /// Baud the chips listen at: what the first chip's MISC_CONTROL was
    /// last set to, or the reset rate.
    pub fn baud(&self) -> u32 {
        let divisor = self
            .chips
            .first()
            .and_then(|chip| chip.registers.get(&MISC_CONTROL))
            .map(|&value| MiscControl::from_register(value).baud_divisor)
            .unwrap_or(MiscControl::RESET_BAUD_DIVISOR);
        MiscControl::baud_rate(divisor)
    }

    /// Puts `device` on the I2C bus of the chip at `index`.
    pub fn attach_i2c(&mut self, index: usize, device: SimI2cDevice) {
        self.chips[index].i2c = Some(device);
    }

    /// The I2C device on the chip at `index`, to inspect or change.
    pub fn i2c_mut(&mut self, index: usize) -> Option<&mut SimI2cDevice> {
        self.chips[index].i2c.as_mut()
    }

    /// Takes the next response the chain sent, if any.
    pub fn pop_response(&mut self) -> Option<[u8; RESPONSE_LEN]> {
        self.responses.pop_front()
    }

    /// Feeds one frame, command or job, CRC included.
    pub fn receive(&mut self, frame: &[u8]) {
        match frame.first() {
            Some(0x21) => self.receive_job(frame),
            Some(_) => self.receive_command(frame),
            None => self.bad_frames += 1,
        }
    }

    fn receive_command(&mut self, frame: &[u8]) {
        let crc_ok = |f: &[u8]| crc5(&f[..f.len() - 1]) == f[f.len() - 1];
        if frame.len() < 5 || frame[1] as usize != frame.len() || !crc_ok(frame) {
            self.bad_frames += 1;
            return;
        }

        let broadcast = frame[0] & 0x10 != 0;
        let code = frame[0] & 0x0f;
        let address = frame[2];
        let register = frame[3];

        match code {
            // Set address: the first chip without one takes it.
            0x1 => {
                if let Some(chip) = self.chips.iter_mut().find(|c| c.address.is_none()) {
                    chip.address = Some(address);
                }
            }
            // Read register.
            0x4 => {
                if !broadcast && self.deaf_reads > 0 {
                    self.deaf_reads -= 1;
                    return;
                }
                let targets: Vec<usize> = self.targets(broadcast, address).collect();
                let values: Vec<u32> = targets
                    .into_iter()
                    .map(|i| self.read(i, register))
                    .collect();
                for value in values {
                    self.responses
                        .push_back(Response::Register { value }.encode());
                }
            }
            // Chain inactive: forget addresses so they are handed out anew.
            0x5 => {
                for chip in &mut self.chips {
                    chip.address = None;
                }
            }
            // Write register.
            0x8 if frame.len() == 9 => {
                let value = u32::from_be_bytes([frame[4], frame[5], frame[6], frame[7]]);
                let mut targets: Vec<usize> = self.targets(broadcast, address).collect();
                if broadcast {
                    self.broadcast_writes.push((register, value));
                }
                if broadcast
                    && register == MISC_CONTROL
                    && self.baud_change_misses > 0
                    && MiscControl::baud_rate(MiscControl::from_register(value).baud_divisor)
                        != self.baud()
                {
                    self.baud_change_misses -= 1;
                    targets.retain(|&i| i < self.miss_baud_change_from);
                }
                for i in targets {
                    if !broadcast {
                        self.chip_writes.push((i, register, value));
                    }
                    if register == GENERAL_I2C_COMMAND {
                        self.i2c_command(i, value);
                    } else {
                        self.chips[i].registers.insert(register, value);
                    }
                }
            }
            _ => self.bad_frames += 1,
        }
    }

    fn targets(&self, broadcast: bool, address: u8) -> impl Iterator<Item = usize> + '_ {
        let reachable = self.reachable();
        self.chips
            .iter()
            .enumerate()
            .take(reachable)
            .filter(move |(_, chip)| broadcast || chip.address == Some(address))
            .map(|(i, _)| i)
    }

    /// Runs one transaction written to GENERAL_I2C_COMMAND: bit 24 starts
    /// it, bits 23:16 hold the 8-bit address with the write flag in bit
    /// 16, bits 15:8 the register and bits 7:0 the data. The result reads
    /// back from the same register, data filled in for a read.
    fn i2c_command(&mut self, index: usize, value: u32) {
        let chip = &mut self.chips[index];
        let misc =
            MiscControl::from_register(chip.registers.get(&MISC_CONTROL).copied().unwrap_or(0));
        let pins_set = misc.tf_function == 3 && misc.rf_as_sda;
        chip.registers.insert(GENERAL_I2C_COMMAND, value);
        let (Some(device), true) = (chip.i2c.as_mut(), pins_set && value & 1 << 24 != 0) else {
            return;
        };
        let hw_address = (value >> 16) as u8;
        let register = (value >> 8) as u8;
        if hw_address >> 1 != device.address {
            return;
        }
        device.transactions += 1;
        device.busy_left = device.busy_reads;
        let result = if hw_address & 1 != 0 {
            device.writes += 1;
            device.registers.insert(register, value as u8);
            value
        } else {
            let data = device.registers.get(&register).copied().unwrap_or(0xff);
            value & !0xff | data as u32
        };
        chip.registers.insert(GENERAL_I2C_COMMAND, result);
    }

    fn read(&mut self, index: usize, register: u8) -> u32 {
        let chip = &mut self.chips[index];
        if register == GENERAL_I2C_COMMAND
            && let Some(device) = chip.i2c.as_mut()
            && device.busy_left > 0
        {
            device.busy_left -= 1;
            return 1 << 31;
        }
        match register {
            CHIP_ADDRESS => (CHIP_ID as u32) << 16 | 0x90 << 8 | chip.address.unwrap_or(0) as u32,
            // The PLL register reads back with bit 31 set.
            PLL_PARAMETER => chip.registers.get(&register).copied().unwrap_or(0) | 1 << 31,
            _ => chip.registers.get(&register).copied().unwrap_or(0),
        }
    }

    fn receive_job(&mut self, frame: &[u8]) {
        let Some(&count) = frame.get(3) else {
            self.bad_frames += 1;
            return;
        };
        let count = count as usize;
        let expected_len = 20 + 32 * count + 2;
        if !matches!(count, 1 | 2 | 4)
            || frame.len() != expected_len
            || frame[1] as usize != expected_len
            || crc16(&frame[..expected_len - 2]).to_be_bytes() != frame[expected_len - 2..]
        {
            self.bad_frames += 1;
            return;
        }
        self.jobs_received += 1;

        let work_id = frame[2] & 0x7f;
        // Second SHA-256 block starts with merkle tail, ntime, nbits in
        // header order; the frame sends nbits before ntime.
        let nbits = &frame[8..12];
        let ntime = &frame[12..16];
        let tail = &frame[16..20];

        for index in 0..count {
            let start = 20 + 32 * index;
            // Words come H7 first; the engine wants H0 first.
            let mut state = [0u8; 32];
            for word in 0..8 {
                let src = start + 4 * (7 - word);
                state[4 * word..4 * word + 4].copy_from_slice(&frame[src..src + 4]);
            }
            let midstate = sha256::Midstate::from_byte_array(state);

            for nonce in self.nonce_window.clone() {
                let mut engine = sha256::HashEngine::from_midstate(midstate, 64);
                engine.input(tail);
                engine.input(ntime);
                engine.input(nbits);
                engine.input(&nonce.to_le_bytes());
                let first = sha256::Hash::from_engine(engine);
                let hash = sha256d::Hash::from_byte_array(
                    sha256::Hash::hash(first.as_byte_array()).to_byte_array(),
                );
                if leading_zero_bits(hash.as_byte_array()) >= self.zero_bits {
                    self.responses.push_back(
                        Response::Nonce {
                            nonce,
                            work_id: work_id + index as u8,
                            solution: 0,
                        }
                        .encode(),
                    );
                }
            }
        }
    }

    /// Address the chip at `index` was given, if any.
    pub fn address_of(&self, index: usize) -> Option<ChipAddress> {
        self.chips[index].address.map(ChipAddress::from_raw)
    }
}

/// Leading zero bits of a hash read as a little-endian 256-bit number,
/// the way Bitcoin compares hashes to targets.
fn leading_zero_bits(hash: &[u8; 32]) -> u32 {
    let mut bits = 0;
    for &byte in hash.iter().rev() {
        if byte == 0 {
            bits += 8;
        } else {
            return bits + byte.leading_zeros();
        }
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::asic::bm1387::work::tests::{fixed_template, task_for};
    use crate::asic::bm1387::{Command, Destination, MidstateCount, Work, WorkBuilder};
    use crate::job_source::GeneralPurposeBits;
    use crate::job_source::test_blocks::block_881423 as block;

    fn decode(frame: [u8; RESPONSE_LEN]) -> Response {
        Response::decode(&frame).unwrap()
    }

    #[test]
    fn hands_out_addresses_in_order() {
        let mut chain = SimChain::new(3);
        chain.receive(Command::ChainInactive.frame().as_slice());
        for i in 0..3 {
            chain.receive(
                Command::SetAddress(ChipAddress::from_index(i))
                    .frame()
                    .as_slice(),
            );
        }
        assert_eq!(chain.address_of(2), Some(ChipAddress::from_index(2)));

        chain.receive(
            Command::ReadRegister {
                destination: Destination::All,
                register: CHIP_ADDRESS,
            }
            .frame()
            .as_slice(),
        );
        let addresses: Vec<u32> = std::iter::from_fn(|| chain.pop_response())
            .map(|f| match decode(f) {
                Response::Register { value } => value & 0xff,
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(addresses, vec![0x00, 0x04, 0x08]);
    }

    #[test]
    fn rejects_bad_crc() {
        let mut chain = SimChain::new(1);
        let mut frame = Command::ChainInactive.frame().as_slice().to_vec();
        frame[4] ^= 1;
        chain.receive(&frame);
        assert_eq!(chain.bad_frames, 1);
    }

    #[test]
    fn finds_the_real_block_nonce() {
        // The sim hashes from the midstate and tail in the frame, so finding
        // block 881423's own nonce checks the whole job layout.
        let template = fixed_template(GeneralPurposeBits::none());
        let work = Work::new(
            template,
            None,
            *block::MERKLE_ROOT,
            block::TIME,
            vec![*block::VERSION],
        );
        let mut chain = SimChain::new(1);
        chain.nonce_window = block::NONCE - 8..block::NONCE + 8;
        chain.zero_bits = 64;
        chain.receive(&work.frame(0x20));

        assert_eq!(
            chain.pop_response().map(decode),
            Some(Response::Nonce {
                nonce: block::NONCE,
                work_id: 0x20,
                solution: 0,
            })
        );
        assert_eq!(chain.pop_response(), None);
    }

    #[test]
    fn reports_midstate_index_and_valid_hashes() {
        let template = fixed_template(GeneralPurposeBits::full());
        let mut builder = WorkBuilder::new(&task_for(template), MidstateCount::Four).unwrap();
        let work = builder.next_work().unwrap();
        let mut chain = SimChain::new(1);
        chain.receive(&work.frame(0x40));

        let mut seen = 0;
        while let Some(frame) = chain.pop_response() {
            let Response::Nonce { nonce, work_id, .. } = decode(frame) else {
                panic!("expected nonce");
            };
            let midstate = (work_id - 0x40) as usize;
            let hash = work.header(midstate, nonce).unwrap().block_hash();
            assert!(leading_zero_bits(hash.as_byte_array()) >= DEFAULT_SIM_ZERO_BITS);
            seen += 1;
        }
        // 4 * 2048 hashes at 1 in 256 gives about 32 nonces.
        assert!(seen > 5, "only {seen} nonces");
    }
}
