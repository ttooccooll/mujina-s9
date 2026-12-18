//! Driver for the s9-io FPGA core that sits between the S9 control board's
//! CPU and its three hashboard chains.
//!
//! The Zynq on the S9 control board does not talk to the chips through a
//! UART the kernel knows about. Braiins OS loads an open (GPLv3) bitstream,
//! s9-io, that gives each chain four small register windows, exported to
//! userspace through UIO:
//!
//! - `chain<N>-common`: version, enable, midstate count, baud and the time
//!   between jobs.
//! - `chain<N>-cmd-rx`: both command FIFOs, for register reads and
//!   writes.
//! - `chain<N>-work-rx`: nonces the chips found, already CRC-checked.
//! - `chain<N>-work-tx`: jobs, which the core sends to the chips one every
//!   `WORK_TIME` ticks.
//!
//! The core frames the bytes itself: it adds CRC5 to commands and the
//! command byte, length, midstate count and CRC16 to jobs. It also widens
//! the 7-bit job id the chips echo back into a 16-bit "extended work id".
//!
//! [`FpgaChain`] drives one chain through the [`Mmio`] trait, so the same
//! code runs against the real windows ([`uio::UioMapping`]) and against
//! [`fake::FakeFpga`], which wraps the chain simulator for tests.
//!
//! Register layout is from the s9-io register map (`fpga-io/map.svd`) in
//! the Braiins OS sources; see `REFERENCE.md`.

use thiserror::Error;

use super::command::Command;
use super::work::{MidstateCount, Work};

/// Clock the core counts work time in. Older Braiins OS sources give
/// 50 MHz, but s9-io 1.0.2, the core Braiins OS 21.04 loads, runs at
/// 100 MHz: on a real S9 at 483 MHz its bosminer wrote `WORK_TIME`
/// 380,000 to 391,000, twice the 50 MHz figure.
pub const F_CLK_HZ: u32 = 100_000_000;

/// Clock the core's UART divides down to the baud rate: `baud = F_CLK / 8 /
/// (div + 1)`. bosminer on s9-io 1.0.2 sets divisor 0x6b for 115740 baud
/// and 0x07 for 1.5625 Mbaud.
pub const UART_CLK_HZ: u32 = F_CLK_HZ / 8;

/// Word-level access to one register window.
///
/// Offsets are in bytes and word-aligned. Reads take `&mut self` because
/// reading a FIFO register pops it.
pub trait Mmio: Send {
    fn read32(&mut self, offset: usize) -> u32;
    fn write32(&mut self, offset: usize, value: u32);
}

/// Register offsets and bits.
pub mod regs {
    /// `chain<N>-common`.
    pub mod common {
        pub const VERSION: usize = 0x00;
        pub const BUILD_ID: usize = 0x04;
        pub const CTRL: usize = 0x08;
        pub const STAT: usize = 0x0c;
        pub const BAUD: usize = 0x10;
        pub const WORK_TIME: usize = 0x14;
        pub const ERR_COUNTER: usize = 0x18;

        pub const CTRL_ERR_CNT_CLEAR: u32 = 1 << 0;
        pub const CTRL_MIDSTATE_SHIFT: u32 = 1;
        pub const CTRL_MIDSTATE_MASK: u32 = 0b11 << CTRL_MIDSTATE_SHIFT;
        pub const CTRL_ENABLE: u32 = 1 << 3;
        pub const CTRL_BM139X: u32 = 1 << 4;
    }

    /// `chain<N>-cmd-rx`: both command FIFOs.
    pub mod cmd {
        pub const RX_FIFO: usize = 0x00;
        pub const TX_FIFO: usize = 0x04;
        pub const CTRL: usize = 0x08;
        pub const STAT: usize = 0x0c;

        pub const CTRL_RST_RX: u32 = 1 << 0;
        pub const CTRL_RST_TX: u32 = 1 << 1;
        pub const CTRL_IRQ_EN: u32 = 1 << 2;

        pub const STAT_RX_EMPTY: u32 = 1 << 0;
        pub const STAT_RX_FULL: u32 = 1 << 1;
        pub const STAT_TX_EMPTY: u32 = 1 << 2;
        pub const STAT_TX_FULL: u32 = 1 << 3;
        pub const STAT_IRQ_PEND: u32 = 1 << 4;
    }

    /// `chain<N>-work-rx`.
    pub mod work_rx {
        pub const FIFO: usize = 0x00;
        pub const CTRL: usize = 0x08;
        pub const STAT: usize = 0x0c;

        pub const CTRL_RST_RX: u32 = 1 << 0;
        pub const CTRL_IRQ_EN: u32 = 1 << 2;

        pub const STAT_RX_EMPTY: u32 = 1 << 0;
        pub const STAT_RX_FULL: u32 = 1 << 1;
        pub const STAT_IRQ_PEND: u32 = 1 << 4;
    }

    /// `chain<N>-work-tx`.
    pub mod work_tx {
        pub const FIFO: usize = 0x04;
        pub const CTRL: usize = 0x08;
        pub const STAT: usize = 0x0c;
        pub const IRQ_THR: usize = 0x10;
        pub const LAST_ID: usize = 0x14;

        pub const CTRL_RST_TX: u32 = 1 << 1;
        pub const CTRL_IRQ_EN: u32 = 1 << 2;

        pub const STAT_TX_EMPTY: u32 = 1 << 2;
        pub const STAT_TX_FULL: u32 = 1 << 3;
        /// Set while the FIFO is below `IRQ_THR`, that is, has room for one
        /// more job of the biggest size.
        pub const STAT_IRQ_PEND: u32 = 1 << 4;

        /// FIFO depth in words.
        pub const FIFO_WORDS: u32 = 2048;
        /// Words in the biggest job, rounded up as Braiins OS does.
        pub const BIGGEST_JOB_WORDS: u32 = 200;
        /// Threshold under which a job is known to fit.
        pub const IRQ_THRESHOLD: u32 = FIFO_WORDS - BIGGEST_JOB_WORDS;
    }
}

/// Contents of the `VERSION` register.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FpgaVersion(pub u32);

impl FpgaVersion {
    /// The s9-io release Braiins OS shipped in its open sources: Antminer,
    /// model 9, version 1.0.0.
    pub const S9_IO_1_0_0: FpgaVersion = FpgaVersion(0x0090_1000);

    pub fn miner_type(self) -> u8 {
        (self.0 >> 28) as u8
    }
    pub fn model(self) -> u8 {
        (self.0 >> 20) as u8
    }
    pub fn major(self) -> u8 {
        ((self.0 >> 12) & 0xf) as u8
    }
    pub fn minor(self) -> u8 {
        ((self.0 >> 8) & 0xf) as u8
    }
    pub fn patch(self) -> u8 {
        self.0 as u8
    }

    /// Whether this is an s9-io core this driver can talk to: an Antminer
    /// S9 core of major version 1. Later minor versions are accepted, since
    /// newer Braiins OS releases may carry a newer bitstream.
    pub fn is_supported(self) -> bool {
        self.miner_type() == 0 && self.model() == 9 && self.major() == 1
    }
}

impl std::fmt::Display for FpgaVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "s9-io {}.{}.{} (type {}, model {})",
            self.major(),
            self.minor(),
            self.patch(),
            self.miner_type(),
            self.model()
        )
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum FpgaError {
    #[error("unsupported FPGA core {0}")]
    UnsupportedVersion(FpgaVersion),
    #[error("command FIFO stayed full")]
    CommandFifoFull,
    #[error("job has {got} midstates but the core is set for {configured}")]
    MidstateMismatch { got: usize, configured: usize },
    #[error("command response FIFO held half a response")]
    Framing,
}

/// A nonce as the core reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FpgaNonce {
    pub nonce: u32,
    /// Work id of the job, as passed to [`FpgaChain::send_job`].
    pub work_id: u16,
    /// Which midstate of the job the nonce belongs to.
    pub midstate_index: u8,
    /// The core's solution number (byte 4 of the chip's response).
    pub solution: u8,
}

/// Packs a work id and midstate index into the core's 16-bit id.
pub fn ext_work_id(work_id: u16, midstate_index: u8, midstates: MidstateCount) -> u16 {
    (work_id << midstates.log2()) | midstate_index as u16
}

/// Number of distinct work ids for a midstate count.
pub fn work_id_count(midstates: MidstateCount) -> usize {
    1 << (16 - midstates.log2())
}

/// Divisor for the core's `BAUD` register and the baud it actually gives.
pub fn baud_divisor(baud: u32) -> (u32, u32) {
    let div = ((UART_CLK_HZ as f64 / baud as f64).round() as u32).max(1) - 1;
    (div, UART_CLK_HZ / (div + 1))
}

/// `WORK_TIME` ticks for chips at `pll_hz`: 90% of the time a core takes to
/// sweep its share of the nonce space for every midstate.
pub fn work_time_ticks(midstates: MidstateCount, pll_hz: u64) -> u32 {
    let secs = 0.9 * (midstates.count() as f64 * (1u64 << 19) as f64) / pll_hz as f64;
    (secs * F_CLK_HZ as f64) as u32
}

/// The four register windows of one chain.
pub struct ChainWindows<M> {
    pub common: M,
    pub cmd: M,
    pub work_rx: M,
    pub work_tx: M,
}

/// One chain behind the s9-io core.
pub struct FpgaChain<M> {
    w: ChainWindows<M>,
    midstates: MidstateCount,
}

/// Spins on a full command FIFO before giving up. Commands are tiny and the
/// FIFO is 1024 words, so this only trips if the core is stuck.
const CMD_FULL_SPINS: u32 = 100_000;

impl<M: Mmio> FpgaChain<M> {
    pub fn new(windows: ChainWindows<M>, midstates: MidstateCount) -> Self {
        Self {
            w: windows,
            midstates,
        }
    }

    pub fn midstates(&self) -> MidstateCount {
        self.midstates
    }

    pub fn version(&mut self) -> FpgaVersion {
        FpgaVersion(self.w.common.read32(regs::common::VERSION))
    }

    /// Unix time the bitstream was built.
    pub fn build_id(&mut self) -> u32 {
        self.w.common.read32(regs::common::BUILD_ID)
    }

    /// Resets the core and its FIFOs and sets the midstate count, as Braiins
    /// OS does: disable, enable, check the version, reset each FIFO, then
    /// enable its interrupt.
    pub fn init(&mut self) -> Result<FpgaVersion, FpgaError> {
        use regs::*;
        self.disable();
        let ctrl = common::CTRL_ENABLE
            | ((self.midstates.log2()) << common::CTRL_MIDSTATE_SHIFT) & common::CTRL_MIDSTATE_MASK;
        self.w.common.write32(common::CTRL, ctrl);

        let version = self.version();
        if !version.is_supported() {
            self.disable();
            return Err(FpgaError::UnsupportedVersion(version));
        }

        self.w
            .cmd
            .write32(cmd::CTRL, cmd::CTRL_RST_RX | cmd::CTRL_RST_TX);
        self.w.cmd.write32(cmd::CTRL, cmd::CTRL_IRQ_EN);

        self.w.work_rx.write32(work_rx::CTRL, work_rx::CTRL_RST_RX);
        self.w.work_rx.write32(work_rx::CTRL, work_rx::CTRL_IRQ_EN);

        self.w
            .work_tx
            .write32(work_tx::IRQ_THR, work_tx::IRQ_THRESHOLD);
        self.w.work_tx.write32(work_tx::CTRL, work_tx::CTRL_RST_TX);
        self.w.work_tx.write32(work_tx::CTRL, work_tx::CTRL_IRQ_EN);

        self.clear_error_count();
        Ok(version)
    }

    /// Stops the core. Jobs in the FIFO stay there until the next reset.
    pub fn disable(&mut self) {
        let ctrl = self.w.common.read32(regs::common::CTRL);
        self.w
            .common
            .write32(regs::common::CTRL, ctrl & !regs::common::CTRL_ENABLE);
    }

    pub fn is_enabled(&mut self) -> bool {
        self.w.common.read32(regs::common::CTRL) & regs::common::CTRL_ENABLE != 0
    }

    /// Sets the core's side of the serial link. Change the chips first.
    pub fn set_baud_divisor(&mut self, divisor: u32) {
        self.w.common.write32(regs::common::BAUD, divisor);
    }

    pub fn baud_divisor(&mut self) -> u32 {
        self.w.common.read32(regs::common::BAUD)
    }

    /// Sets the time between jobs, in [`F_CLK_HZ`] ticks.
    pub fn set_work_time(&mut self, ticks: u32) {
        self.w.common.write32(regs::common::WORK_TIME, ticks);
    }

    pub fn work_time(&mut self) -> u32 {
        self.w.common.read32(regs::common::WORK_TIME)
    }

    /// Responses the core dropped for a bad CRC since the last clear.
    pub fn error_count(&mut self) -> u32 {
        self.w.common.read32(regs::common::ERR_COUNTER)
    }

    pub fn clear_error_count(&mut self) {
        let ctrl = self.w.common.read32(regs::common::CTRL);
        self.w
            .common
            .write32(regs::common::CTRL, ctrl | regs::common::CTRL_ERR_CNT_CLEAR);
        self.w
            .common
            .write32(regs::common::CTRL, ctrl & !regs::common::CTRL_ERR_CNT_CLEAR);
    }

    /// Queues a command. The core adds the CRC.
    pub fn send_command(&mut self, command: &Command) -> Result<(), FpgaError> {
        let payload = command.payload();
        let bytes = payload.as_slice();
        // Every BM1387 command payload is 4 or 8 bytes; the core needs whole
        // words.
        debug_assert_eq!(bytes.len() % 4, 0, "command payload not word aligned");
        for chunk in bytes.chunks(4) {
            let mut word = [0u8; 4];
            word[..chunk.len()].copy_from_slice(chunk);
            self.wait_cmd_not_full()?;
            self.w
                .cmd
                .write32(regs::cmd::TX_FIFO, u32::from_le_bytes(word));
        }
        Ok(())
    }

    fn wait_cmd_not_full(&mut self) -> Result<(), FpgaError> {
        for _ in 0..CMD_FULL_SPINS {
            if self.w.cmd.read32(regs::cmd::STAT) & regs::cmd::STAT_TX_FULL == 0 {
                return Ok(());
            }
            std::hint::spin_loop();
        }
        Err(FpgaError::CommandFifoFull)
    }

    /// Whether every queued command has gone out on the wire.
    pub fn commands_sent(&mut self) -> bool {
        self.w.cmd.read32(regs::cmd::STAT) & regs::cmd::STAT_TX_EMPTY != 0
    }

    /// Takes the next register read reply, if one has arrived. Returns the
    /// register value. The core has already checked the CRC.
    pub fn try_recv_register(&mut self) -> Result<Option<u32>, FpgaError> {
        if self.w.cmd.read32(regs::cmd::STAT) & regs::cmd::STAT_RX_EMPTY != 0 {
            return Ok(None);
        }
        let first = self.w.cmd.read32(regs::cmd::RX_FIFO);
        if self.w.cmd.read32(regs::cmd::STAT) & regs::cmd::STAT_RX_EMPTY != 0 {
            return Err(FpgaError::Framing);
        }
        let _second = self.w.cmd.read32(regs::cmd::RX_FIFO);
        // Bytes 0..4 of the response, big-endian, are the register value.
        Ok(Some(u32::from_be_bytes(first.to_le_bytes())))
    }

    /// Whether the job FIFO has room for one more job.
    pub fn has_room_for_job(&mut self) -> bool {
        self.w.work_tx.read32(regs::work_tx::STAT) & regs::work_tx::STAT_IRQ_PEND != 0
    }

    /// Whether the job FIFO has run dry, meaning the chips are idle.
    pub fn job_fifo_empty(&mut self) -> bool {
        self.w.work_tx.read32(regs::work_tx::STAT) & regs::work_tx::STAT_TX_EMPTY != 0
    }

    /// Queues a job. Call only when [`has_room_for_job`](Self::has_room_for_job).
    pub fn send_job(&mut self, work: &Work, work_id: u16) -> Result<(), FpgaError> {
        if work.midstate_count() != self.midstates {
            return Err(FpgaError::MidstateMismatch {
                got: work.midstate_count().count(),
                configured: self.midstates.count(),
            });
        }
        let id = ext_work_id(work_id, 0, self.midstates);
        for word in work.fpga_words(id) {
            self.w.work_tx.write32(regs::work_tx::FIFO, word);
        }
        Ok(())
    }

    /// Queues one of the jobs Braiins OS sends at bring-up, one per core,
    /// before lowering the voltage: all-zero midstates with nBits and the
    /// merkle tail all ones. Bitmain's firmware does the same and calls it
    /// "open core". Nonces from these jobs carry no meaning.
    pub fn send_open_core_job(&mut self, work_id: u16) {
        let id = ext_work_id(work_id, 0, self.midstates);
        let words = [id as u32, u32::MAX, 0, u32::MAX]
            .into_iter()
            .chain(std::iter::repeat_n(0, 8 * self.midstates.count()));
        for word in words {
            self.w.work_tx.write32(regs::work_tx::FIFO, word);
        }
    }

    /// Words one job takes in the job FIFO.
    pub fn job_words(&self) -> u32 {
        4 + 8 * self.midstates.count() as u32
    }

    /// Sets how many jobs may wait in the FIFO before
    /// [`has_room_for_job`](Self::has_room_for_job) says no.
    ///
    /// Braiins OS lets the FIFO fill to 2048 minus 200 words, about 51
    /// four-midstate jobs or 150 ms of work at 650 MHz. Every queued job
    /// is wasted when the pool sends a new block, so a shorter queue means
    /// fewer stale shares, as long as the host refills it in time.
    pub fn set_job_queue_depth(&mut self, jobs: u32) {
        let words = (jobs.max(2) * self.job_words()).min(regs::work_tx::IRQ_THRESHOLD);
        self.w.work_tx.write32(regs::work_tx::IRQ_THR, words);
    }

    /// Drops every job still waiting in the FIFO, so new work starts with
    /// the next job period instead of after the queue drains.
    pub fn flush_jobs(&mut self) {
        self.w.work_tx.write32(
            regs::work_tx::CTRL,
            regs::work_tx::CTRL_RST_TX | regs::work_tx::CTRL_IRQ_EN,
        );
        self.w
            .work_tx
            .write32(regs::work_tx::CTRL, regs::work_tx::CTRL_IRQ_EN);
    }

    /// Extended id of the last job the core sent to the chips.
    pub fn last_sent_ext_id(&mut self) -> u32 {
        self.w.work_tx.read32(regs::work_tx::LAST_ID)
    }

    /// Takes the next nonce, if one has arrived.
    pub fn try_recv_nonce(&mut self) -> Option<FpgaNonce> {
        if self.w.work_rx.read32(regs::work_rx::STAT) & regs::work_rx::STAT_RX_EMPTY != 0 {
            return None;
        }
        let nonce = self.w.work_rx.read32(regs::work_rx::FIFO);
        let info = self.w.work_rx.read32(regs::work_rx::FIFO);
        let ext = ((info >> 8) & 0xffff) as u16;
        let shift = self.midstates.log2();
        Some(FpgaNonce {
            nonce,
            work_id: ext >> shift,
            midstate_index: (ext & ((1 << shift) - 1)) as u8,
            solution: info as u8,
        })
    }

    pub fn windows_mut(&mut self) -> &mut ChainWindows<M> {
        &mut self.w
    }
}

#[cfg(target_os = "linux")]
pub mod uio {
    //! The real register windows, mapped from `/dev/uioN`.

    use std::fs::{self, File, OpenOptions};
    use std::io;
    use std::num::NonZeroUsize;
    use std::os::unix::fs::OpenOptionsExt;
    use std::path::Path;
    use std::ptr::NonNull;

    use nix::sys::mman::{MapFlags, ProtFlags, mmap, munmap};

    use super::{ChainWindows, Mmio};

    /// One UIO device's first memory map.
    pub struct UioMapping {
        ptr: NonNull<u32>,
        len: usize,
        _file: File,
    }

    // SAFETY: the mapping is device memory owned by this value alone, and
    // all access goes through `&mut self`.
    unsafe impl Send for UioMapping {}

    impl UioMapping {
        /// Maps the UIO device whose `name` attribute is `name`.
        pub fn open_by_name(name: &str) -> io::Result<Self> {
            Self::open_in(Path::new("/sys/class/uio"), Path::new("/dev"), name)
        }

        fn open_in(sys: &Path, dev: &Path, name: &str) -> io::Result<Self> {
            let uio = find_by_name(sys, name)?;
            let size_text = fs::read_to_string(sys.join(&uio).join("maps/map0/size"))?;
            let len = parse_hex(&size_text)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "bad UIO map size"))?;
            let len = NonZeroUsize::new(len)
                .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "empty UIO map"))?;

            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .custom_flags(nix::libc::O_SYNC)
                .open(dev.join(&uio))?;

            // SAFETY: mapping a device file; map 0 of a UIO device is at
            // offset 0.
            let ptr = unsafe {
                mmap(
                    None,
                    len,
                    ProtFlags::PROT_READ | ProtFlags::PROT_WRITE,
                    MapFlags::MAP_SHARED,
                    &file,
                    0,
                )
            }
            .map_err(io::Error::from)?;

            Ok(Self {
                ptr: ptr.cast(),
                len: len.get(),
                _file: file,
            })
        }

        fn check(&self, offset: usize) {
            assert!(
                offset.is_multiple_of(4) && offset + 4 <= self.len,
                "register offset {offset:#x} outside window"
            );
        }
    }

    impl Mmio for UioMapping {
        fn read32(&mut self, offset: usize) -> u32 {
            self.check(offset);
            // SAFETY: in bounds and aligned, checked above.
            unsafe { self.ptr.add(offset / 4).read_volatile() }
        }

        fn write32(&mut self, offset: usize, value: u32) {
            self.check(offset);
            // SAFETY: in bounds and aligned, checked above.
            unsafe { self.ptr.add(offset / 4).write_volatile(value) }
        }
    }

    impl Drop for UioMapping {
        fn drop(&mut self) {
            // SAFETY: unmapping exactly what `open_in` mapped.
            let _ = unsafe { munmap(self.ptr.cast(), self.len) };
        }
    }

    fn find_by_name(sys: &Path, name: &str) -> io::Result<String> {
        for entry in fs::read_dir(sys)? {
            let entry = entry?;
            let dev = entry.file_name().to_string_lossy().into_owned();
            if let Ok(found) = fs::read_to_string(entry.path().join("name"))
                && found.trim() == name
            {
                return Ok(dev);
            }
        }
        Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no UIO device named {name}"),
        ))
    }

    fn parse_hex(text: &str) -> Option<usize> {
        let text = text.trim();
        let digits = text.strip_prefix("0x").unwrap_or(text);
        usize::from_str_radix(digits, 16).ok()
    }

    impl ChainWindows<UioMapping> {
        /// Maps the windows of chain `chain` (6, 7 or 8 on an S9, named
        /// after the connector each hashboard plugs into).
        pub fn open(chain: u8) -> io::Result<Self> {
            let open = |kind: &str| UioMapping::open_by_name(&format!("chain{chain}-{kind}"));
            Ok(Self {
                common: open("common")?,
                cmd: open("cmd-rx")?,
                work_rx: open("work-rx")?,
                work_tx: open("work-tx")?,
            })
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn parses_map_size() {
            assert_eq!(parse_hex("0x00001000\n"), Some(0x1000));
            assert_eq!(parse_hex("1000"), Some(0x1000));
            assert_eq!(parse_hex("zz"), None);
        }

        #[test]
        fn finds_device_by_name() {
            let dir = std::env::temp_dir().join(format!("mujina-uio-{}", std::process::id()));
            for (dev, name) in [("uio0", "chain6-common"), ("uio3", "chain8-work-tx")] {
                fs::create_dir_all(dir.join(dev)).unwrap();
                fs::write(dir.join(dev).join("name"), format!("{name}\n")).unwrap();
            }
            let found = find_by_name(&dir, "chain8-work-tx");
            let missing = find_by_name(&dir, "chain7-common");
            fs::remove_dir_all(&dir).unwrap();
            assert_eq!(found.unwrap(), "uio3");
            assert!(missing.is_err());
        }
    }
}

pub mod fake {
    //! A software s9-io core in front of a [`SimChain`], for tests.
    //!
    //! It behaves the way the real core does at the register level: it
    //! gathers command words, adds the CRC5 and hands the frame to the
    //! chain; it builds wire job frames from the work words and the
    //! midstate count in `CTRL`; it routes register replies to the command
    //! FIFO and nonces to the work FIFO, widening the 7-bit job id the
    //! chips return to the 16-bit id the job was sent with.

    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex, MutexGuard};
    use std::time::{Duration, Instant};

    use super::super::response::{RESPONSE_LEN, Response};
    use super::super::sim::SimChain;
    use super::{ChainWindows, FpgaVersion, Mmio, UART_CLK_HZ, regs};
    use crate::asic::bm13xx::crc::{crc5, crc16};

    #[derive(Clone, Copy, Debug)]
    enum Window {
        Common,
        Cmd,
        WorkRx,
        WorkTx,
    }

    /// State shared by the four windows.
    pub struct FakeState {
        pub sim: SimChain,
        pub version: u32,
        pub build_id: u32,
        pub ctrl: u32,
        pub baud: u32,
        pub work_time: u32,
        pub err_counter: u32,
        pub irq_thr: u32,
        /// When false the job FIFO reports no room, to test back-pressure.
        pub job_room: bool,
        /// Jobs the core handed to the chain.
        pub jobs_sent: u64,
        /// Jobs written while the core was disabled, dropped.
        pub jobs_dropped: u64,
        /// Command frames lost because the core and the chips were at
        /// different baud rates.
        pub garbled_frames: u64,
        /// Time between jobs in place of `WORK_TIME`, to run tests faster
        /// than real chips.
        pub job_period: Option<Duration>,
        /// Release command frames one per `WORK_TIME` period, as the real
        /// core does, instead of at once. A frame goes out at the baud
        /// the core has when its turn comes.
        pub pace_commands: bool,
        cmd_queue: VecDeque<Vec<u8>>,
        last_cmd: Instant,
        cmd_tx: Vec<u8>,
        cmd_rx: VecDeque<u32>,
        work_tx: Vec<u32>,
        /// Whole jobs waiting for their turn, as wire frames with their
        /// extended ids and size in FIFO words.
        queue: VecDeque<(u16, Vec<u8>, u32)>,
        /// When the job at the head of the queue started.
        last_job: Instant,
        work_rx: VecDeque<u32>,
        /// Extended ids of recent jobs, newest last.
        recent_ids: VecDeque<u16>,
        last_id: u32,
    }

    impl FakeState {
        fn midstates(&self) -> usize {
            1 << ((self.ctrl & regs::common::CTRL_MIDSTATE_MASK)
                >> regs::common::CTRL_MIDSTATE_SHIFT)
        }

        fn enabled(&self) -> bool {
            self.ctrl & regs::common::CTRL_ENABLE != 0
        }

        /// Whether the core's UART is within 5% of the chips' baud, as a
        /// real UART needs to read the other side.
        fn link_matches(&self) -> bool {
            let core = UART_CLK_HZ / (self.baud + 1);
            let chips = self.sim.baud();
            core.abs_diff(chips) * 20 <= chips
        }

        fn push_cmd_word(&mut self, word: u32) {
            self.cmd_tx.extend_from_slice(&word.to_le_bytes());
            loop {
                let Some(&len) = self.cmd_tx.get(1) else {
                    return;
                };
                // The length byte counts the CRC the core adds.
                let payload_len = (len as usize).saturating_sub(1).max(2);
                let padded = payload_len.div_ceil(4) * 4;
                if self.cmd_tx.len() < padded {
                    return;
                }
                let frame: Vec<u8> = self.cmd_tx.drain(..padded).take(payload_len).collect();
                if self.pace_commands {
                    if self.cmd_queue.is_empty() {
                        self.last_cmd = Instant::now();
                    }
                    self.cmd_queue.push_back(frame);
                    self.run_due_cmds();
                } else {
                    self.send_cmd(frame);
                }
            }
        }

        fn send_cmd(&mut self, mut frame: Vec<u8>) {
            if !self.link_matches() {
                self.garbled_frames += 1;
                return;
            }
            frame.push(crc5(&frame));
            self.sim.link_baud = Some(UART_CLK_HZ / (self.baud + 1));
            self.sim.receive(&frame);
            self.route_responses();
        }

        /// Sends the command frames whose `WORK_TIME` slot has come.
        fn run_due_cmds(&mut self) {
            let period = Duration::from_nanos(self.work_time.max(1) as u64 * 10);
            while !self.cmd_queue.is_empty() && self.last_cmd.elapsed() >= period {
                self.last_cmd += period;
                let frame = self.cmd_queue.pop_front().unwrap();
                self.send_cmd(frame);
            }
        }

        fn push_work_word(&mut self, word: u32) {
            if !self.enabled() {
                self.work_tx.clear();
                self.jobs_dropped += 1;
                return;
            }
            self.work_tx.push(word);
            let count = self.midstates();
            if self.work_tx.len() < 4 + 8 * count {
                return;
            }
            let words: Vec<u32> = self.work_tx.drain(..).collect();
            let size = words.len() as u32;
            let ext = words[0] as u16;
            let len = 20 + 32 * count + 2;
            let mut frame = Vec::with_capacity(len);
            frame.extend_from_slice(&[0x21, len as u8, (ext & 0x7f) as u8, count as u8]);
            frame.extend_from_slice(&[0; 4]);
            for word in &words[1..4] {
                frame.extend_from_slice(&word.to_le_bytes());
            }
            for word in &words[4..] {
                frame.extend_from_slice(&word.to_be_bytes());
            }
            let crc = crc16(&frame);
            frame.extend_from_slice(&crc.to_be_bytes());

            if self.queue.is_empty() {
                self.last_job = Instant::now();
            }
            self.queue.push_back((ext, frame, size));
            self.run_due_jobs();
        }

        /// Hands the chain every job whose turn has come. With `WORK_TIME`
        /// unset, jobs go out as soon as they are written.
        fn run_due_jobs(&mut self) {
            if !self.enabled() {
                return;
            }
            let period = self
                .job_period
                .unwrap_or(Duration::from_nanos(self.work_time as u64 * 10));
            while !self.queue.is_empty() {
                if !period.is_zero() {
                    if self.last_job.elapsed() < period {
                        return;
                    }
                    self.last_job += period;
                }
                let (ext, frame, _) = self.queue.pop_front().unwrap();
                self.recent_ids.push_back(ext);
                if self.recent_ids.len() > 128 {
                    self.recent_ids.pop_front();
                }
                self.last_id = ext as u32;
                self.jobs_sent += 1;
                self.sim.receive(&frame);
                self.route_responses();
            }
            self.last_job = Instant::now();
        }

        fn queued_words(&self) -> u32 {
            self.queue.iter().map(|(_, _, size)| size).sum::<u32>() + self.work_tx.len() as u32
        }

        fn route_responses(&mut self) {
            while let Some(bytes) = self.sim.pop_response() {
                match Response::decode(&bytes) {
                    Ok(Response::Register { .. }) => self.push_cmd_response(&bytes),
                    Ok(Response::Nonce {
                        nonce,
                        work_id,
                        solution,
                    }) => self.push_nonce(nonce, work_id, solution),
                    Err(_) => self.err_counter += 1,
                }
            }
        }

        fn push_cmd_response(&mut self, bytes: &[u8; RESPONSE_LEN]) {
            let first = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            let second = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], 0]);
            self.cmd_rx.push_back(first);
            self.cmd_rx.push_back(second);
        }

        fn push_nonce(&mut self, nonce: u32, wire_id: u8, solution: u8) {
            let mask = self.midstates() as u16 - 1;
            let base = wire_id as u16 & !mask & 0x7f;
            let Some(&ext) = self.recent_ids.iter().rev().find(|&&id| id & 0x7f == base) else {
                self.err_counter += 1;
                return;
            };
            let ext = ext | (wire_id as u16 & mask);
            self.work_rx.push_back(nonce);
            self.work_rx.push_back((ext as u32) << 8 | solution as u32);
        }
    }

    /// Handle to a fake core; clone it to inspect state from a test.
    #[derive(Clone)]
    pub struct FakeFpga {
        state: Arc<Mutex<FakeState>>,
    }

    impl FakeFpga {
        pub fn new(sim: SimChain) -> Self {
            Self {
                state: Arc::new(Mutex::new(FakeState {
                    sim,
                    version: FpgaVersion::S9_IO_1_0_0.0,
                    build_id: 1_600_000_000,
                    ctrl: 0,
                    baud: 0,
                    work_time: 0,
                    err_counter: 0,
                    irq_thr: 0,
                    job_room: true,
                    jobs_sent: 0,
                    jobs_dropped: 0,
                    garbled_frames: 0,
                    job_period: None,
                    pace_commands: false,
                    cmd_queue: VecDeque::new(),
                    last_cmd: Instant::now(),
                    cmd_tx: Vec::new(),
                    cmd_rx: VecDeque::new(),
                    work_tx: Vec::new(),
                    queue: VecDeque::new(),
                    last_job: Instant::now(),
                    work_rx: VecDeque::new(),
                    recent_ids: VecDeque::new(),
                    last_id: 0,
                })),
            }
        }

        pub fn state(&self) -> MutexGuard<'_, FakeState> {
            self.state.lock().unwrap()
        }

        pub fn windows(&self) -> ChainWindows<FakeWindow> {
            let window = |kind| FakeWindow {
                kind,
                state: self.state.clone(),
            };
            ChainWindows {
                common: window(Window::Common),
                cmd: window(Window::Cmd),
                work_rx: window(Window::WorkRx),
                work_tx: window(Window::WorkTx),
            }
        }
    }

    /// One register window of a [`FakeFpga`].
    pub struct FakeWindow {
        kind: Window,
        state: Arc<Mutex<FakeState>>,
    }

    impl Mmio for FakeWindow {
        fn read32(&mut self, offset: usize) -> u32 {
            let mut s = self.state.lock().unwrap();
            s.run_due_jobs();
            s.run_due_cmds();
            match (self.kind, offset) {
                (Window::Common, regs::common::VERSION) => s.version,
                (Window::Common, regs::common::BUILD_ID) => s.build_id,
                (Window::Common, regs::common::CTRL) => s.ctrl,
                (Window::Common, regs::common::BAUD) => s.baud,
                (Window::Common, regs::common::WORK_TIME) => s.work_time,
                (Window::Common, regs::common::ERR_COUNTER) => s.err_counter,
                (Window::Cmd, regs::cmd::RX_FIFO) => s.cmd_rx.pop_front().unwrap_or(0),
                (Window::Cmd, regs::cmd::STAT) => {
                    let mut stat = 0;
                    if s.cmd_queue.is_empty() {
                        stat |= regs::cmd::STAT_TX_EMPTY;
                    }
                    if s.cmd_rx.is_empty() {
                        stat |= regs::cmd::STAT_RX_EMPTY;
                    }
                    stat
                }
                (Window::WorkRx, regs::work_rx::FIFO) => s.work_rx.pop_front().unwrap_or(0),
                (Window::WorkRx, regs::work_rx::STAT) => {
                    if s.work_rx.is_empty() {
                        regs::work_rx::STAT_RX_EMPTY
                    } else {
                        0
                    }
                }
                (Window::WorkTx, regs::work_tx::STAT) => {
                    let mut stat = 0;
                    let queued = s.queued_words();
                    if queued == 0 {
                        stat |= regs::work_tx::STAT_TX_EMPTY;
                    }
                    if s.job_room && queued < s.irq_thr {
                        stat |= regs::work_tx::STAT_IRQ_PEND;
                    }
                    stat
                }
                (Window::WorkTx, regs::work_tx::IRQ_THR) => s.irq_thr,
                (Window::WorkTx, regs::work_tx::LAST_ID) => s.last_id,
                _ => 0,
            }
        }

        fn write32(&mut self, offset: usize, value: u32) {
            let mut s = self.state.lock().unwrap();
            match (self.kind, offset) {
                (Window::Common, regs::common::CTRL) => {
                    if value & regs::common::CTRL_ERR_CNT_CLEAR != 0 {
                        s.err_counter = 0;
                    }
                    s.ctrl = value & !regs::common::CTRL_ERR_CNT_CLEAR;
                }
                (Window::Common, regs::common::BAUD) => s.baud = value,
                (Window::Common, regs::common::WORK_TIME) => s.work_time = value,
                (Window::Cmd, regs::cmd::TX_FIFO) => s.push_cmd_word(value),
                (Window::Cmd, regs::cmd::CTRL) => {
                    if value & regs::cmd::CTRL_RST_RX != 0 {
                        s.cmd_rx.clear();
                    }
                    if value & regs::cmd::CTRL_RST_TX != 0 {
                        s.cmd_tx.clear();
                    }
                }
                (Window::WorkRx, regs::work_rx::CTRL) => {
                    if value & regs::work_rx::CTRL_RST_RX != 0 {
                        s.work_rx.clear();
                    }
                }
                (Window::WorkTx, regs::work_tx::FIFO) => s.push_work_word(value),
                (Window::WorkTx, regs::work_tx::CTRL) => {
                    if value & regs::work_tx::CTRL_RST_TX != 0 {
                        s.work_tx.clear();
                        s.queue.clear();
                    }
                }
                (Window::WorkTx, regs::work_tx::IRQ_THR) => s.irq_thr = value,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use bitcoin::hashes::Hash;

    use super::fake::FakeFpga;
    use super::*;
    use crate::asic::bm1387::command::{ChipAddress, Destination};
    use crate::asic::bm1387::register::{CHIP_ADDRESS, PLL_PARAMETER, Pll};
    use crate::asic::bm1387::sim::SimChain;
    use crate::asic::bm1387::work::WorkBuilder;
    use crate::asic::bm1387::work::tests::{fixed_template, task_for};
    use crate::job_source::GeneralPurposeBits;

    fn chain(chips: usize, midstates: MidstateCount) -> (FakeFpga, FpgaChain<fake::FakeWindow>) {
        let fake = FakeFpga::new(SimChain::new(chips));
        let mut chain = FpgaChain::new(fake.windows(), midstates);
        chain.init().unwrap();
        // Match the chips' reset baud, or nothing gets through.
        chain.set_baud_divisor(baud_divisor(115_740).0);
        (fake, chain)
    }

    #[test]
    fn nothing_gets_through_at_the_wrong_baud() {
        let (fake, mut chain) = chain(3, MidstateCount::One);
        chain.set_baud_divisor(baud_divisor(2 * 115_740).0);
        chain.send_command(&Command::ChainInactive).unwrap();
        assert_eq!(fake.state().garbled_frames, 1);
    }

    #[test]
    fn version_fields() {
        let v = FpgaVersion::S9_IO_1_0_0;
        assert_eq!(
            (v.miner_type(), v.model(), v.major(), v.minor(), v.patch()),
            (0, 9, 1, 0, 0)
        );
        assert!(v.is_supported());
        assert!(FpgaVersion(0x0090_1203).is_supported());
        assert!(!FpgaVersion(0x0090_2000).is_supported());
        assert!(!FpgaVersion(0x0170_1000).is_supported());
    }

    #[test]
    fn work_time_matches_braiins() {
        // Twice Braiins OS's old 50 MHz test value (36296 for one
        // midstate at 650 MHz), as the core now counts at 100 MHz.
        assert_eq!(work_time_ticks(MidstateCount::One, 650_000_000), 72_593);
        assert_eq!(work_time_ticks(MidstateCount::Four, 650_000_000), 290_374);
        // What bosminer wrote for chain 6 of a real S9 at 483.2 MHz.
        let ticks = work_time_ticks(MidstateCount::Four, 483_218_856);
        assert!((380_000..=391_000).contains(&ticks), "{ticks}");
    }

    #[test]
    fn baud_divisors() {
        // What bosminer on Braiins OS 21.04 writes to the core.
        assert_eq!(baud_divisor(115_740), (0x6b, 115_740));
        assert_eq!(baud_divisor(1_562_500), (0x07, 1_562_500));
    }

    #[test]
    fn ext_work_ids() {
        assert_eq!(ext_work_id(0x1235, 0, MidstateCount::One), 0x1235);
        assert_eq!(ext_work_id(0x048d, 1, MidstateCount::Four), 0x1235);
        assert_eq!(work_id_count(MidstateCount::Four), 16384);
    }

    #[test]
    fn init_sets_midstates_and_enables() {
        let (fake, mut chain) = chain(1, MidstateCount::Four);
        assert!(chain.is_enabled());
        assert_eq!(fake.state().ctrl, regs::common::CTRL_ENABLE | 2 << 1);
        assert_eq!(fake.state().irq_thr, 2048 - 200);
    }

    #[test]
    fn init_rejects_unknown_core() {
        let fake = FakeFpga::new(SimChain::new(1));
        fake.state().version = 0x0170_1000;
        let mut chain = FpgaChain::new(fake.windows(), MidstateCount::One);
        assert_eq!(
            chain.init(),
            Err(FpgaError::UnsupportedVersion(FpgaVersion(0x0170_1000)))
        );
        assert!(!chain.is_enabled());
    }

    #[test]
    fn commands_reach_the_chips_and_replies_come_back() {
        let (fake, mut chain) = chain(3, MidstateCount::One);
        chain.send_command(&Command::ChainInactive).unwrap();
        for i in 0..3 {
            chain
                .send_command(&Command::SetAddress(ChipAddress::from_index(i)))
                .unwrap();
        }
        let pll = Pll::for_frequency(650_000_000).unwrap();
        chain
            .send_command(&Command::WriteRegister {
                destination: Destination::All,
                register: PLL_PARAMETER,
                value: pll.to_register(),
            })
            .unwrap();
        chain
            .send_command(&Command::ReadRegister {
                destination: Destination::All,
                register: CHIP_ADDRESS,
            })
            .unwrap();

        assert_eq!(fake.state().sim.bad_frames, 0);
        for i in 0..3 {
            assert_eq!(
                fake.state().sim.register(i, PLL_PARAMETER),
                Some(pll.to_register())
            );
            let value = chain.try_recv_register().unwrap().unwrap();
            assert_eq!(value >> 16, 0x1387);
            assert_eq!(value as u8, ChipAddress::from_index(i).raw());
        }
        assert_eq!(chain.try_recv_register(), Ok(None));
    }

    fn jobs_round_trip(midstates: MidstateCount) {
        let (fake, mut chain) = chain(1, midstates);
        fake.state().sim.zero_bits = 4;
        let template = fixed_template(GeneralPurposeBits::full());
        let task = task_for(template);
        let mut builder = WorkBuilder::new(&task, midstates).unwrap();

        let mut jobs = Vec::new();
        for id in [7u16, 300, 301] {
            assert!(chain.has_room_for_job());
            let work = builder.next_work().unwrap();
            chain.send_job(&work, id).unwrap();
            jobs.push((id, work));
        }
        assert_eq!(fake.state().jobs_sent, 3);
        assert_eq!(fake.state().sim.bad_frames, 0);

        let mut found = 0;
        while let Some(n) = chain.try_recv_nonce() {
            let (_, work) = jobs.iter().find(|(id, _)| *id == n.work_id).unwrap();
            let header = work.header(n.midstate_index as usize, n.nonce).unwrap();
            let hash = header.block_hash().to_byte_array();
            // At least the sim's 4 leading zero bits, counted from the
            // most significant end of the hash as a number.
            assert_eq!(hash[31] >> 4, 0, "nonce {n:?} does not hash");
            found += 1;
        }
        assert!(found > 0, "no nonces came back");
    }

    #[test]
    fn jobs_round_trip_one_midstate() {
        jobs_round_trip(MidstateCount::One);
    }

    #[test]
    fn jobs_round_trip_four_midstates() {
        jobs_round_trip(MidstateCount::Four);
    }

    #[test]
    fn job_with_wrong_midstate_count_is_refused() {
        let (_fake, mut chain) = chain(1, MidstateCount::Four);
        let task = task_for(fixed_template(GeneralPurposeBits::full()));
        let work = WorkBuilder::new(&task, MidstateCount::One)
            .unwrap()
            .next_work()
            .unwrap();
        assert_eq!(
            chain.send_job(&work, 1),
            Err(FpgaError::MidstateMismatch {
                got: 1,
                configured: 4
            })
        );
    }

    #[test]
    fn back_pressure_is_reported() {
        let (fake, mut chain) = chain(1, MidstateCount::One);
        fake.state().job_room = false;
        assert!(!chain.has_room_for_job());
    }
}
