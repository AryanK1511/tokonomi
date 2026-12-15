use crate::reader::ReadResult;
use crate::sources::usage::*;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

use crate::reader::Batch;
use jiff::{civil::DateTime, tz::TimeZone};
use tokonomi_core::model::sha256_hex;

fn call(tool: Tool, zone: &TimeZone, line: &str) -> Option<UsageEvent> {
    let (header, call) = line.split_once(" agent.conversation_loop: API call #")?;
    let (timestamp, session) = header.split_once(" INFO [")?;
    let session = session.strip_suffix(']')?;
    let wall = timestamp.replace(',', ".").parse::<DateTime>().ok()?;
    let at = zone.to_timestamp(wall).ok()?;
    let (_, fields) = call.split_once(": ")?;
    let value = |key: &str| {
        fields
            .split_ascii_whitespace()
            .find_map(|part| part.strip_prefix(key))
    };
    let number = |s: &str| s.parse::<u64>().ok();
    let input = number(value("in=")?)?;
    let output = number(value("out=")?)?;
    let read = number(value("cache=").unwrap_or("0").split('/').next()?)?;
    let write = number(value("write=").unwrap_or("0"))?;
    let key = value("id=")?;
    if matches!(key, "?" | "None" | "-" | "null") {
        return None;
    }
    let buckets = tokens(net_input(input, read, write)?, output, read, write, 0);
    let mut event = measured(tool, session, key, value("model=")?, at, buckets)?;
    event.response_hash = Some(sha256_hex(key.as_bytes()));
    event.provider = value("provider=")
        .filter(|s| !matches!(*s, "?" | "None" | "unknown"))
        .map(str::to_owned);
    Some(event)
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    let Some((cursor, bytes)) = crate::reader::tail(path, saved)? else {
        return Ok(None);
    };
    let zone = TimeZone::try_system()
        .map_err(|_| tokonomi_store::StoreError::Other("local timezone unavailable".into()))?;
    let mut batch = Batch {
        cursor,
        ..Default::default()
    };
    for line in bytes.split_inclusive(|b| *b == b'\n') {
        if !line.ends_with(b"\n") {
            break;
        }
        batch.cursor.byte_offset = batch
            .cursor
            .byte_offset
            .saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
        if let Ok(s) = std::str::from_utf8(line) {
            batch.events.extend(call(tool, &zone, s));
        }
    }
    Ok(Some(batch))
}
