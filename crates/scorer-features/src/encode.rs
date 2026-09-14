//! Inverse of `decode` (ARCHITECTURE §3.3): scalar/flags per `FieldType`,
//! BCD re-encoded per digit pair, `bytes` fields zero-filled.
//! Guarantees `decode(encode(map, order, values))? == values` for every
//! non-`bytes` field.
//!
//! Moved here from `scorer-service`'s `trajeval` CLI module (thermo-nuclear
//! code quality review, finding I2): this is the exact inverse of `decode`
//! in this file, so it belongs beside it rather than two crates away.

use crate::decode::{decode, DecodeError};
use crate::{CompiledFeatureMap, FeatureValue, FieldType};

#[derive(Debug, thiserror::Error, PartialEq)]
pub enum EncodeError {
    #[error("decoded_order has {got} names; the map has {want} fields")]
    OrderLenMismatch { got: usize, want: usize },
    #[error("decoded_values has {got} entries; decoded_order has {want}")]
    ValuesLenMismatch { got: usize, want: usize },
    #[error("decoded_order[{index}] is {got:?}; map field {index} is {want:?}")]
    OrderNameMismatch {
        index: usize,
        got: String,
        want: String,
    },
    #[error("decoded value of feature {feature:?} is out of BCD pair range")]
    BcdOutOfRange { feature: String },
    #[error("decoded value of feature {feature:?} is out of range for type {ty}")]
    RangeOutOfRange { feature: String, ty: &'static str },
    #[error("re-packed bytes do not decode ({0})")]
    RoundTripDecode(DecodeError),
    #[error("feature {0:?} does not round-trip through decode")]
    RoundTripMismatch(String),
}

type Result<T> = std::result::Result<T, EncodeError>;

fn bcd_pair(v: i64, feature: &str) -> Result<u8> {
    if !(0..=99).contains(&v) {
        return Err(EncodeError::BcdOutOfRange {
            feature: feature.to_string(),
        });
    }
    Ok((((v / 10) as u8) << 4) | (v % 10) as u8)
}

fn range_check(v: i64, lo: i64, hi: i64, feature: &str, ty: &'static str) -> Result<()> {
    if v < lo || v > hi {
        return Err(EncodeError::RangeOutOfRange {
            feature: feature.to_string(),
            ty,
        });
    }
    Ok(())
}

/// Inverse of `decode`: scalar/flags per `FieldType`, BCD re-encoded per
/// digit pair, `bytes` fields zero-filled.
pub fn encode(map: &CompiledFeatureMap, order: &[String], values: &[i64]) -> Result<Vec<u8>> {
    if order.len() != map.fields.len() {
        return Err(EncodeError::OrderLenMismatch {
            got: order.len(),
            want: map.fields.len(),
        });
    }
    if values.len() != order.len() {
        return Err(EncodeError::ValuesLenMismatch {
            got: values.len(),
            want: order.len(),
        });
    }
    for (i, f) in map.fields.iter().enumerate() {
        if order[i] != f.name {
            return Err(EncodeError::OrderNameMismatch {
                index: i,
                got: order[i].clone(),
                want: f.name.clone(),
            });
        }
    }
    let mut buf = vec![0u8; map.total_len];
    // Indexed by POSITION (`i`), matching the `order[i] == f.name` check
    // above, rather than by `f.id` — the two agree only because `compile`
    // happens to assign `id: i as FieldId`; removing the dependence costs
    // nothing.
    for (i, f) in map.fields.iter().enumerate() {
        let v = values[i];
        let dst = &mut buf[f.buf_offset..f.buf_offset + f.width as usize];
        let name = f.name.as_str();
        let ty = f.ty.name();
        match f.ty {
            FieldType::U8 => {
                range_check(v, 0, u8::MAX as i64, name, ty)?;
                dst[0] = v as u8;
            }
            FieldType::U16Le => {
                range_check(v, 0, u16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u16).to_le_bytes());
            }
            FieldType::U16Be => {
                range_check(v, 0, u16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u16).to_be_bytes());
            }
            FieldType::U32Le => {
                range_check(v, 0, u32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u32).to_le_bytes());
            }
            FieldType::U32Be => {
                range_check(v, 0, u32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u32).to_be_bytes());
            }
            FieldType::I8 => {
                range_check(v, i8::MIN as i64, i8::MAX as i64, name, ty)?;
                dst[0] = (v as i8) as u8;
            }
            FieldType::I16Le => {
                range_check(v, i16::MIN as i64, i16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i16).to_le_bytes());
            }
            FieldType::I16Be => {
                range_check(v, i16::MIN as i64, i16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i16).to_be_bytes());
            }
            FieldType::I32Le => {
                range_check(v, i32::MIN as i64, i32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i32).to_le_bytes());
            }
            FieldType::I32Be => {
                range_check(v, i32::MIN as i64, i32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as i32).to_be_bytes());
            }
            FieldType::Bitflags8 => {
                range_check(v, 0, u8::MAX as i64, name, ty)?;
                dst[0] = v as u8;
            }
            FieldType::Bitflags16Le => {
                range_check(v, 0, u16::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u16).to_le_bytes());
            }
            FieldType::Bitflags32Le => {
                range_check(v, 0, u32::MAX as i64, name, ty)?;
                dst.copy_from_slice(&(v as u32).to_le_bytes());
            }
            FieldType::Bcd8 => dst[0] = bcd_pair(v, name)?,
            FieldType::Bcd16Le => {
                range_check(v, 0, 9999, name, ty)?;
                dst[0] = bcd_pair(v % 100, name)?;
                dst[1] = bcd_pair(v / 100, name)?;
            }
            FieldType::Bytes { .. } => {} // zero-filled; excluded from predicates
        }
    }
    // decode(encode(v)) == v for every non-bytes field
    let decoded = decode(map, &buf).map_err(EncodeError::RoundTripDecode)?;
    for (i, f) in map.fields.iter().enumerate() {
        let want = values[i];
        let ok = match decoded.values[i] {
            FeatureValue::UInt(u) => u as i64 == want,
            FeatureValue::Int(i) => i == want,
            FeatureValue::Flags(u) => u as i64 == want,
            FeatureValue::Raw => true,
        };
        if !ok {
            return Err(EncodeError::RoundTripMismatch(f.name.clone()));
        }
    }
    Ok(buf)
}
