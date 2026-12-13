use std::borrow::Cow;

use crate::asset::{AssetLookup, AssetSource, RawAsset};
use crate::resolve::resolve_asset;
use rust_embed::Embed;

#[derive(Embed)]
#[folder = "placeholder/"]
struct PlaceholderEmbed;
#[derive(Copy, Clone, Debug, Default)]
pub struct EmbeddedAssets;

include!(concat!(env!("OUT_DIR"), "/dist_embed.rs"));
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
