//! The decode algorithm (ARCHITECTURE §3.3): length check, then per-field
//! typed reads at derived buffer offsets, endianness explicit in the type.

use smallvec::SmallVec;

use crate::{CompiledFeatureMap, FeatureValue, FieldType};

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum DecodeError {
    /// Maps to per-item error FEATURE_LEN_MISMATCH (API.md §1.1).
    #[error("feature_bytes length {got} != compiled layout total_len {expected}")]
    LenMismatch { expected: usize, got: usize },
    /// Maps to per-item error DECODE_FAILED. BCD nibble > 9 — this is how
    /// corrupted reads surface (ARCHITECTURE §3.3).
    #[error("bad BCD nibble in feature {feature:?}: byte {byte:#04x}")]
    BadBcd { feature: String, byte: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedState {
    /// One value per field, canonical map order.
    pub values: SmallVec<[FeatureValue; 64]>,
}

#[inline]
fn bcd_byte(b: u8, feature: &str) -> Result<u64, DecodeError> {
    let (hi, lo) = (b >> 4, b & 0x0F);
    if hi > 9 || lo > 9 {
        return Err(DecodeError::BadBcd {
            feature: feature.to_string(),
            byte: b,
        });
    }
    Ok((10 * hi + lo) as u64)
}

pub fn decode(map: &CompiledFeatureMap, feature_bytes: &[u8]) -> Result<DecodedState, DecodeError> {
    if feature_bytes.len() != map.total_len {
        return Err(DecodeError::LenMismatch {
            expected: map.total_len,
            got: feature_bytes.len(),
        });
    }

    let mut values: SmallVec<[FeatureValue; 64]> = SmallVec::with_capacity(map.fields.len());
    for f in &map.fields {
        let at = f.buf_offset;
        let b = &feature_bytes[at..at + f.width as usize];
        let v = match f.ty {
            FieldType::U8 => FeatureValue::UInt(b[0] as u64),
            FieldType::U16Le => FeatureValue::UInt(u16::from_le_bytes([b[0], b[1]]) as u64),
            FieldType::U16Be => FeatureValue::UInt(u16::from_be_bytes([b[0], b[1]]) as u64),
            FieldType::U32Le => {
                FeatureValue::UInt(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64)
            }
            FieldType::U32Be => {
                FeatureValue::UInt(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64)
            }
            FieldType::I8 => FeatureValue::Int(b[0] as i8 as i64),
            FieldType::I16Le => FeatureValue::Int(i16::from_le_bytes([b[0], b[1]]) as i64),
            FieldType::I16Be => FeatureValue::Int(i16::from_be_bytes([b[0], b[1]]) as i64),
            FieldType::I32Le => {
                FeatureValue::Int(i32::from_le_bytes([b[0], b[1], b[2], b[3]]) as i64)
            }
            FieldType::I32Be => {
                FeatureValue::Int(i32::from_be_bytes([b[0], b[1], b[2], b[3]]) as i64)
            }
            FieldType::Bitflags8 => FeatureValue::Flags(b[0] as u64),
            FieldType::Bitflags16Le => FeatureValue::Flags(u16::from_le_bytes([b[0], b[1]]) as u64),
            FieldType::Bitflags32Le => {
                FeatureValue::Flags(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as u64)
            }
            // bcd8: one byte; two decimal digits.
            FieldType::Bcd8 => FeatureValue::UInt(bcd_byte(b[0], &f.name)?),
            // bcd16le: two bytes, little-endian digit-pair order — the first
            // (lower-address) byte holds the LOW digit pair:
            // value = pair(b[1]) * 100 + pair(b[0]).
            FieldType::Bcd16Le => {
                let lo = bcd_byte(b[0], &f.name)?;
                let hi = bcd_byte(b[1], &f.name)?;
                FeatureValue::UInt(hi * 100 + lo)
            }
            FieldType::Bytes { .. } => FeatureValue::Raw,
        };
        values.push(v);
    }
    Ok(DecodedState { values })
}
