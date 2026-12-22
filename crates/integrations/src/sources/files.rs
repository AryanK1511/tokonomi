use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use tokonomi_core::fs::file_identity;
use tokonomi_core::model::{ParseWarning, Tool, UsageEvent};
use tokonomi_store::{SourceCursor, StoreError, effective_jsonl_cursor};

#[derive(Debug, Default)]
pub struct Batch {
    pub limits: Vec<tokonomi_store::PlanUsage>,
    pub events: Vec<UsageEvent>,
    pub warnings: Vec<ParseWarning>,
    pub cursor: SourceCursor,
}

pub(crate) type ReadResult = Result<Option<Batch>, StoreError>;
pub(crate) type Reader = fn(Tool, &Path, Option<&SourceCursor>) -> ReadResult;

pub(crate) fn jsonl(path: &Path) -> bool {
    path.extension().is_some_and(|ext| ext == "jsonl")
}

pub fn tail(
    path: &Path,
    saved: Option<&SourceCursor>,
) -> Result<Option<(SourceCursor, Vec<u8>)>, StoreError> {
    if crate::history::compressed(path) {
        let id = crate::history::snapshot_id(path, &path.metadata()?)?;
        if saved.is_some_and(|c| c.file_id == id) {
            return Ok(None);
        }
        let cursor = effective_jsonl_cursor(&path.to_string_lossy(), None, id.as_deref(), 0);
        return Ok(Some((cursor, crate::history::read(path)?)));
    }
    let mut file = File::open(path)?;
    let meta = file.metadata()?;
    let cursor = effective_jsonl_cursor(
        &path.to_string_lossy(),
        saved,
        file_identity(&meta).as_deref(),
        meta.len(),
    );
    if cursor.byte_offset == meta.len() && saved == Some(&cursor) {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(cursor.byte_offset))?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    Ok(Some((cursor, bytes)))
}

use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use tokonomi_core::model::sha256_hex;

pub(crate) fn json_lines<S: Default + Serialize + DeserializeOwned>(
    path: &Path,
    saved: Option<&SourceCursor>,
    mut visit: impl FnMut(&mut S, &Value, u64, &mut Vec<UsageEvent>),
) -> ReadResult {
    let Some((cursor, bytes)) = tail(path, saved)? else {
        return Ok(None);
    };
    let mut state: S = cursor
        .checkpoint_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()?
        .unwrap_or_default();
    let mut batch = Batch {
        cursor,
        ..Default::default()
    };
    for (i, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        if !line.ends_with(b"\n") {
            break;
        }
        let offset = batch.cursor.byte_offset;
        batch.cursor.byte_offset =
            offset.saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
        match serde_json::from_slice::<Value>(line) {
            Ok(value) => visit(&mut state, &value, offset, &mut batch.events),
            Err(_) if !line.iter().all(u8::is_ascii_whitespace) => {
                batch.warnings.push(ParseWarning {
                    line: Some(i + 1),
                    message: "invalid JSON record".into(),
                })
            }
            _ => {}
        }
    }
    batch.cursor.checkpoint_json = Some(serde_json::to_string(&state)?);
    Ok(Some(batch))
}

pub(crate) fn snapshot(
    path: &Path,
    saved: Option<&SourceCursor>,
    parse: impl FnOnce(&Value) -> Option<Vec<UsageEvent>>,
) -> ReadResult {
    let bytes = crate::history::read(path)?;
    let cursor = SourceCursor {
        source_path: path.to_string_lossy().into_owned(),
        file_id: file_identity(&path.metadata()?),
        checkpoint_json: Some(sha256_hex(&bytes)),
        ..Default::default()
    };
    if Some(&cursor) == saved {
        return Ok(None);
    }
    let events = parse(&serde_json::from_slice(&bytes)?)
        .ok_or_else(|| StoreError::Other("invalid usage snapshot".into()))?;
    Ok(Some(Batch {
        cursor,
        events,
        ..Default::default()
    }))
}

// A writer may edit older rows or append through the WAL. Read a consistent snapshot
// and checkpoint the normalized usage, never the potentially private source payload.
pub(crate) fn database(
    path: &Path,
    saved: Option<&SourceCursor>,
    parse: impl FnOnce(&rusqlite::Connection) -> rusqlite::Result<Vec<UsageEvent>>,
) -> ReadResult {
    use sha2::{Digest, Sha256};
    let events = (|| {
        let mut db = crate::history::database(path)?;
        db.busy_timeout(std::time::Duration::from_secs(2))?;
        db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
        let tx = db.transaction()?;
        parse(&tx)
    })()
    .map_err(source_error)?;
    let mut digest = Sha256::new();
    serde_json::to_writer(&mut digest, &events)?;
    let cursor = SourceCursor {
        source_path: path.to_string_lossy().into_owned(),
        file_id: file_identity(&path.metadata()?),
        checkpoint_json: Some(format!("{:x}", digest.finalize())),
        ..Default::default()
    };
    if Some(&cursor) == saved {
        return Ok(None);
    }
    Ok(Some(Batch {
        cursor,
        events,
        ..Default::default()
    }))
}

pub(crate) fn columns(
    db: &rusqlite::Connection,
    table: &str,
) -> rusqlite::Result<std::collections::BTreeSet<String>> {
    db.prepare("SELECT name FROM pragma_table_info(?1)")?
        .query_map([table], |r| r.get(0))?
        .collect()
}

pub(crate) fn source_error(err: rusqlite::Error) -> StoreError {
    StoreError::Other(format!("source database error: {err}"))
}

pub(crate) fn table_exists(conn: &rusqlite::Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |r| r.get(0),
    )
}
