use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokonomi_core::pricing::{
    CatalogParseError, PriceCatalog, merge_source_catalogs, parse_litellm_catalog,
    parse_models_dev_catalog,
};

use crate::config::home_dir;

pub const CACHE_TTL_SECS: u64 = 24 * 60 * 60;
pub const FETCH_TIMEOUT: Duration = Duration::from_secs(3);
pub const DEFAULT_LITELLM_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
pub const DEFAULT_MODELS_DEV_URL: &str = "https://models.dev/api.json";

pub(crate) const LITELLM_CACHE_FILE: &str = "litellm.json";
pub(crate) const MODELS_DEV_CACHE_FILE: &str = "models_dev.json";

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

pub trait CatalogFetcher: Sync {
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
    #[serde(default)]
    explicit_rates: bool,
    checked_at: Timestamp,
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
            if let Some((name, val)) = line.split_once(':')
                && name.trim().eq_ignore_ascii_case("etag")
            {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    block_etag = Some(trimmed.to_owned());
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
    let mut parsed: CachedSourceFile = serde_json::from_str(&raw).ok()?;
    if parsed.catalog.models.is_empty() {
        return None;
    }
    if !parsed.explicit_rates {
        parsed.etag = None;
        for card in parsed.catalog.models.values_mut() {
            for rates in std::iter::once(&mut card.base).chain(card.above_200k.iter_mut()) {
                rates.cache_read_micro_per_mtok = tokonomi_core::pricing::MISSING;
                rates.cache_write_5m_micro_per_mtok = tokonomi_core::pricing::MISSING;
                rates.cache_write_1h_micro_per_mtok = tokonomi_core::pricing::MISSING;
            }
        }
    }
    Some(parsed)
}

fn write_cached_source_atomic(path: &Path, data: &CachedSourceFile) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec(data)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))?;
    tokonomi_core::fs::write_atomic(path, &json)
}

fn remaining(now: Timestamp, since: Timestamp, interval: Duration) -> Duration {
    Duration::try_from(now - since)
        .map(|age| interval.saturating_sub(age))
        .unwrap_or_default()
}

const TTL: Duration = Duration::from_secs(CACHE_TTL_SECS);

#[derive(Debug)]
struct Source {
    path: PathBuf,
    data: Option<CachedSourceFile>,
    retry: Option<(Timestamp, Duration)>,
}

impl Source {
    fn load(path: PathBuf) -> Self {
        Self {
            data: read_cached_source(&path),
            path,
            retry: None,
        }
    }

    fn delay(&self, now: Timestamp) -> Duration {
        if let Some((last, delay)) = self.retry {
            return remaining(now, last, delay);
        }
        self.data
            .as_ref()
            .filter(|data| data.explicit_rates)
            .map_or(Duration::ZERO, |data| remaining(now, data.checked_at, TTL))
    }

    fn refresh(
        &mut self,
        url: &str,
        fetcher: &dyn CatalogFetcher,
        now: Timestamp,
        force: bool,
        parser: fn(&str, Timestamp) -> Result<PriceCatalog, CatalogParseError>,
    ) -> Result<(bool, bool), PricingCacheError> {
        if !force && !self.delay(now).is_zero() {
            return Ok((false, false));
        }
        let retry_delay = self.retry.map_or(Duration::from_secs(60), |(_, delay)| {
            (delay * 2).min(Duration::from_secs(3600))
        });
        self.retry = Some((now, retry_delay));
        let etag = self.data.as_ref().and_then(|data| data.etag.as_deref());
        let updated = match fetcher.fetch(url, etag, FETCH_TIMEOUT) {
            FetchOutcome::Updated { body, etag } => {
                let Ok(catalog) = parser(&body, now) else {
                    return Ok((false, false));
                };
                let record = CachedSourceFile {
                    explicit_rates: true,
                    checked_at: now,
                    etag,
                    catalog,
                };
                write_cached_source_atomic(&self.path, &record)?;
                self.data = Some(record);
                true
            }
            FetchOutcome::NotModified => {
                let Some(record) = &mut self.data else {
                    return Ok((false, false));
                };
                record.checked_at = now;
                record.catalog.generated_at = now;
                write_cached_source_atomic(&self.path, record)?;
                false
            }
            FetchOutcome::Failed(_) => return Ok((false, false)),
        };
        self.retry = None;
        Ok((updated, true))
    }
}

#[derive(Debug)]
pub struct PricingRefresh {
    litellm: Source,
    models_dev: Source,
}

impl PricingRefresh {
    pub fn load(dir: &Path) -> Self {
        Self {
            litellm: Source::load(dir.join(LITELLM_CACHE_FILE)),
            models_dev: Source::load(dir.join(MODELS_DEV_CACHE_FILE)),
        }
    }

    pub fn catalog(&self) -> PriceCatalog {
        merge_source_catalogs(
            self.litellm.data.as_ref().map(|c| &c.catalog),
            self.models_dev.data.as_ref().map(|c| &c.catalog),
        )
    }

    pub fn refresh_due(&mut self, now: Timestamp, fetcher: &dyn CatalogFetcher) -> Duration {
        let _ = self.refresh(&CatalogEndpoints::default(), fetcher, now, false);
        self.litellm.delay(now).min(self.models_dev.delay(now))
    }

    fn refresh(
        &mut self,
        endpoints: &CatalogEndpoints,
        fetcher: &dyn CatalogFetcher,
        now: Timestamp,
        force: bool,
    ) -> Result<RefreshSummary, PricingCacheError> {
        if !force && !self.litellm.delay(now).is_zero() && !self.models_dev.delay(now).is_zero() {
            return Ok(RefreshSummary::default());
        }
        std::thread::scope(|scope| {
            let litellm = scope.spawn(|| {
                self.litellm.refresh(
                    &endpoints.litellm_url,
                    fetcher,
                    now,
                    force,
                    parse_litellm_catalog,
                )
            });
            let models_dev = self.models_dev.refresh(
                &endpoints.models_dev_url,
                fetcher,
                now,
                force,
                parse_models_dev_catalog,
            );
            let (litellm_updated, litellm_ok) = litellm
                .join()
                .map_err(|_| PricingCacheError::UpdateFailed("pricing worker failed".into()))??;
            let (models_dev_updated, mdev_ok) = models_dev?;
            Ok(RefreshSummary {
                litellm_updated,
                models_dev_updated,
                any_succeeded: litellm_ok || mdev_ok,
            })
        })
    }
}

pub fn refresh_cached_catalog(
    cache_dir: &Path,
    endpoints: &CatalogEndpoints,
    fetcher: &dyn CatalogFetcher,
    now: Timestamp,
    force: bool,
) -> Result<RefreshSummary, PricingCacheError> {
    PricingRefresh::load(cache_dir).refresh(endpoints, fetcher, now, force)
}

pub fn load_active_catalog(cache_dir: &Path) -> PriceCatalog {
    PricingRefresh::load(cache_dir).catalog()
}
