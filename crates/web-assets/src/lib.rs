use std::borrow::Cow;
use std::fmt::Write as _;

use rust_embed::Embed;

pub const CANONICAL_SPA_ROUTES: &[&str] = &[
    "/",
    "/attribution",
    "/sessions",
    "/traces",
    "/machines",
    "/settings",
];

pub const CACHE_CONTROL_IMMUTABLE: &str = "public, max-age=31536000, immutable";
pub const CACHE_CONTROL_NO_CACHE: &str = "no-cache";
pub const CACHE_CONTROL_NO_STORE: &str = "no-store";

#[derive(Embed)]
#[folder = "placeholder/"]
struct PlaceholderEmbed;

#[cfg(tokonomi_has_web_dist)]
#[derive(Embed)]
#[folder = "../../web/dist"]
struct DistEmbed;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RawAsset {
    pub bytes: Cow<'static, [u8]>,
    pub sha256: [u8; 32],
}

pub trait AssetSource {
    fn get(&self, path: &str) -> Option<RawAsset>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedAsset {
    pub content_type: &'static str,
    pub cache_control: &'static str,
    pub etag: String,
    pub body: Cow<'static, [u8]>,
    pub is_placeholder: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AssetLookup {
    Found(ResolvedAsset),
    NotModified {
        etag: String,
        cache_control: &'static str,
    },
    NotFound,
}

#[derive(Copy, Clone, Debug, Default)]
pub struct EmbeddedAssets;

impl AssetSource for EmbeddedAssets {
    fn get(&self, path: &str) -> Option<RawAsset> {
        #[cfg(tokonomi_has_web_dist)]
        {
            DistEmbed::get(path).map(|file| RawAsset {
                bytes: file.data,
                sha256: file.metadata.sha256_hash(),
            })
        }
        #[cfg(not(tokonomi_has_web_dist))]
        {
            let _ = path;
            None
        }
    }
}

pub fn content_type_for_path(path: &str) -> &'static str {
    let file_name = path.rsplit('/').next().unwrap_or(path);
    let Some((_, ext)) = file_name.rsplit_once('.') else {
        return "application/octet-stream";
    };
    match ext.to_ascii_lowercase().as_str() {
        "html" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "txt" => "text/plain; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

pub fn resolve_asset<S: AssetSource>(
    source: &S,
    request_path: &str,
    if_none_match: Option<&str>,
) -> AssetLookup {
    let clean = strip_query_and_fragment(request_path);
    if has_forbidden_path_syntax(clean) {
        return AssetLookup::NotFound;
    }

    let normalized = clean.trim_start_matches('/');
    if is_api_path(normalized) {
        return AssetLookup::NotFound;
    }

    let lookup_key = if normalized.is_empty() {
        "index.html"
    } else {
        normalized
    };

    if let Some(raw) = source.get(lookup_key) {
        return build_lookup(
            raw,
            content_type_for_path(lookup_key),
            cache_control_for_asset(lookup_key),
            false,
            if_none_match,
        );
    }

    if is_static_asset_path(normalized) {
        return AssetLookup::NotFound;
    }

    if let Some(index_raw) = source.get("index.html") {
        return build_lookup(
            index_raw,
            "text/html; charset=utf-8",
            CACHE_CONTROL_NO_CACHE,
            false,
            if_none_match,
        );
    }

    build_lookup(
        placeholder_raw(),
        "text/html; charset=utf-8",
        CACHE_CONTROL_NO_STORE,
        true,
        if_none_match,
    )
}

pub fn resolve_embedded(request_path: &str, if_none_match: Option<&str>) -> AssetLookup {
    resolve_asset(&EmbeddedAssets, request_path, if_none_match)
}

fn strip_query_and_fragment(path: &str) -> &str {
    path.split(['?', '#']).next().unwrap_or(path)
}

fn has_forbidden_path_syntax(path: &str) -> bool {
    if path.contains('\\') || path.contains('\0') {
        return true;
    }
    if path.split('/').any(|segment| segment == "..") {
        return true;
    }
    let lower = path.to_ascii_lowercase();
    lower.contains("%2e") || lower.contains("%2f") || lower.contains("%5c")
}

fn is_api_path(normalized: &str) -> bool {
    normalized == "api" || normalized.starts_with("api/")
}

fn is_static_asset_path(normalized: &str) -> bool {
    if normalized.starts_with("assets/") {
        return true;
    }
    let file_name = normalized.rsplit('/').next().unwrap_or(normalized);
    let Some((_, ext)) = file_name.rsplit_once('.') else {
        return false;
    };
    matches!(
        ext.to_ascii_lowercase().as_str(),
        "js" | "mjs"
            | "css"
            | "map"
            | "svg"
            | "png"
            | "jpg"
            | "jpeg"
            | "webp"
            | "ico"
            | "woff"
            | "woff2"
            | "ttf"
            | "json"
            | "txt"
            | "wasm"
            | "xml"
    )
}

fn cache_control_for_asset(path: &str) -> &'static str {
    if path.starts_with("assets/") {
        CACHE_CONTROL_IMMUTABLE
    } else {
        CACHE_CONTROL_NO_CACHE
    }
}

fn format_etag(sha256: &[u8; 32]) -> String {
    let mut out = String::with_capacity(66);
    out.push('"');
    for byte in sha256 {
        let _ = write!(out, "{byte:02x}");
    }
    out.push('"');
    out
}

fn if_none_match_matches(header: &str, etag: &str) -> bool {
    header.split(',').any(|raw| {
        let candidate = raw.trim();
        if candidate == "*" {
            return true;
        }
        let normalized = candidate.strip_prefix("W/").unwrap_or(candidate);
        normalized == etag
    })
}

fn build_lookup(
    raw: RawAsset,
    content_type: &'static str,
    cache_control: &'static str,
    is_placeholder: bool,
    if_none_match: Option<&str>,
) -> AssetLookup {
    let etag = format_etag(&raw.sha256);
    if let Some(header) = if_none_match
        && if_none_match_matches(header, &etag)
    {
        return AssetLookup::NotModified {
            etag,
            cache_control,
        };
    }
    AssetLookup::Found(ResolvedAsset {
        content_type,
        cache_control,
        etag,
        body: raw.bytes,
        is_placeholder,
    })
}

fn placeholder_raw() -> RawAsset {
    match PlaceholderEmbed::get("index.html") {
        Some(file) => RawAsset {
            bytes: file.data,
            sha256: file.metadata.sha256_hash(),
        },
        None => RawAsset {
            bytes: Cow::Borrowed(b"<!doctype html><html><body>Tokonomi Hub</body></html>"),
            sha256: [0; 32],
        },
    }
}
