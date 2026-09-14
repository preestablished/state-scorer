#![forbid(unsafe_code)]
//! Canonical feature-map parsing, validation, compiled layout derivation,
//! and byte decoding (owner docs: state-scorer ARCHITECTURE §3, API.md §1.2
//! and §3; the feature-map schema itself is owned by reference-workload,
//! its API.md §1). Pure crate: no tokio, no I/O.

pub mod compile;
pub mod decode;
pub mod encode;
pub mod predicate;
pub mod schema;

use std::collections::HashMap;

use smallvec::SmallVec;

pub use compile::{compile, parse_feature_map, MapError, Warning};
pub use decode::{decode, DecodeError, DecodedState};
pub use encode::{encode, EncodeError};
pub use predicate::{compute_validity, Bytecode, PredDoc, PredError};

/// Index into `CompiledFeatureMap::fields` (canonical map order).
pub type FieldId = u16;

/// One extraction range of the compiled layout — mirrors the hypervisor
/// CaptureSpec's ExtractRange field-for-field (API.md §1.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractRange {
    pub region: String,
    pub layout_version: u32,
    pub offset: u64,
    pub len: u32,
}

/// Registered framebuffer geometry (API.md §1.2). Unused for scoring in the
/// CPU-only phase but validated at load and against ScoreBatch items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameSpec {
    pub width: u32,
    pub height: u32,
    pub stride: u32,
    pub format: i32, // PixelFormat enum value (proto)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FieldType {
    U8,
    U16Le,
    U16Be,
    U32Le,
    U32Be,
    I8,
    I16Le,
    I16Be,
    I32Le,
    I32Be,
    Bitflags8,
    Bitflags16Le,
    Bitflags32Le,
    Bcd8,
    Bcd16Le,
    Bytes { width: u16 },
}

impl FieldType {
    /// Byte width of the field (explicit only for `bytes`).
    pub fn width(&self) -> u16 {
        match self {
            FieldType::U8 | FieldType::I8 | FieldType::Bitflags8 | FieldType::Bcd8 => 1,
            FieldType::U16Le
            | FieldType::U16Be
            | FieldType::I16Le
            | FieldType::I16Be
            | FieldType::Bitflags16Le
            | FieldType::Bcd16Le => 2,
            FieldType::U32Le
            | FieldType::U32Be
            | FieldType::I32Le
            | FieldType::I32Be
            | FieldType::Bitflags32Le => 4,
            FieldType::Bytes { width } => *width,
        }
    }

    /// Canonical type name as written in feature maps (endianness lives in
    /// the name; there is no separate endian field).
    pub fn name(&self) -> &'static str {
        match self {
            FieldType::U8 => "u8",
            FieldType::U16Le => "u16le",
            FieldType::U16Be => "u16be",
            FieldType::U32Le => "u32le",
            FieldType::U32Be => "u32be",
            FieldType::I8 => "i8",
            FieldType::I16Le => "i16le",
            FieldType::I16Be => "i16be",
            FieldType::I32Le => "i32le",
            FieldType::I32Be => "i32be",
            FieldType::Bitflags8 => "bitflags8",
            FieldType::Bitflags16Le => "bitflags16le",
            FieldType::Bitflags32Le => "bitflags32le",
            FieldType::Bcd8 => "bcd8",
            FieldType::Bcd16Le => "bcd16le",
            FieldType::Bytes { .. } => "bytes",
        }
    }

    /// Integer scalar types are legal `grid` x/y references (refwork §1.3
    /// rule 7): unsigned/signed scalars only — not bitflags/bcd/bytes.
    pub fn is_integer_scalar(&self) -> bool {
        matches!(
            self,
            FieldType::U8
                | FieldType::U16Le
                | FieldType::U16Be
                | FieldType::U32Le
                | FieldType::U32Be
                | FieldType::I8
                | FieldType::I16Le
                | FieldType::I16Be
                | FieldType::I32Le
                | FieldType::I32Be
        )
    }

    pub fn parse(s: &str, declared_width: Option<u16>) -> Option<FieldType> {
        Some(match s {
            "u8" => FieldType::U8,
            "u16le" => FieldType::U16Le,
            "u16be" => FieldType::U16Be,
            "u32le" => FieldType::U32Le,
            "u32be" => FieldType::U32Be,
            "i8" => FieldType::I8,
            "i16le" => FieldType::I16Le,
            "i16be" => FieldType::I16Be,
            "i32le" => FieldType::I32Le,
            "i32be" => FieldType::I32Be,
            "bitflags8" => FieldType::Bitflags8,
            "bitflags16le" => FieldType::Bitflags16Le,
            "bitflags32le" => FieldType::Bitflags32Le,
            "bcd8" => FieldType::Bcd8,
            "bcd16le" => FieldType::Bcd16Le,
            "bytes" => FieldType::Bytes {
                width: declared_width?,
            },
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stability {
    Stable,
    Volatile,
}

/// Open semantics enum: unknown values decode as `Opaque` with a warning
/// (refwork §1.2; state-scorer API.md §3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Semantics {
    Counter,
    PositionX,
    PositionY,
    RoomId,
    Health,
    Resource,
    Flags,
    Mode,
    ProgressFlag,
    Timer,
    Opaque,
}

impl Semantics {
    pub fn parse(s: &str) -> Option<Semantics> {
        Some(match s {
            "counter" => Semantics::Counter,
            "position_x" => Semantics::PositionX,
            "position_y" => Semantics::PositionY,
            "room_id" => Semantics::RoomId,
            "health" => Semantics::Health,
            "resource" => Semantics::Resource,
            "flags" => Semantics::Flags,
            "mode" => Semantics::Mode,
            "progress_flag" => Semantics::ProgressFlag,
            "timer" => Semantics::Timer,
            "opaque" => Semantics::Opaque,
            _ => return None,
        })
    }
}

/// Novelty binning declaration, validated (ARCHITECTURE §6.2; kinds owned by
/// reference-workload API.md §1.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Discretize {
    Identity,
    Bucket {
        size: u64,
    },
    Threshold {
        edges: Vec<i64>,
    },
    Bits,
    Grid {
        x: FieldId,
        y: FieldId,
        room: FieldId,
        cell_w: u64,
        cell_h: u64,
    },
    None,
}

#[derive(Debug, Clone)]
pub struct FieldSpec {
    pub id: FieldId,
    pub name: String,
    pub region: String,
    /// Byte offset within the region (authoring address).
    pub region_offset: u64,
    /// Derived: offset within the packed `feature_bytes` buffer
    /// (= packed_base(range) + (region_offset − range.offset), API.md §1.2).
    pub buf_offset: usize,
    pub width: u16,
    pub ty: FieldType,
    pub semantics: Semantics,
    pub stability: Stability,
    pub discretize: Discretize,
    /// Compiled per-feature guard (full predicate grammar, ARCHITECTURE §4.2).
    pub valid_when: Option<Bytecode>,
}

#[derive(Debug, Clone)]
pub struct CompiledFeatureMap {
    pub schema_version: u32,
    pub meta_name: String,
    pub meta_version: u32,
    /// blake3 of the exact artifact bytes as loaded (no re-serialization).
    pub map_hash: [u8; 32],
    /// blake3 over the canonical serialization of the hash-relevant subset:
    /// regions[].{name,size} then every stable feature's
    /// {name, region, offset, type} in map order (ARCHITECTURE §5).
    /// Unchanged by discretize-only revisions (re-bins).
    pub stable_layout_hash: [u8; 32],
    pub fields: Vec<FieldSpec>,
    pub by_name: HashMap<String, FieldId>,
    pub layout: Vec<ExtractRange>,
    /// Σ layout[i].len — expected feature_bytes length.
    pub total_len: usize,
    /// stability: stable, map order (canonical-hash input).
    pub stable_fields: Vec<FieldId>,
    /// discretize != none, map order (cell-tuple input).
    pub novelty_fields: Vec<FieldId>,
    pub frame: Option<FrameSpec>,
    pub regions: Vec<(String, u64)>,
}

impl CompiledFeatureMap {
    /// Raw captured bytes of one field within a packed feature_bytes buffer.
    /// The buffer must already be length-checked (`decode` does this).
    pub fn raw_bytes<'a>(&self, field: FieldId, feature_bytes: &'a [u8]) -> &'a [u8] {
        let f = &self.fields[field as usize];
        &feature_bytes[f.buf_offset..f.buf_offset + f.width as usize]
    }
}

/// Decoded feature value (ARCHITECTURE §3.2). `Raw` marks `bytes` fields:
/// excluded from predicates; the hash path reads raw bytes by offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FeatureValue {
    UInt(u64),
    Int(i64),
    Flags(u64),
    Raw,
}

/// Convenience alias used throughout the pipeline.
pub type Validity = SmallVec<[bool; 64]>;
