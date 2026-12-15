use std::fmt;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use thiserror::Error;
use tokonomi_store::hub::HubStoreError;

#[derive(Debug, Error)]
pub enum HubError {
    #[error("machine not found: {0}")]
    MachineNotFound(String),
    #[error("hub store error: {0}")]
    Store(String),
}

impl From<HubStoreError> for HubError {
    fn from(err: HubStoreError) -> Self {
        match err {
            HubStoreError::MachineNotFound(id) => Self::MachineNotFound(id),
            other => store_err(other),
        }
    }
}

pub(crate) fn store_err(err: impl fmt::Display) -> HubError {
    HubError::Store(err.to_string())
}

pub(crate) fn error_response(err: &HubError) -> Response {
    let status = match err {
        HubError::MachineNotFound(_) => StatusCode::NOT_FOUND,
        HubError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

impl IntoResponse for HubError {
    fn into_response(self) -> Response {
        StatusCode::INTERNAL_SERVER_ERROR.into_response()
    }
}
