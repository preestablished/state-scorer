//! Per-experiment stats (API.md §1.4) — atomics + a small mutex'd tail for
//! mean_count_novelty_last_1k and the latency histogram.

use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

#[derive(Default)]
pub struct ExperimentStats {
    pub batches_total: AtomicU64,
    pub states_total: AtomicU64,
    pub item_errors_total: AtomicU64,
    pub duplicates_total: AtomicU64,
    pub goal_hits_total: AtomicU64,
    pub prune_verdicts_total: AtomicU64,
    pub retries_deduped_total: AtomicU64,
    pub tail: Mutex<StatsTail>,
}

#[derive(Default)]
pub struct StatsTail {
    /// Ring of the last 1k count_novelty values.
    novelty: Vec<f64>,
    novelty_at: usize,
    /// Batch latencies in µs (bounded ring, 4096 entries).
    latency_us: Vec<u64>,
    latency_at: usize,
}

impl ExperimentStats {
    pub fn record_batch(&self, latency_us: u64, novelties: impl Iterator<Item = f64>) {
        self.batches_total.fetch_add(1, Ordering::Relaxed);
        let mut tail = self.tail.lock();
        for n in novelties {
            if tail.novelty.len() < 1000 {
                tail.novelty.push(n);
            } else {
                let at = tail.novelty_at % 1000;
                tail.novelty[at] = n;
            }
            tail.novelty_at = tail.novelty_at.wrapping_add(1);
        }
        if tail.latency_us.len() < 4096 {
            tail.latency_us.push(latency_us);
        } else {
            let at = tail.latency_at % 4096;
            tail.latency_us[at] = latency_us;
        }
        tail.latency_at = tail.latency_at.wrapping_add(1);
    }

    pub fn mean_count_novelty_last_1k(&self) -> f64 {
        let tail = self.tail.lock();
        if tail.novelty.is_empty() {
            return 0.0;
        }
        tail.novelty.iter().sum::<f64>() / tail.novelty.len() as f64
    }

    /// (p50, p90, p99, max) in µs over the retained latency ring.
    pub fn latency_percentiles(&self) -> (u64, u64, u64, u64) {
        let tail = self.tail.lock();
        if tail.latency_us.is_empty() {
            return (0, 0, 0, 0);
        }
        let mut v = tail.latency_us.clone();
        v.sort_unstable();
        let pick = |p: f64| v[((v.len() - 1) as f64 * p) as usize];
        (
            pick(0.50),
            pick(0.90),
            pick(0.99),
            *v.last().expect("non-empty"),
        )
    }

    pub fn dedup_rate(&self) -> f64 {
        let states = self.states_total.load(Ordering::Relaxed);
        if states == 0 {
            return 0.0;
        }
        self.duplicates_total.load(Ordering::Relaxed) as f64 / states as f64
    }
}
