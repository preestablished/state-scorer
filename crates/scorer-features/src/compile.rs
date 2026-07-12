//! Feature-map parse + load-time validation + compiled-layout derivation
//! (API.md §1.2 checks 1–4, §3 hard checks; ARCHITECTURE §3.4).
//! Every rule has a distinct structured error variant so rejection tests can
//! assert exact details.

use std::collections::HashMap;

use crate::predicate::{self, PredError};
use crate::schema::{DiscretizeDoc, FeatureMapDoc};
use crate::{
    CompiledFeatureMap, Discretize, ExtractRange, FieldId, FieldSpec, FieldType, FrameSpec,
    Semantics, Stability,
};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum MapError {
    #[error("artifact is not valid YAML/JSON: {0}")]
    Parse(String),
    #[error("unknown schema_version {0} (this parser implements major 1)")]
    SchemaVersion(u32),
    #[error("kind {0:?} is not \"feature-map\"")]
    Kind(String),
    #[error("meta.name {0:?} does not match [a-z0-9-]+")]
    MetaName(String),
    #[error("meta.version must be >= 1")]
    MetaVersion,
    #[error("duplicate region {0:?}")]
    DuplicateRegion(String),
    #[error("feature name {0:?} does not match [a-z][a-z0-9_]*")]
    BadFeatureName(String),
    #[error("duplicate feature name {0:?}")]
    DuplicateFeatureName(String),
    #[error("feature {feature:?} references region {region:?} not declared in regions")]
    UnknownRegion { feature: String, region: String },
    #[error("feature {feature:?}: bad offset: {detail}")]
    BadOffset { feature: String, detail: String },
    #[error("feature {feature:?}: unknown type {ty:?} (width declared: {width_declared})")]
    UnknownType {
        feature: String,
        ty: String,
        width_declared: bool,
    },
    #[error("feature {feature:?}: width {declared} conflicts with type-derived width {derived}")]
    WidthMismatch {
        feature: String,
        declared: u16,
        derived: u16,
    },
    #[error("feature {feature:?}: offset {offset} + width {width} exceeds region {region:?} size {size}")]
    OutOfRegionBounds {
        feature: String,
        offset: u64,
        width: u16,
        region: String,
        size: u64,
    },
    #[error("feature {feature:?}: unknown stability {stability:?} (stable|volatile)")]
    BadStability { feature: String, stability: String },
    #[error("feature {feature:?}: bitflags features require discretize bits or none")]
    BitflagsDiscretize { feature: String },
    #[error("feature {feature:?}: unknown or malformed discretize block: {detail}")]
    BadDiscretize { feature: String, detail: String },
    #[error("feature {feature:?}: bucket size must be >= 1")]
    BadBucketSize { feature: String },
    #[error("feature {feature:?}: threshold edges must be non-empty and strictly ascending")]
    BadThresholdEdges { feature: String },
    #[error("feature {feature:?}: grid cell_w/cell_h must be >= 1")]
    BadGridCell { feature: String },
    #[error("feature {feature:?}: grid {role} {referenced:?} does not name a feature in this map")]
    GridUnknownFeature {
        feature: String,
        role: String,
        referenced: String,
    },
    #[error("feature {feature:?}: grid {role} {referenced:?} must be an integer scalar type")]
    GridNotScalar {
        feature: String,
        role: String,
        referenced: String,
    },
    #[error("feature {feature:?}: grid room {referenced:?} must be stability: stable")]
    GridRoomVolatile { feature: String, referenced: String },
    #[error("feature {feature:?}: grid x/y feature {referenced:?} carries its own non-none discretize (no double-counting)")]
    GridDoubleCount { feature: String, referenced: String },
    #[error("feature {feature:?}: valid_when: {source}")]
    ValidWhen { feature: String, source: PredError },
    #[error("feature {feature:?}: valid_when references volatile feature {referenced:?}")]
    ValidWhenVolatile { feature: String, referenced: String },
    #[error("layout range {index} ({region:?} +{offset} len {len}) out of bounds of declared region size {size}")]
    LayoutRangeOutOfBounds {
        index: usize,
        region: String,
        offset: u64,
        len: u32,
        size: u64,
    },
    #[error("layout range {index} references region {region:?} not declared in regions")]
    LayoutUnknownRegion { index: usize, region: String },
    #[error("layout ranges {a} and {b} overlap in region {region:?}")]
    LayoutOverlap { a: usize, b: usize, region: String },
    #[error("layout range {index} has zero length")]
    LayoutZeroLen { index: usize },
    #[error("feature {feature:?} ({region:?} +{offset} width {width}) is not fully contained in exactly one layout range")]
    UncoveredFeature {
        feature: String,
        region: String,
        offset: u64,
        width: u16,
    },
    #[error("layout is empty")]
    EmptyLayout,
    #[error("region {region:?} declares size {size} above the supported max {max}")]
    RegionTooLarge { region: String, size: u64, max: u64 },
    #[error("layout total_len {total} exceeds the supported max {max}")]
    TotalLenTooLarge { total: u64, max: u64 },
    #[error("feature {feature:?}: discretize is not allowed on bytes fields (hash/novelty-exclusion only)")]
    BytesDiscretize { feature: String },
    #[error("feature {feature:?}: {what} {value} exceeds the supported max {max}")]
    DiscretizeParamTooLarge {
        feature: String,
        what: String,
        value: u64,
        max: u64,
    },
}

/// Declared region sizes above this are rejected outright: with sizes and
/// offsets bounded, all downstream u64 end-offset arithmetic is
/// overflow-free by construction (adversarial-review finding 2 — a
/// u64::MAX region size passed saturating bounds checks and let later
/// unchecked adds wrap in release builds).
pub const MAX_REGION_SIZE: u64 = 1 << 32; // 4 GiB
/// Packed feature_bytes buffers above this are rejected (Σ ranges[].len).
pub const MAX_TOTAL_LEN: u64 = 1 << 28; // 256 MiB
/// Bucket sizes / grid cell dimensions must fit i64 (floor division runs
/// in the i64 domain; a larger u64 would flip the divisor negative).
pub const MAX_DISCRETIZE_PARAM: u64 = i64::MAX as u64;

/// Non-fatal load warnings (returned in LoadFeatureMapResponse.warnings).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warning(pub String);

/// Parse the artifact bytes (YAML; JSON accepted since YAML 1.2 is a
/// superset for our purposes). Unknown optional keys are ignored.
pub fn parse_feature_map(bytes: &[u8]) -> Result<FeatureMapDoc, MapError> {
    serde_yaml::from_slice(bytes).map_err(|e| MapError::Parse(e.to_string()))
}

const NAME_RE_HELP: fn(&str) -> bool = |s: &str| {
    let mut chars = s.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
};

fn meta_name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

/// Compile + validate a parsed map against a compiled layout.
///
/// `artifact_bytes` are the exact bytes as loaded (map_hash input — no
/// re-serialization, API.md §2).
pub fn compile(
    doc: &FeatureMapDoc,
    artifact_bytes: &[u8],
    layout: &[ExtractRange],
    frame: Option<FrameSpec>,
) -> Result<(CompiledFeatureMap, Vec<Warning>), Vec<MapError>> {
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    // -- document-level checks -------------------------------------------
    if doc.schema_version != 1 {
        errors.push(MapError::SchemaVersion(doc.schema_version));
    }
    if doc.kind != "feature-map" {
        errors.push(MapError::Kind(doc.kind.clone()));
    }
    if !meta_name_ok(&doc.meta.name) {
        errors.push(MapError::MetaName(doc.meta.name.clone()));
    }
    if doc.meta.version < 1 {
        errors.push(MapError::MetaVersion);
    }

    // -- regions -----------------------------------------------------------
    let mut regions: HashMap<&str, u64> = HashMap::new();
    for r in &doc.regions {
        if r.size > MAX_REGION_SIZE {
            errors.push(MapError::RegionTooLarge {
                region: r.name.clone(),
                size: r.size,
                max: MAX_REGION_SIZE,
            });
        }
        if regions.insert(r.name.as_str(), r.size).is_some() {
            errors.push(MapError::DuplicateRegion(r.name.clone()));
        }
    }

    // -- layout checks 1 + bounds (API.md §1.2 check 1) ---------------------
    if layout.is_empty() {
        errors.push(MapError::EmptyLayout);
    }
    for (i, r) in layout.iter().enumerate() {
        if r.len == 0 {
            errors.push(MapError::LayoutZeroLen { index: i });
        }
        match regions.get(r.region.as_str()) {
            None => errors.push(MapError::LayoutUnknownRegion {
                index: i,
                region: r.region.clone(),
            }),
            Some(&size) => {
                if r.offset.saturating_add(r.len as u64) > size {
                    errors.push(MapError::LayoutRangeOutOfBounds {
                        index: i,
                        region: r.region.clone(),
                        offset: r.offset,
                        len: r.len,
                        size,
                    });
                }
            }
        }
    }
    // non-overlap per region
    for i in 0..layout.len() {
        for j in (i + 1)..layout.len() {
            let (a, b) = (&layout[i], &layout[j]);
            if a.region == b.region {
                // saturating: erroneous huge ranges (already rejected by the
                // bounds/size checks above) must not wrap into a
                // false-negative overlap verdict
                let a_end = a.offset.saturating_add(a.len as u64);
                let b_end = b.offset.saturating_add(b.len as u64);
                if a.offset < b_end && b.offset < a_end {
                    errors.push(MapError::LayoutOverlap {
                        a: i,
                        b: j,
                        region: a.region.clone(),
                    });
                }
            }
        }
    }
    // packed base offsets (packing order = list order); u64 accumulation +
    // explicit cap keeps this overflow-free on every target width
    let mut packed_base = Vec::with_capacity(layout.len());
    let mut total_len_u64: u64 = 0;
    for r in layout {
        packed_base.push(total_len_u64 as usize);
        total_len_u64 += r.len as u64; // len is u32; bounded by ranges * u32
    }
    if total_len_u64 > MAX_TOTAL_LEN {
        errors.push(MapError::TotalLenTooLarge {
            total: total_len_u64,
            max: MAX_TOTAL_LEN,
        });
        total_len_u64 = 0; // neutralize downstream derivation on bad input
    }
    let total_len = total_len_u64 as usize;

    // -- first pass over features: everything except grid/valid_when -------
    struct Pre<'a> {
        doc_index: usize,
        name: &'a str,
        region: &'a str,
        offset: u64,
        ty: FieldType,
        stability: Stability,
        semantics: Semantics,
    }
    let mut by_name: HashMap<String, FieldId> = HashMap::new();
    let mut pre: Vec<Pre> = Vec::with_capacity(doc.features.len());

    for (idx, f) in doc.features.iter().enumerate() {
        if !NAME_RE_HELP(&f.name) {
            errors.push(MapError::BadFeatureName(f.name.clone()));
        }
        if by_name.contains_key(&f.name) {
            errors.push(MapError::DuplicateFeatureName(f.name.clone()));
            continue;
        }

        let offset = match f.offset.value() {
            Ok(v) => v,
            Err(detail) => {
                errors.push(MapError::BadOffset {
                    feature: f.name.clone(),
                    detail,
                });
                continue;
            }
        };

        let ty = match FieldType::parse(&f.ty, f.width) {
            Some(ty) => ty,
            None => {
                errors.push(MapError::UnknownType {
                    feature: f.name.clone(),
                    ty: f.ty.clone(),
                    width_declared: f.width.is_some(),
                });
                continue;
            }
        };
        // width must equal derived value when present (required for bytes,
        // enforced by FieldType::parse returning None without it).
        if let Some(w) = f.width {
            if !matches!(ty, FieldType::Bytes { .. }) && w != ty.width() {
                errors.push(MapError::WidthMismatch {
                    feature: f.name.clone(),
                    declared: w,
                    derived: ty.width(),
                });
            }
        }

        let stability = match f.stability.as_str() {
            "stable" => Stability::Stable,
            "volatile" => Stability::Volatile,
            other => {
                errors.push(MapError::BadStability {
                    feature: f.name.clone(),
                    stability: other.to_string(),
                });
                continue;
            }
        };

        let semantics = Semantics::parse(&f.semantics).unwrap_or_else(|| {
            warnings.push(Warning(format!(
                "feature {:?}: unknown semantics {:?} treated as opaque",
                f.name, f.semantics
            )));
            Semantics::Opaque
        });

        match regions.get(f.region.as_str()) {
            None => {
                errors.push(MapError::UnknownRegion {
                    feature: f.name.clone(),
                    region: f.region.clone(),
                });
                continue;
            }
            Some(&size) => {
                if offset.saturating_add(ty.width() as u64) > size {
                    errors.push(MapError::OutOfRegionBounds {
                        feature: f.name.clone(),
                        offset,
                        width: ty.width(),
                        region: f.region.clone(),
                        size,
                    });
                    continue;
                }
            }
        }

        let id = pre.len() as FieldId;
        by_name.insert(f.name.clone(), id);
        pre.push(Pre {
            doc_index: idx,
            name: &f.name,
            region: &f.region,
            offset,
            ty,
            stability,
            semantics,
        });
    }

    // On first-pass structural failure, later passes reference by_name and
    // could produce misleading cascades — but partial resolution is fine:
    // continue collecting, callers get every independent error at once.

    // -- second pass: discretize (needs by_name for grid) -------------------
    let mut discretizes: Vec<Discretize> = Vec::with_capacity(pre.len());
    for p in &pre {
        let f = &doc.features[p.doc_index];
        let d = match &f.discretize {
            None | Some(DiscretizeDoc::None) => Discretize::None,
            Some(DiscretizeDoc::Identity) => Discretize::Identity,
            Some(DiscretizeDoc::Bucket { size }) => {
                if *size == 0 {
                    errors.push(MapError::BadBucketSize {
                        feature: p.name.to_string(),
                    });
                    Discretize::None
                } else {
                    Discretize::Bucket { size: *size }
                }
            }
            Some(DiscretizeDoc::Threshold { edges }) => {
                if edges.is_empty() || edges.windows(2).any(|w| w[0] >= w[1]) {
                    errors.push(MapError::BadThresholdEdges {
                        feature: p.name.to_string(),
                    });
                    Discretize::None
                } else {
                    Discretize::Threshold {
                        edges: edges.clone(),
                    }
                }
            }
            Some(DiscretizeDoc::Bits) => Discretize::Bits,
            Some(DiscretizeDoc::Grid {
                x,
                y,
                room,
                cell_w,
                cell_h,
            }) => {
                let mut ok = true;
                if *cell_w == 0 || *cell_h == 0 {
                    errors.push(MapError::BadGridCell {
                        feature: p.name.to_string(),
                    });
                    ok = false;
                }
                let mut resolve = |role: &str, name: &str| -> Option<FieldId> {
                    match by_name.get(name) {
                        Some(&id) => Some(id),
                        None => {
                            errors.push(MapError::GridUnknownFeature {
                                feature: p.name.to_string(),
                                role: role.to_string(),
                                referenced: name.to_string(),
                            });
                            None
                        }
                    }
                };
                let xid = resolve("x", x);
                let yid = resolve("y", y);
                let rid = resolve("room", room);
                match (xid, yid, rid) {
                    (Some(xid), Some(yid), Some(rid)) if ok => {
                        for (role, id) in [("x", xid), ("y", yid)] {
                            if !pre[id as usize].ty.is_integer_scalar() {
                                errors.push(MapError::GridNotScalar {
                                    feature: p.name.to_string(),
                                    role: role.to_string(),
                                    referenced: pre[id as usize].name.to_string(),
                                });
                                ok = false;
                            }
                        }
                        if pre[rid as usize].stability != Stability::Stable {
                            errors.push(MapError::GridRoomVolatile {
                                feature: p.name.to_string(),
                                referenced: pre[rid as usize].name.to_string(),
                            });
                            ok = false;
                        }
                        if ok {
                            Discretize::Grid {
                                x: xid,
                                y: yid,
                                room: rid,
                                cell_w: *cell_w,
                                cell_h: *cell_h,
                            }
                        } else {
                            Discretize::None
                        }
                    }
                    _ => Discretize::None,
                }
            }
        };
        // bitflags discretize rule (refwork §1.3 rule 2)
        if matches!(
            p.ty,
            FieldType::Bitflags8 | FieldType::Bitflags16Le | FieldType::Bitflags32Le
        ) && !matches!(d, Discretize::Bits | Discretize::None)
        {
            errors.push(MapError::BitflagsDiscretize {
                feature: p.name.to_string(),
            });
        }
        // bytes fields are hash/novelty-EXCLUSION only: any non-none
        // discretize is rejected — cells.rs relies on this invariant, and
        // `bits` on a wide bytes field would emit 8·width tuple elements
        // per scored state (adversarial-review finding 5)
        if matches!(p.ty, FieldType::Bytes { .. }) && !matches!(d, Discretize::None) {
            errors.push(MapError::BytesDiscretize {
                feature: p.name.to_string(),
            });
        }
        // floor division runs in the i64 domain: parameters above i64::MAX
        // would flip the divisor negative (adversarial-review finding 9)
        let too_large = |what: &str, value: u64, errors: &mut Vec<MapError>| {
            if value > MAX_DISCRETIZE_PARAM {
                errors.push(MapError::DiscretizeParamTooLarge {
                    feature: p.name.to_string(),
                    what: what.to_string(),
                    value,
                    max: MAX_DISCRETIZE_PARAM,
                });
            }
        };
        match &d {
            Discretize::Bucket { size } => too_large("bucket size", *size, &mut errors),
            Discretize::Grid { cell_w, cell_h, .. } => {
                too_large("grid cell_w", *cell_w, &mut errors);
                too_large("grid cell_h", *cell_h, &mut errors);
            }
            _ => {}
        }
        discretizes.push(d);
    }

    // grid x/y no-double-counting (refwork §1.3 rule 7): a feature referenced
    // as x or y must not carry its own non-none discretize unless it is the
    // carrying feature itself.
    for (i, d) in discretizes.iter().enumerate() {
        if let Discretize::Grid { x, y, .. } = d {
            for id in [*x, *y] {
                if id as usize != i && !matches!(discretizes[id as usize], Discretize::None) {
                    errors.push(MapError::GridDoubleCount {
                        feature: pre[i].name.to_string(),
                        referenced: pre[id as usize].name.to_string(),
                    });
                }
            }
        }
    }

    // -- coverage + buf_offset derivation (API.md §1.2 checks 2–3) ---------
    let mut buf_offsets: Vec<usize> = Vec::with_capacity(pre.len());
    for p in &pre {
        let width = p.ty.width() as u64;
        let mut found: Option<usize> = None;
        for (ri, r) in layout.iter().enumerate() {
            if r.region == p.region
                && p.offset >= r.offset
                // saturating: defensive against erroneous huge values that
                // earlier checks already pushed errors for
                && p.offset.saturating_add(width) <= r.offset.saturating_add(r.len as u64)
            {
                found = Some(ri);
                break; // ranges are non-overlapping; first match is the only one
            }
        }
        match found {
            Some(ri) => {
                buf_offsets.push(packed_base[ri] + (p.offset - layout[ri].offset) as usize);
            }
            None => {
                errors.push(MapError::UncoveredFeature {
                    feature: p.name.to_string(),
                    region: p.region.to_string(),
                    offset: p.offset,
                    width: p.ty.width(),
                });
                buf_offsets.push(0);
            }
        }
    }

    // -- build the map (needed to compile valid_when guards) ---------------
    let mut fields: Vec<FieldSpec> = pre
        .iter()
        .enumerate()
        .map(|(i, p)| FieldSpec {
            id: i as FieldId,
            name: p.name.to_string(),
            region: p.region.to_string(),
            region_offset: p.offset,
            buf_offset: buf_offsets[i],
            width: p.ty.width(),
            ty: p.ty,
            semantics: p.semantics,
            stability: p.stability,
            discretize: discretizes[i].clone(),
            valid_when: None,
        })
        .collect();

    let stable_fields: Vec<FieldId> = fields
        .iter()
        .filter(|f| f.stability == Stability::Stable)
        .map(|f| f.id)
        .collect();
    let novelty_fields: Vec<FieldId> = fields
        .iter()
        .filter(|f| !matches!(f.discretize, Discretize::None))
        .map(|f| f.id)
        .collect();

    let mut map = CompiledFeatureMap {
        schema_version: doc.schema_version,
        meta_name: doc.meta.name.clone(),
        meta_version: doc.meta.version,
        map_hash: *blake3::hash(artifact_bytes).as_bytes(),
        stable_layout_hash: [0; 32], // filled below
        fields: Vec::new(),          // moved in below after guard compilation
        by_name: by_name.clone(),
        layout: layout.to_vec(),
        total_len,
        stable_fields,
        novelty_fields,
        frame,
        regions: doc
            .regions
            .iter()
            .map(|r| (r.name.clone(), r.size))
            .collect(),
    };

    // stable_layout_hash: canonical serialization of the hash-relevant
    // subset (ARCHITECTURE §5): regions[].{name,size} in map order, then
    // every stable feature's {name, region, offset, type} in map order.
    // Encoding: length-prefixed strings (u32 LE) and LE integers — explicit
    // and platform-independent.
    {
        let mut h = blake3::Hasher::new();
        h.update(b"determinism.state-scorer.stable-layout.v1");
        for r in &doc.regions {
            h.update(&(r.name.len() as u32).to_le_bytes());
            h.update(r.name.as_bytes());
            h.update(&r.size.to_le_bytes());
        }
        for f in fields.iter().filter(|f| f.stability == Stability::Stable) {
            h.update(&(f.name.len() as u32).to_le_bytes());
            h.update(f.name.as_bytes());
            h.update(&(f.region.len() as u32).to_le_bytes());
            h.update(f.region.as_bytes());
            h.update(&f.region_offset.to_le_bytes());
            let ty = f.ty.name();
            h.update(&(ty.len() as u32).to_le_bytes());
            h.update(ty.as_bytes());
            if let FieldType::Bytes { width } = f.ty {
                h.update(&width.to_le_bytes());
            }
        }
        map.stable_layout_hash = *h.finalize().as_bytes();
    }

    // -- valid_when guards (full predicate grammar; needs the map) ---------
    // Temporarily install fields so compile_pred can resolve identifiers.
    map.fields = fields.clone();
    for (i, p) in pre.iter().enumerate() {
        let f = &doc.features[p.doc_index];
        if let Some(pred_doc) = &f.valid_when {
            match predicate::compile_pred(pred_doc, &map) {
                Ok(bc) => {
                    // guard must reference stable features only — compile_pred
                    // already rejects volatile references (rule: valid_when
                    // references a stable feature). Map that error precisely:
                    fields[i].valid_when = Some(bc);
                }
                Err(PredError::VolatileFeature { feature, .. }) => {
                    errors.push(MapError::ValidWhenVolatile {
                        feature: p.name.to_string(),
                        referenced: feature,
                    });
                }
                Err(e) => {
                    errors.push(MapError::ValidWhen {
                        feature: p.name.to_string(),
                        source: e,
                    });
                }
            }
        }
    }
    map.fields = fields;

    if errors.is_empty() {
        Ok((map, warnings))
    } else {
        Err(errors)
    }
}
