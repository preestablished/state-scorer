//! Cell discretization (ARCHITECTURE §6.2; kinds owned by reference-workload
//! API.md §1.2) and the stable 64-bit cell key.

use smallvec::SmallVec;

use scorer_features::{CompiledFeatureMap, DecodedState, Discretize, FeatureValue, FieldId};

/// A feature whose `valid_when` guard fails contributes this sentinel in
/// place of its discretized value(s) — tuple arity never varies, and the
/// sentinel stays distinct from every real bin.
pub const INVALID_SENTINEL: u64 = u64::MAX;

#[inline]
fn value_i64(state: &DecodedState, id: FieldId) -> i64 {
    match state.values[id as usize] {
        FeatureValue::UInt(v) => v as i64,
        FeatureValue::Int(v) => v,
        FeatureValue::Flags(v) => v as i64,
        FeatureValue::Raw => 0, // bytes fields never carry discretize (compile-checked)
    }
}

/// Encode a (possibly negative) discretized value as a u64 tuple element:
/// two's complement — explicit, stable across architectures.
#[inline]
fn enc(v: i64) -> u64 {
    v as u64
}

/// The discretized tuple, map order; a `grid` entry contributes its triple
/// at the carrying feature's position.
pub fn cell_tuple(
    map: &CompiledFeatureMap,
    state: &DecodedState,
    validity: &[bool],
) -> SmallVec<[u64; 16]> {
    let mut tuple: SmallVec<[u64; 16]> = SmallVec::new();
    for &id in &map.novelty_fields {
        let f = &map.fields[id as usize];
        let valid = validity[id as usize];
        match &f.discretize {
            Discretize::None => {}
            Discretize::Identity => {
                tuple.push(if valid {
                    enc(value_i64(state, id))
                } else {
                    INVALID_SENTINEL
                });
            }
            Discretize::Bucket { size } => {
                tuple.push(if valid {
                    // floor division so negative values bin correctly
                    enc(value_i64(state, id).div_euclid(*size as i64))
                } else {
                    INVALID_SENTINEL
                });
            }
            Discretize::Threshold { edges } => {
                tuple.push(if valid {
                    // bin = number of edges <= v (an edge value belongs to
                    // the interval to its right); intervals 0..=len(edges).
                    // Decision routed to reference-workload as a spec
                    // question (request resolution).
                    let v = value_i64(state, id);
                    edges.iter().filter(|&&e| e <= v).count() as u64
                } else {
                    INVALID_SENTINEL
                });
            }
            Discretize::Bits => {
                // one 0/1 element per bit of the field's width — fixed arity
                let bits = (f.width as u32) * 8;
                if valid {
                    let v = value_i64(state, id) as u64;
                    for b in 0..bits {
                        tuple.push((v >> b) & 1);
                    }
                } else {
                    for _ in 0..bits {
                        tuple.push(INVALID_SENTINEL);
                    }
                }
            }
            Discretize::Grid {
                x,
                y,
                room,
                cell_w,
                cell_h,
            } => {
                // triple (room_value, floor(x/cell_w), floor(y/cell_h)) —
                // per-room spatial cells. The triple is the sentinel when
                // ANY involved feature's guard failed: the carrying feature
                // OR x/y/room — a guard-failed room value must not mint
                // fake per-room cells (spec-audit finding 6; ARCHITECTURE
                // §6.2's sentinel rule read per contributing feature).
                let grid_valid = valid
                    && validity[*x as usize]
                    && validity[*y as usize]
                    && validity[*room as usize];
                if grid_valid {
                    tuple.push(enc(value_i64(state, *room)));
                    tuple.push(enc(value_i64(state, *x).div_euclid(*cell_w as i64)));
                    tuple.push(enc(value_i64(state, *y).div_euclid(*cell_h as i64)));
                } else {
                    tuple.push(INVALID_SENTINEL);
                    tuple.push(INVALID_SENTINEL);
                    tuple.push(INVALID_SENTINEL);
                }
            }
        }
    }
    tuple
}

/// Stable 64-bit cell key: count-prefixed little-endian u64 encoding of the
/// tuple, blake3-hashed, first 8 bytes LE. NEVER SipHash/DefaultHasher —
/// HashMap's default keys are randomized per process (ARCHITECTURE §6.2).
pub fn cell_key(tuple: &[u64]) -> u64 {
    let mut h = blake3::Hasher::new();
    h.update(&(tuple.len() as u64).to_le_bytes());
    for v in tuple {
        h.update(&v.to_le_bytes());
    }
    let digest = h.finalize();
    u64::from_le_bytes(
        digest.as_bytes()[..8]
            .try_into()
            .expect("blake3 is 32 bytes"),
    )
}
