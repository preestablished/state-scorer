//! Raw (pre-compilation) feature-map document, deserialized from YAML/JSON.
//!
//! Canonical schema owned by reference-workload (its API.md §1) — this module
//! mirrors that surface. Unknown optional keys are ignored (forward compat);
//! required-context fields are strict.

use serde::Deserialize;

use crate::predicate::PredDoc;

#[derive(Debug, Clone, Deserialize)]
pub struct FeatureMapDoc {
    pub schema_version: u32,
    pub kind: String,
    pub meta: MetaDoc,
    pub regions: Vec<RegionDoc>,
    pub features: Vec<FeatureDoc>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MetaDoc {
    pub name: String,
    #[serde(default)]
    pub workload: Option<String>,
    #[serde(default)]
    pub game_revision: Option<String>,
    pub version: u32,
    #[serde(default)]
    pub authors: Option<Vec<String>>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RegionDoc {
    pub name: String,
    pub size: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct FeatureDoc {
    pub name: String,
    pub region: String,
    pub offset: OffsetDoc,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(default)]
    pub width: Option<u16>,
    pub semantics: String,
    #[serde(default)]
    pub description: Option<String>,
    pub stability: String,
    #[serde(default)]
    pub discretize: Option<DiscretizeDoc>,
    #[serde(default)]
    pub valid_when: Option<PredDoc>,
}

/// Offsets may be written as integers or `0x…` hex strings.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OffsetDoc {
    Int(u64),
    Hex(String),
}

impl OffsetDoc {
    pub fn value(&self) -> Result<u64, String> {
        match self {
            OffsetDoc::Int(v) => Ok(*v),
            OffsetDoc::Hex(s) => {
                let t = s.trim();
                let hex = t
                    .strip_prefix("0x")
                    .or_else(|| t.strip_prefix("0X"))
                    .ok_or_else(|| format!("offset string {t:?} is not 0x-prefixed hex"))?;
                u64::from_str_radix(hex, 16).map_err(|e| format!("bad hex offset {t:?}: {e}"))
            }
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum DiscretizeDoc {
    Identity,
    Bucket {
        size: u64,
    },
    Threshold {
        edges: Vec<i64>,
    },
    Bits,
    Grid {
        x: String,
        y: String,
        room: String,
        cell_w: u64,
        cell_h: u64,
    },
    None,
}
