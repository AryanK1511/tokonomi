use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use tokonomi_store::hub::MachineCredential;

use crate::{HubError, HubState, error_response};

pub(super) fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

impl HubState {
    fn authenticate(&self, headers: &HeaderMap) -> Result<Option<String>, HubError> {
        let Some(secret) = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
        else {
            self.audit("auth_failure", None, "unauthorized");
            return Ok(None);
        };
        let presented = digest(secret);
        match self.store.machine_credential(&presented)? {
            Some(MachineCredential {
                machine_id,
                secret_hash: stored,
                revoked_at_us,
            }) if bool::from(
                stored
                    .as_deref()
                    .unwrap_or_default()
                    .ct_eq(presented.as_slice()),
            ) =>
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

pub(super) fn authenticated(state: &HubState, headers: &HeaderMap) -> Result<String, Response> {
    match state.authenticate(headers) {
        Ok(Some(machine_id)) => Ok(machine_id),
        Ok(None) => Err(StatusCode::UNAUTHORIZED.into_response()),
        Err(err) => Err(error_response(&err)),
    }
}
