//! Jobs for BM1387 chips: midstates, frames and the host-side rolling that
//! feeds them.
//!
//! The BM1387 does not see the block header. It gets the SHA-256 state
//! after the header's first 64 bytes (the midstate) and the 12 bytes after
//! them (the end of the merkle root, the time and the bits), and searches
//! nonces. With AsicBoost it gets up to four midstates that share those 12
//! bytes, one for each of four block versions, and hashes them in parallel.
//!
//! The chips run out of nonces every few milliseconds, so the host must
//! make hundreds of jobs per second per chain. [`WorkBuilder`] makes them
//! from a [`HashTask`] by rolling the version bits the pool allows, then
//! the extranonce, then (for jobs with a fixed merkle root) the time.

use std::sync::Arc;

use bitcoin::block::{Header as BlockHeader, Version};
use bitcoin::consensus::serialize;
use bitcoin::hash_types::TxMerkleNode;
use bitcoin::hashes::{Hash, HashEngine, sha256};
use thiserror::Error;

use crate::asic::bm13xx::crc::crc16;
use crate::asic::hash_thread::HashTask;
use crate::job_source::{
    Extranonce, ExtranonceIter, GeneralPurposeBits, JobTemplate, MerkleRootKind,
};

/// How many midstates each job carries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidstateCount {
    One = 1,
    Two = 2,
    Four = 4,
}

impl MidstateCount {
    pub const fn count(self) -> usize {
        self as usize
    }

    /// Bits of the work id that the chip uses for the midstate index.
    pub const fn log2(self) -> u32 {
        (self as u32).trailing_zeros()
    }

    /// The most midstates a version mask lets one job carry.
    pub fn for_mask(mask: GeneralPurposeBits) -> Self {
        match mask.to_u16().count_ones() {
            0 => MidstateCount::One,
            1 => MidstateCount::Two,
            _ => MidstateCount::Four,
        }
    }
}

/// SHA-256 state words H0..H7 after the first 64 bytes of a header.
pub type Midstate = [u32; 8];

/// Computes the midstate of a block header.
pub fn midstate(header: &BlockHeader) -> Midstate {
    let bytes = serialize(header);
    let mut engine = sha256::HashEngine::default();
    engine.input(&bytes[..64]);
    let state = engine.midstate().to_byte_array();
    let mut words = [0u32; 8];
    for (word, chunk) in words.iter_mut().zip(state.chunks_exact(4)) {
        *word = u32::from_be_bytes(chunk.try_into().expect("4-byte chunk"));
    }
    words
}

/// One job for a chain, with what the host needs to turn a nonce back into
/// a full header.
#[derive(Clone, Debug)]
pub struct Work {
    /// Template the job came from.
    pub template: Arc<JobTemplate>,
    /// Extranonce that made the merkle root, if the job rolls one.
    pub extranonce: Option<Extranonce>,
    pub merkle_root: TxMerkleNode,
    pub ntime: u32,
    /// Block version behind each midstate, in midstate order.
    pub versions: Vec<Version>,
    pub midstates: Vec<Midstate>,
}

impl Work {
    /// Makes a job for one header per version.
    pub fn new(
        template: Arc<JobTemplate>,
        extranonce: Option<Extranonce>,
        merkle_root: TxMerkleNode,
        ntime: u32,
        versions: Vec<Version>,
    ) -> Self {
        let midstates = versions
            .iter()
            .map(|&version| {
                midstate(&BlockHeader {
                    version,
                    prev_blockhash: template.prev_blockhash,
                    merkle_root,
                    time: ntime,
                    bits: template.bits,
                    nonce: 0,
                })
            })
            .collect();
        Self {
            template,
            extranonce,
            merkle_root,
            ntime,
            versions,
            midstates,
        }
    }

    /// Header for a nonce found on one of this job's midstates.
    pub fn header(&self, midstate_index: usize, nonce: u32) -> Option<BlockHeader> {
        Some(BlockHeader {
            version: *self.versions.get(midstate_index)?,
            prev_blockhash: self.template.prev_blockhash,
            merkle_root: self.merkle_root,
            time: self.ntime,
            bits: self.template.bits,
            nonce,
        })
    }

    /// Last four bytes of the merkle root as a little-endian word, the
    /// first word of the header's second SHA-256 block.
    pub fn merkle_tail(&self) -> u32 {
        let root = self.merkle_root.to_byte_array();
        u32::from_le_bytes([root[28], root[29], root[30], root[31]])
    }

    pub fn nbits(&self) -> u32 {
        self.template.bits.to_consensus()
    }

    pub fn midstate_count(&self) -> MidstateCount {
        match self.midstates.len() {
            1 => MidstateCount::One,
            2 => MidstateCount::Two,
            4 => MidstateCount::Four,
            n => unreachable!("job with {n} midstates"),
        }
    }

    /// The job as it goes to the chips over the wire.
    ///
    /// `work_id` is the 7-bit id the chips return with each nonce; its low
    /// bits must be zero for the midstate index to fit.
    pub fn frame(&self, work_id: u8) -> Vec<u8> {
        let count = self.midstates.len();
        let len = 4 + 4 + 12 + 32 * count + 2;
        let mut frame = Vec::with_capacity(len);
        frame.push(0x21);
        frame.push(len as u8);
        frame.push(work_id & 0x7f);
        frame.push(count as u8);
        frame.extend_from_slice(&[0; 4]);
        frame.extend_from_slice(&self.nbits().to_le_bytes());
        frame.extend_from_slice(&self.ntime.to_le_bytes());
        frame.extend_from_slice(&self.merkle_tail().to_le_bytes());
        for midstate in &self.midstates {
            for word in midstate.iter().rev() {
                frame.extend_from_slice(&word.to_be_bytes());
            }
        }
        let crc = crc16(&frame);
        frame.extend_from_slice(&crc.to_be_bytes());
        frame
    }

    /// The job as words for the WORK_TX FIFO of the Braiins S9 FPGA core,
    /// which adds the command byte, length, midstate count and CRC itself.
    pub fn fpga_words(&self, ext_work_id: u16) -> Vec<u32> {
        let mut words = Vec::with_capacity(4 + 8 * self.midstates.len());
        words.push(ext_work_id as u32);
        words.push(self.nbits());
        words.push(self.ntime);
        words.push(self.merkle_tail());
        for midstate in &self.midstates {
            words.extend(midstate.iter().rev());
        }
        words
    }
}

/// Makes a stream of jobs from one task.
///
/// Rolls the version bits in the template's mask, one value per midstate,
/// then moves to the next extranonce. A job with a fixed merkle root rolls
/// the time instead, up to [`WorkBuilder::MAX_NTIME_ROLL`] seconds ahead.
pub struct WorkBuilder {
    template: Arc<JobTemplate>,
    midstates: MidstateCount,
    extranonces: Option<ExtranonceIter>,
    extranonce: Option<Extranonce>,
    merkle_root: TxMerkleNode,
    ntime: u32,
    /// Next value to spread over the version mask.
    version_counter: u32,
}

impl WorkBuilder {
    /// Seconds a fixed-merkle-root job may roll its time forward.
    pub const MAX_NTIME_ROLL: u32 = 60;

    pub fn new(task: &HashTask, midstates: MidstateCount) -> Result<Self, WorkError> {
        let template = task.template.clone();
        let mask_bits = template.version.gp_bits_mask().to_u16().count_ones();
        if (midstates.count() as u32) > 1 << mask_bits {
            return Err(WorkError::NotEnoughVersionBits {
                midstates: midstates.count(),
                mask: template.version.gp_bits_mask(),
            });
        }

        let (extranonces, extranonce, merkle_root) = match &template.merkle_root {
            MerkleRootKind::Fixed(root) => (None, None, *root),
            MerkleRootKind::Computed(_) => {
                // The scheduler starts each task at the start of its range.
                let mut iter = task
                    .extranonce_range
                    .as_ref()
                    .ok_or(WorkError::NoExtranonce)?
                    .iter();
                let first = iter.next().ok_or(WorkError::Exhausted)?;
                let root = template
                    .compute_merkle_root(&first)
                    .map_err(|e| WorkError::MerkleRoot(e.to_string()))?;
                (Some(iter), Some(first), root)
            }
        };

        Ok(Self {
            template,
            midstates,
            extranonces,
            extranonce,
            merkle_root,
            ntime: task.ntime,
            version_counter: 0,
        })
    }

    pub fn midstates(&self) -> MidstateCount {
        self.midstates
    }

    /// Extranonce behind the jobs being made now.
    pub fn current_extranonce(&self) -> Option<Extranonce> {
        self.extranonce
    }

    /// Next job, or `None` once the task's search space is used up.
    pub fn next_work(&mut self) -> Option<Work> {
        let mask = self.template.version.gp_bits_mask();
        let space = 1u32 << mask.to_u16().count_ones();
        let count = self.midstates.count() as u32;

        if self.version_counter + count > space {
            self.advance_merkle_root()?;
            self.version_counter = 0;
        }

        let versions = (self.version_counter..self.version_counter + count)
            .map(|n| {
                let gp = GeneralPurposeBits::new(deposit(n, mask.to_u16()));
                gp.apply_to_version(self.template.version.base())
            })
            .collect();
        self.version_counter += count;

        Some(Work::new(
            self.template.clone(),
            self.extranonce,
            self.merkle_root,
            self.ntime,
            versions,
        ))
    }

    fn advance_merkle_root(&mut self) -> Option<()> {
        match &mut self.extranonces {
            Some(iter) => {
                let next = iter.next()?;
                self.merkle_root = self.template.compute_merkle_root(&next).ok()?;
                self.extranonce = Some(next);
            }
            None => {
                if self.ntime >= self.template.time + Self::MAX_NTIME_ROLL {
                    return None;
                }
                self.ntime += 1;
            }
        }
        Some(())
    }
}

/// Spreads the low bits of `value` over the set bits of `mask`, lowest
/// first (the BMI2 `pdep` operation).
fn deposit(value: u32, mask: u16) -> u16 {
    let mut result = 0u16;
    let mut bit = 0;
    for position in 0..16 {
        if mask & (1 << position) != 0 {
            if value & (1 << bit) != 0 {
                result |= 1 << position;
            }
            bit += 1;
        }
    }
    result
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WorkError {
    #[error("{midstates} midstates need more version bits than mask {mask} allows")]
    NotEnoughVersionBits {
        midstates: usize,
        mask: GeneralPurposeBits,
    },
    #[error("task has no extranonce range to roll")]
    NoExtranonce,
    #[error("task's extranonce range is used up")]
    Exhausted,
    #[error("merkle root: {0}")]
    MerkleRoot(String),
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::job_source::VersionTemplate;
    use crate::job_source::test_blocks::block_881423 as block;
    use bitcoin::pow::Target;

    pub(crate) fn fixed_template(version_mask: GeneralPurposeBits) -> Arc<JobTemplate> {
        let base = Version::from_consensus(
            block::VERSION.to_consensus() & !((version_mask.to_u16() as i32) << 13),
        );
        Arc::new(JobTemplate {
            id: "881423".into(),
            prev_blockhash: *block::PREV_BLOCKHASH,
            version: VersionTemplate::new(base, version_mask).unwrap(),
            bits: *block::BITS,
            share_target: Target::MAX,
            time: block::TIME,
            merkle_root: MerkleRootKind::Fixed(*block::MERKLE_ROOT),
        })
    }

    #[test]
    fn midstate_matches_braiins_test_block() {
        // Block 171874 and its midstate from the Braiins OS test blocks.
        let header: BlockHeader = bitcoin::consensus::deserialize(&[
            0x01, 0x00, 0x00, 0x00, 0xb3, 0xae, 0xc1, 0x0c, 0xfb, 0x91, 0xd3, 0x9d, 0x00, 0x5f,
            0x1a, 0x1e, 0x2a, 0x12, 0x7a, 0x81, 0xe4, 0xaf, 0x24, 0x5f, 0xc0, 0xc4, 0xb6, 0xd0,
            0x88, 0x04, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x7e, 0x6e, 0xbb, 0xf2, 0x03, 0x5c,
            0xab, 0x93, 0x76, 0x13, 0x8a, 0x28, 0xef, 0x23, 0x1f, 0x05, 0x5f, 0xc9, 0xd6, 0x75,
            0x3f, 0xdb, 0x0f, 0x83, 0x09, 0xf3, 0xe9, 0xa0, 0x2f, 0xa7, 0x22, 0xce, 0x14, 0x26,
            0x67, 0x4f, 0x87, 0x32, 0x0b, 0x1a, 0x00, 0x01, 0x87, 0xa2,
        ])
        .unwrap();
        let expected =
            hex::decode("e48f544a9a3afa71451471134df6c35682b400254bfe0860c99876bf4679ba4e")
                .unwrap();
        let bytes: Vec<u8> = midstate(&header)
            .iter()
            .flat_map(|w| w.to_be_bytes())
            .collect();
        assert_eq!(bytes, expected);
    }

    #[test]
    fn frame_layout_and_crc() {
        let template = fixed_template(GeneralPurposeBits::none());
        let work = Work::new(
            template,
            None,
            *block::MERKLE_ROOT,
            block::TIME,
            vec![*block::VERSION],
        );
        let frame = work.frame(0x10);

        assert_eq!(frame.len(), 54);
        assert_eq!(&frame[..4], &[0x21, 0x36, 0x10, 0x01]);
        // nbits, ntime and the merkle tail in header order.
        assert_eq!(&frame[8..12], block::bits_bytes());
        assert_eq!(&frame[12..16], block::time_bytes());
        assert_eq!(&frame[16..20], &block::merkle_root_bytes()[28..32]);
        // Midstate words go H7 first.
        assert_eq!(&frame[20..24], &work.midstates[0][7].to_be_bytes());
        assert_eq!(frame[52..], crc16(&frame[..52]).to_be_bytes());
    }

    #[test]
    fn four_midstate_frame_length() {
        let template = fixed_template(GeneralPurposeBits::full());
        let mut builder = WorkBuilder::new(&task_for(template), MidstateCount::Four).unwrap();
        let work = builder.next_work().unwrap();
        assert_eq!(work.frame(0).len(), 150);
        assert_eq!(work.fpga_words(0).len(), 4 + 32);
    }

    #[test]
    fn builder_rolls_versions_then_time() {
        // A two-bit mask gives exactly one four-midstate job per ntime.
        let mask = GeneralPurposeBits::new(0b1001);
        let template = fixed_template(mask);
        let mut builder =
            WorkBuilder::new(&task_for(template.clone()), MidstateCount::Four).unwrap();

        let first = builder.next_work().unwrap();
        let gp: Vec<u16> = first
            .versions
            .iter()
            .map(|v| GeneralPurposeBits::from_version(*v).to_u16() & mask.to_u16())
            .collect();
        assert_eq!(gp, vec![0b0000, 0b0001, 0b1000, 0b1001]);
        assert_eq!(first.ntime, template.time);

        let second = builder.next_work().unwrap();
        assert_eq!(second.ntime, template.time + 1);
    }

    #[test]
    fn builder_stops_after_ntime_limit() {
        let template = fixed_template(GeneralPurposeBits::none());
        let mut builder = WorkBuilder::new(&task_for(template), MidstateCount::One).unwrap();
        let jobs = std::iter::from_fn(|| builder.next_work()).count();
        assert_eq!(jobs, WorkBuilder::MAX_NTIME_ROLL as usize + 1);
    }

    #[test]
    fn builder_refuses_midstates_without_version_bits() {
        let template = fixed_template(GeneralPurposeBits::none());
        assert!(matches!(
            WorkBuilder::new(&task_for(template), MidstateCount::Four),
            Err(WorkError::NotEnoughVersionBits { .. })
        ));
    }

    #[test]
    fn midstate_count_for_mask() {
        assert_eq!(
            MidstateCount::for_mask(GeneralPurposeBits::none()),
            MidstateCount::One
        );
        assert_eq!(
            MidstateCount::for_mask(GeneralPurposeBits::new(0x10)),
            MidstateCount::Two
        );
        assert_eq!(
            MidstateCount::for_mask(GeneralPurposeBits::full()),
            MidstateCount::Four
        );
    }

    #[test]
    fn deposit_spreads_bits() {
        assert_eq!(deposit(0b11, 0b1010), 0b1010);
        assert_eq!(deposit(0b01, 0b1010), 0b0010);
        assert_eq!(deposit(0b10, 0b1010), 0b1000);
    }

    #[test]
    fn header_reproduces_block_hash() {
        let template = fixed_template(GeneralPurposeBits::none());
        let work = Work::new(
            template,
            None,
            *block::MERKLE_ROOT,
            block::TIME,
            vec![*block::VERSION],
        );
        let header = work.header(0, block::NONCE).unwrap();
        assert_eq!(header.block_hash(), *block::BLOCK_HASH);
        assert_eq!(
            header.block_hash().to_byte_array(),
            block::BLOCK_HASH.to_byte_array()
        );
    }

    pub(crate) fn task_for(template: Arc<JobTemplate>) -> HashTask {
        let (share_tx, _share_rx) = tokio::sync::mpsc::channel(1);
        HashTask {
            ntime: template.time,
            template,
            extranonce_range: None,
            extranonce: None,
            share_target: Target::MAX,
            share_tx,
        }
    }
}
