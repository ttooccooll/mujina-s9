//! Hashboard power controller (PIC) on Antminer S19-series hashboards.
//!
//! The PIC switches the hashboard's chip power on and off, watches for a
//! heartbeat from the host, and bridges the board's LM75A temperature
//! sensors. The protocol here was recorded from stock control-board
//! firmware talking to PIC firmware 0x89 on a BHB42601 board.
//!
//! Every byte is a separate I2C transfer. A host frame is
//!
//! ```text
//! 55 AA len cmd data... sum_hi sum_lo
//! ```
//!
//! with `len = 4 + data.len()` and `sum = len + cmd + sum(data)` (16 bit).
//! The PIC's reply is read one byte at a time about 50 ms later, either
//! as a short `cmd 01` acknowledgement or as
//!
//! ```text
//! len cmd data... sum_hi sum_lo
//! ```
//!
//! The PIC also has bootloader commands that erase or rewrite its own
//! firmware. Only the [`Command`] variants below can be built, so this
//! driver cannot send those.

use std::io;
use std::time::Duration;

use thiserror::Error;
use tokio::time;

/// Firmware version this driver was recorded against.
pub const KNOWN_FIRMWARE: u8 = 0x89;

/// Delay between the end of a frame and reading the reply.
const REPLY_DELAY: Duration = Duration::from_millis(50);

/// Delay the stock firmware waits after a reset or application start.
const START_DELAY: Duration = Duration::from_millis(500);

/// Byte-at-a-time access to the PIC.
///
/// The PIC takes each byte of a frame as its own I2C transfer.
pub trait ByteBus: Send {
    /// Writes one byte.
    fn write_byte(&mut self, byte: u8) -> io::Result<()>;

    /// Reads one byte.
    fn read_byte(&mut self) -> io::Result<u8>;
}

/// The commands this driver can send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    /// Restarts the PIC into its bootloader.
    Reset,
    /// Leaves the bootloader and runs the application.
    StartApp,
    /// Reads the application firmware version.
    Version,
    /// Switches the chips' power on or off.
    Power(bool),
    /// Keeps the PIC's power watchdog satisfied.
    Heartbeat,
    /// Reads the board's input voltage.
    InputVoltage,
    /// Writes one byte to a device on the board's sensor bus.
    SensorWrite { addr: u8, byte: u8 },
    /// Reads bytes from a device on the board's sensor bus.
    SensorRead { addr: u8, count: u8 },
}

impl Command {
    fn code(self) -> u8 {
        match self {
            Self::Reset => 0x07,
            Self::StartApp => 0x06,
            Self::Version => 0x17,
            Self::Power(_) => 0x15,
            Self::Heartbeat => 0x16,
            Self::InputVoltage => 0x3a,
            Self::SensorWrite { .. } => 0x3b,
            Self::SensorRead { .. } => 0x3c,
        }
    }

    fn data(self) -> Vec<u8> {
        match self {
            Self::Power(on) => vec![u8::from(on)],
            Self::SensorWrite { addr, byte } => vec![addr, byte],
            Self::SensorRead { addr, count } => vec![addr, count],
            _ => Vec::new(),
        }
    }

    /// Length of the PIC's reply in bytes.
    fn reply_len(self) -> usize {
        match self {
            Self::Reset | Self::StartApp | Self::Power(_) | Self::SensorWrite { .. } => 2,
            Self::Version => 5,
            Self::Heartbeat => 6,
            Self::InputVoltage => 7,
            // len, cmd, status, data..., sum_hi, sum_lo
            Self::SensorRead { count, .. } => 5 + count as usize,
        }
    }

    /// Whether a long reply starts its data with a status byte.
    fn has_status(self) -> bool {
        !matches!(self, Self::Version)
    }

    /// Encodes the host frame.
    pub fn frame(self) -> Vec<u8> {
        let data = self.data();
        let len = (4 + data.len()) as u8;
        let mut sum = u16::from(len) + u16::from(self.code());
        let mut frame = vec![0x55, 0xAA, len, self.code()];
        for b in &data {
            sum = sum.wrapping_add(u16::from(*b));
            frame.push(*b);
        }
        frame.extend_from_slice(&sum.to_be_bytes());
        frame
    }
}

/// Why a PIC command failed.
#[derive(Debug, Error)]
pub enum PicError {
    #[error("PIC bus: {0}")]
    Bus(#[from] io::Error),
    #[error("unexpected PIC reply to {command:?}: {reply:02x?}")]
    BadReply { command: Command, reply: Vec<u8> },
    #[error("PIC firmware {0:#04x}, expected {KNOWN_FIRMWARE:#04x}")]
    UnknownFirmware(u8),
}

/// Checks a reply and returns its payload (after the status byte, if any).
fn parse_reply(command: Command, reply: &[u8]) -> Result<Vec<u8>, PicError> {
    let bad = || PicError::BadReply {
        command,
        reply: reply.to_vec(),
    };
    if reply.len() == 2 {
        return if reply == [command.code(), 0x01] {
            Ok(Vec::new())
        } else {
            Err(bad())
        };
    }
    let n = reply.len();
    if n < 4 || reply[0] as usize != n || reply[1] != command.code() {
        return Err(bad());
    }
    let sum = reply[..n - 2]
        .iter()
        .fold(0u16, |s, b| s.wrapping_add(u16::from(*b)));
    if sum != u16::from_be_bytes([reply[n - 2], reply[n - 1]]) {
        return Err(bad());
    }
    let body = &reply[2..n - 2];
    if command.has_status() {
        match body.split_first() {
            Some((0x01, rest)) => Ok(rest.to_vec()),
            _ => Err(bad()),
        }
    } else {
        Ok(body.to_vec())
    }
}

/// Converts an LM75A reading to degrees C.
///
/// The reading is two bytes of 11-bit two's complement in 0.125 C
/// steps.
pub fn lm75a_celsius(hi: u8, lo: u8) -> f32 {
    f32::from(i16::from_be_bytes([hi, lo]) >> 5) * 0.125
}

/// Converts the PIC's raw input voltage reading to volts.
///
/// Fitted to the stock firmware's log (506 -> 12.03688 V,
/// 507 -> 12.06136 V, 508 -> 12.08584 V).
pub fn input_volts(raw: u16) -> f32 {
    0.02448 * f32::from(raw) - 0.35
}

/// A hashboard PIC.
pub struct Pic<B: ByteBus> {
    bus: B,
}

impl<B: ByteBus> Pic<B> {
    /// Creates a driver for the PIC on `bus`.
    pub fn new(bus: B) -> Self {
        Self { bus }
    }

    /// Sends one command and returns the reply payload.
    pub async fn command(&mut self, command: Command) -> Result<Vec<u8>, PicError> {
        for b in command.frame() {
            self.bus.write_byte(b)?;
        }
        time::sleep(REPLY_DELAY).await;
        let mut reply = Vec::with_capacity(command.reply_len());
        for _ in 0..command.reply_len() {
            reply.push(self.bus.read_byte()?);
        }
        parse_reply(command, &reply)
    }

    /// Ends any half-sent frame.
    ///
    /// The stock firmware sends eight zero bytes before resetting the
    /// PIC.
    pub async fn flush(&mut self) -> Result<(), PicError> {
        for _ in 0..8 {
            self.bus.write_byte(0x00)?;
        }
        time::sleep(REPLY_DELAY).await;
        Ok(())
    }

    /// Resets the PIC, starts its application and checks the firmware
    /// version, in the stock firmware's order and timing.
    pub async fn start(&mut self) -> Result<u8, PicError> {
        self.flush().await?;
        self.command(Command::Reset).await?;
        time::sleep(START_DELAY).await;
        self.command(Command::StartApp).await?;
        time::sleep(START_DELAY).await;
        let version = self.version().await?;
        if version != KNOWN_FIRMWARE {
            return Err(PicError::UnknownFirmware(version));
        }
        Ok(version)
    }

    /// Returns the application firmware version.
    pub async fn version(&mut self) -> Result<u8, PicError> {
        let data = self.command(Command::Version).await?;
        Ok(data.first().copied().unwrap_or(0))
    }

    /// Switches the chips' power on or off.
    pub async fn set_power(&mut self, on: bool) -> Result<(), PicError> {
        self.command(Command::Power(on)).await.map(|_| ())
    }

    /// Sends the heartbeat that keeps the chips' power on.
    ///
    /// The PIC switches the power off by itself when the heartbeats
    /// stop for long enough.
    pub async fn heartbeat(&mut self) -> Result<(), PicError> {
        self.command(Command::Heartbeat).await.map(|_| ())
    }

    /// Returns the board's input voltage in volts and the raw reading.
    pub async fn input_voltage(&mut self) -> Result<(f32, u16), PicError> {
        let command = Command::InputVoltage;
        let data = self.command(command).await?;
        let [hi, lo] = data[..] else {
            return Err(PicError::BadReply {
                command,
                reply: data,
            });
        };
        let raw = u16::from_be_bytes([hi, lo]);
        Ok((input_volts(raw), raw))
    }

    /// Reads an LM75A on the board's sensor bus, in degrees C.
    pub async fn lm75a(&mut self, addr: u8) -> Result<f32, PicError> {
        self.command(Command::SensorWrite { addr, byte: 0x00 })
            .await?;
        time::sleep(REPLY_DELAY).await;
        let command = Command::SensorRead { addr, count: 2 };
        let data = self.command(command).await?;
        let [hi, lo] = data[..] else {
            return Err(PicError::BadReply {
                command,
                reply: data,
            });
        };
        Ok(lm75a_celsius(hi, lo))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{HashMap, VecDeque};
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Answers like the recorded PIC (firmware 0x89) and logs every
    /// byte written.
    ///
    /// Each LM75A answers 41.375 C until a test sets its reading. A
    /// sensor set to `None` answers no request, as an unplugged one
    /// does, and the input voltage reads 12.06 V.
    #[derive(Clone)]
    pub(crate) struct SimPic {
        pub written: Arc<Mutex<Vec<u8>>>,
        pub powered: Arc<Mutex<bool>>,
        pub heartbeats: Arc<Mutex<u32>>,
        sensors: Arc<Mutex<HashMap<u8, Option<f32>>>>,
        frame: Arc<Mutex<Vec<u8>>>,
        replies: Arc<Mutex<VecDeque<u8>>>,
    }

    impl Default for SimPic {
        fn default() -> Self {
            let sensors = (0x48..=0x4b).map(|addr| (addr, Some(41.375))).collect();
            Self {
                written: Arc::default(),
                powered: Arc::default(),
                heartbeats: Arc::default(),
                sensors: Arc::new(Mutex::new(sensors)),
                frame: Arc::default(),
                replies: Arc::default(),
            }
        }
    }

    fn long_reply(cmd: u8, data: &[u8]) -> Vec<u8> {
        let mut r = vec![(data.len() + 4) as u8, cmd];
        r.extend_from_slice(data);
        let sum = r.iter().fold(0u16, |s, b| s.wrapping_add(u16::from(*b)));
        r.extend_from_slice(&sum.to_be_bytes());
        r
    }

    impl SimPic {
        /// Sets the reading of the LM75A at `addr`, or makes it silent
        /// with `None`.
        pub fn set_sensor(&self, addr: u8, celsius: Option<f32>) {
            self.sensors.lock().unwrap().insert(addr, celsius);
        }

        /// Sets every LM75A to `celsius`.
        pub fn set_all_sensors(&self, celsius: Option<f32>) {
            for addr in 0x48..=0x4b {
                self.set_sensor(addr, celsius);
            }
        }

        fn sensor(&self, addr: u8) -> Option<f32> {
            self.sensors.lock().unwrap().get(&addr).copied().flatten()
        }

        fn answer(&self, f: &[u8]) {
            let reply = match f[3] {
                0x07 | 0x06 => vec![f[3], 0x01],
                0x3b => match self.sensor(f[4]) {
                    Some(_) => vec![0x3b, 0x01],
                    None => vec![0x3b, 0x00],
                },
                0x15 => {
                    *self.powered.lock().unwrap() = f[4] == 1;
                    vec![0x15, 0x01]
                }
                0x17 => long_reply(0x17, &[0x89]),
                0x16 => {
                    *self.heartbeats.lock().unwrap() += 1;
                    long_reply(0x16, &[0x01, 0x00])
                }
                0x3a => long_reply(0x3a, &[0x01, 0x01, 0xfb]),
                0x3c => match self.sensor(f[4]) {
                    Some(c) => {
                        let raw = (((c / 0.125).round() as i16) << 5).to_be_bytes();
                        long_reply(0x3c, &[0x01, raw[0], raw[1]])
                    }
                    None => long_reply(0x3c, &[0x00, 0x00, 0x00]),
                },
                other => panic!("SimPic: command {other:#04x} is not allowed"),
            };
            self.replies.lock().unwrap().extend(reply);
        }
    }

    impl ByteBus for SimPic {
        fn write_byte(&mut self, byte: u8) -> io::Result<()> {
            self.written.lock().unwrap().push(byte);
            let mut f = self.frame.lock().unwrap();
            if f.is_empty() && byte != 0x55 {
                return Ok(());
            }
            f.push(byte);
            if f.len() == 2 && f[1] != 0xAA {
                f.clear();
            } else if f.len() >= 3 && f.len() == f[2] as usize + 2 {
                let frame = std::mem::take(&mut *f);
                drop(f);
                // A reply nobody read is gone by the next command, as
                // on the PIC.
                self.replies.lock().unwrap().clear();
                self.answer(&frame);
            }
            Ok(())
        }

        fn read_byte(&mut self) -> io::Result<u8> {
            self.replies
                .lock()
                .unwrap()
                .pop_front()
                .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no reply byte"))
        }
    }

    #[test]
    fn frames_match_recording() {
        // Frames as recorded from the stock firmware.
        assert_eq!(Command::Reset.frame(), [0x55, 0xaa, 0x04, 0x07, 0x00, 0x0b]);
        assert_eq!(
            Command::StartApp.frame(),
            [0x55, 0xaa, 0x04, 0x06, 0x00, 0x0a]
        );
        assert_eq!(
            Command::Version.frame(),
            [0x55, 0xaa, 0x04, 0x17, 0x00, 0x1b]
        );
        assert_eq!(
            Command::Power(true).frame(),
            [0x55, 0xaa, 0x05, 0x15, 0x01, 0x00, 0x1b]
        );
        assert_eq!(
            Command::Power(false).frame(),
            [0x55, 0xaa, 0x05, 0x15, 0x00, 0x00, 0x1a]
        );
        assert_eq!(
            Command::Heartbeat.frame(),
            [0x55, 0xaa, 0x04, 0x16, 0x00, 0x1a]
        );
        assert_eq!(
            Command::InputVoltage.frame(),
            [0x55, 0xaa, 0x04, 0x3a, 0x00, 0x3e]
        );
        assert_eq!(
            Command::SensorWrite {
                addr: 0x48,
                byte: 0
            }
            .frame(),
            [0x55, 0xaa, 0x06, 0x3b, 0x48, 0x00, 0x00, 0x89]
        );
        assert_eq!(
            Command::SensorRead {
                addr: 0x4b,
                count: 2
            }
            .frame(),
            [0x55, 0xaa, 0x06, 0x3c, 0x4b, 0x02, 0x00, 0x8f]
        );
    }

    #[test]
    fn parses_recorded_replies() {
        assert_eq!(
            parse_reply(Command::Version, &[0x05, 0x17, 0x89, 0x00, 0xa5]).unwrap(),
            [0x89]
        );
        assert_eq!(
            parse_reply(
                Command::InputVoltage,
                &[0x07, 0x3a, 0x01, 0x01, 0xfa, 0x01, 0x3d]
            )
            .unwrap(),
            [0x01, 0xfa]
        );
        assert_eq!(
            parse_reply(
                Command::SensorRead {
                    addr: 0x48,
                    count: 2
                },
                &[0x07, 0x3c, 0x01, 0x29, 0x60, 0x00, 0xcd]
            )
            .unwrap(),
            [0x29, 0x60]
        );
        assert!(parse_reply(Command::Heartbeat, &[0x06, 0x16, 0x01, 0x00, 0x00, 0x1d]).is_ok());
        assert!(parse_reply(Command::Power(true), &[0x15, 0x01]).is_ok());
    }

    #[test]
    fn rejects_bad_replies() {
        // wrong checksum
        assert!(parse_reply(Command::Version, &[0x05, 0x17, 0x89, 0x00, 0xa6]).is_err());
        // failure status
        assert!(
            parse_reply(
                Command::InputVoltage,
                &[0x07, 0x3a, 0x00, 0x01, 0xfa, 0x01, 0x3c]
            )
            .is_err()
        );
        // short nack
        assert!(parse_reply(Command::Power(true), &[0x15, 0x00]).is_err());
        // reply to a different command
        assert!(parse_reply(Command::Reset, &[0x06, 0x01]).is_err());
    }

    #[test]
    fn conversions() {
        assert!((lm75a_celsius(0x29, 0x60) - 41.375).abs() < 1e-6);
        assert!((lm75a_celsius(0xff, 0xe0) + 0.125).abs() < 1e-6);
        assert!((input_volts(507) - 12.06136).abs() < 1e-3);
    }

    #[tokio::test(start_paused = true)]
    async fn start_follows_stock_order() {
        let sim = SimPic::default();
        let mut pic = Pic::new(sim.clone());
        assert_eq!(pic.start().await.unwrap(), 0x89);
        let w = sim.written.lock().unwrap().clone();
        let mut expected = vec![0u8; 8];
        expected.extend(Command::Reset.frame());
        expected.extend(Command::StartApp.frame());
        expected.extend(Command::Version.frame());
        assert_eq!(w, expected);
    }

    #[tokio::test(start_paused = true)]
    async fn power_and_sensors() {
        let sim = SimPic::default();
        let mut pic = Pic::new(sim.clone());
        pic.set_power(true).await.unwrap();
        assert!(*sim.powered.lock().unwrap());
        pic.heartbeat().await.unwrap();
        let (v, raw) = pic.input_voltage().await.unwrap();
        assert_eq!(raw, 507);
        assert!((v - 12.06).abs() < 0.01);
        assert!((pic.lm75a(0x48).await.unwrap() - 41.375).abs() < 1e-6);
        pic.set_power(false).await.unwrap();
        assert!(!*sim.powered.lock().unwrap());
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_sensor_is_an_error_and_the_others_still_read() {
        let sim = SimPic::default();
        sim.set_sensor(0x49, None);
        sim.set_sensor(0x4a, Some(-3.5));
        let mut pic = Pic::new(sim.clone());
        assert!(pic.lm75a(0x49).await.is_err());
        assert_eq!(pic.lm75a(0x4a).await.unwrap(), -3.5);
        assert_eq!(pic.lm75a(0x48).await.unwrap(), 41.375);
    }
}
