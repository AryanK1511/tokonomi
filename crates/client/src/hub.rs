use std::fmt;

use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::QueryClientError;
use crate::credentials::{check_transport, normalize_hub_url, validate_query_token};
use crate::filters::{
    ActivityFilter, AttributionDim, SessionsFilter, encode_query, percent_encode,
};
use crate::transport::{CurlQueryTransport, HttpResponse, QueryTransport};
use crate::types::{
    AttributionResponse, BillingReport, IntegrationsResponse, MachinesResponse, OverviewResponse,
    PlanReport, ProgressResponse, SessionDetailResponse, SessionsResponse, TraceSessionResponse,
};

pub struct HubQueryClient<T: QueryTransport = CurlQueryTransport> {
    base_url: String,
    token: String,
    transport: T,
}

impl<T: QueryTransport> fmt::Debug for HubQueryClient<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubQueryClient")
            .field("base_url", &self.base_url)
            .field("token", &"[REDACTED]")
            .finish_non_exhaustive()
    }
}

impl HubQueryClient<CurlQueryTransport> {
    pub fn new(
        hub_url: impl AsRef<str>,
        token: impl AsRef<str>,
        allow_insecure_http: bool,
    ) -> Result<Self, QueryClientError> {
        Self::with_transport(hub_url, token, allow_insecure_http, CurlQueryTransport)
    }
}

impl<T: QueryTransport> HubQueryClient<T> {
    pub fn with_transport(
        hub_url: impl AsRef<str>,
        token: impl AsRef<str>,
        allow_insecure_http: bool,
        transport: T,
    ) -> Result<Self, QueryClientError> {
        let base_url = normalize_hub_url(hub_url.as_ref())?;
        check_transport(&base_url, allow_insecure_http)?;
        let token = validate_query_token(token.as_ref())?.to_owned();
        Ok(Self {
            base_url,
            token,
            transport,
        })
    }

    pub fn hub_url(&self) -> &str {
        &self.base_url
    }

    pub fn overview(&self, filter: &ActivityFilter) -> Result<OverviewResponse, QueryClientError> {
        let mut pairs = Vec::new();
        filter.append_query_pairs(&mut pairs);
        self.get_json("/api/v1/overview", &pairs)
    }

    pub fn billing(&self, filter: &ActivityFilter) -> Result<BillingReport, QueryClientError> {
        Ok(BillingReport::from(self.overview(filter)?))
    }

    pub fn attribution(
        &self,
        group_by: AttributionDim,
        filter: &ActivityFilter,
    ) -> Result<AttributionResponse, QueryClientError> {
        let mut pairs = vec![("by".to_owned(), group_by.as_str().to_owned())];
        filter.append_query_pairs(&mut pairs);
        self.get_json("/api/v1/attribution", &pairs)
    }

    pub fn sessions(&self, filter: &SessionsFilter) -> Result<SessionsResponse, QueryClientError> {
        let mut pairs = Vec::new();
        filter.append_query_pairs(&mut pairs);
        self.get_json("/api/v1/sessions", &pairs)
    }

    pub fn session_detail(
        &self,
        machine_id: &str,
        session_id: &str,
        tool: Option<&str>,
    ) -> Result<SessionDetailResponse, QueryClientError> {
        let path = session_path("/api/v1/sessions", machine_id, session_id)?;
        let pairs = tool_pairs(tool)?;
        self.get_json(&path, &pairs)
    }

    pub fn machines(&self, filter: &ActivityFilter) -> Result<MachinesResponse, QueryClientError> {
        let mut pairs = Vec::new();
        filter.append_query_pairs(&mut pairs);
        self.get_json("/api/v1/machines", &pairs)
    }

    pub fn subscriptions(&self) -> Result<PlanReport, QueryClientError> {
        self.get_json("/api/v1/plan-usage", &[])
    }

    pub fn progress(&self) -> Result<ProgressResponse, QueryClientError> {
        self.get_json("/api/v1/progress", &[])
    }

    pub fn integrations(&self) -> Result<IntegrationsResponse, QueryClientError> {
        self.get_json("/api/v1/integrations", &[])
    }

    pub fn search_traces(
        &self,
        filter: &SessionsFilter,
    ) -> Result<SessionsResponse, QueryClientError> {
        let query = filter
            .query
            .as_deref()
            .map(str::trim)
            .filter(|q| !q.is_empty())
            .ok_or_else(|| {
                QueryClientError::InvalidInput(
                    "trace search requires a non-empty --search query".to_owned(),
                )
            })?;
        let mut scoped = filter.clone();
        scoped.query = Some(query.to_owned());
        let mut pairs = Vec::new();
        scoped.append_query_pairs(&mut pairs);
        self.get_json("/api/v1/traces/search", &pairs)
    }

    pub fn trace_session(
        &self,
        machine_id: &str,
        session_id: &str,
        tool: Option<&str>,
    ) -> Result<TraceSessionResponse, QueryClientError> {
        let path = session_path("/api/v1/traces/sessions", machine_id, session_id)?;
        let pairs = tool_pairs(tool)?;
        self.get_json(&path, &pairs)
    }

    fn get_json<R: DeserializeOwned>(
        &self,
        path: &str,
        pairs: &[(String, String)],
    ) -> Result<R, QueryClientError> {
        let url = format!("{}{path}{}", self.base_url, encode_query(pairs));
        let response = self.transport.get(&url, &self.token)?;
        decode_response(response)
    }
}

fn session_path(
    prefix: &str,
    machine_id: &str,
    session_id: &str,
) -> Result<String, QueryClientError> {
    let machine_id = machine_id.trim();
    let session_id = session_id.trim();
    if machine_id.is_empty() || session_id.is_empty() {
        return Err(QueryClientError::InvalidInput(
            "machine_id and session_id must not be empty".to_owned(),
        ));
    }
    Ok(format!(
        "{prefix}/{}/{}",
        percent_encode(machine_id),
        percent_encode(session_id)
    ))
}

fn tool_pairs(tool: Option<&str>) -> Result<Vec<(String, String)>, QueryClientError> {
    match tool {
        None => Ok(Vec::new()),
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(QueryClientError::InvalidInput(
                    "tool filter must not be empty".to_owned(),
                ));
            }
            Ok(vec![("tool".to_owned(), trimmed.to_owned())])
        }
    }
}

fn extract_error_message(body: &str, fallback: &str) -> String {
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v.get("error").and_then(Value::as_str).map(str::to_owned))
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| {
            let trimmed = body.trim();
            if trimmed.is_empty() {
                fallback.to_owned()
            } else {
                trimmed.to_owned()
            }
        })
}

fn decode_response<R: DeserializeOwned>(response: HttpResponse) -> Result<R, QueryClientError> {
    match response.status {
        200 => serde_json::from_str(&response.body)
            .map_err(|e| QueryClientError::Decode(format!("{e}"))),
        400 => Err(QueryClientError::InvalidInput(extract_error_message(
            &response.body,
            "bad request",
        ))),
        401 => Err(QueryClientError::Unauthorized(extract_error_message(
            &response.body,
            "invalid, missing, or revoked query token",
        ))),
        403 => Err(QueryClientError::Forbidden(extract_error_message(
            &response.body,
            "insufficient access for this query",
        ))),
        404 => Err(QueryClientError::NotFound(extract_error_message(
            &response.body,
            "resource not found",
        ))),
        status => Err(QueryClientError::ServerError {
            status,
            message: extract_error_message(&response.body, "unexpected Hub response"),
        }),
    }
}
