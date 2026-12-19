//! Share and connection counters a source keeps for the API.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Counters shared between a job source and whoever reports on it.
///
/// Cloning gives another handle to the same counters. Updates are
/// relaxed atomic stores, so keeping them costs the source nothing
/// worth measuring.
#[derive(Clone, Debug, Default)]
pub struct SourceStats(Arc<Inner>);

#[derive(Debug, Default)]
struct Inner {
    accepted: AtomicU64,
    rejected: AtomicU64,
    /// Set once the source knows it has a connection to track.
    tracks_connection: AtomicBool,
    connected: AtomicBool,
}

impl SourceStats {
    pub fn share_accepted(&self) {
        self.0.accepted.fetch_add(1, Ordering::Relaxed);
    }

    pub fn share_rejected(&self) {
        self.0.rejected.fetch_add(1, Ordering::Relaxed);
    }

    pub fn set_connected(&self, connected: bool) {
        self.0.tracks_connection.store(true, Ordering::Relaxed);
        self.0.connected.store(connected, Ordering::Relaxed);
    }

    pub fn accepted(&self) -> u64 {
        self.0.accepted.load(Ordering::Relaxed)
    }

    pub fn rejected(&self) -> u64 {
        self.0.rejected.load(Ordering::Relaxed)
    }

    /// Whether the source is connected, or `None` for a source with no
    /// connection (or one that has not tried to connect yet).
    pub fn connected(&self) -> Option<bool> {
        self.0
            .tracks_connection
            .load(Ordering::Relaxed)
            .then(|| self.0.connected.load(Ordering::Relaxed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_share_the_counters() {
        let stats = SourceStats::default();
        let other = stats.clone();
        assert_eq!(stats.connected(), None);
        other.share_accepted();
        other.share_accepted();
        other.share_rejected();
        other.set_connected(true);
        assert_eq!(stats.accepted(), 2);
        assert_eq!(stats.rejected(), 1);
        assert_eq!(stats.connected(), Some(true));
        other.set_connected(false);
        assert_eq!(stats.connected(), Some(false));
    }
}
