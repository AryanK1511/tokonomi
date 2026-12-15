use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use thiserror::Error;

use crate::model::Tool;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Error)]
pub enum BlobError {
    #[error("blob already exists with different bytes: {0}")]
    AlreadyExists(String),
    #[error("invalid blob key: {0}")]
    InvalidKey(String),
    #[error("blob io error: {0}")]
    Io(#[from] std::io::Error),
}

pub trait ChunkBlobStore: Send + Sync + fmt::Debug {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError>;
    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError>;
    fn delete(&self, key: &str) -> Result<(), BlobError>;
    fn exists(&self, key: &str) -> Result<bool, BlobError>;
}

#[derive(Clone, Debug)]
pub struct LocalFsBlobStore {
    root: PathBuf,
}

impl LocalFsBlobStore {
    pub fn new(root: &Path) -> Self {
        Self {
            root: root.to_path_buf(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    fn path_for(&self, key: &str) -> Result<PathBuf, BlobError> {
        if is_valid_key(key) {
            Ok(self.root.join(key))
        } else {
            Err(BlobError::InvalidKey(key.to_owned()))
        }
    }
}

pub fn is_valid_key(key: &str) -> bool {
    let parts: Vec<&str> = key.split('/').collect();
    let [prefix, machine, tool, hash, file] = parts.as_slice() else {
        return false;
    };
    let tool_ok = tool
        .parse::<Tool>()
        .ok()
        .and_then(Tool::archive_format)
        .is_some();
    let seq = file.strip_suffix(".zst").unwrap_or("");
    *prefix == "traces"
        && !machine.is_empty()
        && machine
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && tool_ok
        && hash.len() == 64
        && hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        && seq.len() >= 8
        && seq.bytes().all(|b| b.is_ascii_digit())
}

impl ChunkBlobStore for LocalFsBlobStore {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError> {
        let path = self.path_for(key)?;
        if path.is_file() {
            return if fs::read(&path)? == bytes {
                Ok(())
            } else {
                Err(BlobError::AlreadyExists(key.to_owned()))
            };
        }
        let parent = path
            .parent()
            .ok_or_else(|| BlobError::InvalidKey(key.to_owned()))?;
        fs::create_dir_all(parent)?;
        let n = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = parent.join(format!(".{}.{n}.tmp", std::process::id()));
        // A crashed process with a reused PID may have left a hard link to a live blob.
        let mut file = fs::File::create_new(&tmp)?;
        let result = (|| {
            file.write_all(bytes)?;
            file.sync_all()?;
            // hard_link never replaces an existing object, unlike rename, so a racing writer
            // fails here instead of silently overwriting a stored chunk.
            fs::hard_link(&tmp, &path)?;
            Ok(())
        })();
        let _ = fs::remove_file(&tmp);
        result
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        let path = self.path_for(key)?;
        if !path.is_file() {
            return Ok(None);
        }
        Ok(Some(fs::read(path)?))
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        let path = self.path_for(key)?;
        if path.is_file() {
            fs::remove_file(path)?;
        }
        Ok(())
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        Ok(self.path_for(key)?.is_file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-STOR-21, R-STOR-22
    #[test]
    fn put_preserves_exact_bytes_across_replays_and_conflicts() -> Result<(), BlobError> {
        let dir = std::env::temp_dir().join(format!("tokonomi-blob-{}", std::process::id()));
        fs::create_dir(&dir)?;
        let blobs = LocalFsBlobStore::new(&dir);
        let key = crate::trace::blob_key("m_local", Tool::Codex, &"a".repeat(64), 0);
        let bytes = b"\x00\xfftrace";
        blobs.put(&key, bytes)?;
        assert_eq!(fs::read(dir.join(&key))?, bytes);
        blobs.put(&key, bytes)?;
        assert!(matches!(
            blobs.put(&key, b"other"),
            Err(BlobError::AlreadyExists(_))
        ));
        assert_eq!(fs::read(dir.join(&key))?, bytes);
        fs::remove_dir_all(dir)?;
        Ok(())
    }
}
