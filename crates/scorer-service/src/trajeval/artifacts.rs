//! Artifact documents (owned by reference-workload; field names are pinned)
//! and small IO/parsing/hash helpers shared by the `inputs` and `bytes`
//! phases.

use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use super::cli::TrajevalError;
use super::Result;

// ---------------------------------------------------------------------------
// Artifact documents
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub(crate) struct LayoutDoc {
    pub ranges: Vec<RangeDoc>,
    pub blake3: String,
    #[serde(default)]
    pub total_len: Option<u64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct RangeDoc {
    pub region: String,
    pub layout_version: u32,
    pub offset: u64,
    pub len: u32,
}

#[derive(Debug, Deserialize)]
pub(crate) struct CaptureRow {
    pub capture_id: String,
    pub frame_index: u64,
    pub layout_hash: String,
    #[serde(default)]
    pub feature_bytes: Option<FeatureBytesRef>,
    #[serde(default)]
    pub decoded_order: Vec<String>,
    #[serde(default)]
    pub decoded_values: Vec<i64>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct FeatureBytesRef {
    #[serde(rename = "ref")]
    pub path: String,
    pub len: usize,
    pub blake3: String,
}

#[derive(Debug, Deserialize)]
pub(crate) struct TraceRow {
    pub capture_id: String,
    pub frame_index: u64,
    pub active_stages: Vec<String>,
    pub expected_highest_stage: String,
    pub prune: bool,
    pub goal: bool,
    pub first_boss_coverage: bool,
    #[serde(default)]
    pub decoded_order: Vec<String>,
    #[serde(default)]
    pub decoded_values: Vec<i64>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

pub(crate) fn b3(bytes: &[u8]) -> String {
    format!("blake3:{}", blake3::hash(bytes).to_hex())
}

pub(crate) fn norm_hash(s: &str) -> &str {
    match s.split_once(':') {
        Some((prefix, rest)) if prefix.eq_ignore_ascii_case("blake3") => rest,
        _ => s,
    }
}

pub(crate) fn hash_eq(a: &str, b: &str) -> bool {
    norm_hash(a).eq_ignore_ascii_case(norm_hash(b))
}

pub(crate) fn read_flag(flag: &str, path: &Path) -> Result<Vec<u8>> {
    std::fs::read(path).map_err(|e| TrajevalError::Input(format!("cannot read {flag}: {e}")))
}

pub(crate) fn parse_jsonl<T: for<'de> Deserialize<'de>>(
    flag: &str,
    bytes: &[u8],
) -> Result<Vec<T>> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| TrajevalError::Input(format!("{flag} is not UTF-8: {e}")))?;
    let mut rows = Vec::new();
    for (i, line) in text.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let row: T = serde_json::from_str(line)
            .map_err(|e| TrajevalError::Input(format!("{flag} line {}: {e}", i + 1)))?;
        rows.push(row);
    }
    if rows.is_empty() {
        return Err(TrajevalError::Input(format!("{flag} has no rows")));
    }
    Ok(rows)
}

/// A `feature_bytes.ref` must stay inside `--artifacts-root`.
pub(crate) fn safe_relative(rel: &str) -> Result<PathBuf> {
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(TrajevalError::Input(
            "feature_bytes.ref must be a plain relative path under --artifacts-root".into(),
        ));
    }
    Ok(p.to_path_buf())
}
