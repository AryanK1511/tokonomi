//! Shared synchronous, read-only typed client for querying a Tokonomi Hub.
//! Behavior: spec/hub.md

mod credentials;
mod error;
mod filters;
mod hub;
mod transport;
mod types;

pub use credentials::{
    QueryCredentials, check_transport, clear_query_credentials, default_query_credentials_path,
    load_query_credentials, normalize_hub_url, same_hub_origin, save_query_credentials,
    validate_query_token,
};
pub use error::QueryClientError;
pub use filters::{ActivityFilter, AttributionDim, SessionsFilter};
pub use hub::HubQueryClient;
pub use transport::{CurlQueryTransport, HttpResponse, QueryTransport};
pub use types::{
    AttributionResponse, AttributionRow, BillingReport, BurnPoint, Integration,
    IntegrationsResponse, MachineIntegration, MachineProgress, MachineSummary, MachinesResponse,
    OverviewResponse, PlanCycle, PlanReport, ProgressResponse, SessionContribution,
    SessionDetailResponse, SessionStep, SessionSummary, SessionTreeNode, SessionsResponse,
    ToolStages, ToolUsageSummary, TraceSessionResponse, TraceTurn, TranscriptMatch,
};
