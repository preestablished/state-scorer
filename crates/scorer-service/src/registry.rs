//! Experiment registry and lifecycle state (ARCHITECTURE §2).

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::RwLock;

use crate::stats::ExperimentStats;
use scorer_archive::Archives;
use scorer_dsl::CompiledScoringProgram;
use scorer_features::CompiledFeatureMap;

pub struct ExperimentState {
    pub feature_map: Option<Arc<CompiledFeatureMap>>,
    pub program: Option<Arc<CompiledScoringProgram>>,
    pub archives: Archives,
    /// Last successfully restored checkpoint_id (retention protection).
    pub last_restored: Option<String>,
}

pub struct ExperimentContext {
    pub experiment_id: String,
    pub state: RwLock<ExperimentState>,
    pub stats: ExperimentStats,
}

impl ExperimentContext {
    pub fn new(experiment_id: String, window: usize) -> Self {
        ExperimentContext {
            experiment_id,
            state: RwLock::new(ExperimentState {
                feature_map: None,
                program: None,
                archives: Archives::new([0; 32], [0; 32], window),
                last_restored: None,
            }),
            stats: ExperimentStats::default(),
        }
    }
}

#[derive(Default)]
pub struct Registry {
    pub experiments: RwLock<HashMap<String, Arc<ExperimentContext>>>,
}

impl Registry {
    pub fn get(&self, id: &str) -> Option<Arc<ExperimentContext>> {
        self.experiments.read().get(id).cloned()
    }

    /// Load RPCs create the experiment on first touch.
    pub fn get_or_create(&self, id: &str, window: usize) -> Arc<ExperimentContext> {
        if let Some(ctx) = self.get(id) {
            return ctx;
        }
        let mut map = self.experiments.write();
        map.entry(id.to_string())
            .or_insert_with(|| Arc::new(ExperimentContext::new(id.to_string(), window)))
            .clone()
    }

    pub fn all(&self) -> Vec<Arc<ExperimentContext>> {
        self.experiments.read().values().cloned().collect()
    }
}
