//! Boards built into the machine the daemon runs on.
//!
//! Some miners run the daemon on their own control board, with the
//! hashboards wired to it directly rather than through USB: the Antminer
//! S9 is one. Such a board is found once at startup and never leaves.

/// Identifies a built-in board.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DeviceId(String);

impl DeviceId {
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }
}

/// A built-in board, and which virtual board descriptor builds it.
#[derive(Debug, Clone)]
pub struct PlatformDeviceInfo {
    pub device_id: DeviceId,
    /// The `device_type` of its
    /// [`VirtualBoardDescriptor`](crate::board::VirtualBoardDescriptor).
    pub device_type: &'static str,
}
