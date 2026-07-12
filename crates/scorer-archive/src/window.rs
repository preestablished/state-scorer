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
        if self.order.len() == self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.index.remove(&old);
                self.entries.pop_front();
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
    pub fn rebuild_index(&mut self) {
        self.index = self
            .order
            .iter()
            .cloned()
            .zip(self.entries.iter().cloned())
            .collect();
    }
}
