//! Hardware traits backed by Linux kernel interfaces, for boards whose
//! controller runs Linux itself (Zynq control boards and the like) rather
//! than sitting behind USB.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use async_trait::async_trait;

use super::gpio::{GpioPin, PinMode, PinValue};
use super::i2c::{I2c, I2cError};
use super::{HwError, Result};

/// `I2C_SLAVE` from linux/i2c-dev.h: address for later reads and writes.
const I2C_SLAVE: u64 = 0x0703;

nix::ioctl_write_int_bad!(i2c_set_slave, I2C_SLAVE);

/// An I2C bus through `/dev/i2c-N`.
///
/// Calls block for as long as the transfer takes, which on the small
/// controllers this serves is a few hundred microseconds per byte.
pub struct LinuxI2c {
    file: File,
    path: PathBuf,
    selected: Option<u8>,
}

impl LinuxI2c {
    pub fn open(path: impl AsRef<Path>) -> io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        Ok(Self {
            file,
            path,
            selected: None,
        })
    }

    fn select(&mut self, address: u8) -> Result<()> {
        if self.selected != Some(address) {
            // SAFETY: the descriptor is an open i2c-dev file; the ioctl
            // takes the address by value.
            unsafe { i2c_set_slave(self.file.as_raw_fd(), address as i32) }
                .map_err(|e| HwError::Io(io::Error::from(e)))?;
            self.selected = Some(address);
        }
        Ok(())
    }

    fn map_error(&self, address: u8, error: io::Error) -> HwError {
        // ENXIO and EREMOTEIO are how i2c-dev reports a missing ACK.
        match error.raw_os_error() {
            Some(nix::libc::ENXIO | nix::libc::EREMOTEIO) => HwError::I2c(I2cError::NoAck(address)),
            _ => HwError::I2c(I2cError::Other(format!(
                "{} at {address:#04x}: {error}",
                self.path.display()
            ))),
        }
    }
}

#[async_trait]
impl I2c for LinuxI2c {
    async fn write(&mut self, addr: u8, data: &[u8]) -> Result<()> {
        self.select(addr)?;
        self.file
            .write_all(data)
            .map_err(|e| self.map_error(addr, e))
    }

    async fn read(&mut self, addr: u8, buffer: &mut [u8]) -> Result<()> {
        self.select(addr)?;
        self.file
            .read_exact(buffer)
            .map_err(|e| self.map_error(addr, e))
    }

    /// A write followed by a separate read, without a repeated start.
    async fn write_read(&mut self, addr: u8, write: &[u8], read: &mut [u8]) -> Result<()> {
        self.write(addr, write).await?;
        self.read(addr, read).await
    }

    async fn set_frequency(&mut self, _hz: u32) -> Result<()> {
        Err(HwError::NotSupported(
            "the bus clock is set in the device tree".into(),
        ))
    }
}

/// GPIO lines through the sysfs interface, `/sys/class/gpio`.
///
/// Line numbers are global kernel numbers, which on Zynq boards run past
/// 255, so this does not implement [`super::Gpio`].
#[derive(Clone, Debug)]
pub struct SysfsGpio {
    root: PathBuf,
}

impl Default for SysfsGpio {
    fn default() -> Self {
        Self::new("/sys/class/gpio")
    }
}

impl SysfsGpio {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: root.into() }
    }

    /// Exports line `number` if no one has yet and returns it.
    pub fn pin(&self, number: u32) -> Result<SysfsPin> {
        let dir = self.root.join(format!("gpio{number}"));
        if !dir.exists() {
            fs::write(self.root.join("export"), number.to_string())?;
            // The kernel makes the directory at once, but its files can
            // stay root-only for a moment until udev fixes them up.
            for _ in 0..50 {
                if dir.join("direction").exists() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        if !dir.join("direction").exists() {
            return Err(HwError::Other(format!(
                "gpio{number} did not appear after export"
            )));
        }
        Ok(SysfsPin { dir })
    }
}

/// One exported sysfs GPIO line.
#[derive(Clone, Debug)]
pub struct SysfsPin {
    dir: PathBuf,
}

impl SysfsPin {
    /// Makes the line an output already driving `value`, so it never
    /// glitches to the other level on the way.
    pub fn set_output(&mut self, value: PinValue) -> Result<()> {
        let direction = match value {
            PinValue::Low => "low",
            PinValue::High => "high",
        };
        fs::write(self.dir.join("direction"), direction)?;
        Ok(())
    }

    pub fn read_value(&self) -> Result<PinValue> {
        let text = fs::read_to_string(self.dir.join("value"))?;
        match text.trim() {
            "0" => Ok(PinValue::Low),
            "1" => Ok(PinValue::High),
            other => Err(HwError::Other(format!(
                "{} reads {other:?}",
                self.dir.display()
            ))),
        }
    }
}

#[async_trait]
impl GpioPin for SysfsPin {
    async fn set_mode(&mut self, mode: PinMode) -> Result<()> {
        let direction = match mode {
            PinMode::Input => "in",
            PinMode::Output => "out",
        };
        fs::write(self.dir.join("direction"), direction)?;
        Ok(())
    }

    async fn write(&mut self, value: PinValue) -> Result<()> {
        let text = if bool::from(value) { "1" } else { "0" };
        fs::write(self.dir.join("value"), text)?;
        Ok(())
    }

    async fn read(&mut self) -> Result<PinValue> {
        self.read_value()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_sysfs(lines: &[u32]) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "mujina-gpio-{}-{}",
            std::process::id(),
            lines
                .iter()
                .map(|n| n.to_string())
                .collect::<Vec<_>>()
                .join("-")
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("export"), "").unwrap();
        for n in lines {
            let dir = root.join(format!("gpio{n}"));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("value"), "0\n").unwrap();
            fs::write(dir.join("direction"), "in\n").unwrap();
        }
        root
    }

    #[tokio::test]
    async fn drives_and_reads_lines() {
        let root = fake_sysfs(&[888, 897]);
        let gpio = SysfsGpio::new(&root);

        let mut reset = gpio.pin(888).unwrap();
        reset.set_output(PinValue::Low).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("gpio888/direction")).unwrap(),
            "low"
        );
        reset.write(PinValue::High).await.unwrap();
        assert_eq!(reset.read().await.unwrap(), PinValue::High);

        let plug = gpio.pin(897).unwrap();
        assert_eq!(plug.read_value().unwrap(), PinValue::Low);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn exports_missing_lines() {
        let root = fake_sysfs(&[]);
        let gpio = SysfsGpio::new(&root);

        // Nothing makes the line, as when the number is wrong.
        assert!(gpio.pin(891).is_err());
        assert_eq!(fs::read_to_string(root.join("export")).unwrap(), "891");

        // Play the kernel: the line shows up a little after the export.
        let dir = root.join("gpio890");
        let kernel = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("direction"), "in\n").unwrap();
        });
        gpio.pin(890).unwrap();
        assert_eq!(fs::read_to_string(root.join("export")).unwrap(), "890");
        kernel.join().unwrap();
        fs::remove_dir_all(root).unwrap();
    }
}
