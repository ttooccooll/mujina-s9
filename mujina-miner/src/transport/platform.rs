//! Platform transport for boards wired to the host's own peripherals.
//!
//! A miner's control board reaches its hashboards through its own
//! UARTs, GPIOs, and I2C buses rather than through USB. Nothing on
//! such a bus announces itself, so configuration declares the board:
//! `MUJINA_PLATFORM_BOARD` names a board type, and the backplane looks
//! the type up among the virtual board descriptors.

use std::env;

/// Environment variable that declares a platform board.
pub const BOARD_VARIABLE: &str = "MUJINA_PLATFORM_BOARD";

/// Identifies a platform device.
///
/// The transport reports the same ID when a device connects and when
/// it disconnects.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceId(String);

impl DeviceId {
    /// Creates an ID from its text.
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// A board declared by configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformDeviceInfo {
    /// Key reported to the backplane.
    pub device_id: DeviceId,

    /// Board type, matched against the virtual board descriptors.
    pub board: String,
}

impl PlatformDeviceInfo {
    /// Reads the board declared in [`BOARD_VARIABLE`].
    ///
    /// Returns `None` when the variable is unset or blank.
    pub fn from_env() -> Option<Self> {
        Self::declared(env::var(BOARD_VARIABLE).ok().as_deref())
    }

    /// Returns the board that `value` declares, or `None` for no
    /// value or a blank one.
    fn declared(value: Option<&str>) -> Option<Self> {
        let board = value?.trim();
        if board.is_empty() {
            return None;
        }
        Some(Self {
            device_id: DeviceId::new(format!("platform-{board}")),
            board: board.to_string(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_board_type_declares_one_board() {
        assert_eq!(
            PlatformDeviceInfo::declared(Some(" s19jpro-amlogic\n")),
            Some(PlatformDeviceInfo {
                device_id: DeviceId::new("platform-s19jpro-amlogic"),
                board: "s19jpro-amlogic".to_string(),
            })
        );
    }

    #[test]
    fn no_value_or_a_blank_one_declares_nothing() {
        assert_eq!(PlatformDeviceInfo::declared(None), None);
        assert_eq!(PlatformDeviceInfo::declared(Some("")), None);
        assert_eq!(PlatformDeviceInfo::declared(Some("  ")), None);
    }
}
