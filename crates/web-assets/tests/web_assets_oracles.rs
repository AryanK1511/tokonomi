use std::borrow::Cow;
use std::collections::BTreeMap;

use proptest::prelude::*;
use tokonomi_web_assets::{
    AssetLookup, AssetSource, CACHE_CONTROL_IMMUTABLE, CACHE_CONTROL_NO_CACHE,
    CACHE_CONTROL_NO_STORE, CANONICAL_SPA_ROUTES, EmbeddedAssets, RawAsset, content_type_for_path,
    resolve_asset, resolve_embedded,
};

struct MemoryAssets {
    files: BTreeMap<String, RawAsset>,
}

impl MemoryAssets {
    fn empty() -> Self {
        Self {
            files: BTreeMap::new(),
        }
    }

    fn with_files(entries: &[(&str, &[u8], [u8; 32])]) -> Self {
        let mut files = BTreeMap::new();
        for (path, bytes, sha256) in entries {
            files.insert(
                (*path).to_owned(),
                RawAsset {
                    bytes: Cow::Owned((*bytes).to_vec()),
                    sha256: *sha256,
                },
            );
        }
        Self { files }
    }
}

impl AssetSource for MemoryAssets {
    fn get(&self, path: &str) -> Option<RawAsset> {
        self.files.get(path).cloned()
    }
}

fn sample_bundle() -> MemoryAssets {
    MemoryAssets::with_files(&[
        (
            "index.html",
            b"<!doctype html><html><body>tokonomi-spa</body></html>",
            [0x11; 32],
        ),
        (
            "assets/app-9a8b7c.js",
            b"console.log('tokonomi');",
            [0x22; 32],
        ),
        (
            "assets/style-1a2b3c.css",
            b"body { background: #0a0b0e; }",
            [0x33; 32],
        ),
        ("favicon.ico", b"\x00\x00\x01\x00", [0x44; 32]),
        ("manifest.json", b"{\"name\":\"Tokonomi\"}", [0x55; 32]),
    ])
}

fn is_quoted_sha256_etag(etag: &str) -> bool {
    let Some(inner) = etag.strip_prefix('"').and_then(|s| s.strip_suffix('"')) else {
        return false;
    };
    inner.len() == 64
        && inner
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

// Covers: R-UI-1
#[test]
fn rejects_path_traversal_and_unsafe_characters() {
    let bundle = sample_bundle();
    let empty = MemoryAssets::empty();

    let bad_paths = [
        "/../etc/passwd",
        "/assets/../../secret.txt",
        "/..",
        "..",
        "/a/b/..",
        "/assets\\app.js",
        "/index.html\0.png",
        "/%2e%2e/index.html",
        "/%2E%2E/index.html",
        "/assets/%2findex.html",
        "/assets/%2Findex.html",
        "/assets/%5cindex.html",
        "/assets/%5Cindex.html",
        "/%2e/index.html",
    ];

    for path in bad_paths {
        assert_eq!(
            resolve_asset(&bundle, path, None),
            AssetLookup::NotFound,
            "expected NotFound for traversal path {path:?} with bundle"
        );
        assert_eq!(
            resolve_asset(&empty, path, None),
            AssetLookup::NotFound,
            "expected NotFound for traversal path {path:?} with empty source"
        );
    }

    // A non-traversal segment containing consecutive dots inside a name is still a valid SPA route.
    match resolve_asset(&bundle, "/sessions/node-1/range..v2", None) {
        AssetLookup::Found(asset) => {
            assert_eq!(asset.content_type, "text/html; charset=utf-8");
            assert!(!asset.is_placeholder);
        }
        other => panic!("expected SPA fallback for non-traversal dotted segment, got {other:?}"),
    }
}

// Covers: R-UI-1
proptest! {
    #[test]
    fn proptest_traversal_sequences_always_not_found(
        prefix in "[a-zA-Z0-9_-]{0,8}",
        suffix in "[a-zA-Z0-9._-]{0,8}",
        bad in prop_oneof![
            Just("/../".to_owned()),
            Just("\\".to_owned()),
            Just("\0".to_owned()),
            Just("%2e".to_owned()),
            Just("%2E".to_owned()),
            Just("%2f".to_owned()),
            Just("%2F".to_owned()),
            Just("%5c".to_owned()),
            Just("%5C".to_owned()),
        ],
    ) {
        let bundle = sample_bundle();
        let path = format!("/{prefix}{bad}{suffix}");
        prop_assert_eq!(resolve_asset(&bundle, &path, None), AssetLookup::NotFound);
    }
}

// Covers: R-UI-2
#[test]
fn excludes_api_paths_from_spa_and_placeholder_fallback() {
    let bundle = sample_bundle();
    let empty = MemoryAssets::empty();

    let api_paths = [
        "/api",
        "/api/",
        "/api/v1/overview",
        "/api/v1/unknown",
        "/api/v1/stream?since=123",
        "/api?health=1",
        "/api#section",
        "api/v1/config",
    ];

    for path in api_paths {
        assert_eq!(
            resolve_asset(&bundle, path, None),
            AssetLookup::NotFound,
            "expected NotFound for API path {path:?} with bundle"
        );
        assert_eq!(
            resolve_asset(&empty, path, None),
            AssetLookup::NotFound,
            "expected NotFound for API path {path:?} with empty source"
        );
    }

    // Paths that merely share the "api" prefix as part of a longer segment remain SPA routes.
    match resolve_asset(&bundle, "/api-docs", None) {
        AssetLookup::Found(asset) => {
            assert_eq!(asset.content_type, "text/html; charset=utf-8");
        }
        other => panic!("expected SPA fallback for /api-docs, got {other:?}"),
    }
}

// Covers: R-UI-2
proptest! {
    #[test]
    fn proptest_any_api_subpath_returns_not_found(
        rest in "[a-zA-Z0-9_./-]{0,32}",
    ) {
        let bundle = sample_bundle();
        let path = format!("/api/{rest}");
        prop_assert_eq!(resolve_asset(&bundle, &path, None), AssetLookup::NotFound);
    }
}

// Covers: R-UI-3
#[test]
fn resolves_exact_assets_and_deterministic_mime_types() {
    let cases = [
        ("index.html", "text/html; charset=utf-8"),
        ("INDEX.HTML", "text/html; charset=utf-8"),
        ("assets/app.js", "text/javascript; charset=utf-8"),
        ("assets/mod.mjs", "text/javascript; charset=utf-8"),
        ("assets/main.css", "text/css; charset=utf-8"),
        ("manifest.json", "application/json; charset=utf-8"),
        ("assets/app.js.map", "application/json; charset=utf-8"),
        ("logo.svg", "image/svg+xml"),
        ("icon.png", "image/png"),
        ("favicon.ico", "image/x-icon"),
        ("font.woff2", "font/woff2"),
        ("font.woff", "font/woff"),
        ("robots.txt", "text/plain; charset=utf-8"),
        ("engine.wasm", "application/wasm"),
        ("archive.bin", "application/octet-stream"),
        ("LICENSE", "application/octet-stream"),
    ];
    for (path, expected) in cases {
        assert_eq!(
            content_type_for_path(path),
            expected,
            "MIME mismatch for {path}"
        );
    }

    let bundle = sample_bundle();

    for root in ["/", "", "/index.html", "/?tab=roi#top"] {
        match resolve_asset(&bundle, root, None) {
            AssetLookup::Found(asset) => {
                assert_eq!(asset.content_type, "text/html; charset=utf-8");
                assert_eq!(
                    asset.body.as_ref(),
                    b"<!doctype html><html><body>tokonomi-spa</body></html>"
                );
                assert!(!asset.is_placeholder);
            }
            other => panic!("expected Found for {root:?}, got {other:?}"),
        }
    }

    match resolve_asset(&bundle, "/assets/app-9a8b7c.js?v=2#frag", None) {
        AssetLookup::Found(asset) => {
            assert_eq!(asset.content_type, "text/javascript; charset=utf-8");
            assert_eq!(asset.body.as_ref(), b"console.log('tokonomi');");
            assert!(!asset.is_placeholder);
        }
        other => panic!("expected Found for js asset, got {other:?}"),
    }

    match resolve_asset(&bundle, "/manifest.json", None) {
        AssetLookup::Found(asset) => {
            assert_eq!(asset.content_type, "application/json; charset=utf-8");
            assert_eq!(asset.body.as_ref(), b"{\"name\":\"Tokonomi\"}");
        }
        other => panic!("expected Found for manifest.json, got {other:?}"),
    }
}

// Covers: R-UI-4
#[test]
fn applies_cache_control_by_asset_location() {
    let bundle = sample_bundle();

    match resolve_asset(&bundle, "/assets/app-9a8b7c.js", None) {
        AssetLookup::Found(asset) => assert_eq!(asset.cache_control, CACHE_CONTROL_IMMUTABLE),
        other => panic!("expected Found for hashed JS asset, got {other:?}"),
    }

    match resolve_asset(&bundle, "/assets/style-1a2b3c.css", None) {
        AssetLookup::Found(asset) => assert_eq!(asset.cache_control, CACHE_CONTROL_IMMUTABLE),
        other => panic!("expected Found for hashed CSS asset, got {other:?}"),
    }

    for non_immutable in [
        "/",
        "/index.html",
        "/favicon.ico",
        "/manifest.json",
        "/traces",
    ] {
        match resolve_asset(&bundle, non_immutable, None) {
            AssetLookup::Found(asset) => {
                assert_eq!(
                    asset.cache_control, CACHE_CONTROL_NO_CACHE,
                    "wrong Cache-Control for {non_immutable}"
                );
            }
            other => panic!("expected Found for {non_immutable}, got {other:?}"),
        }
    }
}

// Covers: R-UI-5
#[test]
fn computes_etag_and_handles_if_none_match() {
    let bundle = sample_bundle();
    let expected_js_etag = format!("\"{}\"", "22".repeat(32));
    let expected_html_etag = format!("\"{}\"", "11".repeat(32));

    match resolve_asset(&bundle, "/assets/app-9a8b7c.js", None) {
        AssetLookup::Found(asset) => {
            assert_eq!(asset.etag, expected_js_etag);
            assert!(is_quoted_sha256_etag(&asset.etag));
        }
        other => panic!("expected Found, got {other:?}"),
    }

    // Exact match, weak ETag, comma-separated list, and wildcard all return NotModified.
    let matching_headers = [
        expected_js_etag.clone(),
        format!("W/{expected_js_etag}"),
        format!("\"other\", {expected_js_etag}, \"another\""),
        format!("\"other\", W/{expected_js_etag}"),
        "*".to_owned(),
    ];

    for header in &matching_headers {
        assert_eq!(
            resolve_asset(&bundle, "/assets/app-9a8b7c.js", Some(header)),
            AssetLookup::NotModified {
                etag: expected_js_etag.clone(),
                cache_control: CACHE_CONTROL_IMMUTABLE,
            },
            "expected NotModified for If-None-Match: {header}"
        );
    }

    // SPA fallback respects If-None-Match against index.html's ETag with no-cache.
    assert_eq!(
        resolve_asset(&bundle, "/attribution", Some(&expected_html_etag)),
        AssetLookup::NotModified {
            etag: expected_html_etag,
            cache_control: CACHE_CONTROL_NO_CACHE,
        }
    );

    // Non-matching or empty headers return full Found response.
    for header in ["\"0000\"", "", "   ", "W/\"mismatch\""] {
        match resolve_asset(&bundle, "/assets/app-9a8b7c.js", Some(header)) {
            AssetLookup::Found(asset) => {
                assert_eq!(asset.etag, expected_js_etag);
                assert_eq!(asset.body.as_ref(), b"console.log('tokonomi');");
            }
            other => panic!("expected Found for non-matching header {header:?}, got {other:?}"),
        }
    }
}

// Covers: R-UI-5
proptest! {
    #[test]
    fn proptest_etag_round_trip(digest in prop::array::uniform32(any::<u8>())) {
        let bundle = MemoryAssets::with_files(&[
            ("index.html", b"<html></html>", [0xaa; 32]),
            ("assets/chunk.js", b"export {};", digest),
        ]);
        let found = resolve_asset(&bundle, "/assets/chunk.js", None);
        let AssetLookup::Found(asset) = found else {
            prop_assert!(false, "expected Found");
            unreachable!();
        };
        prop_assert!(is_quoted_sha256_etag(&asset.etag));
        let not_mod = resolve_asset(&bundle, "/assets/chunk.js", Some(&asset.etag));
        prop_assert_eq!(
            not_mod,
            AssetLookup::NotModified {
                etag: asset.etag,
                cache_control: CACHE_CONTROL_IMMUTABLE,
            }
        );
    }
}

// Covers: R-UI-6
#[test]
fn spa_fallback_excludes_missing_static_files() {
    let bundle = sample_bundle();

    let missing_static = [
        "/assets/does-not-exist",
        "/assets/missing-123.js",
        "/missing.js",
        "/missing.mjs",
        "/missing.css",
        "/missing.map",
        "/missing.svg",
        "/missing.png",
        "/missing.jpg",
        "/missing.jpeg",
        "/missing.webp",
        "/missing.ico",
        "/missing.woff",
        "/missing.woff2",
        "/missing.ttf",
        "/missing.json",
        "/missing.txt",
        "/missing.wasm",
        "/missing.xml",
        "/MISSING.CSS",
    ];

    for path in missing_static {
        assert_eq!(
            resolve_asset(&bundle, path, None),
            AssetLookup::NotFound,
            "missing static path {path} must return 404 NotFound, not index.html"
        );
    }

    for spa_route in [
        "/overview",
        "/sessions/work-mbp.local/sess-42",
        "/traces/sessions/dev.box/trace-1",
    ] {
        match resolve_asset(&bundle, spa_route, None) {
            AssetLookup::Found(asset) => {
                assert_eq!(asset.content_type, "text/html; charset=utf-8");
                assert_eq!(asset.cache_control, CACHE_CONTROL_NO_CACHE);
                assert!(!asset.is_placeholder);
            }
            other => panic!("expected SPA index.html fallback for {spa_route}, got {other:?}"),
        }
    }
}

// Covers: R-UI-7
#[test]
fn serves_placeholder_html_when_dist_absent() {
    let empty = MemoryAssets::empty();

    let first = resolve_asset(&empty, "/", None);
    let AssetLookup::Found(asset) = first else {
        panic!("expected placeholder Found for /, got {first:?}");
    };

    assert!(asset.is_placeholder);
    assert_eq!(asset.content_type, "text/html; charset=utf-8");
    assert_eq!(asset.cache_control, CACHE_CONTROL_NO_STORE);
    assert!(is_quoted_sha256_etag(&asset.etag));

    let html = std::str::from_utf8(asset.body.as_ref()).unwrap();
    assert!(html.to_ascii_lowercase().contains("<!doctype html>"));
    assert!(html.contains("Tokonomi"));
    assert!(
        html.contains("cd web &amp;&amp; pnpm install --frozen-lockfile &amp;&amp; pnpm run build")
    );

    // Conditional request against placeholder ETag returns NotModified with no-store.
    assert_eq!(
        resolve_asset(&empty, "/machines", Some(&asset.etag)),
        AssetLookup::NotModified {
            etag: asset.etag.clone(),
            cache_control: CACHE_CONTROL_NO_STORE,
        }
    );

    // /api/* and missing static assets still return NotFound when dist is absent.
    assert_eq!(
        resolve_asset(&empty, "/api/v1/overview", None),
        AssetLookup::NotFound
    );
    assert_eq!(
        resolve_asset(&empty, "/assets/app.js", None),
        AssetLookup::NotFound
    );
    assert_eq!(
        resolve_asset(&empty, "/favicon.ico", None),
        AssetLookup::NotFound
    );
}

// Covers: R-UI-8
#[test]
fn canonical_spa_routes_and_session_detail_resolve() {
    assert_eq!(
        CANONICAL_SPA_ROUTES,
        &[
            "/",
            "/attribution",
            "/sessions",
            "/traces",
            "/machines",
            "/settings",
            "/integrations",
        ]
    );

    let bundle = sample_bundle();
    let empty = MemoryAssets::empty();

    let all_routes = CANONICAL_SPA_ROUTES
        .iter()
        .copied()
        .chain(["/sessions/mbp.local/sess-0192"]);

    for route in all_routes {
        match resolve_asset(&bundle, route, None) {
            AssetLookup::Found(asset) => {
                assert_eq!(asset.content_type, "text/html; charset=utf-8");
                assert!(!asset.is_placeholder);
            }
            other => panic!("expected Found for built route {route}, got {other:?}"),
        }

        match resolve_asset(&empty, route, None) {
            AssetLookup::Found(asset) => {
                assert_eq!(asset.content_type, "text/html; charset=utf-8");
                assert!(asset.is_placeholder);
            }
            other => panic!("expected placeholder Found for unbuilt route {route}, got {other:?}"),
        }
    }
}

// Covers: R-UI-9
#[test]
fn embedded_assets_serves_root_and_excludes_api_without_node() {
    match resolve_embedded("/", None) {
        AssetLookup::Found(asset) => {
            assert_eq!(asset.content_type, "text/html; charset=utf-8");
            assert!(is_quoted_sha256_etag(&asset.etag));
            let html = std::str::from_utf8(asset.body.as_ref()).unwrap();
            assert!(html.to_ascii_lowercase().contains("<html"));
        }
        other => panic!("expected embedded root HTML, got {other:?}"),
    }

    assert_eq!(
        resolve_embedded("/api/v1/overview", None),
        AssetLookup::NotFound
    );
    assert_eq!(EmbeddedAssets.get("__definitely_missing__"), None);
}

// Covers: R-UI-9
proptest! {
    #[test]
    fn proptest_embedded_never_panics_on_arbitrary_input(
        path in ".*",
        inm in proptest::option::of(".*"),
    ) {
        let _ = resolve_embedded(&path, inm.as_deref());
    }
}
