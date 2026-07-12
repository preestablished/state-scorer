//! Predicate core: AST, type checking, postfix bytecode, stack evaluator.
//!
//! The grammar is reference-workload API.md §2.3 (normative); the full
//! grammar (`all`/`any`/`not` included) applies everywhere a predicate
//! appears — scoring-program predicates AND the feature map's `valid_when`
//! (ARCHITECTURE §4.2). This module lives in scorer-features (not
//! scorer-dsl) because `FieldSpec.valid_when` compiles to `Bytecode`;
//! scorer-dsl re-exports and builds program compilation on top.

use serde::Deserialize;
use smallvec::SmallVec;

use crate::{CompiledFeatureMap, DecodedState, FeatureValue, FieldId, FieldType, Stability};

/// Raw predicate document, straight from YAML/JSON.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum PredDoc {
    All {
        all: Vec<PredDoc>,
    },
    Any {
        any: Vec<PredDoc>,
    },
    Not {
        not: Box<PredDoc>,
    },
    Bit {
        feature: String,
        op: BitOpDoc,
        bit: u32,
    },
    Cmp {
        feature: String,
        op: CmpOpDoc,
        value: IntDoc,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CmpOpDoc {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BitOpDoc {
    BitSet,
    BitClear,
}

/// Integers may be decimal or `0x…` hex strings (refwork §2.3).
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum IntDoc {
    Int(i64),
    Hex(String),
}

impl IntDoc {
    pub fn value(&self) -> Result<i64, String> {
        match self {
            IntDoc::Int(v) => Ok(*v),
            IntDoc::Hex(s) => {
                let t = s.trim();
                let (neg, t) = match t.strip_prefix('-') {
                    Some(rest) => (true, rest),
                    None => (false, t),
                };
                let hex = t
                    .strip_prefix("0x")
                    .or_else(|| t.strip_prefix("0X"))
                    .ok_or_else(|| format!("integer string {s:?} is not 0x-prefixed hex"))?;
                let v = i64::from_str_radix(hex, 16)
                    .map_err(|e| format!("bad hex integer {s:?}: {e}"))?;
                Ok(if neg { -v } else { v })
            }
        }
    }
}

/// Flat postfix bytecode (ARCHITECTURE §4.2). Evaluated on a fixed-size
/// stack; no allocation during eval.
#[derive(Debug, Clone, PartialEq)]
pub enum Op {
    PushConst(i64),
    PushFeat(FieldId),
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    BitSet(FieldId, u8),
    BitClear(FieldId, u8),
    And,
    Or,
    Not,
    Popcount(FieldId),
    Identity(FieldId),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bytecode {
    pub ops: Vec<Op>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PredError {
    #[error("unknown feature {feature:?} in predicate {pred}")]
    UnknownFeature { feature: String, pred: String },
    #[error("volatile feature {feature:?} used in predicate {pred} (must be stability: stable)")]
    VolatileFeature { feature: String, pred: String },
    #[error("bytes feature {feature:?} used in predicate {pred} (bytes are hash/novelty-only)")]
    BytesFeature { feature: String, pred: String },
    #[error("{op} on non-bitflags feature {feature:?} in predicate {pred}")]
    BitOpOnNonFlags {
        op: String,
        feature: String,
        pred: String,
    },
    #[error("bit {bit} out of range for {feature:?} ({width_bits}-bit flags) in predicate {pred}")]
    BitOutOfRange {
        bit: u32,
        feature: String,
        width_bits: u32,
        pred: String,
    },
    #[error("bad integer literal in predicate {pred}: {detail}")]
    BadInt { detail: String, pred: String },
    #[error("empty {combinator} list in predicate {pred}")]
    EmptyCombinator { combinator: String, pred: String },
    #[error("predicate nesting exceeds depth 64 in predicate {pred}")]
    TooDeep { pred: String },
}

/// Render a predicate doc back to a compact form for error messages, so the
/// offending predicate is visible in compile errors (M2 accept-when).
pub fn render_pred(p: &PredDoc) -> String {
    match p {
        PredDoc::Cmp { feature, op, value } => {
            let v = match value {
                IntDoc::Int(v) => v.to_string(),
                IntDoc::Hex(s) => s.clone(),
            };
            let op = format!("{op:?}").to_lowercase();
            format!("{{feature: {feature}, op: {op}, value: {v}}}")
        }
        PredDoc::Bit { feature, op, bit } => {
            let op = match op {
                BitOpDoc::BitSet => "bit_set",
                BitOpDoc::BitClear => "bit_clear",
            };
            format!("{{feature: {feature}, op: {op}, bit: {bit}}}")
        }
        PredDoc::All { all } => {
            format!(
                "{{all: [{}]}}",
                all.iter().map(render_pred).collect::<Vec<_>>().join(", ")
            )
        }
        PredDoc::Any { any } => {
            format!(
                "{{any: [{}]}}",
                any.iter().map(render_pred).collect::<Vec<_>>().join(", ")
            )
        }
        PredDoc::Not { not } => format!("{{not: {}}}", render_pred(not)),
    }
}

fn is_bitflags(ty: FieldType) -> bool {
    matches!(
        ty,
        FieldType::Bitflags8 | FieldType::Bitflags16Le | FieldType::Bitflags32Le
    )
}

fn flags_width_bits(ty: FieldType) -> u32 {
    match ty {
        FieldType::Bitflags8 => 8,
        FieldType::Bitflags16Le => 16,
        FieldType::Bitflags32Le => 32,
        _ => 0,
    }
}

/// Compile a predicate against a compiled feature map: resolve identifiers,
/// enforce typing rules (refwork §1.3 rules 3–4; state-scorer API.md §4),
/// emit postfix bytecode.
pub fn compile_pred(doc: &PredDoc, map: &CompiledFeatureMap) -> Result<Bytecode, PredError> {
    let mut ops = Vec::new();
    emit(doc, map, &mut ops, 0)?;
    // The evaluator's stack is fixed at 16 slots; combinators compile to a
    // left fold so depth grows only with first-child nesting. Verify the
    // emitted code fits, so eval can never overflow in release builds.
    let (mut cur, mut max) = (0i32, 0i32);
    for op in &ops {
        cur += match op {
            Op::PushConst(_)
            | Op::PushFeat(_)
            | Op::BitSet(..)
            | Op::BitClear(..)
            | Op::Popcount(_)
            | Op::Identity(_) => 1,
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge | Op::And | Op::Or => -1,
            Op::Not => 0,
        };
        max = max.max(cur);
    }
    if max as usize > STACK {
        return Err(PredError::TooDeep {
            pred: render_pred(doc),
        });
    }
    Ok(Bytecode { ops })
}

fn resolve_pred_field(
    feature: &str,
    doc: &PredDoc,
    map: &CompiledFeatureMap,
) -> Result<FieldId, PredError> {
    let id = *map
        .by_name
        .get(feature)
        .ok_or_else(|| PredError::UnknownFeature {
            feature: feature.to_string(),
            pred: render_pred(doc),
        })?;
    let spec = &map.fields[id as usize];
    if spec.stability == Stability::Volatile {
        return Err(PredError::VolatileFeature {
            feature: feature.to_string(),
            pred: render_pred(doc),
        });
    }
    if matches!(spec.ty, FieldType::Bytes { .. }) {
        return Err(PredError::BytesFeature {
            feature: feature.to_string(),
            pred: render_pred(doc),
        });
    }
    Ok(id)
}

fn emit(
    doc: &PredDoc,
    map: &CompiledFeatureMap,
    ops: &mut Vec<Op>,
    depth: u32,
) -> Result<(), PredError> {
    if depth > 64 {
        return Err(PredError::TooDeep {
            pred: render_pred(doc),
        });
    }
    match doc {
        PredDoc::Cmp { feature, op, value } => {
            let id = resolve_pred_field(feature, doc, map)?;
            let v = value.value().map_err(|detail| PredError::BadInt {
                detail,
                pred: render_pred(doc),
            })?;
            ops.push(Op::PushFeat(id));
            ops.push(Op::PushConst(v));
            ops.push(match op {
                CmpOpDoc::Eq => Op::Eq,
                CmpOpDoc::Ne => Op::Ne,
                CmpOpDoc::Lt => Op::Lt,
                CmpOpDoc::Le => Op::Le,
                CmpOpDoc::Gt => Op::Gt,
                CmpOpDoc::Ge => Op::Ge,
            });
        }
        PredDoc::Bit { feature, op, bit } => {
            let id = resolve_pred_field(feature, doc, map)?;
            let spec = &map.fields[id as usize];
            if !is_bitflags(spec.ty) {
                let op = match op {
                    BitOpDoc::BitSet => "bit_set",
                    BitOpDoc::BitClear => "bit_clear",
                };
                return Err(PredError::BitOpOnNonFlags {
                    op: op.to_string(),
                    feature: feature.clone(),
                    pred: render_pred(doc),
                });
            }
            let width_bits = flags_width_bits(spec.ty);
            // The published schema allows bit 0..=31; we additionally reject
            // bits beyond the field's width (spec observation recorded in the
            // request resolution — stricter than the JSON Schema).
            if *bit > 31 || *bit >= width_bits {
                return Err(PredError::BitOutOfRange {
                    bit: *bit,
                    feature: feature.clone(),
                    width_bits,
                    pred: render_pred(doc),
                });
            }
            ops.push(match op {
                BitOpDoc::BitSet => Op::BitSet(id, *bit as u8),
                BitOpDoc::BitClear => Op::BitClear(id, *bit as u8),
            });
        }
        PredDoc::All { all } => {
            if all.is_empty() {
                return Err(PredError::EmptyCombinator {
                    combinator: "all".into(),
                    pred: render_pred(doc),
                });
            }
            emit(&all[0], map, ops, depth + 1)?;
            for p in &all[1..] {
                emit(p, map, ops, depth + 1)?;
                ops.push(Op::And);
            }
        }
        PredDoc::Any { any } => {
            if any.is_empty() {
                return Err(PredError::EmptyCombinator {
                    combinator: "any".into(),
                    pred: render_pred(doc),
                });
            }
            emit(&any[0], map, ops, depth + 1)?;
            for p in &any[1..] {
                emit(p, map, ops, depth + 1)?;
                ops.push(Op::Or);
            }
        }
        PredDoc::Not { not } => {
            emit(not, map, ops, depth + 1)?;
            ops.push(Op::Not);
        }
    }
    Ok(())
}

/// Reduce kinds for shaping expressions (refwork §2.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reduce {
    Identity,
    Popcount,
}

/// Stack value during eval. `Invalid` marks a `PushFeat` of a field whose
/// `valid_when` guard failed: any comparison consuming it yields false, so
/// the enclosing *leaf* evaluates false. NOTE this is not conservative under
/// negation (`not{leaf}` over a failed guard evaluates true) — semantics
/// pinned by test and flagged to reference-workload in the request
/// resolution.
#[derive(Clone, Copy)]
enum Val {
    Num(i64),
    Invalid,
}

impl Val {
    #[inline]
    fn truthy(self) -> bool {
        matches!(self, Val::Num(v) if v != 0)
    }
}

const STACK: usize = 16;

/// Evaluate a compiled predicate (0/1 result as bool).
pub fn eval(bc: &Bytecode, state: &DecodedState, validity: &[bool]) -> bool {
    match eval_val(bc, state, validity) {
        Val::Num(v) => v != 0,
        Val::Invalid => false,
    }
}

/// Evaluate a shaping reduce expression to i64. A reduce over a failed-guard
/// feature contributes 0.
pub fn eval_i64(bc: &Bytecode, state: &DecodedState, validity: &[bool]) -> i64 {
    match eval_val(bc, state, validity) {
        Val::Num(v) => v,
        Val::Invalid => 0,
    }
}

fn eval_val(bc: &Bytecode, state: &DecodedState, validity: &[bool]) -> Val {
    let mut stack = [Val::Num(0); STACK];
    let mut sp: usize = 0;

    // Feature reads: decoded values are ≤ 32-bit numerics, exactly
    // representable in i64. `Raw` never reaches here (compile rejects bytes
    // fields in predicates).
    #[inline]
    fn feat(state: &DecodedState, id: FieldId) -> i64 {
        match state.values[id as usize] {
            FeatureValue::UInt(v) => v as i64,
            FeatureValue::Int(v) => v,
            FeatureValue::Flags(v) => v as i64,
            FeatureValue::Raw => 0,
        }
    }

    #[inline]
    fn cmp(a: Val, b: Val, f: impl Fn(i64, i64) -> bool) -> Val {
        match (a, b) {
            (Val::Num(a), Val::Num(b)) => Val::Num(f(a, b) as i64),
            _ => Val::Num(0), // failed guard ⇒ leaf false
        }
    }

    for op in &bc.ops {
        match *op {
            Op::PushConst(v) => {
                stack[sp] = Val::Num(v);
                sp += 1;
            }
            Op::PushFeat(id) => {
                stack[sp] = if validity[id as usize] {
                    Val::Num(feat(state, id))
                } else {
                    Val::Invalid
                };
                sp += 1;
            }
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                sp -= 2;
                let (a, b) = (stack[sp], stack[sp + 1]);
                stack[sp] = match *op {
                    Op::Eq => cmp(a, b, |a, b| a == b),
                    Op::Ne => cmp(a, b, |a, b| a != b),
                    Op::Lt => cmp(a, b, |a, b| a < b),
                    Op::Le => cmp(a, b, |a, b| a <= b),
                    Op::Gt => cmp(a, b, |a, b| a > b),
                    Op::Ge => cmp(a, b, |a, b| a >= b),
                    _ => unreachable!(),
                };
                sp += 1;
            }
            Op::BitSet(id, bit) => {
                let hit = validity[id as usize] && ((feat(state, id) >> bit) & 1) == 1;
                stack[sp] = Val::Num(hit as i64);
                sp += 1;
            }
            Op::BitClear(id, bit) => {
                let hit = validity[id as usize] && ((feat(state, id) >> bit) & 1) == 0;
                stack[sp] = Val::Num(hit as i64);
                sp += 1;
            }
            Op::And => {
                sp -= 2;
                let r = stack[sp].truthy() && stack[sp + 1].truthy();
                stack[sp] = Val::Num(r as i64);
                sp += 1;
            }
            Op::Or => {
                sp -= 2;
                let r = stack[sp].truthy() || stack[sp + 1].truthy();
                stack[sp] = Val::Num(r as i64);
                sp += 1;
            }
            Op::Not => {
                let r = !stack[sp - 1].truthy();
                stack[sp - 1] = Val::Num(r as i64);
            }
            Op::Popcount(id) => {
                stack[sp] = if validity[id as usize] {
                    Val::Num((feat(state, id) as u64).count_ones() as i64)
                } else {
                    Val::Invalid
                };
                sp += 1;
            }
            Op::Identity(id) => {
                stack[sp] = if validity[id as usize] {
                    Val::Num(feat(state, id))
                } else {
                    Val::Invalid
                };
                sp += 1;
            }
        }
        debug_assert!(sp <= STACK, "predicate eval stack overflow");
    }
    debug_assert_eq!(sp, 1, "predicate bytecode must leave exactly one value");
    stack[0]
}

/// Compute per-field validity: `valid_when` guards evaluated against the
/// decoded state. Guards reference stable features and are evaluated with
/// all fields treated as valid (guards are not chained through other guards;
/// a guard reads raw stable values).
pub fn compute_validity(map: &CompiledFeatureMap, state: &DecodedState) -> SmallVec<[bool; 64]> {
    let all_valid: SmallVec<[bool; 64]> = smallvec::smallvec![true; map.fields.len()];
    let mut validity = all_valid.clone();
    for f in &map.fields {
        if let Some(bc) = &f.valid_when {
            validity[f.id as usize] = eval(bc, state, &all_valid);
        }
    }
    validity
}
