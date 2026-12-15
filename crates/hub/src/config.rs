use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::header::{ETAG, IF_MATCH};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde_json::{Value, json};
use tokonomi_core::fs::{create_no_clobber, write_atomic};
use tokonomi_core::model::sha256_hex;
use tokonomi_integrations::config::{
    CollectionPolicy, ConfigError, HubConfig, TokonomiConfig, default_tokonomi_config_json,
    parse_tokonomi_config,
};

use crate::api::format_ts_us;
use crate::sse::{EventBroadcaster, HubStreamEvent};
use crate::{Clock, HubState, error_response, store_err};

const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(500);

const AGENT_OWNED_CONFIG_KEYS: [&str; 5] = ["db_path", "sources", "watcher", "capture", "sync"];

fn strip_retired_keys(fields: &mut serde_json::Map<String, Value>) -> bool {
    let subscriptions = fields.remove("subscriptions");
    let mappings = fields.remove("usage_mappings");
    subscriptions.is_some() || mappings.is_some()
}

fn config_value(text: &str) -> Result<Value, ConfigError> {
    let mut value: Value = serde_json::from_str(text)?;
    if let Some(fields) = value.as_object_mut() {
        strip_retired_keys(fields);
    }
    Ok(value)
}

pub(super) fn parse_config(text: &str) -> Result<(TokonomiConfig, Value), ConfigError> {
    let config = parse_tokonomi_config(text)?;
    let value = config_value(text)?;
    Ok((config, value))
}

fn machines_mut(root: &mut serde_json::Map<String, Value>) -> Option<&mut Value> {
    let hub = root
        .entry("hub")
        .or_insert_with(|| json!({}))
        .as_object_mut()?;
    Some(hub.entry("machines").or_insert_with(|| json!({})))
}

#[derive(Debug)]
pub(super) struct ConfigState {
    pub(super) path: Option<PathBuf>,
    pub(crate) db_path: PathBuf,
    pub(crate) active: TokonomiConfig,
    pub(super) active_value: Value,
    pub(super) revision: Option<String>,
    pub(super) disk_digest: Option<String>,
    pub(super) error: Option<String>,
}

fn exclusion_warning(pattern: &str) -> Option<&'static str> {
    let pattern = pattern.trim();
    if pattern == "/" {
        Some("use /* to exclude all absolute paths")
    } else if pattern.ends_with('/') {
        Some("remove the trailing slash to exclude the directory and its descendants")
    } else if pattern.ends_with("/*") && pattern != "/*" {
        Some("the wildcard excludes descendants only; remove /* to exclude the directory too")
    } else {
        None
    }
}

fn warn_exclusions(machine: Option<&str>, patterns: &[String]) {
    for (index, pattern) in patterns.iter().enumerate() {
        if let Some(warning) = exclusion_warning(pattern) {
            let scope =
                machine.map_or_else(|| "hub".to_owned(), |id| format!("hub.machines[{id:?}]"));
            eprintln!("warning: {scope}.logging.exclude_projects[{index}]: {warning}");
        }
    }
}

impl ConfigState {
    pub(crate) fn registry(&self) -> tokonomi_integrations::registry::Registry {
        self.path
            .as_deref()
            .and_then(Path::parent)
            .map(tokonomi_integrations::registry::Registry::discover)
            .unwrap_or_default()
    }

    pub(crate) fn parse_with(
        &self,
        text: &str,
        registry: &tokonomi_integrations::registry::Registry,
    ) -> Result<(TokonomiConfig, Value), ConfigError> {
        let known = tokonomi_store::peek_known_tools(&self.db_path)
            .map_err(|_| ConfigError::invalid("inventory unavailable"))?;
        let config = registry.parse_with_history(text, &known)?;
        Ok((config, config_value(text)?))
    }

    pub(crate) fn activate(&mut self, active: TokonomiConfig, value: Value, digest: String) {
        warn_exclusions(None, &active.hub.logging.exclude_projects);
        for (id, machine) in &active.hub.machines {
            if let Some(patterns) = &machine.logging.exclude_projects {
                warn_exclusions(Some(id), patterns);
            }
        }
        self.active = active;
        self.active_value = value;
        self.revision = Some(digest.clone());
        self.disk_digest = Some(digest);
        self.error = None;
    }
}

pub(super) fn reload_config(
    config: &Mutex<ConfigState>,
    events: &EventBroadcaster,
    clock: &dyn Clock,
) {
    let activated_digest = {
        let Ok(mut state) = config.lock() else {
            return;
        };
        let Some(path) = state.path.clone() else {
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let digest = sha256_hex(&bytes);
        if state.disk_digest.as_deref() == Some(digest.as_str()) {
            return;
        }
        let parsed = std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())
            .and_then(|text| {
                state
                    .parse_with(text, &state.registry())
                    .map_err(|e| e.message)
            });
        match parsed {
            Ok((active, value)) => {
                let changed = state.revision.as_deref() != Some(digest.as_str());
                state.activate(active, value, digest.clone());
                changed.then_some(digest)
            }
            Err(err) => {
                state.disk_digest = Some(digest);
                state.error = Some(err);
                None
            }
        }
    };
    if let Some(rev) = activated_digest {
        events.send(HubStreamEvent::config_changed(
            format_ts_us(clock.now_us()),
            rev,
        ));
    }
}

impl HubState {
    pub fn with_config(self, config_path: &Path) -> Result<Self, ConfigError> {
        let io_err = |e: std::io::Error| ConfigError {
            message: format!("{}: {e}", config_path.display()),
            line: None,
            column: None,
        };
        if !config_path.exists() {
            if let Some(parent) = config_path.parent() {
                std::fs::create_dir_all(parent).map_err(io_err)?;
            }
            create_no_clobber(config_path, default_tokonomi_config_json().as_bytes())
                .map_err(io_err)?;
        }
        let bytes = std::fs::read(config_path).map_err(io_err)?;
        let text = std::str::from_utf8(&bytes).map_err(|e| ConfigError {
            message: e.to_string(),
            line: None,
            column: None,
        })?;
        if let Ok(mut state) = self.config.lock() {
            state.path = Some(config_path.to_path_buf());
            let (active, value) = state.parse_with(text, &state.registry())?;
            state.activate(active, value, sha256_hex(&bytes));
        }
        Ok(self)
    }

    pub fn watch_config(&self) {
        let config: Weak<Mutex<ConfigState>> = Arc::downgrade(&self.config);
        let events = self.events.clone();
        let clock = Arc::clone(&self.clock);
        std::thread::spawn(move || {
            while let Some(config) = config.upgrade() {
                reload_config(&config, &events, clock.as_ref());
                drop(config);
                std::thread::sleep(CONFIG_POLL_INTERVAL);
            }
        });
    }

    pub fn active_revision(&self) -> Option<String> {
        self.config.lock().ok().and_then(|s| s.revision.clone())
    }

    pub fn local_collection_enabled(&self) -> bool {
        self.with_document(|config| config.hub.local_collection)
    }

    pub fn bind_addr(&self) -> String {
        self.with_active(HubConfig::bind_addr)
    }

    pub(crate) fn with_active<T>(&self, f: impl FnOnce(&HubConfig) -> T) -> T {
        self.with_document(|config| f(&config.hub_config()))
    }

    pub(crate) fn with_document<T>(&self, f: impl FnOnce(&TokonomiConfig) -> T) -> T {
        reload_config(&self.config, &self.events, self.clock.as_ref());
        match self.config.lock() {
            Ok(state) => f(&state.active),
            Err(poisoned) => f(&poisoned.into_inner().active),
        }
    }

    pub(super) fn collection_policy(&self, machine_id: &str) -> CollectionPolicy {
        self.with_active(|c| c.collection_policy(machine_id))
    }

    pub(super) fn ensure_machine_entry(
        &self,
        machine_id: &str,
        hostname: &str,
    ) -> std::io::Result<()> {
        reload_config(&self.config, &self.events, self.clock.as_ref());
        let mut state = self
            .config
            .lock()
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        let Some(path) = state.path.clone() else {
            return Ok(());
        };
        if state.error.is_some() || state.active.hub.machines.contains_key(machine_id) {
            return Ok(());
        }
        let mut value = state.active_value.clone();
        let Some(root) = value.as_object_mut() else {
            return Ok(());
        };
        if let Some(map) = machines_mut(root).and_then(Value::as_object_mut) {
            map.insert(machine_id.to_owned(), json!({ "hostname": hostname }));
        }
        let mut text = serde_json::to_string_pretty(&value)?;
        text.push('\n');
        let (active, value) = state
            .parse_with(&text, &state.registry())
            .map_err(std::io::Error::other)?;
        write_atomic(&path, text.as_bytes())?;
        state.activate(active, value, sha256_hex(text.as_bytes()));
        Ok(())
    }
}

pub(super) async fn get_config_route(State(state): State<HubState>) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let Ok(config) = state.config.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let mut body = json!({
        "config": config.active_value,
        "revision": config.revision,
        "error": config.error,
    });
    body["config"]["hub"]["local_collection"] = Value::Bool(config.active.hub.local_collection);
    let mut response = (StatusCode::OK, Json(body)).into_response();
    if let Some(etag) = config
        .revision
        .as_ref()
        .and_then(|r| format!("\"{r}\"").parse().ok())
    {
        response.headers_mut().insert(ETAG, etag);
    }
    response
}

fn preserve_agent_owned_fields(text: &str, current: &Value) -> String {
    let (Ok(Value::Object(mut incoming)), Value::Object(current)) =
        (serde_json::from_str::<Value>(text), current)
    else {
        return text.to_owned();
    };
    let mut changed = strip_retired_keys(&mut incoming);
    for key in AGENT_OWNED_CONFIG_KEYS {
        if let (false, Some(existing)) = (incoming.contains_key(key), current.get(key)) {
            incoming.insert(key.to_owned(), existing.clone());
            changed = true;
        }
    }
    if !changed {
        return text.to_owned();
    }
    let mut merged =
        serde_json::to_string_pretty(&Value::Object(incoming)).unwrap_or_else(|_| text.to_owned());
    merged.push('\n');
    merged
}

pub(super) async fn put_config_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let Some(if_match) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok()) else {
        return StatusCode::PRECONDITION_REQUIRED.into_response();
    };
    let if_match = if_match.trim().trim_start_matches("W/").trim_matches('"');
    let digest = {
        let Ok(mut config) = state.config.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let Some(path) = config.path.clone() else {
            return StatusCode::CONFLICT.into_response();
        };
        if config.error.is_some() || config.disk_digest.as_deref() != Some(if_match) {
            return StatusCode::CONFLICT.into_response();
        }
        let original = match std::str::from_utf8(&body) {
            Ok(text) => text,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.to_string() })),
                )
                    .into_response();
            }
        };
        let text = preserve_agent_owned_fields(original, &config.active_value);
        let registry = config.registry();
        // Report errors against the editor text even when a sparse PUT needs merging.
        let parsed = config.parse_with(original, &registry).and_then(|parsed| {
            if text == original {
                Ok(parsed)
            } else {
                config.parse_with(&text, &registry)
            }
        });
        let (active, value) = match parsed {
            Ok(parsed) => parsed,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.message })),
                )
                    .into_response();
            }
        };
        if let Err(err) = write_atomic(&path, text.as_bytes()) {
            return error_response(&store_err(err));
        }
        let digest = sha256_hex(text.as_bytes());
        config.activate(active, value, digest.clone());
        digest
    };
    state.events.send(HubStreamEvent::config_changed(
        format_ts_us(state.clock.now_us()),
        digest.clone(),
    ));
    let mut response = (StatusCode::OK, Json(json!({ "revision": digest }))).into_response();
    if let Ok(etag) = format!("\"{digest}\"").parse() {
        response.headers_mut().insert(ETAG, etag);
    }
    response
}

#[test]
fn exclusion_migration_preserves_project_boundaries() {
    for (pattern, project, excluded, warn) in [
        ("/", "/work", false, true),
        ("/*", "/work", true, false),
        (" /work/private/ ", "/work/private/repo", false, true),
        ("/work/private/*", "/work/private", false, true),
        ("/work/private/*", "/work/private/repo", true, true),
        ("/work/private", "/work/private", true, false),
        ("/work/private", "/work/private/repo", true, false),
        ("/work/private", "/work/private2", false, false),
    ] {
        let policy = CollectionPolicy {
            exclude_projects: vec![pattern.to_owned()],
            ..CollectionPolicy::default()
        };
        assert_eq!(exclusion_warning(pattern).is_some(), warn, "{pattern}");
        assert_eq!(
            !policy.allows_project(Some(project)),
            excluded,
            "{pattern} {project}"
        );
    }
}
