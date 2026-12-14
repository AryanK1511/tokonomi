use std::collections::BTreeMap;

use serde::Deserialize;

use super::policy::{CollectionPolicy, MachineEntry};
use super::subscriptions::Subscription;
use super::validation::{ServerUrl, parse_server_url};

const DEFAULT_SERVER_URL: &str = "http://127.0.0.1:7742";

const HTTPS_BIND_ADDR: &str = "127.0.0.1:7742";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RawServer {
    pub(super) url: String,
}

impl Default for RawServer {
    fn default() -> Self {
        Self {
            url: DEFAULT_SERVER_URL.to_owned(),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubConfig {
    pub server_url: String,
    pub subscriptions: Vec<Subscription>,
    pub logging: CollectionPolicy,
    pub machines: BTreeMap<String, MachineEntry>,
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

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubSection {
    pub server_url: String,
    pub local_collection: bool,
    pub logging: CollectionPolicy,
    pub machines: BTreeMap<String, MachineEntry>,
}

impl Default for HubSection {
    fn default() -> Self {
        Self {
            server_url: DEFAULT_SERVER_URL.to_owned(),
            local_collection: false,
            logging: CollectionPolicy::default(),
            machines: BTreeMap::new(),
        }
    }
}
