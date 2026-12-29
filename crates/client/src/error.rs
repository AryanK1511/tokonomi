use std::path::PathBuf;

use thiserror::Error;

#[derive(Debug, Error)]
pub enum QueryClientError {
    #[error("invalid query input: {0}")]
    InvalidInput(String),
    #[error("missing Hub query configuration: {0}")]
    MissingCredentials(String),
    #[error("query credentials file {0} is readable by other users; run `chmod 600 {0}`")]
    InsecurePermissions(PathBuf),
    #[error(
        "refusing to send query credentials over insecure transport to {0}; use https:// or pass --allow-insecure-http"
    )]
    InsecureTransport(String),
    #[error(
        "stored query credentials belong to {configured}, refusing to send them to {requested}; pass --token or update credentials with `tokonomi query auth set`"
    )]
    CredentialHubMismatch {
        configured: String,
        requested: String,
    },
    #[error("hub unreachable: {0}")]
    Unreachable(String),
    #[error("unauthorized: {0}")]
    Unauthorized(String),
    #[error("forbidden: {0}")]
    Forbidden(String),
    #[error("not found: {0}")]
    NotFound(String),
    #[error("hub returned HTTP {status}: {message}")]
    ServerError { status: u16, message: String },
    #[error("invalid hub response: {0}")]
    Decode(String),
    #[error("query credentials I/O error: {0}")]
    Io(String),
}
