use crate::model::ParseWarning;
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VarintError {
    Truncated,
    Overflow,
    Unterminated,
}

pub fn read_varint(buf: &[u8], pos: &mut usize) -> Result<u64, VarintError> {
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

#[derive(Debug)]
pub enum WireValue<'a> {
    Varint(u64),
    Fixed64,
    Bytes(&'a [u8]),
    Fixed32,
}

fn proto_err(msg: impl Into<String>) -> ParseWarning {
    ParseWarning {
        line: None,
        message: msg.into(),
    }
}

pub fn varint_warning(err: VarintError) -> ParseWarning {
    proto_err(match err {
        VarintError::Truncated => "truncated protobuf varint",
        VarintError::Overflow => "protobuf varint overflow",
        VarintError::Unterminated => "unterminated protobuf varint",
    })
}

pub fn read_field<'a>(
    buf: &'a [u8],
    pos: &mut usize,
) -> Result<(u64, WireValue<'a>), ParseWarning> {
    let tag = read_varint(buf, pos).map_err(varint_warning)?;
    let field_num = tag >> 3;
    let wire_type = tag & 0x07;
    if field_num == 0 {
        return Err(proto_err("invalid protobuf field number 0"));
    }
    match wire_type {
        0 => Ok((
            field_num,
            WireValue::Varint(read_varint(buf, pos).map_err(varint_warning)?),
        )),
        1 => {
            let end = pos
                .checked_add(8)
                .ok_or_else(|| proto_err("protobuf length overflow"))?;
            if end > buf.len() {
                return Err(proto_err("truncated protobuf fixed64"));
            }
            *pos = end;
            Ok((field_num, WireValue::Fixed64))
        }
        2 => {
            let len_u64 = read_varint(buf, pos).map_err(varint_warning)?;
            let len = usize::try_from(len_u64)
                .map_err(|_| proto_err("protobuf length exceeds addressable range"))?;
            let end = pos
                .checked_add(len)
                .ok_or_else(|| proto_err("protobuf length overflow"))?;
            let slice = buf
                .get(*pos..end)
                .ok_or_else(|| proto_err("truncated protobuf length-delimited field"))?;
            *pos = end;
            Ok((field_num, WireValue::Bytes(slice)))
        }
        5 => {
            let end = pos
                .checked_add(4)
                .ok_or_else(|| proto_err("protobuf length overflow"))?;
            if end > buf.len() {
                return Err(proto_err("truncated protobuf fixed32"));
            }
            *pos = end;
            Ok((field_num, WireValue::Fixed32))
        }
        _ => Err(proto_err(format!(
            "unsupported protobuf wire type {wire_type}"
        ))),
    }
}

pub fn varint_to_i64(value: u64) -> i64 {
    i64::from_le_bytes(value.to_le_bytes())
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
