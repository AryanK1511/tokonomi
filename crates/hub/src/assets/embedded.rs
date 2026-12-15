use std::borrow::Cow;

use super::asset::{AssetLookup, AssetSource, RawAsset};
use super::resolve::resolve_asset;
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "placeholder/"]
struct PlaceholderEmbed;
#[derive(Copy, Clone, Debug, Default)]
pub struct EmbeddedAssets;

#[cfg(has_dashboard)]
#[derive(Embed)]
#[folder = "../../web/dist/"]
struct Dashboard;

impl AssetSource for EmbeddedAssets {
    fn get(&self, path: &str) -> Option<RawAsset> {
        #[cfg(has_dashboard)]
        return Dashboard::get(path).map(|file| RawAsset {
            bytes: file.data,
            sha256: file.metadata.sha256_hash(),
        });
        #[cfg(not(has_dashboard))]
        {
            let _ = path;
            None
        }
    }
}

pub fn resolve_embedded(request_path: &str, if_none_match: Option<&str>) -> AssetLookup {
    resolve_asset(&EmbeddedAssets, request_path, if_none_match)
}
pub(crate) fn placeholder_raw() -> RawAsset {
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
