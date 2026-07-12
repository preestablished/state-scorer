//! Bounded batch-ID dedup window (API.md §1.1): the most recent N applied
//! `client_batch_id`s per experiment with their recorded response bytes.
//! A retried ID inside the window replays the recorded response
//! byte-identically with NO archive mutation. Serialized inside the
//! checkpoint (deterministic: insertion order, not map iteration), so the
//! guarantee survives restore.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BatchDedupWindow {
    capacity: usize,
    /// Insertion order (oldest front). Determinism: serialization uses this
    /// ordered form only.
    order: VecDeque<String>,
    #[serde(skip)]
    index: HashMap<String, Vec<u8>>,
    /// (id, recorded response bytes) parallel to `order` for serialization.
    entries: VecDeque<Vec<u8>>,
}

impl BatchDedupWindow {
    pub fn new(capacity: usize) -> Self {
        BatchDedupWindow {
            capacity,
            order: VecDeque::new(),
            index: HashMap::new(),
            entries: VecDeque::new(),
        }
    }

    pub fn get(&self, client_batch_id: &str) -> Option<&[u8]> {
        self.index.get(client_batch_id).map(|v| v.as_slice())
    }

    /// Record an applied batch. An ID that has aged out is treated as new.
    pub fn record(&mut self, client_batch_id: String, response_bytes: Vec<u8>) {
        if self.index.contains_key(&client_batch_id) {
            return; // already recorded (replays never re-record)
        }
        if self.capacity == 0 {
            return; // degenerate config: never record
        }
        // `>=`, not `==`: a restored window longer than the (possibly
        // reconfigured) capacity must drain, never grow unbounded
        // (adversarial-review finding 8)
        while self.order.len() >= self.capacity {
            match self.order.pop_front() {
                Some(old) => {
                    self.index.remove(&old);
                    self.entries.pop_front();
                }
                None => break,
            }
        }
        self.index
            .insert(client_batch_id.clone(), response_bytes.clone());
        self.order.push_back(client_batch_id);
        self.entries.push_back(response_bytes);
    }

    pub fn len(&self) -> usize {
        self.order.len()
    }

    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Rebuild the lookup index after deserialization (serde skips it).
    /// Fails on order/entries desync — a hash-consistent-but-malformed blob
    /// must not silently truncate (adversarial-review finding 8).
    pub fn rebuild_index(&mut self) -> Result<(), String> {
        if self.order.len() != self.entries.len() {
            return Err(format!(
                "dedup window desync: {} ids vs {} entries",
                self.order.len(),
                self.entries.len()
            ));
        }
        self.index = self
            .order
            .iter()
            .cloned()
            .zip(self.entries.iter().cloned())
            .collect();
        Ok(())
    }

    /// Clamp to the service-configured capacity after a restore (the
    /// serialized capacity must not override config), draining oldest
    /// entries if the restored window is longer.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        while self.order.len() > capacity {
            if let Some(old) = self.order.pop_front() {
                self.index.remove(&old);
                self.entries.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evicts_oldest_at_capacity() {
        let mut w = BatchDedupWindow::new(3);
        for i in 0..5 {
            w.record(format!("b{i}"), vec![i as u8]);
        }
        assert_eq!(w.len(), 3);
        assert!(w.get("b0").is_none(), "aged out");
        assert!(w.get("b1").is_none(), "aged out");
        assert_eq!(w.get("b4"), Some(&[4u8][..]));
        // an aged-out id is treated as NEW (re-recordable)
        w.record("b0".into(), vec![99]);
        assert_eq!(w.get("b0"), Some(&[99u8][..]));
    }

    #[test]
    fn replay_never_rerecords() {
        let mut w = BatchDedupWindow::new(2);
        w.record("a".into(), vec![1]);
        w.record("a".into(), vec![2]); // ignored
        assert_eq!(w.get("a"), Some(&[1u8][..]));
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn zero_capacity_records_nothing() {
        let mut w = BatchDedupWindow::new(0);
        w.record("a".into(), vec![1]);
        assert!(w.get("a").is_none());
        assert!(w.is_empty());
    }

    #[test]
    fn set_capacity_drains_oldest() {
        let mut w = BatchDedupWindow::new(10);
        for i in 0..6 {
            w.record(format!("b{i}"), vec![i as u8]);
        }
        w.set_capacity(2);
        assert_eq!(w.len(), 2);
        assert!(w.get("b3").is_none());
        assert_eq!(w.get("b5"), Some(&[5u8][..]));
        // and eviction keeps working at the new capacity
        w.record("b6".into(), vec![6]);
        assert_eq!(w.len(), 2);
        assert!(w.get("b4").is_none());
    }

    #[test]
    fn rebuild_index_rejects_desync() {
        let mut w = BatchDedupWindow::new(4);
        w.record("a".into(), vec![1]);
        w.entries.push_back(vec![2]); // simulate a malformed blob
        assert!(w.rebuild_index().is_err());
    }
}
