//! Program-level compiler + evaluator.
//!
//! Structure and semantics: reference-workload API.md §2.1–§2.3 (normative);
//! structural validation per state-scorer API.md §4 (JSON-Schema-equivalent,
//! implemented in Rust); compiled form per ARCHITECTURE §4.4; evaluator
//! semantics per refwork §2.2 / ARCHITECTURE §4.3.

use serde::Deserialize;
use smallvec::SmallVec;

use scorer_features::predicate::{
    compile_pred, eval, eval_i64, render_pred, Bytecode, Op, PredDoc, PredError,
};
use scorer_features::{CompiledFeatureMap, DecodedState, FieldType, Stability};

// ---------------------------------------------------------------------------
// Raw document (serde). Unknown top-level optional fields are ignored
// (forward compatibility — refwork document-conventions rule).
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct ProgramDoc {
    schema_version: u32,
    kind: String,
    meta: MetaDoc,
    stages: StagesDoc,
    #[serde(default)]
    shaping: Vec<ShapingDoc>,
    #[serde(default)]
    penalties: Vec<PenaltyDoc>,
    goal: GoalDoc,
    #[serde(default)]
    novelty: Option<NoveltyDoc>,
}

#[derive(Debug, Deserialize)]
struct MetaDoc {
    name: String,
    feature_map: String,
    version: u32,
}

#[derive(Debug, Deserialize)]
struct StagesDoc {
    #[serde(default = "default_true")]
    monotone: bool,
    list: Vec<StageDoc>,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct StageDoc {
    name: String,
    points: f64,
    when: PredDoc,
    #[serde(default)]
    requires: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct ShapingDoc {
    name: String,
    weight: f64,
    expr: ExprDoc,
}

#[derive(Debug, Deserialize)]
struct ExprDoc {
    feature: String,
    reduce: String,
}

#[derive(Debug, Deserialize)]
struct PenaltyDoc {
    name: String,
    when: PredDoc,
    action: String,
}

#[derive(Debug, Deserialize)]
struct GoalDoc {
    name: String,
    predicate: PredDoc,
}

// The novelty block is the one object API.md §4 marks
// `additionalProperties: false` (it is scorer-recognized, so typos here
// would silently change scoring) — spec-audit finding 4.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct NoveltyDoc {
    #[serde(default = "default_count_weight")]
    count_weight: f64,
    #[serde(default)]
    visual_weight: f64,
    #[serde(default)]
    visual_tier: Option<String>,
}

fn default_count_weight() -> f64 {
    1.0
}

// ---------------------------------------------------------------------------
// Compiled form (ARCHITECTURE §4.4)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VisualTier {
    Off,
    Phash,
    Rnd,
    Knn,
}

#[derive(Debug, Clone, Copy)]
pub struct NoveltyMixing {
    pub count_weight: f64,
    pub visual_weight: f64,
    pub visual_tier: VisualTier,
}

impl Default for NoveltyMixing {
    fn default() -> Self {
        // Absent novelty block ⇒ count-only defaults (API.md §4 notes).
        NoveltyMixing {
            count_weight: 1.0,
            visual_weight: 0.0,
            visual_tier: VisualTier::Off,
        }
    }
}

#[derive(Debug, Clone)]
pub struct CompiledStage {
    pub name: String,
    pub points: f64,
    pub when: Bytecode,
    /// Indices of prerequisite (earlier) stages.
    pub requires: SmallVec<[u16; 4]>,
}

#[derive(Debug, Clone)]
pub struct CompiledScoringProgram {
    pub schema_version: u32,
    pub meta_name: String,
    pub meta_feature_map: String,
    pub meta_version: u32,
    /// blake3 of the exact artifact bytes as loaded.
    pub program_hash: [u8; 32],
    /// Artifact order = ScoreResult.stage indexing (1-based).
    pub stages: Vec<CompiledStage>,
    pub shaping: Vec<(String, Bytecode, f64)>,
    /// action: prune — verdict-only.
    pub penalties: Vec<(String, Bytecode)>,
    pub goal: Bytecode,
    /// Normalized goal predicate for display (LoadScoringProgramResponse).
    pub goal_expr: String,
    pub novelty_cfg: NoveltyMixing,
}

impl CompiledScoringProgram {
    /// Component order for the response contract: stages, then shaping,
    /// then penalties (API.md §1.2 component_names).
    pub fn component_names(&self) -> Vec<String> {
        self.stages
            .iter()
            .map(|s| s.name.clone())
            .chain(self.shaping.iter().map(|s| s.0.clone()))
            .chain(self.penalties.iter().map(|p| p.0.clone()))
            .collect()
    }

    pub fn stage_names(&self) -> Vec<String> {
        self.stages.iter().map(|s| s.name.clone()).collect()
    }
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum ProgramError {
    #[error("artifact is not valid YAML/JSON: {0}")]
    Parse(String),
    #[error("unknown schema_version {0} (this compiler implements major 1)")]
    SchemaVersion(u32),
    #[error("kind {0:?} is not \"scoring-program\"")]
    Kind(String),
    #[error("meta.name {0:?} does not match [a-z0-9-]+")]
    MetaName(String),
    #[error("meta.version must be >= 1")]
    MetaVersion,
    #[error("stages.monotone: false is reserved in v1 (undefined semantics)")]
    MonotoneFalse,
    #[error("stages.list must have 1..=256 entries (got {0})")]
    StageCount(usize),
    #[error("shaping must have <= 64 entries (got {0})")]
    ShapingCount(usize),
    #[error("penalties must have <= 64 entries (got {0})")]
    PenaltyCount(usize),
    #[error("{kind} name {name:?} does not match [a-z][a-z0-9_]{{0,63}}")]
    BadIdent { kind: String, name: String },
    #[error("duplicate stage name {0:?}")]
    DuplicateStageName(String),
    #[error("stage {stage:?}: points must be >= 0")]
    NegativePoints { stage: String },
    #[error("stage {stage:?}: requires has more than 8 entries")]
    RequiresCount { stage: String },
    #[error("stage {stage:?}: requires references {referenced:?} which is not an EARLIER stage")]
    RequiresNotEarlier { stage: String, referenced: String },
    #[error("penalty {penalty:?}: action {action:?} is not \"prune\"")]
    BadAction { penalty: String, action: String },
    #[error("shaping {shaping:?}: unknown reduce {reduce:?} (identity|popcount)")]
    BadReduce { shaping: String, reduce: String },
    #[error("shaping {shaping:?}: unknown feature {feature:?}")]
    ShapingUnknownFeature { shaping: String, feature: String },
    #[error("shaping {shaping:?}: bytes feature {feature:?} not allowed in expressions")]
    ShapingBytesFeature { shaping: String, feature: String },
    #[error("shaping {shaping:?}: reduce popcount requires a bitflags* feature (got {feature:?})")]
    PopcountOnNonFlags { shaping: String, feature: String },
    #[error("novelty.count_weight/visual_weight must be >= 0")]
    NegativeNoveltyWeight,
    #[error("novelty.visual_tier {0:?} unknown (off|phash|rnd|knn)")]
    BadVisualTier(String),
    #[error("in {location}: {source}")]
    Pred { location: String, source: PredError },
}

fn ident_ok(s: &str) -> bool {
    if s.is_empty() || s.len() > 64 {
        return false;
    }
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn meta_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

// ---------------------------------------------------------------------------
// Compiler
// ---------------------------------------------------------------------------

/// Non-fatal compile warnings (LoadScoringProgramResponse.warnings).
pub type Warnings = Vec<String>;

pub fn compile_program(
    artifact_bytes: &[u8],
    map: &CompiledFeatureMap,
) -> Result<(CompiledScoringProgram, Warnings), Vec<ProgramError>> {
    let doc: ProgramDoc = match serde_yaml::from_slice(artifact_bytes) {
        Ok(d) => d,
        Err(e) => return Err(vec![ProgramError::Parse(e.to_string())]),
    };

    let mut errors: Vec<ProgramError> = Vec::new();
    let mut warnings: Warnings = Vec::new();

    if doc.schema_version != 1 {
        errors.push(ProgramError::SchemaVersion(doc.schema_version));
    }
    if doc.kind != "scoring-program" {
        errors.push(ProgramError::Kind(doc.kind.clone()));
    }
    if !meta_name_ok(&doc.meta.name) {
        errors.push(ProgramError::MetaName(doc.meta.name.clone()));
    }
    if doc.meta.version < 1 {
        errors.push(ProgramError::MetaVersion);
    }
    if !doc.stages.monotone {
        errors.push(ProgramError::MonotoneFalse);
    }
    if doc.stages.list.is_empty() || doc.stages.list.len() > 256 {
        errors.push(ProgramError::StageCount(doc.stages.list.len()));
    }
    if doc.shaping.len() > 64 {
        errors.push(ProgramError::ShapingCount(doc.shaping.len()));
    }
    if doc.penalties.len() > 64 {
        errors.push(ProgramError::PenaltyCount(doc.penalties.len()));
    }

    // -- stages -------------------------------------------------------------
    let mut stages: Vec<CompiledStage> = Vec::with_capacity(doc.stages.list.len());
    let mut stage_index: std::collections::HashMap<&str, u16> = std::collections::HashMap::new();
    for (i, s) in doc.stages.list.iter().enumerate() {
        if !ident_ok(&s.name) {
            errors.push(ProgramError::BadIdent {
                kind: "stage".into(),
                name: s.name.clone(),
            });
        }
        if stage_index.contains_key(s.name.as_str()) {
            errors.push(ProgramError::DuplicateStageName(s.name.clone()));
        }
        if s.points < 0.0 {
            errors.push(ProgramError::NegativePoints {
                stage: s.name.clone(),
            });
        }
        if s.requires.len() > 8 {
            errors.push(ProgramError::RequiresCount {
                stage: s.name.clone(),
            });
        }
        let mut requires: SmallVec<[u16; 4]> = SmallVec::new();
        for r in &s.requires {
            match stage_index.get(r.as_str()) {
                // only EARLIER stages are visible here — cycles impossible
                Some(&idx) => requires.push(idx),
                None => errors.push(ProgramError::RequiresNotEarlier {
                    stage: s.name.clone(),
                    referenced: r.clone(),
                }),
            }
        }
        let when = match compile_pred(&s.when, map) {
            Ok(bc) => bc,
            Err(e) => {
                errors.push(ProgramError::Pred {
                    location: format!("stage {:?} when", s.name),
                    source: e,
                });
                Bytecode::default()
            }
        };
        stage_index.insert(s.name.as_str(), i as u16);
        stages.push(CompiledStage {
            name: s.name.clone(),
            points: s.points,
            when,
            requires,
        });
    }

    // -- shaping --------------------------------------------------------------
    // A shaping expr is {feature, reduce}: compiles to a single-op bytecode.
    // Volatile feature here is a WARNING, not an error (API.md §4 semantics),
    // so field resolution is done manually rather than via compile_pred.
    let mut shaping: Vec<(String, Bytecode, f64)> = Vec::with_capacity(doc.shaping.len());
    for sh in &doc.shaping {
        if !ident_ok(&sh.name) {
            errors.push(ProgramError::BadIdent {
                kind: "shaping".into(),
                name: sh.name.clone(),
            });
        }
        let Some(&id) = map.by_name.get(&sh.expr.feature) else {
            errors.push(ProgramError::ShapingUnknownFeature {
                shaping: sh.name.clone(),
                feature: sh.expr.feature.clone(),
            });
            continue;
        };
        let spec = &map.fields[id as usize];
        if matches!(spec.ty, FieldType::Bytes { .. }) {
            errors.push(ProgramError::ShapingBytesFeature {
                shaping: sh.name.clone(),
                feature: sh.expr.feature.clone(),
            });
            continue;
        }
        if spec.stability == Stability::Volatile {
            warnings.push(format!(
                "shaping {:?}: volatile feature {:?} in expr (advisory reads)",
                sh.name, sh.expr.feature
            ));
        }
        let is_flags = matches!(
            spec.ty,
            FieldType::Bitflags8 | FieldType::Bitflags16Le | FieldType::Bitflags32Le
        );
        let op = match sh.expr.reduce.as_str() {
            "identity" => Op::Identity(id),
            "popcount" => {
                if !is_flags {
                    errors.push(ProgramError::PopcountOnNonFlags {
                        shaping: sh.name.clone(),
                        feature: sh.expr.feature.clone(),
                    });
                    continue;
                }
                Op::Popcount(id)
            }
            other => {
                errors.push(ProgramError::BadReduce {
                    shaping: sh.name.clone(),
                    reduce: other.to_string(),
                });
                continue;
            }
        };
        shaping.push((sh.name.clone(), Bytecode { ops: vec![op] }, sh.weight));
    }

    // -- penalties -------------------------------------------------------------
    let mut penalties: Vec<(String, Bytecode)> = Vec::with_capacity(doc.penalties.len());
    for p in &doc.penalties {
        if !ident_ok(&p.name) {
            errors.push(ProgramError::BadIdent {
                kind: "penalty".into(),
                name: p.name.clone(),
            });
        }
        if p.action != "prune" {
            errors.push(ProgramError::BadAction {
                penalty: p.name.clone(),
                action: p.action.clone(),
            });
        }
        match compile_pred(&p.when, map) {
            Ok(bc) => penalties.push((p.name.clone(), bc)),
            Err(e) => errors.push(ProgramError::Pred {
                location: format!("penalty {:?} when", p.name),
                source: e,
            }),
        }
    }

    // -- goal ---------------------------------------------------------------
    if !ident_ok(&doc.goal.name) {
        errors.push(ProgramError::BadIdent {
            kind: "goal".into(),
            name: doc.goal.name.clone(),
        });
    }
    let goal = match compile_pred(&doc.goal.predicate, map) {
        Ok(bc) => bc,
        Err(e) => {
            errors.push(ProgramError::Pred {
                location: "goal predicate".into(),
                source: e,
            });
            Bytecode::default()
        }
    };
    let goal_expr = render_pred(&doc.goal.predicate);

    // -- novelty block -----------------------------------------------------
    let novelty_cfg = match &doc.novelty {
        None => NoveltyMixing::default(),
        Some(n) => {
            if n.count_weight < 0.0 || n.visual_weight < 0.0 {
                errors.push(ProgramError::NegativeNoveltyWeight);
            }
            let visual_tier = match n.visual_tier.as_deref() {
                None | Some("off") => VisualTier::Off,
                Some("phash") => VisualTier::Phash,
                Some("rnd") => VisualTier::Rnd,
                Some("knn") => VisualTier::Knn,
                Some(other) => {
                    errors.push(ProgramError::BadVisualTier(other.to_string()));
                    VisualTier::Off
                }
            };
            if visual_tier != VisualTier::Off {
                // GPU tiers are Phase 8 (request scope): compile-accepted,
                // runtime-inert in this build. Visual novelty stays 0.
                warnings.push(format!(
                    "novelty.visual_tier {:?} accepted but inert: visual tiers are deferred (Phase 8); visual_novelty = 0",
                    n.visual_tier.as_deref().unwrap_or("off")
                ));
            }
            NoveltyMixing {
                count_weight: n.count_weight,
                visual_weight: n.visual_weight,
                visual_tier,
            }
        }
    };

    if !errors.is_empty() {
        return Err(errors);
    }

    Ok((
        CompiledScoringProgram {
            schema_version: doc.schema_version,
            meta_name: doc.meta.name,
            meta_feature_map: doc.meta.feature_map,
            meta_version: doc.meta.version,
            program_hash: *blake3::hash(artifact_bytes).as_bytes(),
            stages,
            shaping,
            penalties,
            goal,
            goal_expr,
            novelty_cfg,
        },
        warnings,
    ))
}

// ---------------------------------------------------------------------------
// Evaluator (refwork §2.2; ARCHITECTURE §4.3 — stateless on purpose)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub struct ComponentScore {
    pub name: String,
    /// stage: points if held else 0; shaping: weight·reduce(expr);
    /// penalty: always 0 (verdict-only).
    pub value: f64,
    /// stage: predicate holds + requires satisfied; shaping: always true;
    /// penalty: its `when` holds.
    pub unlocked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Evaluation {
    /// Σ points of held (gate-satisfied) stages + Σ shaping terms.
    pub progress_score: f64,
    /// Highest 1-based index of a held stage; 0 = none.
    pub stage: u32,
    /// Any penalty's `when` holds (verdict, never a score mutation).
    pub prune: bool,
    pub goal_hit: bool,
    /// Order: stages, then shaping, then penalties.
    pub components: Vec<ComponentScore>,
}

pub fn evaluate(
    program: &CompiledScoringProgram,
    state: &DecodedState,
    validity: &[bool],
) -> Evaluation {
    let mut components =
        Vec::with_capacity(program.stages.len() + program.shaping.len() + program.penalties.len());
    let mut progress = 0.0f64;
    let mut stage_out: u32 = 0;

    // Single forward pass: `requires` reference earlier stages only.
    let mut held: SmallVec<[bool; 32]> = SmallVec::with_capacity(program.stages.len());
    for (i, s) in program.stages.iter().enumerate() {
        let pred_holds = eval(&s.when, state, validity);
        let gate_ok = s.requires.iter().all(|&r| held[r as usize]);
        let h = pred_holds && gate_ok;
        held.push(h);
        if h {
            progress += s.points;
            stage_out = (i + 1) as u32;
        }
        components.push(ComponentScore {
            name: s.name.clone(),
            value: if h { s.points } else { 0.0 },
            unlocked: h,
        });
    }

    for (name, bc, weight) in &program.shaping {
        let v = *weight * eval_i64(bc, state, validity) as f64;
        progress += v;
        components.push(ComponentScore {
            name: name.clone(),
            value: v,
            unlocked: true,
        });
    }

    let mut prune = false;
    for (name, bc) in &program.penalties {
        let hit = eval(bc, state, validity);
        prune |= hit;
        components.push(ComponentScore {
            name: name.clone(),
            value: 0.0,
            unlocked: hit,
        });
    }

    let goal_hit = eval(&program.goal, state, validity);

    Evaluation {
        progress_score: progress,
        stage: stage_out,
        prune,
        goal_hit,
        components,
    }
}
