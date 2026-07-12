//! Clock injection (review decision, plan 05 §1): `created_unix_ms` sits
//! inside MANIFEST.json, which is inside the `archive_ref` hash — the
//! archive determinism test needs byte-identical refs between the restored
//! and control runs, so tests inject a fixed clock. Production uses
//! `SystemClock`. Spec observation (recorded in the request resolution): a
//! re-checkpoint at a different wall time changes `archive_ref` while file
//! bytes stay identical.

use std::time::{SystemTime, UNIX_EPOCH};

pub trait Clock: Send + Sync {
    fn unix_ms(&self) -> u64;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn unix_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct FixedClock(pub u64);

impl Clock for FixedClock {
    fn unix_ms(&self) -> u64 {
        self.0
    }
}
