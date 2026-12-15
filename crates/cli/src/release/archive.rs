use super::err;
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use std::io::{Cursor, Read, Write};
use std::path::Path;

pub fn filename(platform: &str) -> String {
    let ext = if platform.starts_with("windows") {
        "zip"
    } else {
        "tar.gz"
    };
    format!("tokonomi-{platform}.{ext}")
}

pub fn verify_archive_paths(entries: &[(&Path, bool)], executable: &str) -> Result<(), String> {
    if !matches!(executable, "tokonomi" | "tokonomi.exe")
        || entries.len() != 2
        || ![executable, "release.json"].iter().all(|name| {
            entries
                .iter()
                .any(|(path, link)| !*link && path.as_os_str() == *name)
        })
    {
        return Err("expected exactly the executable and release.json as regular files".into());
    }
    Ok(())
}

pub(super) fn pack(platform: &str, executable: &[u8], metadata: &[u8]) -> Result<Vec<u8>, String> {
    if platform == "windows-x64" {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for (name, bytes) in [("tokonomi.exe", executable), ("release.json", metadata)] {
            writer
                .start_file(
                    name,
                    zip::write::SimpleFileOptions::default()
                        .compression_method(zip::CompressionMethod::Stored),
                )
                .map_err(err)?;
            writer.write_all(bytes).map_err(err)?;
        }
        return Ok(writer.finish().map_err(err)?.into_inner());
    }
    let mut writer = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    for (name, mode, bytes) in [
        ("tokonomi", 0o755, executable),
        ("release.json", 0o644, metadata),
    ] {
        let mut header = tar::Header::new_gnu();
        header.set_size(bytes.len() as u64);
        header.set_mode(mode);
        writer.append_data(&mut header, name, bytes).map_err(err)?;
    }
    writer.into_inner().map_err(err)?.finish().map_err(err)
}

// Never extract archive paths to disk. Only the two recognized members become files.
pub(super) fn unpack(platform: &str, bytes: &[u8]) -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut executable = Vec::new();
    let mut metadata = Vec::new();
    let mut read = |name: &str, reader: &mut dyn Read| -> Result<(), String> {
        let (out, max) = if name == "release.json" {
            (&mut metadata, 16384)
        } else {
            (&mut executable, 256 * 1024 * 1024)
        };
        let len = reader.take(max + 1).read_to_end(out).map_err(err)?;
        if len == 0 || len as u64 > max {
            return Err("invalid package member size".into());
        }
        Ok(())
    };
    if platform == "windows-x64" {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).map_err(err)?;
        if archive.len() != 2 {
            return Err("invalid ZIP contents".into());
        }
        for i in 0..2 {
            let mut file = archive.by_index(i).map_err(err)?;
            let name = file.name().to_owned();
            if !file.is_file()
                || file.is_symlink()
                || !matches!(name.as_str(), "tokonomi.exe" | "release.json")
            {
                return Err("unexpected ZIP entry".into());
            }
            read(&name, &mut file)?;
        }
    } else {
        let mut archive = tar::Archive::new(GzDecoder::new(bytes));
        let mut count = 0;
        for entry in archive.entries().map_err(err)? {
            let mut file = entry.map_err(err)?;
            count += 1;
            if count > 2 || !file.header().entry_type().is_file() {
                return Err("invalid tar contents".into());
            }
            match file.path_bytes().as_ref() {
                b"tokonomi" => read("tokonomi", &mut file)?,
                b"release.json" => read("release.json", &mut file)?,
                _ => return Err("unexpected tar entry".into()),
            }
        }
    }
    if executable.is_empty() || metadata.is_empty() {
        return Err("incomplete package".into());
    }
    Ok((executable, metadata))
}
