use std::io::{self, Write};
use std::path::{Path, PathBuf};

fn write_temp(path: &Path, bytes: &[u8]) -> io::Result<PathBuf> {
    let mut attempt = 0u64;
    loop {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(format!(".tmp-{}-{attempt}", std::process::id()));
        let tmp = path.with_file_name(name);
        match std::fs::File::create_new(&tmp) {
            Ok(mut file) => {
                if let Err(err) = file.write_all(bytes) {
                    let _ = std::fs::remove_file(&tmp);
                    return Err(err);
                }
                return Ok(tmp);
            }
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => attempt += 1,
            Err(err) => return Err(err),
        }
    }
}

pub fn file_identity(meta: &std::fs::Metadata) -> Option<String> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        Some(format!("{}:{}", meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        None
    }
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = write_temp(path, bytes)?;
    let result = std::fs::rename(&tmp, path);
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

pub fn create_no_clobber(path: &Path, bytes: &[u8]) -> io::Result<bool> {
    let tmp = write_temp(path, bytes)?;
    let result = match std::fs::hard_link(&tmp, path) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_clobber_atomic_write_and_file_identity() {
        let dir = std::env::temp_dir().join(format!("tokonomi-fs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.json");
        let _ = std::fs::remove_file(&path);
        assert!(create_no_clobber(&path, b"first").unwrap());
        let stale = dir.join(format!("config.json.tmp-{}-0", std::process::id()));
        std::fs::hard_link(&path, &stale).unwrap();
        assert!(!create_no_clobber(&path, b"second").unwrap());
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        write_atomic(&path, b"third").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"third");
        assert_eq!(std::fs::read(&stale).unwrap(), b"first");
        std::fs::remove_file(stale).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let other = dir.join("other.json");
        std::fs::write(&other, b"third").unwrap();
        #[cfg(unix)]
        {
            let id = file_identity(&std::fs::metadata(&path).unwrap());
            assert_eq!(id, file_identity(&std::fs::metadata(&path).unwrap()));
            assert_ne!(id, file_identity(&std::fs::metadata(&other).unwrap()));
            assert!(id.is_some_and(|id| id.contains(':')));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
