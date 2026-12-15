use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::model::ParseWarning;
use crate::protobuf::read_varint;

pub(super) const MAX_PROTO_DEPTH: usize = 64;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AntigravityExport {
    pub bytes: Vec<u8>,
    pub warnings: Vec<ParseWarning>,
    pub last_row_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
}

fn read_bytes<'a>(buf: &'a [u8], pos: &mut usize, len: usize) -> Option<&'a [u8]> {
    let head = buf.get(*pos..pos.checked_add(len)?)?;
    *pos += len;
    Some(head)
}

pub(super) fn decode_proto_tree(buf: &[u8], depth: usize) -> Option<Map<String, Value>> {
    if depth > MAX_PROTO_DEPTH {
        return None;
    }
    let mut fields: Map<String, Value> = Map::new();
    let mut pos = 0;
    while pos < buf.len() {
        let tag = read_varint(buf, &mut pos).ok()?;
        let field = tag >> 3;
        if field == 0 {
            return None;
        }
        let value = match tag & 7 {
            0 => json!(read_varint(buf, &mut pos).ok()?),
            1 => json!(u64::from_le_bytes(
                read_bytes(buf, &mut pos, 8)?.try_into().ok()?
            )),
            5 => json!(u32::from_le_bytes(
                read_bytes(buf, &mut pos, 4)?.try_into().ok()?
            )),
            2 => {
                let len = usize::try_from(read_varint(buf, &mut pos).ok()?).ok()?;
                bytes_value(read_bytes(buf, &mut pos, len)?, depth + 1)
            }
            _ => return None,
        };
        if let Value::Array(entries) = fields
            .entry(field.to_string())
            .or_insert_with(|| Value::Array(Vec::new()))
        {
            entries.push(value);
        }
    }
    Some(fields)
}

fn bytes_value(payload: &[u8], depth: usize) -> Value {
    if let Some(tree) = decode_proto_tree(payload, depth) {
        return Value::Object(tree);
    }
    match std::str::from_utf8(payload) {
        Ok(s) => Value::String(s.to_owned()),
        Err(_) => json!({ "b64": STANDARD.encode(payload) }),
    }
}

fn export_rows(
    table: &str,
    rows: &[(i64, Vec<u8>)],
    after: Option<i64>,
    export: &mut AntigravityExport,
) -> Option<i64> {
    let mut last = after;
    let mut selected: Vec<&(i64, Vec<u8>)> = rows
        .iter()
        .filter(|(idx, _)| after.is_none_or(|a| *idx > a))
        .collect();
    selected.sort_by_key(|(idx, _)| *idx);
    for (idx, blob) in selected {
        let line = match decode_proto_tree(blob, 0) {
            Some(fields) => json!({ "table": table, "idx": idx, "fields": fields }),
            None => {
                export.warnings.push(ParseWarning {
                    line: None,
                    message: format!("antigravity {table} row {idx}: malformed protobuf"),
                });
                json!({ "table": table, "idx": idx, "b64": STANDARD.encode(blob) })
            }
        };
        export.bytes.extend(line.to_string().into_bytes());
        export.bytes.push(b'\n');
        last = Some(last.map_or(*idx, |l| l.max(*idx)));
    }
    last
}

pub fn export_antigravity_rows(
    steps: &[(i64, Vec<u8>)],
    gen_metadata: &[(i64, Vec<u8>)],
    last_row_idx: Option<i64>,
    last_meta_idx: Option<i64>,
) -> AntigravityExport {
    let mut export = AntigravityExport::default();
    export.last_row_idx = export_rows("steps", steps, last_row_idx, &mut export);
    export.last_meta_idx = export_rows("gen_metadata", gen_metadata, last_meta_idx, &mut export);
    export
}
