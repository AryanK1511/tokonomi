use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use tokonomi_core::model::Tool;

use crate::{BlobError, ChunkBlobStore};

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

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

fn is_valid_key(key: &str) -> bool {
    let parts: Vec<&str> = key.split('/').collect();
    let [prefix, machine, tool, hash, file] = parts.as_slice() else {
        return false;
    };
    let tool_ok = [Tool::ClaudeCode, Tool::Codex, Tool::Antigravity]
        .iter()
        .any(|t| t.as_str() == *tool);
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
        let result = (|| {
            let mut file = fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            // shortcut: a concurrent put of the same key from another process fails here
            // instead of comparing bytes; the Hub serializes puts, so add that if a second
            // writer ever appears. hard_link never replaces an existing object, unlike rename.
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
