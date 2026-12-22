use axum::extract::{Path, Request, State};
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Serialize;
use serde_json::json;
use tokonomi_core::ids::random_base64url;
use tokonomi_store::hub::{BrowserSession, QueryTokenScope};
use ts_rs::TS;

use crate::query_tokens::QueryTokenAuth;
use crate::{HubError, HubState, auth::digest, store_err};

const HOUR: i64 = 3_600_000_000;
const LIFETIME: i64 = 168 * HOUR;
const COOKIE: &str = "tokonomi_session";
type Result<T> = std::result::Result<T, HubError>;

#[derive(Clone)]
pub(crate) struct Current(pub String);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct CallerAccess {
    pub traces: bool,
}

fn query_route_scope(path: &str) -> Option<QueryTokenScope> {
    let rest = path.strip_prefix("/api/v1/")?;
    let segments: Vec<&str> = rest.split('/').collect();
    match segments.as_slice() {
        [
            "overview" | "attribution" | "sessions" | "machines" | "progress" | "plan-usage"
            | "integrations",
        ] => Some(QueryTokenScope::Analytics),
        ["sessions", machine_id, session_id]
            if !machine_id.is_empty() && !session_id.is_empty() =>
        {
            Some(QueryTokenScope::Analytics)
        }
        ["traces", "search"] => Some(QueryTokenScope::AnalyticsTraces),
        ["traces", "sessions", machine_id, session_id]
            if !machine_id.is_empty() && !session_id.is_empty() =>
        {
            Some(QueryTokenScope::AnalyticsTraces)
        }
        _ => None,
    }
}

fn forbidden_json(message: &str) -> Response {
    let mut res = (StatusCode::FORBIDDEN, Json(json!({ "error": message }))).into_response();
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    res
}

fn cookie(state: &HubState, token: &str) -> Result<HeaderValue> {
    let secure = state.with_active(|cfg| cfg.server_url.starts_with("https://"));
    let flags = if secure { "; Secure" } else { "" };
    let age = if token.is_empty() {
        0
    } else {
        LIFETIME / 1_000_000
    };
    let mut value = HeaderValue::from_str(&format!(
        "{COOKIE}={token}; Path=/; HttpOnly; SameSite=Lax; Max-Age={age}{flags}"
    ))
    .map_err(store_err)?;
    value.set_sensitive(true);
    Ok(value)
}

pub(crate) fn signed_in(
    state: &HubState,
    token: &str,
    response: impl IntoResponse,
) -> Result<Response> {
    let mut res = response.into_response();
    res.headers_mut()
        .insert(header::SET_COOKIE, cookie(state, token)?);
    Ok(res)
}

fn token(headers: &HeaderMap) -> Option<&str> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|h| h.to_str().ok())
        .flat_map(|s| s.split(';'))
        .filter_map(|s| s.trim().split_once('='))
        .find_map(|(key, value)| (key == COOKIE && value.len() == 43).then_some(value))
}

pub(crate) async fn guard(
    State(state): State<HubState>,
    mut req: Request,
    next: Next,
) -> Result<Response> {
    let path = req.uri().path();
    let public = matches!(path, "/api/v1/auth/setup" | "/api/v1/auth/login");
    let status = path == "/api/v1/auth/status";
    let auth_route = path.starts_with("/api/v1/auth/");
    let mut renewal = None;
    let mut query_token = false;
    match state.authenticate_query_token(req.headers())? {
        QueryTokenAuth::Active(scope) => {
            if *req.method() != Method::GET {
                return Ok(forbidden_json("query tokens have read-only access"));
            }
            let Some(required) = query_route_scope(path) else {
                return Ok(forbidden_json(
                    "query tokens cannot access administrative or account routes",
                ));
            };
            if required.allows_traces() && !scope.allows_traces() {
                return Ok(forbidden_json(
                    "trace access requires a query token with traces scope",
                ));
            }
            query_token = true;
            req.extensions_mut().insert(CallerAccess {
                traces: scope.allows_traces(),
            });
        }
        QueryTokenAuth::Invalid => {
            return Ok(StatusCode::UNAUTHORIZED.into_response());
        }
        QueryTokenAuth::NotPresent => {
            if !public {
                let now = state.clock.now_us();
                if let Some(value) = token(req.headers())
                    && let Some((id, renew)) = state.store.touch_browser(
                        &digest(value),
                        now,
                        now + 42 * HOUR,
                        now + LIFETIME,
                    )?
                {
                    if renew {
                        renewal = Some(cookie(&state, value)?);
                    }
                    req.extensions_mut().insert(Current(id));
                    req.extensions_mut().insert(CallerAccess { traces: true });
                } else if !status {
                    return Ok(StatusCode::UNAUTHORIZED.into_response());
                }
            }
        }
    }
    if !query_token
        && !matches!(*req.method(), Method::GET | Method::HEAD | Method::OPTIONS)
        && !req
            .headers()
            .get("x-tokonomi-request")
            .is_some_and(|v| v == "1")
    {
        return Ok(StatusCode::FORBIDDEN.into_response());
    }
    let mut res = next.run(req).await;
    // JSON extractor errors can otherwise reflect submitted fields or values.
    if auth_route && res.status().is_client_error() {
        res = res.status().into_response();
    }
    if let Some(value) = renewal {
        res.headers_mut().entry(header::SET_COOKIE).or_insert(value);
    }
    res.headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

#[derive(Serialize, TS)]
#[ts(export)]
pub(crate) struct AuthStatus {
    #[ts(type = r#""signed_in" | "signed_out" | "setup_required""#)]
    status: &'static str,
}

pub(crate) async fn status(
    State(state): State<HubState>,
    current: Option<Extension<Current>>,
) -> Result<Json<AuthStatus>> {
    let status = if current.is_some() {
        "signed_in"
    } else if state.has_owner()? {
        "signed_out"
    } else {
        "setup_required"
    };
    Ok(Json(AuthStatus { status }))
}

pub(crate) fn new_session(
    state: &HubState,
    user_id: &str,
    headers: &HeaderMap,
) -> Result<(BrowserSession, String)> {
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default();
    let identify = |pairs: &[(&str, &str)]| {
        pairs
            .iter()
            .find(|(key, _)| ua.contains(key))
            .map_or("Unknown", |(_, name)| *name)
            .to_owned()
    };
    let browser = identify(&[
        ("Edg/", "Edge"),
        ("Firefox/", "Firefox"),
        ("FxiOS/", "Firefox"),
        ("Chrome/", "Chrome"),
        ("CriOS/", "Chrome"),
        ("Safari/", "Safari"),
    ]);
    let os = identify(&[
        ("Android", "Android"),
        ("iPhone", "iOS"),
        ("iPad", "iPadOS"),
        ("Macintosh", "Mac OS"),
        ("Windows", "Windows"),
        ("Linux", "Linux"),
    ]);
    let token = random_base64url(32).map_err(store_err)?;
    let now = state.clock.now_us();
    Ok((
        BrowserSession {
            id: random_base64url(16).map_err(store_err)?,
            user_id: user_id.to_owned(),
            digest: digest(&token),
            browser,
            os,
            last_active_at_us: now,
            expires_at_us: now + LIFETIME,
        },
        token,
    ))
}

#[derive(Serialize, TS)]
#[ts(export)]
struct BrowserInfo {
    id: String,
    browser: String,
    os: String,
    last_active_at_us: i64,
    current: bool,
}

#[derive(Serialize, TS)]
#[ts(export)]
pub(crate) struct BrowserList {
    sessions: Vec<BrowserInfo>,
}

pub(crate) async fn list(
    State(state): State<HubState>,
    Extension(current): Extension<Current>,
) -> Result<Json<BrowserList>> {
    let sessions = state
        .store
        .browsers(state.clock.now_us())?
        .into_iter()
        .map(|row| BrowserInfo {
            current: row.id == current.0,
            id: row.id,
            browser: row.browser,
            os: row.os,
            last_active_at_us: row.last_active_at_us,
        })
        .collect();
    Ok(Json(BrowserList { sessions }))
}

pub(crate) async fn logout(
    state: State<HubState>,
    current: Extension<Current>,
) -> Result<Response> {
    let Extension(Current(id)) = current;
    state.store.revoke_browser(&id, state.clock.now_us())?;
    signed_in(&state, "", StatusCode::NO_CONTENT)
}

pub(crate) async fn revoke(
    State(state): State<HubState>,
    Extension(current): Extension<Current>,
    Path(id): Path<String>,
) -> Result<Response> {
    if id == "others" {
        state.store.revoke_other_browsers(&current.0)?;
    } else if !state.store.revoke_browser(&id, state.clock.now_us())? {
        return Ok(StatusCode::NOT_FOUND.into_response());
    }
    if id == current.0 {
        signed_in(&state, "", StatusCode::NO_CONTENT)
    } else {
        Ok(StatusCode::NO_CONTENT.into_response())
    }
}
