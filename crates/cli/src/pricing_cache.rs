use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::pricing::{
    CatalogParseError, PriceCatalog, merge_source_catalogs, parse_litellm_catalog,
    parse_models_dev_catalog, select_active_catalog,
};

use crate::config::home_dir;

pub const CACHE_TTL_SECS: u64 = 24 * 60 * 60;
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(3);
pub const DEFAULT_LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
pub const DEFAULT_MODELS_DEV_URL: &str = "https://models.dev/api.json";

const LITELLM_CACHE_FILE: &str = "litellm.json";
const MODELS_DEV_CACHE_FILE: &str = "models_dev.json";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogEndpoints {
    pub litellm_url: String,
    pub models_dev_url: String,
}

impl Default for CatalogEndpoints {
    fn default() -> Self {
        Self {
            litellm_url: DEFAULT_LITELLM_URL.to_owned(),
            models_dev_url: DEFAULT_MODELS_DEV_URL.to_owned(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FetchOutcome {
    NotModified,
    Updated { body: String, etag: Option<String> },
    Failed(String),
}

pub trait CatalogFetcher {
    fn fetch(&self, url: &str, etag: Option<&str>, timeout: Duration) -> FetchOutcome;
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub struct RefreshSummary {
    pub litellm_updated: bool,
    pub models_dev_updated: bool,
    pub any_succeeded: bool,
}

#[derive(Debug, Error)]
pub enum PricingCacheError {
    #[error("{0}")]
    UpdateFailed(String),
    #[error("pricing cache I/O error: {0}")]
    Io(#[from] std::io::Error),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct CachedSourceFile {
    checked_at: DateTime<Utc>,
    etag: Option<String>,
    catalog: PriceCatalog,
}

#[derive(Copy, Clone, Debug, Default)]
pub struct CurlCatalogFetcher;

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    let mut i = 0;
    while i + 1 < buf.len() {
        if i + 3 < buf.len() && &buf[i..i + 4] == b"\r\n\r\n" {
            return Some((i, i + 4));
        }
        if &buf[i..i + 2] == b"\n\n" {
            return Some((i, i + 2));
        }
        i += 1;
    }
    None
}

fn parse_http_response(raw: &[u8]) -> Result<(u16, Option<String>, String), String> {
    let mut rest = raw;
    let mut last_status: Option<u16> = None;
    let mut last_etag: Option<String> = None;

    while rest.starts_with(b"HTTP/") {
        let Some((hdr_end, body_start)) = find_header_end(rest) else {
            return Err("incomplete HTTP response headers".to_owned());
        };
        let header_bytes = &rest[..hdr_end];
        let header_str = String::from_utf8_lossy(header_bytes);
        let mut lines = header_str.lines();
        let status_line = lines.next().unwrap_or_default();
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| format!("invalid HTTP status line: {status_line}"))?;
        last_status = Some(status);

        let mut block_etag = None;
        for line in lines {
            if let Some((name, val)) = line.split_once(':') {
                if name.trim().eq_ignore_ascii_case("etag") {
                    let trimmed = val.trim();
                    if !trimmed.is_empty() {
                        block_etag = Some(trimmed.to_owned());
                    }
                }
            }
        }
        last_etag = block_etag;
        rest = &rest[body_start..];
    }

    let status = last_status.ok_or_else(|| "missing HTTP response status".to_owned())?;
    let body = String::from_utf8(rest.to_vec())
        .map_err(|e| format!("response body is not valid UTF-8: {e}"))?;
    Ok((status, last_etag, body))
}

impl CatalogFetcher for CurlCatalogFetcher {
    fn fetch(&self, url: &str, etag: Option<&str>, timeout: Duration) -> FetchOutcome {
        let secs = timeout.as_secs().max(1).to_string();
        let mut cmd = Command::new("curl");
        cmd.args([
            "-sS",
            "-L",
            "--connect-timeout",
            &secs,
            "--max-time",
            &secs,
            "-i",
        ]);
        if let Some(tag) = etag {
            cmd.arg("-H").arg(format!("If-None-Match: {tag}"));
        }
        cmd.arg("--").arg(url);

        let output = match cmd.output() {
            Ok(out) => out,
            Err(err) => return FetchOutcome::Failed(format!("failed to invoke curl: {err}")),
        };
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return FetchOutcome::Failed(format!("curl failed: {}", stderr.trim()));
        }

        match parse_http_response(&output.stdout) {
            Ok((304, _, _)) => FetchOutcome::NotModified,
            Ok((200, etag, body)) => FetchOutcome::Updated { body, etag },
            Ok((status, _, _)) => FetchOutcome::Failed(format!("unexpected HTTP status {status}")),
            Err(err) => FetchOutcome::Failed(err),
        }
    }
}

pub(crate) fn default_pricing_cache_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(xdg).join("tokonomi").join("pricing");
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cache")
        .join("tokonomi")
        .join("pricing")
}

fn read_cached_source(path: &Path) -> Option<CachedSourceFile> {
    let raw = std::fs::read_to_string(path).ok()?;
    let parsed: CachedSourceFile = serde_json::from_str(&raw).ok()?;
    if parsed.catalog.models.is_empty() {
        return None;
    }
    Some(parsed)
}

fn write_cached_source_atomic(path: &Path, data: &CachedSourceFile) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec(data)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("catalog.json");
    let tmp_path = path.with_file_name(format!(".{file_name}.{pid}.{seq}.tmp"));

    if let Err(err) = std::fs::write(&tmp_path, json) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = std::fs::rename(&tmp_path, path) {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

fn is_fresh(cached: &CachedSourceFile, now: DateTime<Utc>) -> bool {
    let ttl = chrono::Duration::seconds(i64::try_from(CACHE_TTL_SECS).unwrap_or(86_400));
    let elapsed = now.signed_duration_since(cached.checked_at);
    elapsed >= chrono::Duration::zero() && elapsed < ttl
}

fn refresh_single_source<F>(
    path: &Path,
    url: &str,
    fetcher: &dyn CatalogFetcher,
    now: DateTime<Utc>,
    force: bool,
    parser: F,
) -> Result<(bool, bool), PricingCacheError>
where
    F: Fn(&str, DateTime<Utc>) -> Result<PriceCatalog, CatalogParseError>,
{
    let existing = read_cached_source(path);
    if !force {
        if let Some(ref cached) = existing {
            if is_fresh(cached, now) {
                return Ok((false, false));
            }
        }
    }

    let etag = existing.as_ref().and_then(|c| c.etag.as_deref());
    match fetcher.fetch(url, etag, FETCH_TIMEOUT) {
        FetchOutcome::Updated { body, etag } => {
            if let Ok(catalog) = parser(&body, now) {
                let record = CachedSourceFile {
                    checked_at: now,
                    etag,
                    catalog,
                };
                write_cached_source_atomic(path, &record)?;
                Ok((true, true))
            } else {
                Ok((false, false))
            }
        }
        FetchOutcome::NotModified => {
            if let Some(mut prev) = existing {
                prev.checked_at = now;
                if now > prev.catalog.generated_at {
                    prev.catalog.generated_at = now;
                }
                write_cached_source_atomic(path, &prev)?;
                Ok((false, true))
            } else {
                Ok((false, false))
            }
        }
        FetchOutcome::Failed(_) => Ok((false, false)),
    }
}

pub fn refresh_cached_catalog(
    cache_dir: &Path,
    endpoints: &CatalogEndpoints,
    fetcher: &dyn CatalogFetcher,
    now: DateTime<Utc>,
    force: bool,
) -> Result<RefreshSummary, PricingCacheError> {
    let litellm_path = cache_dir.join(LITELLM_CACHE_FILE);
    let mdev_path = cache_dir.join(MODELS_DEV_CACHE_FILE);

    let (litellm_updated, litellm_ok) = refresh_single_source(
        &litellm_path,
        &endpoints.litellm_url,
        fetcher,
        now,
        force,
        parse_litellm_catalog,
    )?;
    let (models_dev_updated, mdev_ok) = refresh_single_source(
        &mdev_path,
        &endpoints.models_dev_url,
        fetcher,
        now,
        force,
        parse_models_dev_catalog,
    )?;

    Ok(RefreshSummary {
        litellm_updated,
        models_dev_updated,
        any_succeeded: litellm_ok || mdev_ok,
    })
}

pub fn load_active_catalog(cache_dir: &Path, bundled: &PriceCatalog) -> PriceCatalog {
    let litellm = read_cached_source(&cache_dir.join(LITELLM_CACHE_FILE));
    let mdev = read_cached_source(&cache_dir.join(MODELS_DEV_CACHE_FILE));

    if litellm.is_none() && mdev.is_none() {
        return bundled.clone();
    }

    let merged = merge_source_catalogs(
        litellm.as_ref().map(|c| &c.catalog),
        mdev.as_ref().map(|c| &c.catalog),
    );
    select_active_catalog(bundled, Some(&merged))
}
