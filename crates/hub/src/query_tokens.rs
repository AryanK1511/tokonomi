use std::fmt;

use axum::http::HeaderMap;
use axum::http::header::AUTHORIZATION;
use subtle::ConstantTimeEq;
use tokonomi_core::ids::random_base64url;
use tokonomi_store::hub::{QueryTokenInfo, QueryTokenScope};

use crate::auth::digest;
use crate::{HubError, HubState, store_err};

pub(crate) const QUERY_TOKEN_PREFIX: &str = "tkq_";
const QUERY_TOKEN_ID_PREFIX: &str = "q_";

#[derive(Clone, Eq, PartialEq)]
pub struct IssuedQueryToken {
    pub token_id: String,
    pub label: String,
    pub scope: QueryTokenScope,
    pub token: String,
}

impl fmt::Debug for IssuedQueryToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedQueryToken")
            .field("token_id", &self.token_id)
            .field("label", &self.label)
            .field("scope", &self.scope)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub(crate) enum QueryTokenAuth {
    NotPresent,
    Invalid,
    Active(QueryTokenScope),
}

impl HubState {
    pub fn create_query_token(
        &self,
        label: Option<&str>,
        allow_traces: bool,
    ) -> Result<IssuedQueryToken, HubError> {
        let label = label
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("default");
        if label.len() > 128 {
            return Err(store_err("query token label must be 128 bytes or fewer"));
        }
        let token_id = format!(
            "{QUERY_TOKEN_ID_PREFIX}{}",
            random_base64url(16).map_err(store_err)?
        );
        let token = format!(
            "{QUERY_TOKEN_PREFIX}{}",
            random_base64url(32).map_err(store_err)?
        );
        let scope = if allow_traces {
            QueryTokenScope::AnalyticsTraces
        } else {
            QueryTokenScope::Analytics
        };
        let hash = digest(&token);
        let now = self.clock.now_us();
        self.store
            .create_query_token(&token_id, label, scope, &hash, now)?;
        Ok(IssuedQueryToken {
            token_id,
            label: label.to_owned(),
            scope,
            token,
        })
    }

    pub fn list_query_tokens(&self) -> Result<Vec<QueryTokenInfo>, HubError> {
        self.store.list_query_tokens().map_err(Into::into)
    }

    pub fn revoke_query_token(&self, token_id: &str) -> Result<bool, HubError> {
        self.store
            .revoke_query_token(token_id, self.clock.now_us())
            .map_err(Into::into)
    }

    pub(crate) fn authenticate_query_token(
        &self,
        headers: &HeaderMap,
    ) -> Result<QueryTokenAuth, HubError> {
        let Some(raw) = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
        else {
            return Ok(QueryTokenAuth::NotPresent);
        };
        if !raw.starts_with(QUERY_TOKEN_PREFIX) {
            return Ok(QueryTokenAuth::NotPresent);
        }
        let presented = digest(raw);
        let Some(record) = self.store.lookup_query_token(&presented)? else {
            return Ok(QueryTokenAuth::Invalid);
        };
        let matched = bool::from(record.token_hash.as_slice().ct_eq(presented.as_slice()));
        if !matched || record.revoked_at_us.is_some() {
            return Ok(QueryTokenAuth::Invalid);
        }
        let _ = self
            .store
            .touch_query_token(&record.token_id, self.clock.now_us());
        Ok(QueryTokenAuth::Active(record.scope))
    }
}
