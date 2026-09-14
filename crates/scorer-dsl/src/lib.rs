#![forbid(unsafe_code)]
//! Scoring-program compiler + evaluator (ARCHITECTURE §4; DSL surface owned
//! by reference-workload API.md §2; structural gate = state-scorer API.md §4
//! JSON Schema, implemented in Rust). Pure crate: no tokio, no I/O.
//!
//! The predicate core (grammar, bytecode, eval) lives in
//! `scorer_features::predicate` and is re-exported here.

pub mod program;
pub mod trajectory;

pub use program::{
    compile_program, evaluate, CompiledScoringProgram, CompiledStage, ComponentScore, Evaluation,
    NoveltyMixing, ProgramError, VisualTier,
};
pub use scorer_features::predicate::{
    compile_pred, eval, eval_i64, render_pred, Bytecode, Op, PredDoc, PredError, Reduce,
};
