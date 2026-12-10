use std::collections::BTreeMap;

use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use thiserror::Error;

use crate::model::Tool;

const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:7742";
const HTTPS_BIND_ADDR: &str = "127.0.0.1:7742";
const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];
const NANOS_PER_USD: u64 = 1_000_000_000;
const ALL_TOOLS: [Tool; 3] = [Tool::ClaudeCode, Tool::Codex, Tool::Antigravity];

const DEFAULT_HUB_CONFIG_JSON: &str = r#"{
  "server": { "url": "http://127.0.0.1:7742" },
  "subscriptions": [],
  "logging": {
    "traces": true,
    "tools": ["claude_code", "codex", "antigravity"],
    "exclude_projects": [],
    "exclude_trace_projects": [],
    "redaction": { "enabled": true, "extra_patterns": [] }
  },
  "machines": {}
}
"#;

#[derive(Clone, Debug, Eq, PartialEq, Error)]
#[error("{message}")]
pub struct ConfigError {
    pub message: String,
    pub line: Option<usize>,
    pub column: Option<usize>,
}

impl ConfigError {
    fn invalid(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            line: None,
            column: None,
        }
    }
}

impl From<serde_json::Error> for ConfigError {
    fn from(err: serde_json::Error) -> Self {
        Self {
            message: err.to_string(),
            line: Some(err.line()),
            column: Some(err.column()),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
pub struct PlanEntry {
    pub provider: String,
    pub plan: String,
    pub monthly_nanodollars: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize)]
#[serde(try_from = "RawSubscription")]
pub struct Subscription {
    pub provider: String,
    pub plan: String,
    pub custom_monthly_nanodollars: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSubscription {
    provider: String,
    plan: String,
    #[serde(default)]
    custom_monthly_usd: Option<Box<RawValue>>,
}

impl TryFrom<RawSubscription> for Subscription {
    type Error = String;

    fn try_from(raw: RawSubscription) -> Result<Self, String> {
        let custom_monthly_nanodollars = raw
            .custom_monthly_usd
            .map(|v| parse_usd_nanodollars(v.get()).map_err(|e| e.message))
            .transpose()?;
        if custom_monthly_nanodollars.is_none() && catalog_price(&raw.provider, &raw.plan).is_none()
        {
            return Err(format!(
                "unknown plan `{}/{}`; set custom_monthly_usd for plans outside the Plan Catalog",
                raw.provider, raw.plan
            ));
        }
        Ok(Self {
            provider: raw.provider,
            plan: raw.plan,
            custom_monthly_nanodollars,
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct PlanPrices {
    pub by_tool: BTreeMap<Tool, u64>,
    pub overall_nanodollars: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RedactionPolicy {
    pub enabled: bool,
    pub extra_patterns: Vec<String>,
}

impl Default for RedactionPolicy {
    fn default() -> Self {
        Self {
            enabled: true,
            extra_patterns: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CollectionPolicy {
    pub traces: bool,
    pub tools: Vec<Tool>,
    pub exclude_projects: Vec<String>,
    pub exclude_trace_projects: Vec<String>,
    pub redaction: RedactionPolicy,
}

impl Default for CollectionPolicy {
    fn default() -> Self {
        Self {
            traces: true,
            tools: ALL_TOOLS.to_vec(),
            exclude_projects: Vec::new(),
            exclude_trace_projects: Vec::new(),
            redaction: RedactionPolicy::default(),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RedactionOverride {
    pub enabled: Option<bool>,
    pub extra_patterns: Option<Vec<String>>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LoggingOverride {
    pub traces: Option<bool>,
    pub tools: Option<Vec<Tool>>,
    pub exclude_projects: Option<Vec<String>>,
    pub exclude_trace_projects: Option<Vec<String>>,
    pub redaction: RedactionOverride,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct MachineEntry {
    pub hostname: String,
    pub logging: LoggingOverride,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubConfig {
    pub server_url: String,
    pub subscriptions: Vec<Subscription>,
    pub logging: CollectionPolicy,
    pub machines: BTreeMap<String, MachineEntry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawServer {
    url: String,
}

impl Default for RawServer {
    fn default() -> Self {
        Self {
            url: DEFAULT_SERVER_URL.to_owned(),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawHubConfig {
    #[serde(default)]
    server: RawServer,
    #[serde(default)]
    subscriptions: Vec<Subscription>,
    #[serde(default)]
    logging: CollectionPolicy,
    #[serde(default)]
    machines: BTreeMap<String, MachineEntry>,
}

struct ServerUrl<'a> {
    https: bool,
    host: &'a str,
    port: Option<u16>,
}

fn parse_server_url(url: &str) -> Result<ServerUrl<'_>, String> {
    let invalid = || format!("invalid server.url `{url}`");
    let (https, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("{}: scheme must be http or https", invalid()));
    };
    if rest.contains(['?', '#', '@']) {
        return Err(format!(
            "{}: userinfo, query, and fragment are not allowed",
            invalid()
        ));
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !path.is_empty() {
        return Err(format!("{}: path must be empty or `/`", invalid()));
    }
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']').ok_or_else(invalid)?;
        let (host, after) = authority.split_at(end + 1);
        match after {
            "" => (host, None),
            _ => (host, Some(after.strip_prefix(':').ok_or_else(invalid)?)),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return Err(invalid());
    }
    let port = port
        .map(|p| p.parse::<u16>().map_err(|_| invalid()))
        .transpose()?;
    if !https && !LOOPBACK_HOSTS.contains(&host) {
        return Err(format!(
            "{}: http is only allowed for 127.0.0.1, localhost, or [::1]; use https for remote Machines",
            invalid()
        ));
    }
    Ok(ServerUrl { https, host, port })
}

fn check_patterns(patterns: &[String]) -> Result<(), ConfigError> {
    for pattern in patterns {
        Regex::new(pattern).map_err(|e| {
            ConfigError::invalid(format!("invalid redaction pattern `{pattern}`: {e}"))
        })?;
    }
    Ok(())
}

fn catalog_price(provider: &str, plan: &str) -> Option<u64> {
    bundled_plan_catalog()
        .into_iter()
        .find(|p| p.provider == provider && p.plan == plan)
        .map(|p| p.monthly_nanodollars)
}

pub fn bundled_plan_catalog() -> Vec<PlanEntry> {
    serde_json::from_str(include_str!("bundled_plans.json")).unwrap_or_default()
}

pub fn provider_for_tool(tool: Tool) -> &'static str {
    match tool {
        Tool::ClaudeCode => "anthropic",
        Tool::Codex => "openai",
        Tool::Antigravity => "google",
    }
}

pub fn parse_usd_nanodollars(json_literal: &str) -> Result<u64, ConfigError> {
    let invalid = || {
        ConfigError::invalid(format!(
            "invalid custom_monthly_usd `{json_literal}`: expected a non-negative number with at most 9 decimal places and no exponent"
        ))
    };
    let (whole, frac) = json_literal.split_once('.').unwrap_or((json_literal, ""));
    if frac.len() > 9 {
        return Err(invalid());
    }
    let whole: u64 = whole.parse().map_err(|_| invalid())?;
    let frac: u64 = format!("{frac:0<9}").parse().map_err(|_| invalid())?;
    whole
        .checked_mul(NANOS_PER_USD)
        .and_then(|n| n.checked_add(frac))
        .ok_or_else(invalid)
}

pub fn resolve_plan_prices(subscriptions: &[Subscription]) -> PlanPrices {
    let mut prices = PlanPrices::default();
    for sub in subscriptions {
        let price = sub
            .custom_monthly_nanodollars
            .or_else(|| catalog_price(&sub.provider, &sub.plan))
            .unwrap_or(0);
        prices.overall_nanodollars = prices.overall_nanodollars.saturating_add(price);
        if let Some(tool) = ALL_TOOLS
            .into_iter()
            .find(|t| provider_for_tool(*t) == sub.provider)
        {
            let slot = prices.by_tool.entry(tool).or_insert(0);
            *slot = slot.saturating_add(price);
        }
    }
    prices
}

pub fn default_hub_config_json() -> String {
    DEFAULT_HUB_CONFIG_JSON.to_owned()
}

pub fn parse_hub_config(text: &str) -> Result<HubConfig, ConfigError> {
    let raw: RawHubConfig = serde_json::from_str(text)?;
    parse_server_url(&raw.server.url).map_err(ConfigError::invalid)?;
    check_patterns(&raw.logging.redaction.extra_patterns)?;
    for entry in raw.machines.values() {
        if let Some(patterns) = &entry.logging.redaction.extra_patterns {
            check_patterns(patterns)?;
        }
    }
    Ok(HubConfig {
        server_url: raw.server.url,
        subscriptions: raw.subscriptions,
        logging: raw.logging,
        machines: raw.machines,
    })
}

impl HubConfig {
    pub fn collection_policy(&self, machine_id: &str) -> CollectionPolicy {
        let mut policy = self.logging.clone();
        let Some(entry) = self.machines.get(machine_id) else {
            return policy;
        };
        let o = &entry.logging;
        if let Some(v) = o.traces {
            policy.traces = v;
        }
        if let Some(v) = &o.tools {
            policy.tools.clone_from(v);
        }
        if let Some(v) = &o.exclude_projects {
            policy.exclude_projects.clone_from(v);
        }
        if let Some(v) = &o.exclude_trace_projects {
            policy.exclude_trace_projects.clone_from(v);
        }
        if let Some(v) = o.redaction.enabled {
            policy.redaction.enabled = v;
        }
        if let Some(v) = &o.redaction.extra_patterns {
            policy.redaction.extra_patterns.clone_from(v);
        }
        policy
    }

    pub fn bind_addr(&self) -> String {
        match parse_server_url(&self.server_url) {
            Ok(ServerUrl {
                https: false,
                host,
                port,
            }) => format!("{host}:{}", port.unwrap_or(80)),
            _ => HTTPS_BIND_ADDR.to_owned(),
        }
    }
}

fn starts_with_ignore_ascii_case(haystack: &str, prefix: &str) -> bool {
    haystack
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

fn project_matches_pattern(project: &str, raw_pattern: &str) -> bool {
    let pat = raw_pattern.trim();
    if pat.is_empty() {
        return false;
    }
    if project.eq_ignore_ascii_case(pat) {
        return true;
    }
    if let Some(prefix) = pat.strip_suffix('*').filter(|_| pat.ends_with("/*")) {
        return starts_with_ignore_ascii_case(project, prefix);
    }
    starts_with_ignore_ascii_case(project, pat) && project.as_bytes().get(pat.len()) == Some(&b'/')
}

fn matches_any_pattern(project: Option<&str>, patterns: &[String]) -> bool {
    let Some(project) = project.filter(|p| !p.is_empty()) else {
        return false;
    };
    patterns
        .iter()
        .any(|pat| project_matches_pattern(project, pat))
}

impl CollectionPolicy {
    pub fn allows_tool(&self, tool: Tool) -> bool {
        self.tools.contains(&tool)
    }

    pub fn allows_project(&self, project: Option<&str>) -> bool {
        !matches_any_pattern(project, &self.exclude_projects)
    }

    pub fn allows_trace_project(&self, project: Option<&str>) -> bool {
        self.allows_project(project) && !matches_any_pattern(project, &self.exclude_trace_projects)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bracketed_loopback_without_port_binds_port_80() {
        let config = HubConfig {
            server_url: "http://[::1]".to_owned(),
            subscriptions: vec![],
            logging: CollectionPolicy::default(),
            machines: BTreeMap::new(),
        };
        assert!(parse_server_url("http://[::1]").is_ok());
        assert!(parse_server_url("http://[::1]x").is_err());
        assert_eq!(config.bind_addr(), "[::1]:80");
    }

    #[test]
    fn bare_asterisk_without_slash_is_not_treated_as_wildcard() {
        let policy = CollectionPolicy {
            exclude_projects: vec!["github.com/org*".to_owned()],
            ..CollectionPolicy::default()
        };
        assert!(policy.allows_project(Some("github.com/org/repo")));
        assert!(policy.allows_project(Some("github.com/org2")));
        assert!(!policy.allows_project(Some("github.com/org*")));
    }
}
