//! Embedded dashboard assets: serves `web/dist` from the binary with MIME types, caching headers, ETags and SPA fallback.
//! Behavior: spec/web.md

mod asset;
mod embedded;
mod resolve;

pub use asset::{AssetLookup, AssetSource, RawAsset, ResolvedAsset};
pub use embedded::{EmbeddedAssets, resolve_embedded};
pub use resolve::{
    CACHE_CONTROL_IMMUTABLE, CACHE_CONTROL_NO_CACHE, CACHE_CONTROL_NO_STORE, CANONICAL_SPA_ROUTES,
    content_type_for_path, resolve_asset,
};
