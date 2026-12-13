#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum VarintError {
    Truncated,
    Overflow,
    Unterminated,
}

pub(crate) fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64, VarintError> {
    let mut result: u64 = 0;
    let mut shift: u32 = 0;
    for _ in 0..10 {
        let &byte = buf.get(*pos).ok_or(VarintError::Truncated)?;
        *pos += 1;
        if shift == 63 && byte > 1 {
            return Err(VarintError::Overflow);
        }
        result |= u64::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return Ok(result);
        }
        shift += 7;
    }
    Err(VarintError::Unterminated)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_and_rejects_malformed_varints() {
        let mut pos = 0;
        assert_eq!(read_varint(&[0x96, 0x01, 0x07], &mut pos), Ok(150));
        assert_eq!(read_varint(&[0x96, 0x01, 0x07], &mut pos), Ok(7));
        assert_eq!(read_varint(&[0x80], &mut 0), Err(VarintError::Truncated));
        let max = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x01];
        assert_eq!(read_varint(&max, &mut 0), Ok(u64::MAX));
        let over = [0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x02];
        assert_eq!(read_varint(&over, &mut 0), Err(VarintError::Overflow));
        assert_eq!(read_varint(&[0x80; 11], &mut 0), Err(VarintError::Overflow));
    }
}
