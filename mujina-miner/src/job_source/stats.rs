//! Share and connection counters a source keeps for the API.

use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};

/// Counters a job source shares with the scheduler.
///
/// Cloning gives another handle to the same counters.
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
    /// Counts a share the pool accepted.
    pub fn share_accepted(&self) {
        self.0.accepted.fetch_add(1, Ordering::Relaxed);
    }

    /// Counts a share the pool rejected.
    pub fn share_rejected(&self) {
        self.0.rejected.fetch_add(1, Ordering::Relaxed);
    }

    /// Records whether the source has a usable connection.
    pub fn set_connected(&self, connected: bool) {
        self.0.tracks_connection.store(true, Ordering::Relaxed);
        self.0.connected.store(connected, Ordering::Relaxed);
    }

    /// Returns the number of accepted shares.
    pub fn accepted(&self) -> u64 {
        self.0.accepted.load(Ordering::Relaxed)
    }

    /// Returns the number of rejected shares.
    pub fn rejected(&self) -> u64 {
        self.0.rejected.load(Ordering::Relaxed)
    }

    /// Returns whether the source is connected, or `None` for a source
    /// with no connection or one that has not tried to connect yet.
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
