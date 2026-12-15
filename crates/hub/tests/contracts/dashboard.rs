use axum::{
    body::Body,
    http::{HeaderValue, Request, header},
};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use tokio::sync::OnceCell;
use tokonomi_hub::{HubState, router};
use tower::ServiceExt;

// Each isolated Store gets a browser, shared by the existing resource requests.
type Cookie = Arc<OnceCell<HeaderValue>>;
static BROWSERS: LazyLock<Mutex<HashMap<String, Cookie>>> = LazyLock::new(Default::default);

async fn setup(state: &HubState) -> Result<HeaderValue, String> {
    let code = state.issue_setup_code().map_err(|e| e.to_string())?;
    let body = json!({"setup_code":code,"name":"Test","email":"test@example.test","password":"Localpass1"});
    let req = Request::post("/api/v1/auth/setup")
        .header("content-type", "application/json")
        .header("x-tokonomi-request", "1")
        .body(Body::from(body.to_string()))
        .map_err(|e| e.to_string())?;
    let Ok(reply) = router(state.clone()).oneshot(req).await;
    assert_eq!(reply.status(), 201);
    let cookie = reply.headers()[header::SET_COOKIE]
        .to_str()
        .map_err(|e| e.to_string())?;
    let pair = cookie.split(';').next().ok_or("missing cookie")?;
    HeaderValue::from_str(pair).map_err(|e| e.to_string())
}

pub(super) async fn authorize(
    state: &HubState,
    mut request: Request<Body>,
) -> Result<Request<Body>, String> {
    let path = request.uri().path();
    if path.starts_with("/api/v1/") && !path.starts_with("/api/v1/agent/") {
        let browser = BROWSERS
            .lock()
            .map_err(|e| e.to_string())?
            .entry(state.local_machine_id().to_owned())
            .or_default()
            .clone();
        let cookie = browser.get_or_try_init(|| setup(state)).await?;
        request.headers_mut().insert(header::COOKIE, cookie.clone());
        request
            .headers_mut()
            .insert("x-tokonomi-request", HeaderValue::from_static("1"));
    }
    Ok(request)
}
