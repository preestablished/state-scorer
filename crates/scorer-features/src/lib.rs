#![forbid(unsafe_code)]

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExtractRange {
    pub offset: u32,
    pub width: u8,
}

pub fn decode_le(bytes: &[u8], range: ExtractRange) -> Option<u64> {
    let start = range.offset as usize;
    let end = start.checked_add(range.width as usize)?;
    let slice = bytes.get(start..end)?;
    let mut out = [0_u8; 8];
    out[..slice.len()].copy_from_slice(slice);
    Some(u64::from_le_bytes(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_little_endian_feature() {
        assert_eq!(
            decode_le(
                &[1, 2, 3],
                ExtractRange {
                    offset: 1,
                    width: 2
                }
            ),
            Some(770)
        );
    }
}
