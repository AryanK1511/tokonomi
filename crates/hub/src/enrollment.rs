use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokonomi_core::ids::{new_machine_id, random_base64url};
use tokonomi_store::hub::{Enrollment, EnrollmentOutcome};
use ts_rs::TS;

use crate::auth::digest;
use crate::config::reload_config;
use crate::{HubError, HubState, error_response, store_err};

const JOIN_TOKEN_TTL_US: i64 = 900_000_000;
const JOIN_TOKEN_PREFIX: &str = "tkj_";
const MACHINE_SECRET_PREFIX: &str = "tks_";
const SECRET_BYTES: usize = 32;
const MAX_HOSTNAME_BYTES: usize = 255;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export, rename = "CreateJoinTokenResponse")]
pub struct IssuedJoinToken {
    pub join_token: String,
    pub expires_at_us: i64,
    pub machine_id: Option<String>,
    pub join_command: String,
}

enum EnrollOutcome {
    Created {
        machine_id: String,
        machine_secret: String,
    },
    Unauthorized,
    BadRequest,
    SelfEnrollment,
}

#[derive(Default, Deserialize, TS)]
#[ts(export, optional_fields)]
#[serde(deny_unknown_fields)]
struct CreateJoinTokenRequest {
    machine_id: Option<String>,
}

impl HubState {
    pub fn create_join_token(&self, machine_id: Option<&str>) -> Result<IssuedJoinToken, HubError> {
        let now = self.clock.now_us();
        let join_token = format!(
            "{JOIN_TOKEN_PREFIX}{}",
            random_base64url(SECRET_BYTES).map_err(store_err)?
        );
        let expires_at_us = now.saturating_add(JOIN_TOKEN_TTL_US);
        self.store
            .create_join_token(&digest(&join_token), machine_id, now, expires_at_us)?;
        let server_url = self.with_active(|c| c.server_url.clone());
        Ok(IssuedJoinToken {
            join_command: format!("tokonomi agent enroll {server_url} {join_token}"),
            join_token,
            expires_at_us,
            machine_id: machine_id.map(str::to_owned),
        })
    }

    pub fn revoke_machine(&self, machine_id: &str) -> Result<(), HubError> {
        self.store.revoke_machine(machine_id, self.clock.now_us())?;
        self.audit("revoke", Some(machine_id), "success");
        Ok(())
    }

    fn enroll(&self, body: &[u8]) -> Result<EnrollOutcome, HubError> {
        let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let Some(join_token) = request.get("join_token").and_then(Value::as_str) else {
            self.audit("auth_failure", None, "unauthorized");
            return Ok(EnrollOutcome::Unauthorized);
        };
        let hostname = request
            .get("hostname")
            .and_then(Value::as_str)
            .filter(|h| !h.is_empty() && h.len() <= MAX_HOSTNAME_BYTES);
        let os = request.get("os").and_then(Value::as_str);
        let arch = request.get("arch").and_then(Value::as_str);
        let agent_version = request.get("agent_version").and_then(Value::as_str);
        let claimed_local_id = request.get("local_machine_id").and_then(Value::as_str);
        if claimed_local_id == Some(self.local_machine_id.as_str()) {
            self.audit("enroll", claimed_local_id, "self_enrollment_rejected");
            return Ok(EnrollOutcome::SelfEnrollment);
        }
        let new_machine_id = new_machine_id().map_err(store_err)?;
        let machine_secret = format!(
            "{MACHINE_SECRET_PREFIX}{}",
            random_base64url(SECRET_BYTES).map_err(store_err)?
        );
        let outcome = self.store.enroll_machine(
            Enrollment {
                token_hash: &digest(join_token),
                new_machine_id,
                secret_hash: &digest(&machine_secret),
                hostname,
                os,
                arch,
                agent_version,
                now_us: self.clock.now_us(),
            },
            |id, hostname| self.ensure_machine_entry(id, hostname),
        )?;
        match outcome {
            EnrollmentOutcome::Created(machine_id) => {
                self.audit("enroll", Some(&machine_id), "success");
                Ok(EnrollOutcome::Created {
                    machine_id,
                    machine_secret,
                })
            }
            EnrollmentOutcome::InvalidToken => {
                self.audit("auth_failure", None, "unauthorized");
                Ok(EnrollOutcome::Unauthorized)
            }
            EnrollmentOutcome::InvalidHostname => Ok(EnrollOutcome::BadRequest),
        }
    }
}

pub(super) async fn create_join_token_route(
    State(state): State<HubState>,
    body: Bytes,
) -> Response {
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

pub(super) async fn revoke_machine_route(
    State(state): State<HubState>,
    UrlPath(machine_id): UrlPath<String>,
) -> Response {
    match state.revoke_machine(&machine_id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => error_response(&err),
    }
}

pub(super) async fn enroll_route(State(state): State<HubState>, body: Bytes) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    match state.enroll(&body) {
        Ok(EnrollOutcome::Created {
            machine_id,
            machine_secret,
        }) => {
            let policy = state.collection_policy(&machine_id);
            (
                StatusCode::CREATED,
                Json(json!({
                    "machine_id": machine_id,
                    "machine_secret": machine_secret,
                    "collection_policy": policy,
                })),
            )
                .into_response()
        }
        Ok(EnrollOutcome::Unauthorized) => StatusCode::UNAUTHORIZED.into_response(),
        Ok(EnrollOutcome::SelfEnrollment) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "a Hub cannot enroll its own Local Machine" })),
        )
            .into_response(),
        Ok(EnrollOutcome::BadRequest) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "hostname must be 1 to 255 bytes" })),
        )
            .into_response(),
        Err(err) => error_response(&err),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

    use crate::{AuditWriter, Clock, SystemClock};

    #[derive(Debug)]
    struct ManualClock(AtomicI64);

    impl Clock for ManualClock {
        fn now_us(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn audit() -> AuditWriter {
        Arc::new(Mutex::new(Vec::<u8>::new()))
    }

    #[tokio::test]
    async fn enrollment_can_retry_after_config_write_failure() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(SystemClock),
            audit(),
        )
        .unwrap()
        .with_config(&dir.path().join("config.json"))
        .unwrap();
        let issued = state.create_join_token(None).unwrap();
        let body = Bytes::from(
            json!({ "join_token": issued.join_token, "hostname": "laptop" }).to_string(),
        );
        let before = state.list_machines().unwrap().len();
        let config_path = dir.path().join("config.json");
        let backup_path = dir.path().join("config.backup.json");
        std::fs::rename(&config_path, &backup_path).unwrap();
        std::fs::create_dir(&config_path).unwrap();
        let failed = enroll_route(State(state.clone()), body.clone()).await;
        assert_eq!(failed.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(state.list_machines().unwrap().len(), before);

        std::fs::remove_dir(&config_path).unwrap();
        std::fs::rename(&backup_path, &config_path).unwrap();
        let retry = enroll_route(State(state.clone()), body).await;
        assert_eq!(retry.status(), StatusCode::CREATED);
        assert_eq!(state.list_machines().unwrap().len(), before + 1);
    }

    #[test]
    fn join_token_is_rejected_at_its_exact_expiry() {
        let dir = tempfile::TempDir::new().unwrap();
        let clock = Arc::new(ManualClock(AtomicI64::new(1_000)));
        let state =
            HubState::open(&dir.path().join("tokonomi.sqlite"), clock.clone(), audit()).unwrap();
        let issued = state.create_join_token(None).unwrap();
        clock.0.store(issued.expires_at_us, Ordering::SeqCst);
        let body = json!({ "join_token": issued.join_token, "hostname": "laptop" }).to_string();
        assert!(matches!(
            state.enroll(body.as_bytes()).unwrap(),
            EnrollOutcome::Unauthorized
        ));
    }
}
