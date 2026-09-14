//! Phase 1 (thermo-nuclear review C2): load every file, compute hashes,
//! parse + validate `layout.json`, and compile the feature map + scoring
//! program. Everything downstream reads from the returned [`Inputs`].

use scorer_dsl::{compile_program, CompiledScoringProgram};
use scorer_features::{compile, parse_feature_map, CompiledFeatureMap, ExtractRange};

use super::artifacts::{b3, read_flag, LayoutDoc};
use super::cli::{Args, TrajevalError};
use super::Result;

pub(crate) struct Inputs {
    pub map: CompiledFeatureMap,
    pub program: CompiledScoringProgram,
    pub ranges: Vec<ExtractRange>,
    pub expected_len: u32,
    pub layout: LayoutDoc,
    pub map_bytes: Vec<u8>,
    pub program_bytes: Vec<u8>,
    pub trace_bytes: Vec<u8>,
    pub captures_bytes: Option<Vec<u8>>,
    pub map_hash: String,
    pub program_hash: String,
    pub layout_file_hash: String,
    pub trace_hash: String,
    pub captures_hash: Option<String>,
    /// Warnings from the LOCAL compile (used verbatim in the evidence when
    /// `--engine inproc`; the grpc engine reports the SERVER's counts
    /// instead — see `engine::evaluate`).
    pub map_warning_count: usize,
    pub program_warning_count: usize,
    pub has_shaping: bool,
    pub shaping_names: Vec<String>,
}

pub(crate) fn load(args: &Args) -> Result<Inputs> {
    let inp = |m: String| TrajevalError::Input(m);

    // -- inputs + hashes -----------------------------------------------------
    let map_bytes = read_flag("--map", &args.map)?;
    let program_bytes = read_flag("--program", &args.program)?;
    let layout_bytes = read_flag("--layout", &args.layout)?;
    let trace_bytes = read_flag("--trace", &args.trace)?;
    let captures_bytes = match &args.captures {
        Some(p) => Some(read_flag("--captures", p)?),
        None => None,
    };
    let map_hash = b3(&map_bytes);
    let program_hash = b3(&program_bytes);
    let layout_file_hash = b3(&layout_bytes);
    let trace_hash = b3(&trace_bytes);
    let captures_hash = captures_bytes.as_deref().map(b3);

    // -- layout ----------------------------------------------------------------
    let layout: LayoutDoc = serde_json::from_slice(&layout_bytes)
        .map_err(|e| inp(format!("--layout is not a layout.json: {e}")))?;
    if layout.ranges.is_empty() {
        return Err(inp("--layout has no ranges".into()));
    }
    let ranges: Vec<ExtractRange> = layout
        .ranges
        .iter()
        .map(|r| ExtractRange {
            region: r.region.clone(),
            layout_version: r.layout_version,
            offset: r.offset,
            len: r.len,
        })
        .collect();
    let sum_len: u64 = ranges.iter().map(|r| r.len as u64).sum();
    if let Some(t) = layout.total_len {
        if t != sum_len {
            return Err(inp(format!(
                "--layout total_len {t} != Σ ranges.len {sum_len}"
            )));
        }
    }
    let expected_len =
        u32::try_from(sum_len).map_err(|_| inp("--layout Σ ranges.len exceeds u32".into()))?;

    // -- compile (both engines need the map for the byte-resolution phase) ---
    let map_doc =
        parse_feature_map(&map_bytes).map_err(|e| inp(format!("--map does not parse: {e}")))?;
    let (map, map_warnings) = compile(&map_doc, &map_bytes, &ranges, None).map_err(|errs| {
        inp(format!(
            "--map does not compile against --layout ({} error(s)): {}",
            errs.len(),
            errs.iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    if map.total_len as u64 != sum_len {
        return Err(inp(format!(
            "compiled map total_len {} != Σ layout.ranges.len {}",
            map.total_len, sum_len
        )));
    }
    let (program, program_warnings) = compile_program(&program_bytes, &map).map_err(|errs| {
        inp(format!(
            "--program does not compile ({} error(s)): {}",
            errs.len(),
            errs.iter()
                .map(|e| e.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        ))
    })?;
    let has_shaping = !program.shaping.is_empty();
    let shaping_names: Vec<String> = program.shaping.iter().map(|s| s.0.clone()).collect();

    // `compile_program` only rejects duplicate STAGE names
    // (`ProgramError::DuplicateStageName`); it does not check that a
    // shaping or penalty component's name differs from a stage's (or from
    // another shaping/penalty component's). A collision is silently
    // misclassified by `FrameEval::from_components`, which splits purely
    // by name — so reject it here, where the failure names the real cause.
    {
        let names = program.component_names();
        let mut seen = std::collections::BTreeSet::new();
        if let Some(dup) = names.iter().find(|n| !seen.insert((*n).clone())) {
            return Err(inp(format!(
                "--program has more than one component named {dup:?}; stage/shaping/penalty \
                 names must be distinct for the trajectory reduction"
            )));
        }
    }

    Ok(Inputs {
        map,
        program,
        ranges,
        expected_len,
        layout,
        map_bytes,
        program_bytes,
        trace_bytes,
        captures_bytes,
        map_hash,
        program_hash,
        layout_file_hash,
        trace_hash,
        captures_hash,
        map_warning_count: map_warnings.len(),
        program_warning_count: program_warnings.len(),
        has_shaping,
        shaping_names,
    })
}
