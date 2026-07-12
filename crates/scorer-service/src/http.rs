//! HTTP surface (API.md §6): GET /healthz and GET /metrics (Prometheus
//! text, hand-rendered — ARCHITECTURE §10 series minus GPU/visual ones).

use std::sync::atomic::Ordering;
use std::sync::Arc;

use axum::extract::State;
use axum::routing::get;
use axum::Router;

use crate::registry::Registry;

pub fn router(registry: Arc<Registry>) -> Router {
    Router::new()
        .route("/healthz", get(healthz))
        .route("/metrics", get(metrics))
        .with_state(registry)
}

async fn healthz() -> axum::Json<serde_json::Value> {
    axum::Json(serde_json::json!({ "status": "ok", "version": crate::version_string() }))
}

async fn metrics(State(registry): State<Arc<Registry>>) -> String {
    let mut out = String::new();
    let mut counter = |name: &str, help: &str, value: u64| {
        out.push_str(&format!(
            "# HELP {name} {help}\n# TYPE {name} counter\n{name} {value}\n"
        ));
    };
    let contexts = registry.all();
    let sum = |f: &dyn Fn(&crate::registry::ExperimentContext) -> u64| -> u64 {
        contexts.iter().map(|c| f(c)).sum()
    };
    counter(
        "scorer_batches_total",
        "Applied + score-only batches",
        sum(&|c| c.stats.batches_total.load(Ordering::Relaxed)),
    );
    counter(
        "scorer_states_total",
        "States scored",
        sum(&|c| c.stats.states_total.load(Ordering::Relaxed)),
    );
    counter(
        "scorer_item_errors_total",
        "Per-item errors",
        sum(&|c| c.stats.item_errors_total.load(Ordering::Relaxed)),
    );
    counter(
        "scorer_goal_hits_total",
        "Goal predicate hits",
        sum(&|c| c.stats.goal_hits_total.load(Ordering::Relaxed)),
    );
    counter(
        "scorer_prune_verdicts_total",
        "Prune verdicts",
        sum(&|c| c.stats.prune_verdicts_total.load(Ordering::Relaxed)),
    );
    counter(
        "scorer_batch_retries_deduped_total",
        "Batch-ID window replays",
        sum(&|c| c.stats.retries_deduped_total.load(Ordering::Relaxed)),
    );
    let cells: u64 = contexts
        .iter()
        .map(|c| c.state.read().archives.count.cells.len() as u64)
        .sum();
    out.push_str(&format!(
        "# HELP scorer_cells_total Distinct novelty cells\n# TYPE scorer_cells_total gauge\nscorer_cells_total {cells}\n"
    ));
    // per-experiment gauges (ARCHITECTURE §10 names; seconds units).
    // Deferred to M7 hardening: {stage} latency breakdown,
    // scorer_archive_bytes, scorer_archive_checkpoint_seconds,
    // item-error {kind} labels.
    out.push_str(
        "# HELP scorer_batch_latency_seconds ScoreBatch latency quantiles\n\
         # TYPE scorer_batch_latency_seconds gauge\n\
         # HELP scorer_dedup_rate duplicates / states scored\n\
         # TYPE scorer_dedup_rate gauge\n\
         # HELP scorer_cell_novelty_mean mean count-novelty over the last 1k states\n\
         # TYPE scorer_cell_novelty_mean gauge\n",
    );
    for c in &contexts {
        let (p50, p90, p99, max) = c.stats.latency_percentiles();
        let id = &c.experiment_id;
        let s = |us: u64| us as f64 / 1e6;
        out.push_str(&format!(
            "scorer_batch_latency_seconds{{experiment=\"{id}\",quantile=\"0.5\"}} {}\n\
             scorer_batch_latency_seconds{{experiment=\"{id}\",quantile=\"0.9\"}} {}\n\
             scorer_batch_latency_seconds{{experiment=\"{id}\",quantile=\"0.99\"}} {}\n\
             scorer_batch_latency_seconds{{experiment=\"{id}\",quantile=\"1.0\"}} {}\n\
             scorer_dedup_rate{{experiment=\"{id}\"}} {}\n\
             scorer_cell_novelty_mean{{experiment=\"{id}\"}} {}\n",
            s(p50),
            s(p90),
            s(p99),
            s(max),
            c.stats.dedup_rate(),
            c.stats.mean_count_novelty_last_1k(),
        ));
    }
    out
}
