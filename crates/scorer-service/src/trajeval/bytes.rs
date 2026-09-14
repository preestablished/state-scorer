//! Phase 3 (thermo-nuclear review C2): resolve `feature_bytes` for every
//! labeled frame, either from verified artifacts (`--artifacts-root`) or by
//! re-packing the trace/capture row's own decoded values through
//! `scorer_features::encode` (the canonical inverse of `decode`, review I2).
//!
//! Produces one total `Vec<Option<Frame>>` — `None` means unrecoverable —
//! rather than a recovered subset plus a parallel `missing_at` index list
//! (review I5): the splice into evaluations becomes a structural zip in
//! `engine::evaluate` instead of an `.expect()`-guarded positional scan.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use scorer_dsl::trajectory::FrameLabel;
use scorer_features::{encode, CompiledFeatureMap, EncodeError};

use super::artifacts::{b3, hash_eq, parse_jsonl, safe_relative, CaptureRow, TraceRow};
use super::cli::{Args, TrajevalError};
use super::engine::Frame;
use super::inputs::Inputs;
use super::Result;

/// Map an `EncodeError` back onto the pre-move `repack:` / `repack_roundtrip:`
/// message prefixes (thermo-nuclear review I2) so evaluator messages are
/// byte-identical to before the move into `scorer-features`.
fn repack_err(e: EncodeError) -> TrajevalError {
    match e {
        EncodeError::RoundTripDecode(_) | EncodeError::RoundTripMismatch(_) => {
            TrajevalError::Input(format!("repack_roundtrip: {e}"))
        }
        _ => TrajevalError::Input(format!("repack: {e}")),
    }
}

pub(crate) fn resolve(
    args: &Args,
    inputs: &Inputs,
    trace_rows: &[TraceRow],
    labels: &[FrameLabel],
) -> Result<(Vec<Option<Frame>>, &'static str)> {
    let inp = |m: String| TrajevalError::Input(m);

    // -- captures (optional) + layout_hash cross-check ---------------------
    let mut captures: HashMap<String, CaptureRow> = HashMap::new();
    if let Some(bytes) = &inputs.captures_bytes {
        let rows: Vec<CaptureRow> = parse_jsonl("--captures", bytes)?;
        for (i, row) in rows.into_iter().enumerate() {
            if !hash_eq(&row.layout_hash, &inputs.layout.blake3) {
                return Err(inp(format!(
                    "layout_hash_mismatch: --captures line {} carries a layout_hash that differs from --layout blake3",
                    i + 1
                )));
            }
            if let Some(fb) = &row.feature_bytes {
                if fb.len as u64 != inputs.expected_len as u64 {
                    return Err(inp(format!(
                        "--captures line {}: feature_bytes.len {} != Σ layout.ranges.len {}",
                        i + 1,
                        fb.len,
                        inputs.expected_len
                    )));
                }
            }
            if captures.insert(row.capture_id.clone(), row).is_some() {
                return Err(inp(format!(
                    "--captures line {}: duplicate capture_id",
                    i + 1
                )));
            }
        }
    }
    if args.artifacts_root.is_some() && inputs.captures_bytes.is_none() {
        return Err(inp("--artifacts-root requires --captures".into()));
    }

    // -- bytes per labeled frame (K2: raw preferred, repack fallback) ------------
    let bytes_source: &'static str = if args.artifacts_root.is_some() {
        "raw"
    } else {
        "repacked"
    };
    // Canonicalised once: `safe_relative` rejects `..` and absolute paths,
    // but not a symlink inside the tree pointing out of it. Re-checking the
    // prefix after resolving the join makes the "stays inside
    // --artifacts-root" containment claim true against symlinks too.
    let canon_artifacts_root: Option<PathBuf> = match &args.artifacts_root {
        Some(root) => Some(
            root.canonicalize()
                .map_err(|e| inp(format!("cannot resolve --artifacts-root: {e}")))?,
        ),
        None => None,
    };
    let captures_bytes_present = inputs.captures_bytes.is_some();

    let frames: Vec<Option<Frame>> = trace_rows
        .iter()
        .zip(labels.iter())
        .map(|(r, l)| {
            resolve_one(
                args,
                &inputs.map,
                &captures,
                canon_artifacts_root.as_deref(),
                captures_bytes_present,
                r,
                l,
            )
        })
        .collect::<Result<_>>()?;

    if args.verbose {
        let with_bytes = frames.iter().flatten().count();
        let missing = frames.len() - with_bytes;
        eprintln!(
            "trajeval: {} labeled frames, {} with bytes ({bytes_source}), {} missing captures",
            labels.len(),
            with_bytes,
            missing
        );
    }

    Ok((frames, bytes_source))
}

/// Resolve bytes for one (trace row, label) pair. `Ok(None)` ⇒ neither an
/// artifact nor a trace-row repack recovered this frame's bytes; the caller
/// splices a `MISSING_CAPTURE` item error for it (review I5).
fn resolve_one(
    args: &Args,
    map: &CompiledFeatureMap,
    captures: &HashMap<String, CaptureRow>,
    canon_artifacts_root: Option<&Path>,
    captures_bytes_present: bool,
    r: &TraceRow,
    l: &FrameLabel,
) -> Result<Option<Frame>> {
    let inp = |m: String| TrajevalError::Input(m);

    let cap = captures.get(&l.capture_id);
    if captures_bytes_present && cap.is_none() {
        // Try the trace row's own decoded values before declaring the
        // frame missing — the same inverse the `(_, None)` arm below
        // uses, and the trace row carries exactly those fields.
        if !r.decoded_order.is_empty() {
            if let Ok(bytes) = encode(map, &r.decoded_order, &r.decoded_values) {
                return Ok(Some(Frame {
                    capture_id: l.capture_id.clone(),
                    frame_index: l.frame_index,
                    bytes,
                }));
            }
        }
        return Ok(None);
    }
    let bytes = match (&args.artifacts_root, cap) {
        (Some(root), Some(cap)) => {
            let fb = cap.feature_bytes.as_ref().ok_or_else(|| {
                inp(format!(
                    "--captures row for capture {:?} has no feature_bytes; use the repack fallback (omit --artifacts-root)",
                    cap.capture_id
                ))
            })?;
            let rel = safe_relative(&fb.path)?;
            let joined = root.join(&rel);
            let canon = joined.canonicalize().map_err(|e| {
                inp(format!(
                    "cannot read feature_bytes artifact for capture {:?} under --artifacts-root: {e}",
                    cap.capture_id
                ))
            })?;
            if !canon.starts_with(canon_artifacts_root.unwrap()) {
                return Err(inp(format!(
                    "feature_bytes.ref for capture {:?} resolves outside --artifacts-root",
                    cap.capture_id
                )));
            }
            let data = std::fs::read(&canon).map_err(|e| {
                inp(format!(
                    "cannot read feature_bytes artifact for capture {:?} under --artifacts-root: {e}",
                    cap.capture_id
                ))
            })?;
            if data.len() != fb.len || !hash_eq(&b3(&data), &fb.blake3) {
                return Err(inp(format!(
                    "feature_bytes integrity failure for capture {:?} (len or blake3 differs from the index row)",
                    cap.capture_id
                )));
            }
            data
        }
        (None, Some(cap)) => encode(map, &cap.decoded_order, &cap.decoded_values)
            .map_err(repack_err)
            .map_err(|e| inp(format!("capture {:?}: {e}", cap.capture_id)))?,
        (_, None) => encode(map, &r.decoded_order, &r.decoded_values)
            .map_err(repack_err)
            .map_err(|e| inp(format!("trace capture {:?}: {e}", r.capture_id)))?,
    };
    if cap.is_some_and(|c| c.frame_index != l.frame_index) {
        return Err(inp(format!(
            "capture {:?}: frame_index differs between --captures and --trace",
            l.capture_id
        )));
    }
    Ok(Some(Frame {
        capture_id: l.capture_id.clone(),
        frame_index: l.frame_index,
        bytes,
    }))
}
