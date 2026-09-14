#![forbid(unsafe_code)]
//! tonic server: experiment registry, CPU batch pipeline (decode -> DSL ->
//! hash -> cell -> goal), archive lifecycle RPCs, metrics, /healthz.
//! ARCHITECTURE §2/§8/§9; wire contract API.md §1.

pub mod config;
pub mod http;
pub mod registry;
pub mod service;
pub mod stats;
pub mod trajeval;

pub use config::Config;
pub use registry::{ExperimentContext, Registry};
pub use service::ScorerService;

/// crate version + git sha (build.rs; "unknown" without .git)
pub fn version_string() -> String {
    format!("{}+{}", env!("CARGO_PKG_VERSION"), env!("SCORER_GIT_SHA"))
}
