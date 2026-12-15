//! Recover the original source name and bytes without unpacking logs to disk.
use rusqlite::{Connection, OpenFlags};
use std::borrow::Cow;
use std::fs::{File, Metadata};
use std::io::{self, Read};
use std::path::Path;

pub fn compressed(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("zst" | "gz")
    )
}

pub fn original(path: &Path) -> Cow<'_, Path> {
    let mut name = if compressed(path) {
        Cow::Owned(path.with_extension(""))
    } else {
        Cow::Borrowed(path)
    };
    if let Some(suffix) = name.extension().and_then(|s| s.to_str())
        && ((suffix.bytes().all(|b| b.is_ascii_digit())
            && suffix.parse::<u64>().is_ok_and(|n| n > 0))
            || (suffix.len() == 10 && suffix.parse::<jiff::civil::Date>().is_ok()))
    {
        name.to_mut().set_extension("");
    }
    name
}

// An archive is a snapshot. Its decoded offsets cannot be compared to its on-disk length.
pub fn snapshot_id(path: &Path, meta: &Metadata) -> io::Result<Option<String>> {
    if !compressed(path) {
        return Ok(None);
    }
    let modified = meta
        .modified()?
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |t| t.as_nanos());
    let id = tokonomi_core::fs::file_identity(meta).unwrap_or_default();
    Ok(Some(format!("packed:{id}:{}:{modified}", meta.len())))
}

pub fn open(path: &Path) -> io::Result<Box<dyn Read>> {
    let file = File::open(path)?;
    Ok(match path.extension().and_then(|s| s.to_str()) {
        Some("gz") => Box::new(flate2::read::MultiGzDecoder::new(file)),
        Some("zst") => Box::new(zstd::stream::read::Decoder::new(file)?),
        _ => Box::new(file),
    })
}

pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    if !compressed(path) {
        return std::fs::read(path);
    }
    let mut bytes = Vec::new();
    open(path)?.read_to_end(&mut bytes)?;
    Ok(bytes)
}

pub(crate) fn database(path: &Path) -> rusqlite::Result<Connection> {
    if !compressed(path) {
        return Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        );
    }
    let mut bytes = read(path).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if bytes.len() < 100 || !bytes.starts_with(b"SQLite format 3\0") {
        return Err(rusqlite::Error::InvalidQuery);
    }
    // SQLite's in-memory deserializer has no WAL. Use the standalone snapshot only.
    if bytes[18..20] == [2, 2] {
        bytes[18..20].copy_from_slice(&[1, 1]);
    }
    let mut db = Connection::open_in_memory()?;
    db.deserialize_read_exact("main", bytes.as_slice(), bytes.len(), true)?;
    db.execute_batch("PRAGMA query_only=ON; PRAGMA trusted_schema=OFF;")?;
    let check: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
    if check != "ok" {
        return Err(rusqlite::Error::InvalidQuery);
    }
    Ok(db)
}
