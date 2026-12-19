//! Voltage controller on Antminer S9 hashboards.
//!
//! Each S9 hashboard carries a PIC16 microcontroller that switches and
//! sets the board's DC/DC converter. All three sit on the control board's
//! `/dev/i2c-0`, at 0x50 plus the chain index minus one, so chains 6, 7
//! and 8 answer at 0x55, 0x56 and 0x57.
//!
//! The protocol is Bitmain's, as Braiins OS documents it:
//!
//! - Every command is `0x55 0xAA cmd args...`, and every byte goes out as
//!   its own one-byte I2C write. The PIC drops bytes when it is busy, so
//!   each one is retried.
//! - Replies are read one byte per transaction. A longer read returns one
//!   good byte and then garbage.
//! - After a reset the PIC sits in its boot loader and has to be told to
//!   jump to the application. Only the application obeys voltage commands.
//! - Once the output is on, the PIC wants a heartbeat at least every few
//!   seconds and cuts the board's power about ten seconds after the last
//!   one. Whatever happens to the miner, a board left unattended powers
//!   itself down.
//!
//! The boot loader can also erase and rewrite the PIC's program. Braiins
//! OS does that when it finds firmware it does not expect. This driver
//! never does: it has no erase or write commands at all, and an
//! unexpected version is an error for the operator to look at.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use async_trait::async_trait;
use tokio::sync::Mutex;
use tokio::time;

use super::regulator::VoltageRegulator;
use crate::hw_trait::I2c;
use crate::tracing::prelude::*;
use crate::types::Voltage;

/// I2C address of chain 1's controller; chain `n` is at `BASE + n - 1`.
pub const BASE_ADDRESS: u8 = 0x50;

/// Application firmware version this driver knows.
pub const EXPECTED_VERSION: u8 = 0x03;

const MAGIC: [u8; 2] = [0x55, 0xaa];

/// Command bytes. The flash erase and write commands are left out on
/// purpose.
mod cmd {
    pub const SET_FLASH_POINTER: u8 = 0x01;
    pub const READ_FLASH_DATA: u8 = 0x03;
    pub const JUMP_TO_APP: u8 = 0x06;
    pub const RESET: u8 = 0x07;
    pub const GET_FLASH_POINTER: u8 = 0x08;
    pub const SET_VOLTAGE: u8 = 0x10;
    pub const ENABLE_VOLTAGE: u8 = 0x15;
    pub const HEARTBEAT: u8 = 0x16;
    pub const GET_VERSION: u8 = 0x17;
    pub const GET_VOLTAGE: u8 = 0x18;
}

/// Bytes the PIC returns per flash read.
const FLASH_BLOCK_BYTES: usize = 16;

/// A set point in the PIC's own units.
///
/// The PIC takes one byte, and a higher byte means a lower voltage. The
/// conversion is bmminer's, which Braiins OS kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PicVoltage(u8);

impl PicVoltage {
    const COEF_1: f64 = 1608.420446;
    const COEF_2: f64 = 170.423497;

    /// The highest voltage the PIC can set, about 9.44 V.
    pub const MAX: Self = Self(0);
    /// The lowest voltage the PIC can set, about 7.94 V.
    pub const MIN: Self = Self(255);

    /// The nearest set point to `volts`, or `None` outside the PIC's range.
    pub fn from_volts(volts: f32) -> Option<Self> {
        let raw = (Self::COEF_1 - Self::COEF_2 * f64::from(volts)).round();
        (0.0..=255.0).contains(&raw).then_some(Self(raw as u8))
    }

    pub const fn from_raw(raw: u8) -> Self {
        Self(raw)
    }

    pub const fn raw(self) -> u8 {
        self.0
    }

    pub fn volts(self) -> f32 {
        ((Self::COEF_1 - f64::from(self.0)) / Self::COEF_2) as f32
    }
}

impl fmt::Display for PicVoltage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:.2} V", self.volts())
    }
}

impl TryFrom<Voltage> for PicVoltage {
    type Error = anyhow::Error;

    fn try_from(voltage: Voltage) -> Result<Self> {
        Self::from_volts(voltage.volts()).with_context(|| {
            format!(
                "{:.2} V is outside the hashboard's {} to {}",
                voltage.volts(),
                Self::MIN,
                Self::MAX
            )
        })
    }
}

/// Factory test results the PIC keeps in its flash, read before the
/// application starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FactoryData {
    /// Bad core count per chip, from the `BADCORE` block.
    pub bad_cores: Option<Vec<u8>>,
    /// Bitmain frequency table index per chip, from the `FREQ` block.
    pub frequency_index: Option<Vec<u8>>,
}

impl FactoryData {
    const BADCORE_START: u16 = 0xf80;
    const BADCORE_BYTES: usize = 0x40;
    const BADCORE_MAGIC: u8 = 0x23;
    const FREQ_START: u16 = 0xfa0;
    const FREQ_BYTES: usize = 0x80;
    const FREQ_MAGIC: u8 = 0x7d;
    const CHIPS: usize = 63;

    fn parse_bad_cores(data: &[u8]) -> Option<Vec<u8>> {
        (data.len() == Self::BADCORE_BYTES && data[0] == Self::BADCORE_MAGIC).then(|| {
            (0..Self::CHIPS)
                .map(|i| {
                    if i % 2 == 0 {
                        data[i + 1] >> 4
                    } else {
                        data[i] & 0x0f
                    }
                })
                .collect()
        })
    }

    fn parse_frequency_index(data: &[u8]) -> Option<Vec<u8>> {
        if data.len() != Self::FREQ_BYTES || data[1] != Self::FREQ_MAGIC {
            return None;
        }
        let step_down = match data[0] & 0x3f {
            0x3f => 0,
            n => n,
        };
        Some(
            (0..Self::CHIPS)
                .map(|i| data[3 + i * 2].saturating_sub(step_down))
                .collect(),
        )
    }
}

/// Clock in MHz for each index of Bitmain's BM1387 frequency table
/// (`freq_pll_1385` in bmminer's `driver-btm-c5.h`), which the `FREQ`
/// block refers to.
const BITMAIN_FREQ_MHZ: [u16; 114] = [
    100, 125, 150, 175, 200, 225, 250, 275, 300, 325, 350, 375, 400, 404, 406, 408, 412, 416, 418,
    420, 425, 429, 431, 433, 437, 441, 443, 445, 450, 454, 456, 458, 462, 466, 468, 470, 475, 479,
    481, 483, 487, 491, 493, 495, 500, 504, 506, 508, 512, 516, 518, 520, 525, 529, 531, 533, 537,
    543, 550, 556, 562, 568, 575, 581, 587, 593, 600, 606, 612, 618, 625, 631, 637, 643, 650, 656,
    662, 668, 675, 681, 687, 693, 700, 706, 712, 718, 725, 731, 737, 743, 750, 756, 762, 768, 775,
    781, 787, 793, 800, 825, 850, 875, 900, 925, 950, 975, 1000, 1025, 1050, 1075, 1100, 1125,
    1150, 1175,
];

impl FactoryData {
    /// Each chip's factory clock in Hz, or `None` when the block is
    /// absent or names an index past the end of Bitmain's table.
    pub fn chip_clocks_hz(&self) -> Option<Vec<u64>> {
        self.frequency_index
            .as_ref()?
            .iter()
            .map(|&i| {
                BITMAIN_FREQ_MHZ
                    .get(usize::from(i))
                    .map(|&mhz| u64::from(mhz) * 1_000_000)
            })
            .collect()
    }
}

/// An I2C bus shared by all three controllers.
pub type SharedI2c = Arc<Mutex<Box<dyn I2c>>>;

/// Timing of the PIC protocol. Tests shrink it.
#[derive(Clone, Debug)]
pub struct PicTiming {
    /// Tries per byte before a write fails.
    pub byte_tries: u32,
    /// Wait between tries.
    pub retry_delay: Duration,
    /// Time the PIC needs after a reset before it answers again.
    pub reset_delay: Duration,
    /// Time the PIC needs after jumping to the application or taking a
    /// new set point.
    pub command_delay: Duration,
}

impl Default for PicTiming {
    fn default() -> Self {
        Self {
            byte_tries: 15,
            retry_delay: Duration::from_millis(100),
            reset_delay: Duration::from_millis(500),
            command_delay: Duration::from_millis(100),
        }
    }
}

/// The voltage controller on one hashboard.
pub struct S9Pic {
    bus: SharedI2c,
    address: u8,
    timing: PicTiming,
    voltage: Option<PicVoltage>,
    enabled: bool,
    /// A command failed part way, so the PIC's parser may be waiting for
    /// the rest of it.
    desynced: bool,
}

impl S9Pic {
    /// The controller of chain `chain`, as the control board numbers its
    /// connectors (6, 7 and 8 on an S9).
    pub fn new(bus: SharedI2c, chain: u8, timing: PicTiming) -> Self {
        Self {
            bus,
            address: BASE_ADDRESS + chain - 1,
            timing,
            voltage: None,
            enabled: false,
            desynced: false,
        }
    }

    pub fn address(&self) -> u8 {
        self.address
    }

    /// Resets the PIC into its boot loader, reads the factory data and
    /// starts the application, then checks its version.
    ///
    /// Leaves the output off. Fails, without touching the PIC's program,
    /// when the version is not the one this driver knows.
    pub async fn start(&mut self) -> Result<FactoryData> {
        self.reset().await?;
        let factory = self.read_factory_data().await;
        self.send(cmd::JUMP_TO_APP, &[]).await?;
        time::sleep(self.timing.command_delay).await;

        let version = self.read(cmd::GET_VERSION, 1).await?[0];
        if version != EXPECTED_VERSION {
            bail!(
                "voltage controller at {:#04x} runs firmware {version:#04x}, not \
                 {EXPECTED_VERSION:#04x}; it is left as it is",
                self.address
            );
        }
        debug!(
            address = self.address,
            version, "Voltage controller started"
        );
        Ok(factory)
    }

    /// Puts the PIC back in its boot loader. The output goes off with it.
    pub async fn reset(&mut self) -> Result<()> {
        // The PIC's command parser does not look for the start of a
        // command again after a mismatch, and it may be part way through
        // an earlier command's arguments. A run of non-magic bytes brings
        // it back to the start.
        self.send(0x00, &[0; 16]).await?;
        self.send(cmd::RESET, &[]).await?;
        time::sleep(self.timing.reset_delay).await;
        self.voltage = None;
        self.enabled = false;
        Ok(())
    }

    /// Switches the board's power on or off.
    pub async fn enable(&mut self, on: bool) -> Result<()> {
        self.send(cmd::ENABLE_VOLTAGE, &[on as u8]).await?;
        self.enabled = on;
        Ok(())
    }

    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    pub async fn set_voltage(&mut self, voltage: PicVoltage) -> Result<()> {
        if self.voltage == Some(voltage) {
            return Ok(());
        }
        debug!(address = self.address, %voltage, "Setting hashboard voltage");
        self.send(cmd::SET_VOLTAGE, &[voltage.raw()]).await?;
        time::sleep(self.timing.command_delay).await;
        self.voltage = Some(voltage);
        Ok(())
    }

    /// The set point, from the cache when this driver set it.
    pub async fn voltage(&mut self) -> Result<PicVoltage> {
        match self.voltage {
            Some(v) => Ok(v),
            None => {
                let v = PicVoltage::from_raw(self.read(cmd::GET_VOLTAGE, 1).await?[0]);
                self.voltage = Some(v);
                Ok(v)
            }
        }
    }

    /// Tells the PIC the miner is alive.
    pub async fn heartbeat(&mut self) -> Result<()> {
        self.send(cmd::HEARTBEAT, &[]).await
    }

    async fn read_factory_data(&mut self) -> FactoryData {
        let mut factory = FactoryData::default();
        match self
            .read_flash(FactoryData::BADCORE_START, FactoryData::BADCORE_BYTES)
            .await
        {
            Ok(data) => factory.bad_cores = FactoryData::parse_bad_cores(&data),
            Err(e) => debug!(address = self.address, error = %e, "No bad core data"),
        }
        match self
            .read_flash(FactoryData::FREQ_START, FactoryData::FREQ_BYTES)
            .await
        {
            Ok(data) => factory.frequency_index = FactoryData::parse_frequency_index(&data),
            Err(e) => debug!(address = self.address, error = %e, "No frequency data"),
        }
        factory
    }

    /// Reads `bytes` from the PIC's flash at word address `start`. Only
    /// the read pointer moves; nothing is written to flash.
    async fn read_flash(&mut self, start: u16, bytes: usize) -> Result<Vec<u8>> {
        self.send(cmd::SET_FLASH_POINTER, &start.to_be_bytes())
            .await?;
        let at = self.read(cmd::GET_FLASH_POINTER, 2).await?;
        let at = u16::from_be_bytes([at[0], at[1]]);
        ensure!(
            at == start,
            "flash pointer at {at:#x}, asked for {start:#x}"
        );
        let mut data = Vec::with_capacity(bytes);
        while data.len() < bytes {
            data.extend(self.read(cmd::READ_FLASH_DATA, FLASH_BLOCK_BYTES).await?);
        }
        data.truncate(bytes);
        Ok(data)
    }

    async fn send(&mut self, command: u8, args: &[u8]) -> Result<()> {
        // The parser does not look for a new command after a mismatch,
        // so after a command that failed part way it would take the next
        // one's bytes as the rest of the old one. A run of non-magic
        // bytes brings it back to the start, as in `reset`.
        if self.desynced {
            for _ in 0..16 {
                self.write_byte(0).await?;
            }
            self.desynced = false;
        }
        for &byte in MAGIC.iter().chain([command].iter()).chain(args) {
            if let Err(e) = self.write_byte(byte).await {
                self.desynced = true;
                return Err(e);
            }
        }
        Ok(())
    }

    async fn write_byte(&mut self, byte: u8) -> Result<()> {
        let mut tries = 0;
        loop {
            tries += 1;
            let result = self.bus.lock().await.write(self.address, &[byte]).await;
            match result {
                Ok(()) => return Ok(()),
                Err(e) if tries >= self.timing.byte_tries => {
                    return Err(e).with_context(|| {
                        format!(
                            "voltage controller at {:#04x} did not take a byte in {tries} tries",
                            self.address
                        )
                    });
                }
                Err(e) => {
                    trace!(address = self.address, error = %e, "PIC write retry");
                    time::sleep(self.timing.retry_delay).await;
                }
            }
        }
    }

    async fn read(&mut self, command: u8, len: usize) -> Result<Vec<u8>> {
        self.send(command, &[]).await?;
        let mut reply = Vec::with_capacity(len);
        for _ in 0..len {
            let mut byte = [0u8];
            self.bus
                .lock()
                .await
                .read(self.address, &mut byte)
                .await
                .with_context(|| format!("reading voltage controller at {:#04x}", self.address))?;
            reply.push(byte[0]);
        }
        Ok(reply)
    }
}

/// A hashboard's [`S9Pic`] behind a lock, shared by the chain's hash
/// thread, which sets the voltage, and the board, which sends the
/// heartbeats.
pub type SharedPic = Arc<Mutex<S9Pic>>;

/// The voltage regulator interface of a hashboard's PIC.
pub struct PicRegulator(pub SharedPic);

#[async_trait]
impl VoltageRegulator for PicRegulator {
    async fn enable(&mut self) -> Result<()> {
        self.0.lock().await.enable(true).await
    }

    async fn disable(&mut self) -> Result<()> {
        self.0.lock().await.enable(false).await
    }

    async fn is_enabled(&mut self) -> Result<bool> {
        Ok(self.0.lock().await.is_enabled())
    }

    async fn set_voltage(&mut self, voltage: Voltage) -> Result<()> {
        let pic = PicVoltage::try_from(voltage)?;
        self.0.lock().await.set_voltage(pic).await
    }

    async fn get_voltage(&mut self) -> Result<Voltage> {
        let pic = self.0.lock().await.voltage().await?;
        Ok(Voltage::from_mv((pic.volts() * 1000.0).round() as i32))
    }
}

pub mod fake {
    //! A PIC that follows the real one closely enough to test the
    //! driver: the same command parser, flaws included, a boot loader
    //! that ignores voltage commands, a reset that takes time, and the
    //! power cut when heartbeats stop.

    use std::collections::HashMap;
    use std::sync::{Arc, Mutex as StdMutex};
    use std::time::Duration;

    use async_trait::async_trait;
    use tokio::time::Instant;

    use super::cmd;
    use crate::hw_trait::{HwError, I2c, I2cError, Result};

    /// What one fake PIC knows and has seen.
    #[derive(Debug)]
    pub struct FakePicState {
        pub version: u8,
        pub in_app: bool,
        pub voltage: u8,
        pub enabled: bool,
        /// Set when the watchdog cut the power.
        pub watchdog_tripped: bool,
        pub heartbeats: u32,
        pub resets: u32,
        /// Every command byte the parser accepted, in order.
        pub commands: Vec<u8>,
        /// Commands that would change the PIC's flash.
        pub flash_writes: u32,
        /// Flash by word address, two bytes per word.
        pub flash: HashMap<u16, [u8; 2]>,
        /// Writes to refuse before taking the next one.
        pub nak_writes: u32,
        pub watchdog: Duration,
        pub reset_time: Duration,
        reset_at: Option<Instant>,
        last_heartbeat: Instant,
        parser: Parser,
        flash_pointer: u16,
        reply: Vec<u8>,
    }

    #[derive(Debug)]
    enum Parser {
        Magic(usize),
        Args { command: u8, args: Vec<u8> },
    }

    impl FakePicState {
        fn new(version: u8) -> Self {
            Self {
                version,
                in_app: false,
                voltage: 0,
                enabled: false,
                watchdog_tripped: false,
                heartbeats: 0,
                resets: 0,
                commands: Vec::new(),
                flash_writes: 0,
                flash: HashMap::new(),
                nak_writes: 0,
                watchdog: Duration::from_secs(10),
                reset_time: Duration::from_millis(300),
                reset_at: None,
                last_heartbeat: Instant::now(),
                parser: Parser::Magic(0),
                flash_pointer: 0,
                reply: Vec::new(),
            }
        }

        /// Writes `bytes` into flash from word address `start`.
        pub fn load_flash(&mut self, start: u16, bytes: &[u8]) {
            for (i, pair) in bytes.chunks(2).enumerate() {
                self.flash
                    .insert(start + i as u16, [pair[0], *pair.get(1).unwrap_or(&0)]);
            }
        }

        fn check_watchdog(&mut self) {
            if self.enabled && self.last_heartbeat.elapsed() > self.watchdog {
                self.enabled = false;
                self.watchdog_tripped = true;
            }
        }

        fn booting(&self) -> bool {
            self.reset_at
                .is_some_and(|at| at.elapsed() < self.reset_time)
        }

        fn arg_count(command: u8) -> usize {
            match command {
                cmd::SET_FLASH_POINTER => 2,
                cmd::SET_VOLTAGE | cmd::ENABLE_VOLTAGE => 1,
                // SEND_DATA_TO_IIC
                0x02 => 16,
                _ => 0,
            }
        }

        fn take(&mut self, byte: u8) {
            match &mut self.parser {
                // The real parser does not try the byte that broke a
                // match as the start of a new one.
                Parser::Magic(n) => {
                    if byte == super::MAGIC[*n] {
                        *n += 1;
                        if *n == 2 {
                            self.parser = Parser::Args {
                                command: 0xff,
                                args: Vec::new(),
                            };
                        }
                    } else {
                        *n = 0;
                    }
                }
                Parser::Args { command: 0xff, .. } => {
                    let wanted = Self::arg_count(byte);
                    self.parser = Parser::Args {
                        command: byte,
                        args: Vec::new(),
                    };
                    if wanted == 0 {
                        self.execute(byte, Vec::new());
                    }
                }
                Parser::Args { command, args } => {
                    args.push(byte);
                    let command = *command;
                    if args.len() == Self::arg_count(command) {
                        let args = std::mem::take(args);
                        self.execute(command, args);
                    }
                }
            }
        }

        fn execute(&mut self, command: u8, args: Vec<u8>) {
            self.parser = Parser::Magic(0);
            self.commands.push(command);
            self.check_watchdog();
            match command {
                cmd::RESET => {
                    self.resets += 1;
                    self.in_app = false;
                    self.enabled = false;
                    self.reset_at = Some(Instant::now());
                }
                cmd::JUMP_TO_APP => self.in_app = true,
                cmd::GET_VERSION => {
                    self.reply = vec![if self.in_app { self.version } else { 0xff }]
                }
                cmd::SET_FLASH_POINTER if !self.in_app => {
                    self.flash_pointer = u16::from_be_bytes([args[0], args[1]]);
                }
                cmd::GET_FLASH_POINTER => self.reply = self.flash_pointer.to_be_bytes().to_vec(),
                cmd::READ_FLASH_DATA if !self.in_app => {
                    self.reply = (0..8)
                        .flat_map(|i| {
                            self.flash
                                .get(&(self.flash_pointer + i))
                                .copied()
                                .unwrap_or([0xff, 0xff])
                        })
                        .collect();
                    self.flash_pointer += 8;
                }
                // Erase, write and send-data.
                0x02 | 0x04 | 0x05 | 0x09 => self.flash_writes += 1,
                cmd::SET_VOLTAGE if self.in_app => self.voltage = args[0],
                cmd::ENABLE_VOLTAGE if self.in_app => {
                    self.enabled = args[0] != 0;
                    if self.enabled {
                        self.watchdog_tripped = false;
                        self.last_heartbeat = Instant::now();
                    }
                }
                cmd::HEARTBEAT if self.in_app => {
                    self.heartbeats += 1;
                    self.last_heartbeat = Instant::now();
                }
                cmd::GET_VOLTAGE => self.reply = vec![self.voltage],
                _ => {}
            }
            self.reply.reverse();
        }

        /// Whether the board has power at this moment.
        pub fn powered(&mut self) -> bool {
            self.check_watchdog();
            self.enabled
        }
    }

    pub type FakePicHandle = Arc<StdMutex<FakePicState>>;

    /// An I2C bus with fake PICs on it.
    #[derive(Default)]
    pub struct FakePicBus {
        pics: HashMap<u8, FakePicHandle>,
    }

    impl FakePicBus {
        pub fn new() -> Self {
            Self::default()
        }

        /// Puts a PIC with application `version` on chain `chain`.
        pub fn add(&mut self, chain: u8, version: u8) -> FakePicHandle {
            let handle = Arc::new(StdMutex::new(FakePicState::new(version)));
            self.pics
                .insert(super::BASE_ADDRESS + chain - 1, handle.clone());
            handle
        }

        fn pic(&self, addr: u8) -> Result<&FakePicHandle> {
            self.pics
                .get(&addr)
                .ok_or(HwError::I2c(I2cError::NoAck(addr)))
        }
    }

    #[async_trait]
    impl I2c for FakePicBus {
        async fn write(&mut self, addr: u8, data: &[u8]) -> Result<()> {
            let mut pic = self.pic(addr)?.lock().unwrap();
            if pic.booting() {
                return Err(HwError::I2c(I2cError::NoAck(addr)));
            }
            if pic.nak_writes > 0 {
                pic.nak_writes -= 1;
                return Err(HwError::I2c(I2cError::NoAck(addr)));
            }
            for &b in data {
                pic.take(b);
            }
            Ok(())
        }

        async fn read(&mut self, addr: u8, buffer: &mut [u8]) -> Result<()> {
            let mut pic = self.pic(addr)?.lock().unwrap();
            if pic.booting() {
                return Err(HwError::I2c(I2cError::NoAck(addr)));
            }
            // Only the first byte of a transaction is good.
            let first = pic.reply.pop().unwrap_or(0xff);
            for (i, b) in buffer.iter_mut().enumerate() {
                *b = if i == 0 { first } else { 0x5a };
            }
            Ok(())
        }

        async fn write_read(&mut self, addr: u8, write: &[u8], read: &mut [u8]) -> Result<()> {
            self.write(addr, write).await?;
            self.read(addr, read).await
        }

        async fn set_frequency(&mut self, _hz: u32) -> Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fake::{FakePicBus, FakePicHandle};
    use super::*;

    fn bus_with(chain: u8, version: u8) -> (SharedI2c, FakePicHandle) {
        let mut bus = FakePicBus::new();
        let pic = bus.add(chain, version);
        (Arc::new(Mutex::new(Box::new(bus))), pic)
    }

    #[test]
    fn voltage_conversion_matches_bmminer() {
        assert_eq!(PicVoltage::from_volts(9.4).unwrap().raw(), 6);
        assert_eq!(PicVoltage::from_volts(8.9).unwrap().raw(), 92);
        assert_eq!(PicVoltage::from_volts(8.1).unwrap().raw(), 228);
        assert!(PicVoltage::from_volts(10.0).is_none());
        assert!(PicVoltage::from_volts(7.9).is_none());
        assert!((PicVoltage::from_raw(92).volts() - 8.9).abs() < 0.01);
        assert!(PicVoltage::from_volts(7.941_513).is_some());
        assert!(PicVoltage::from_volts(7.935_645).is_none());
        assert!(PicVoltage::from_volts(9.437_785).is_some());
        assert!(PicVoltage::from_volts(9.443_653).is_none());
    }

    #[test]
    fn addresses_follow_the_chain() {
        let (bus, _) = bus_with(6, 3);
        assert_eq!(
            S9Pic::new(bus.clone(), 6, PicTiming::default()).address(),
            0x55
        );
        assert_eq!(S9Pic::new(bus, 8, PicTiming::default()).address(), 0x57);
    }

    #[tokio::test(start_paused = true)]
    async fn starts_sets_voltage_and_powers_the_board() {
        let (bus, fake) = bus_with(7, EXPECTED_VERSION);
        let mut pic = S9Pic::new(bus, 7, PicTiming::default());

        pic.start().await.unwrap();
        assert!(fake.lock().unwrap().in_app);
        assert_eq!(fake.lock().unwrap().resets, 1);

        pic.set_voltage(PicVoltage::from_volts(9.4).unwrap())
            .await
            .unwrap();
        pic.enable(true).await.unwrap();
        assert_eq!(fake.lock().unwrap().voltage, 6);
        assert!(fake.lock().unwrap().powered());

        let mut regulator = PicRegulator(Arc::new(Mutex::new(pic)));
        regulator.set_voltage(Voltage::from_mv(8800)).await.unwrap();
        assert_eq!(fake.lock().unwrap().voltage, 109);
        let read_back = regulator.get_voltage().await.unwrap();
        assert!((read_back.volts() - 8.8).abs() < 0.01);
        assert!(regulator.set_voltage(Voltage::from_mv(9600)).await.is_err());

        regulator.disable().await.unwrap();
        assert!(!fake.lock().unwrap().powered());
        assert_eq!(fake.lock().unwrap().flash_writes, 0);
    }

    #[tokio::test(start_paused = true)]
    async fn refuses_unknown_firmware_without_reflashing() {
        let (bus, fake) = bus_with(6, 0x04);
        let mut pic = S9Pic::new(bus, 6, PicTiming::default());
        let err = pic.start().await.unwrap_err();
        assert!(err.to_string().contains("0x04"), "{err}");
        assert_eq!(fake.lock().unwrap().flash_writes, 0);
        assert!(!fake.lock().unwrap().powered());
    }

    #[tokio::test(start_paused = true)]
    async fn the_board_loses_power_without_heartbeats() {
        let (bus, fake) = bus_with(8, EXPECTED_VERSION);
        let mut pic = S9Pic::new(bus, 8, PicTiming::default());
        pic.start().await.unwrap();
        pic.enable(true).await.unwrap();

        for _ in 0..20 {
            time::sleep(Duration::from_secs(1)).await;
            pic.heartbeat().await.unwrap();
        }
        assert!(fake.lock().unwrap().powered());
        assert_eq!(fake.lock().unwrap().heartbeats, 20);

        time::sleep(Duration::from_secs(11)).await;
        assert!(!fake.lock().unwrap().powered());
        assert!(fake.lock().unwrap().watchdog_tripped);
    }

    #[tokio::test(start_paused = true)]
    async fn retries_dropped_bytes() {
        let (bus, fake) = bus_with(6, EXPECTED_VERSION);
        let mut pic = S9Pic::new(bus, 6, PicTiming::default());
        pic.start().await.unwrap();

        fake.lock().unwrap().nak_writes = 5;
        pic.enable(true).await.unwrap();
        assert!(fake.lock().unwrap().powered());

        fake.lock().unwrap().nak_writes = 100;
        assert!(pic.heartbeat().await.is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn a_parser_left_mid_command_is_recovered_by_reset() {
        let (bus, fake) = bus_with(6, EXPECTED_VERSION);
        // An earlier run stopped half way through a set-voltage command.
        bus.lock().await.write(0x55, &[0x55]).await.unwrap();
        bus.lock().await.write(0x55, &[0xaa]).await.unwrap();
        bus.lock().await.write(0x55, &[0x10]).await.unwrap();

        let mut pic = S9Pic::new(bus, 6, PicTiming::default());
        pic.start().await.unwrap();
        assert_eq!(fake.lock().unwrap().resets, 1);
        assert!(fake.lock().unwrap().in_app);
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_that_failed_part_way_does_not_swallow_the_next() {
        let (bus, fake) = bus_with(6, EXPECTED_VERSION);
        let mut pic = S9Pic::new(bus.clone(), 6, PicTiming::default());
        pic.start().await.unwrap();
        pic.enable(true).await.unwrap();

        // A heartbeat dies after its first two bytes, leaving the parser
        // waiting for a command byte.
        bus.lock().await.write(0x55, &[0x55]).await.unwrap();
        bus.lock().await.write(0x55, &[0xaa]).await.unwrap();
        fake.lock().unwrap().nak_writes = 100;
        assert!(pic.heartbeat().await.is_err());
        fake.lock().unwrap().nak_writes = 0;

        let before = fake.lock().unwrap().heartbeats;
        pic.heartbeat().await.unwrap();
        assert_eq!(fake.lock().unwrap().heartbeats, before + 1);
        assert!(fake.lock().unwrap().powered());
    }

    #[tokio::test(start_paused = true)]
    async fn reads_the_factory_data() {
        let (bus, fake) = bus_with(6, EXPECTED_VERSION);
        {
            let mut f = fake.lock().unwrap();
            let mut badcore = vec![0u8; 0x40];
            badcore[0] = 0x23;
            badcore[1] = 0x20; // chip 0: 2 bad cores
            badcore[1] |= 0x01; // chip 1: 1 bad core
            f.load_flash(0xf80, &badcore);

            let mut freq = vec![0u8; 0x80];
            freq[0] = 0x02; // step down
            freq[1] = 0x7d;
            for i in 0..63 {
                freq[3 + i * 2] = 20 + (i % 3) as u8;
            }
            f.load_flash(0xfa0, &freq);
        }

        let mut pic = S9Pic::new(bus, 6, PicTiming::default());
        let factory = pic.start().await.unwrap();
        let bad = factory.bad_cores.clone().unwrap();
        assert_eq!(&bad[..2], &[2, 1]);
        let freq = factory.frequency_index.clone().unwrap();
        assert_eq!(freq.len(), 63);
        assert_eq!(&freq[..3], &[18, 19, 20]);
        let clocks = factory.chip_clocks_hz().unwrap();
        assert_eq!(&clocks[..3], &[418_000_000, 420_000_000, 425_000_000]);
        assert_eq!(fake.lock().unwrap().flash_writes, 0);
    }

    #[test]
    fn factory_clocks_reject_unknown_indexes() {
        let mut factory = FactoryData {
            frequency_index: Some(vec![74, 82, 98]),
            ..Default::default()
        };
        assert_eq!(
            factory.chip_clocks_hz().unwrap(),
            vec![650_000_000, 700_000_000, 800_000_000]
        );
        factory.frequency_index = Some(vec![74, 200]);
        assert_eq!(factory.chip_clocks_hz(), None);
        assert_eq!(FactoryData::default().chip_clocks_hz(), None);
    }

    #[tokio::test(start_paused = true)]
    async fn blank_factory_data_is_absent() {
        let (bus, _) = bus_with(6, EXPECTED_VERSION);
        let mut pic = S9Pic::new(bus, 6, PicTiming::default());
        let factory = pic.start().await.unwrap();
        assert_eq!(factory, FactoryData::default());
    }
}
