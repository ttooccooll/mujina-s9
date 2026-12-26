//! Control-board peripherals reached through Linux device files: an
//! i2c-dev bus, sysfs GPIOs and sysfs PWM fan outputs.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use async_trait::async_trait;

use super::FanOutputs;
use super::pic::ByteBus;
use crate::asic::bm13xx::peripherals::ResetLine;

/// One device on a Linux i2c-dev bus, accessed a byte at a time.
pub struct I2cDevice {
    file: File,
}

// I2C_SLAVE from <linux/i2c-dev.h>: select the target address.
nix::ioctl_write_int_bad!(i2c_set_target, 0x0703);

impl I2cDevice {
    /// Opens `bus` and selects the device at `addr`.
    pub fn open(bus: &Path, addr: u8) -> Result<Self> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(bus)
            .with_context(|| format!("open {}", bus.display()))?;
        // SAFETY: the fd is open for the lifetime of the call and the
        // ioctl takes a plain integer argument.
        unsafe { i2c_set_target(file.as_raw_fd(), i32::from(addr)) }
            .with_context(|| format!("select I2C address {addr:#04x} on {}", bus.display()))?;
        Ok(Self { file })
    }
}

impl ByteBus for I2cDevice {
    fn write_byte(&mut self, byte: u8) -> io::Result<()> {
        self.file.write_all(&[byte])
    }

    fn read_byte(&mut self) -> io::Result<u8> {
        let mut b = [0u8; 1];
        self.file.read_exact(&mut b)?;
        Ok(b[0])
    }
}

/// A sysfs GPIO used as the chain reset line.
///
/// Low holds the chips in reset.
#[derive(Clone)]
pub struct SysfsReset {
    root: PathBuf,
    gpio: u32,
}

impl SysfsReset {
    /// Opens the GPIO, exporting it if needed, and drives it low.
    pub fn open(root: &Path, gpio: u32) -> Result<Self> {
        let dir = root.join(format!("gpio{gpio}"));
        if !dir.exists() {
            fs::write(root.join("export"), gpio.to_string())
                .with_context(|| format!("export GPIO {gpio}"))?;
        }
        fs::write(dir.join("direction"), "low")
            .with_context(|| format!("set GPIO {gpio} as output"))?;
        Ok(Self {
            root: root.to_path_buf(),
            gpio,
        })
    }

    fn set(&self, high: bool) -> Result<()> {
        let path = self.root.join(format!("gpio{}/value", self.gpio));
        fs::write(&path, if high { "1" } else { "0" })
            .with_context(|| format!("write {}", path.display()))
    }
}

#[async_trait]
impl ResetLine for SysfsReset {
    async fn assert(&mut self) -> Result<()> {
        self.set(false)
    }

    async fn release(&mut self) -> Result<()> {
        self.set(true)
    }
}

/// The chassis fans, driven by sysfs PWM channels.
pub struct SysfsFans {
    channels: Vec<PathBuf>,
}

impl SysfsFans {
    /// Opens `channels` of the PWM chip at `chip`, exporting any that
    /// are not exported yet.
    pub fn open(chip: &Path, channels: &[u32]) -> Result<Self> {
        let mut paths = Vec::new();
        for ch in channels {
            let dir = chip.join(format!("pwm{ch}"));
            if !dir.exists() {
                fs::write(chip.join("export"), ch.to_string())
                    .with_context(|| format!("export PWM channel {ch}"))?;
            }
            paths.push(dir);
        }
        Ok(Self { channels: paths })
    }
}

impl FanOutputs for SysfsFans {
    /// Sets every channel to `percent` duty and enables it.
    fn set_percent(&self, percent: u8) -> Result<()> {
        let percent = u64::from(percent.min(100));
        for dir in &self.channels {
            let period: u64 = fs::read_to_string(dir.join("period"))
                .with_context(|| format!("read {}/period", dir.display()))?
                .trim()
                .parse()
                .context("parse PWM period")?;
            let period = if period == 0 {
                fs::write(dir.join("period"), "100000")?;
                100_000
            } else {
                period
            };
            fs::write(dir.join("duty_cycle"), (period * percent / 100).to_string())
                .with_context(|| format!("write {}/duty_cycle", dir.display()))?;
            fs::write(dir.join("enable"), "1")
                .with_context(|| format!("write {}/enable", dir.display()))?;
        }
        Ok(())
    }

    /// Reads back what each channel is set to, as a percent of its
    /// period.
    ///
    /// A channel that is disabled, has no period, or cannot be read
    /// shows as `None`.
    fn output_percents(&self) -> Vec<Option<u8>> {
        self.channels
            .iter()
            .map(|dir| {
                let read = |name: &str| -> Option<u64> {
                    fs::read_to_string(dir.join(name)).ok()?.trim().parse().ok()
                };
                let (period, duty) = (read("period")?, read("duty_cycle")?);
                if period == 0 || read("enable")? != 1 {
                    return None;
                }
                Some(((duty * 100 + period / 2) / period).min(100) as u8)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Returns an empty directory for one test.
    fn tempdir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mujina-s19jpro-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[tokio::test]
    async fn reset_line_writes_value() {
        let root = tempdir("gpio");
        fs::create_dir_all(root.join("gpio455")).unwrap();
        let mut reset = SysfsReset::open(&root, 455).unwrap();
        assert_eq!(
            fs::read_to_string(root.join("gpio455/direction")).unwrap(),
            "low"
        );
        reset.release().await.unwrap();
        assert_eq!(fs::read_to_string(root.join("gpio455/value")).unwrap(), "1");
        reset.assert().await.unwrap();
        assert_eq!(fs::read_to_string(root.join("gpio455/value")).unwrap(), "0");
    }

    #[test]
    fn fans_scale_duty_to_period() {
        let chip = tempdir("pwm");
        for ch in 0..2 {
            let d = chip.join(format!("pwm{ch}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("period"), "100000\n").unwrap();
        }
        let fans = SysfsFans::open(&chip, &[0, 1]).unwrap();
        fans.set_percent(60).unwrap();
        for ch in 0..2 {
            let d = chip.join(format!("pwm{ch}"));
            assert_eq!(fs::read_to_string(d.join("duty_cycle")).unwrap(), "60000");
            assert_eq!(fs::read_to_string(d.join("enable")).unwrap(), "1");
        }
    }

    #[test]
    fn fans_read_back_what_is_really_set() {
        let chip = tempdir("pwm-readback");
        for ch in 0..2 {
            let d = chip.join(format!("pwm{ch}"));
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join("period"), "100000\n").unwrap();
        }
        let fans = SysfsFans::open(&chip, &[0, 1]).unwrap();
        // Never enabled yet: unknown.
        assert_eq!(fans.output_percents(), vec![None, None]);
        fans.set_percent(30).unwrap();
        assert_eq!(fans.output_percents(), vec![Some(30), Some(30)]);
        // Something else (BOSminer on its way out, say) sets one to 100%.
        fs::write(chip.join("pwm0/duty_cycle"), "100000\n").unwrap();
        assert_eq!(fans.output_percents(), vec![Some(100), Some(30)]);
        fs::write(chip.join("pwm1/enable"), "0\n").unwrap();
        assert_eq!(fans.output_percents(), vec![Some(100), None]);
    }
}
