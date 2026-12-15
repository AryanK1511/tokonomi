use std::borrow::Cow;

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
