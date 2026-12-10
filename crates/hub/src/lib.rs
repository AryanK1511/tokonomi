use std::fmt;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;

mod schema;

use schema::{join_tokens, machines};

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");
const JOIN_TOKEN_TTL_US: i64 = 900_000_000;
const JOIN_TOKEN_PREFIX: &str = "tkj_";
const MACHINE_SECRET_PREFIX: &str = "tks_";
const MACHINE_ID_PREFIX: &str = "m_";
const SECRET_BYTES: usize = 32;
const SECRET_CHARS: usize = 43;
const MACHINE_ID_BYTES: usize = 16;
const MAX_HOSTNAME_BYTES: usize = 255;

pub trait Clock: Send + Sync + fmt::Debug {
    fn now_us(&self) -> i64;
}

#[derive(Copy, Clone, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_us(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
    }
}

pub type AuditWriter = Arc<Mutex<dyn Write + Send>>;

#[derive(Clone)]
pub struct HubState {
    conn: Arc<Mutex<SqliteConnection>>,
    clock: Arc<dyn Clock>,
    audit: AuditWriter,
}

impl fmt::Debug for HubState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubState")
            .field("clock", &self.clock)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedJoinToken {
    pub join_token: String,
    pub expires_at_us: i64,
    pub machine_id: Option<String>,
}

#[derive(Debug, Error)]
pub enum HubError {
    #[error("machine not found: {0}")]
    MachineNotFound(String),
    #[error("hub store error: {0}")]
    Store(String),
}

enum EnrollOutcome {
    Created {
        machine_id: String,
        machine_secret: String,
    },
    Unauthorized,
    BadRequest,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateJoinTokenRequest {
    machine_id: Option<String>,
}

fn store_err(err: impl fmt::Display) -> HubError {
    HubError::Store(err.to_string())
}

fn random_base64url(len: usize) -> Result<String, HubError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(store_err)?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

fn well_formed(value: &str, prefix: &str) -> bool {
    value.strip_prefix(prefix).is_some_and(|rest| {
        rest.len() == SECRET_CHARS
            && rest
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    })
}

impl HubState {
    pub fn open(
        db_path: &Path,
        clock: Arc<dyn Clock>,
        audit: AuditWriter,
    ) -> Result<Self, HubError> {
        if let Some(parent) = db_path.parent().filter(|p| !p.as_os_str().is_empty()) {
            std::fs::create_dir_all(parent).map_err(store_err)?;
        }
        let url = db_path
            .to_str()
            .ok_or_else(|| HubError::Store("hub store path is not valid UTF-8".to_owned()))?;
        let mut conn = SqliteConnection::establish(url).map_err(store_err)?;
        conn.batch_execute(
            "PRAGMA busy_timeout = 5000; PRAGMA journal_mode = WAL; \
             PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;",
        )
        .map_err(store_err)?;
        conn.run_pending_migrations(MIGRATIONS).map_err(store_err)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            clock,
            audit,
        })
    }

    fn conn(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubError> {
        self.conn
            .lock()
            .map_err(|_| HubError::Store("hub store lock poisoned".to_owned()))
    }

    fn audit(&self, event: &str, machine_id: Option<&str>, outcome: &str) {
        let line = json!({
            "ts_us": self.clock.now_us(),
            "event": event,
            "machine_id": machine_id,
            "outcome": outcome,
        });
        if let Ok(mut writer) = self.audit.lock() {
            let _ = writeln!(writer, "{line}");
            let _ = writer.flush();
        }
    }

    pub fn create_join_token(&self, machine_id: Option<&str>) -> Result<IssuedJoinToken, HubError> {
        let now = self.clock.now_us();
        let join_token = format!("{JOIN_TOKEN_PREFIX}{}", random_base64url(SECRET_BYTES)?);
        let expires_at_us = now.saturating_add(JOIN_TOKEN_TTL_US);
        let mut conn = self.conn()?;
        if let Some(id) = machine_id {
            let exists: i64 = machines::table
                .find(id)
                .count()
                .get_result(&mut *conn)
                .map_err(store_err)?;
            if exists == 0 {
                return Err(HubError::MachineNotFound(id.to_owned()));
            }
        }
        diesel::insert_into(join_tokens::table)
            .values((
                join_tokens::token_hash.eq(digest(&join_token)),
                join_tokens::machine_id.eq(machine_id),
                join_tokens::created_at_us.eq(now),
                join_tokens::expires_at_us.eq(expires_at_us),
            ))
            .execute(&mut *conn)
            .map_err(store_err)?;
        Ok(IssuedJoinToken {
            join_token,
            expires_at_us,
            machine_id: machine_id.map(str::to_owned),
        })
    }

    pub fn revoke_machine(&self, machine_id: &str) -> Result<(), HubError> {
        let now = self.clock.now_us();
        {
            let mut conn = self.conn()?;
            let updated = diesel::update(
                machines::table
                    .find(machine_id)
                    .filter(machines::revoked_at_us.is_null()),
            )
            .set(machines::revoked_at_us.eq(Some(now)))
            .execute(&mut *conn)
            .map_err(store_err)?;
            if updated == 0 {
                let exists: i64 = machines::table
                    .find(machine_id)
                    .count()
                    .get_result(&mut *conn)
                    .map_err(store_err)?;
                if exists == 0 {
                    return Err(HubError::MachineNotFound(machine_id.to_owned()));
                }
            }
        }
        self.audit("revoke", Some(machine_id), "success");
        Ok(())
    }

    fn enroll(&self, body: &[u8]) -> Result<EnrollOutcome, HubError> {
        let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let Some(join_token) = request
            .get("join_token")
            .and_then(Value::as_str)
            .filter(|t| well_formed(t, JOIN_TOKEN_PREFIX))
        else {
            self.audit("auth_failure", None, "unauthorized");
            return Ok(EnrollOutcome::Unauthorized);
        };
        let hostname = request
            .get("hostname")
            .and_then(Value::as_str)
            .filter(|h| !h.is_empty() && h.len() <= MAX_HOSTNAME_BYTES);
        let token_hash = digest(join_token);
        let new_machine_id = format!("{MACHINE_ID_PREFIX}{}", random_base64url(MACHINE_ID_BYTES)?);
        let machine_secret = format!("{MACHINE_SECRET_PREFIX}{}", random_base64url(SECRET_BYTES)?);
        let secret_hash = digest(&machine_secret);
        let now = self.clock.now_us();

        let outcome = self
            .conn()?
            .immediate_transaction(|conn| -> QueryResult<EnrollOutcome> {
                let row: Option<(Option<String>, i64, Option<i64>)> = join_tokens::table
                    .find(&token_hash)
                    .select((
                        join_tokens::machine_id,
                        join_tokens::expires_at_us,
                        join_tokens::consumed_at_us,
                    ))
                    .first(conn)
                    .optional()?;
                let target = match row {
                    Some((target, expires_at_us, None)) if now < expires_at_us => target,
                    _ => return Ok(EnrollOutcome::Unauthorized),
                };
                let Some(hostname) = hostname else {
                    return Ok(EnrollOutcome::BadRequest);
                };
                let consumed = diesel::update(
                    join_tokens::table
                        .find(&token_hash)
                        .filter(join_tokens::consumed_at_us.is_null()),
                )
                .set(join_tokens::consumed_at_us.eq(Some(now)))
                .execute(conn)?;
                if consumed != 1 {
                    return Ok(EnrollOutcome::Unauthorized);
                }
                let machine_id = match target {
                    Some(id) => {
                        diesel::update(machines::table.find(&id))
                            .set((
                                machines::hostname.eq(hostname),
                                machines::secret_hash.eq(&secret_hash),
                                machines::revoked_at_us.eq(None::<i64>),
                            ))
                            .execute(conn)?;
                        id
                    }
                    None => {
                        diesel::insert_into(machines::table)
                            .values((
                                machines::machine_id.eq(&new_machine_id),
                                machines::hostname.eq(hostname),
                                machines::secret_hash.eq(&secret_hash),
                                machines::created_at_us.eq(now),
                            ))
                            .execute(conn)?;
                        new_machine_id.clone()
                    }
                };
                Ok(EnrollOutcome::Created {
                    machine_id,
                    machine_secret: machine_secret.clone(),
                })
            })
            .map_err(store_err)?;

        match &outcome {
            EnrollOutcome::Created { machine_id, .. } => {
                self.audit("enroll", Some(machine_id), "success");
            }
            EnrollOutcome::Unauthorized => self.audit("auth_failure", None, "unauthorized"),
            EnrollOutcome::BadRequest => {}
        }
        Ok(outcome)
    }

    fn authenticate(&self, headers: &HeaderMap) -> Result<Option<String>, HubError> {
        let Some(secret) = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
            .filter(|s| well_formed(s, MACHINE_SECRET_PREFIX))
        else {
            self.audit("auth_failure", None, "unauthorized");
            return Ok(None);
        };
        let presented = digest(secret);
        let row: Option<(String, Vec<u8>, Option<i64>)> = machines::table
            .filter(machines::secret_hash.eq(&presented))
            .select((
                machines::machine_id,
                machines::secret_hash,
                machines::revoked_at_us,
            ))
            .first(&mut *self.conn()?)
            .optional()
            .map_err(store_err)?;
        match row {
            Some((machine_id, stored, revoked_at_us))
                if bool::from(stored.as_slice().ct_eq(presented.as_slice())) =>
            {
                if revoked_at_us.is_none() {
                    Ok(Some(machine_id))
                } else {
                    self.audit("auth_failure", Some(&machine_id), "unauthorized");
                    Ok(None)
                }
            }
            _ => {
                self.audit("auth_failure", None, "unauthorized");
                Ok(None)
            }
        }
    }
}

fn error_response(err: &HubError) -> Response {
    let status = match err {
        HubError::MachineNotFound(_) => StatusCode::NOT_FOUND,
        HubError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

async fn create_join_token_route(State(state): State<HubState>, body: Bytes) -> Response {
    let request = if body.iter().all(u8::is_ascii_whitespace) {
        CreateJoinTokenRequest::default()
    } else {
        match serde_json::from_slice::<CreateJoinTokenRequest>(&body) {
            Ok(request) => request,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.to_string() })),
                )
                    .into_response();
            }
        }
    };
    match state.create_join_token(request.machine_id.as_deref()) {
        Ok(issued) => (StatusCode::CREATED, Json(issued)).into_response(),
        Err(err) => error_response(&err),
    }
}

async fn revoke_machine_route(
    State(state): State<HubState>,
    UrlPath(machine_id): UrlPath<String>,
) -> Response {
    match state.revoke_machine(&machine_id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => error_response(&err),
    }
}

async fn enroll_route(State(state): State<HubState>, body: Bytes) -> Response {
    match state.enroll(&body) {
        Ok(EnrollOutcome::Created {
            machine_id,
            machine_secret,
        }) => (
            StatusCode::CREATED,
            Json(json!({ "machine_id": machine_id, "machine_secret": machine_secret })),
        )
            .into_response(),
        Ok(EnrollOutcome::Unauthorized) => StatusCode::UNAUTHORIZED.into_response(),
        Ok(EnrollOutcome::BadRequest) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "hostname must be 1 to 255 bytes" })),
        )
            .into_response(),
        Err(err) => error_response(&err),
    }
}

fn authenticated(state: &HubState, headers: &HeaderMap, ok: StatusCode) -> Response {
    match state.authenticate(headers) {
        Ok(Some(_)) => ok.into_response(),
        Ok(None) => StatusCode::UNAUTHORIZED.into_response(),
        Err(err) => error_response(&err),
    }
}

async fn heartbeat_route(State(state): State<HubState>, headers: HeaderMap) -> Response {
    authenticated(&state, &headers, StatusCode::NO_CONTENT)
}

async fn unspecified_agent_route(State(state): State<HubState>, headers: HeaderMap) -> Response {
    // Ingest and trace payloads are specified separately; only authentication is enforced here.
    authenticated(&state, &headers, StatusCode::NOT_IMPLEMENTED)
}

// shortcut: Diesel calls run on the async worker behind one mutex; move to spawn_blocking if Hub latency matters.
pub fn router(state: HubState) -> Router {
    Router::new()
        .route("/api/v1/join-tokens", post(create_join_token_route))
        .route(
            "/api/v1/machines/{machine_id}",
            delete(revoke_machine_route),
        )
        .route("/api/v1/agent/enroll", post(enroll_route))
        .route("/api/v1/agent/heartbeat", post(heartbeat_route))
        .route("/api/v1/agent/ingest", post(unspecified_agent_route))
        .route("/api/v1/agent/traces/chunks", post(unspecified_agent_route))
        .with_state(state)
}
