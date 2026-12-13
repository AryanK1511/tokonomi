use axum::body::Body;
use axum::http::header::{CACHE_CONTROL, CONTENT_TYPE, ETAG, IF_NONE_MATCH};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use tokonomi_web_assets::{AssetLookup, EmbeddedAssets, resolve_asset};

pub(crate) async fn spa_fallback_route(method: Method, uri: Uri, headers: HeaderMap) -> Response {
    let if_none_match = headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok());
    match resolve_asset(&EmbeddedAssets, uri.path(), if_none_match) {
        AssetLookup::NotFound => StatusCode::NOT_FOUND.into_response(),
        AssetLookup::NotModified {
            etag,
            cache_control,
        } => {
            if method != Method::GET && method != Method::HEAD {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            let mut resp = StatusCode::NOT_MODIFIED.into_response();
            if let Ok(v) = HeaderValue::from_str(&etag) {
                resp.headers_mut().insert(ETAG, v);
            }
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(cache_control));
            resp
        }
        AssetLookup::Found(asset) => {
            if method != Method::GET && method != Method::HEAD {
                return StatusCode::METHOD_NOT_ALLOWED.into_response();
            }
            let body = if method == Method::HEAD {
                Body::empty()
            } else {
                Body::from(asset.body)
            };
            let mut resp = (StatusCode::OK, body).into_response();
            resp.headers_mut()
                .insert(CONTENT_TYPE, HeaderValue::from_static(asset.content_type));
            resp.headers_mut()
                .insert(CACHE_CONTROL, HeaderValue::from_static(asset.cache_control));
            if let Ok(v) = HeaderValue::from_str(&asset.etag) {
                resp.headers_mut().insert(ETAG, v);
            }
            resp
        }
    }
}
