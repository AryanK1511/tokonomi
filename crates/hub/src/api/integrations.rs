use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{bad_request, format_ts_us, not_found};
use crate::config::reload_config;
use crate::{HubState, HubStreamEvent, error_response, store_err};
use axum::{
    Json,
    body::Bytes,
    extract::{Path as UrlPath, State},
    http::{HeaderMap, StatusCode, header::IF_MATCH},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokonomi_core::fs::write_atomic;
use tokonomi_core::inventory::{Capability, IntegrationError, IntegrationStatus, InventoryItem};
use tokonomi_core::model::{Tool, sha256_hex};
use tokonomi_integrations::custom::CustomManifest;
use tokonomi_integrations::registry::{account_inventory, builtin, provider, providers::PROVIDERS};
use ts_rs::TS;

#[derive(Serialize, TS)]
#[ts(export)]
struct MachineIntegration {
    machine_id: String,
    name: Option<String>,
    color: Option<String>,
    icon: Option<String>,
    status: IntegrationStatus,
    allowed: bool,
    last_success_us: Option<i64>,
    error: Option<IntegrationError>,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct Integration {
    id: Tool,
    name: String,
    color: String,
    icon: Option<String>,
    capabilities: Vec<Capability>,
    machines: Vec<MachineIntegration>,
    built_in: bool,
    editable: bool,
    subscription_provider: Option<String>,
    access: Option<String>,
    scope_label: Option<String>,
}

impl Integration {
    fn new(item: InventoryItem, editable: bool) -> Self {
        let account = provider(item.id.as_str());
        Self {
            id: item.id,
            name: item.name,
            color: item.color,
            icon: item.icon,
            capabilities: item.capabilities,
            machines: Vec::new(),
            built_in: builtin(item.id).is_some() || account.is_some(),
            editable,
            subscription_provider: builtin(item.id)
                .and_then(|m| m.subscription.as_ref())
                .map(|s| s.provider.to_owned()),
            access: account.map(|p| p.access.into()),
            scope_label: account
                .filter(|p| !p.scope.is_empty())
                .map(|p| p.scope.into()),
        }
    }
}

#[derive(Serialize, TS)]
#[ts(export)]
struct IntegrationsResponse {
    integrations: Vec<Integration>,
    plans: Vec<tokonomi_core::config::PlanEntry>,
    rejected: Vec<String>,
    local_machine_id: String,
    revision: Option<String>,
}

pub(crate) async fn integrations_route(State(state): State<HubState>) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let (registry, config, revision) = {
        let Ok(active) = state.config.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        (
            active.registry(),
            active.active.clone(),
            active.revision.clone(),
        )
    };
    let mut catalog = BTreeMap::new();
    for tool in registry.tools() {
        if let Some(item) = registry.inventory(tool, true) {
            catalog.insert(tool, Integration::new(item, true));
        }
    }
    for p in PROVIDERS {
        catalog.insert(p.id, Integration::new(p.inventory(true), false));
    }
    let mut stored = match state.local_store().inventory(None) {
        Ok(v) => v,
        Err(e) => return error_response(&store_err(e)),
    };
    match account_inventory(&state.local_store(), &config.billing) {
        Ok(items) => stored.extend(
            items
                .into_iter()
                .map(|v| (state.local_machine_id.clone(), v)),
        ),
        Err(e) => return error_response(&store_err(e)),
    }
    let hub = config.hub_config();
    for (machine, item) in stored {
        let account = item.capabilities.contains(&Capability::Account)
            && !item.capabilities.contains(&Capability::Usage);
        let local = machine == state.local_machine_id;
        let enabled = config.sources.enabled(item.id);
        let allowed = if account {
            item.status != IntegrationStatus::Disabled
        } else if local {
            enabled
        } else {
            hub.collection_policy(&machine).allows_tool(item.id)
        };
        let status = if account {
            item.status
        } else if local && !enabled {
            IntegrationStatus::Disabled
        } else if local && item.status == IntegrationStatus::Disabled {
            IntegrationStatus::Missing
        } else {
            item.status
        };
        let distinct = !local
            && catalog.get(&item.id).is_some_and(|i| {
                !i.built_in && (i.name != item.name || i.color != item.color || i.icon != item.icon)
            });
        let entry = MachineIntegration {
            machine_id: machine,
            status,
            allowed,
            last_success_us: item.last_success_us,
            error: item.error,
            name: distinct.then(|| item.name.clone()),
            color: distinct.then(|| item.color.clone()),
            icon: if distinct { item.icon.clone() } else { None },
        };
        catalog
            .entry(item.id)
            .or_insert_with(|| Integration::new(item, false))
            .machines
            .push(entry);
    }
    for item in catalog
        .values_mut()
        .filter(|i| i.editable || i.access.is_some())
    {
        if !item
            .machines
            .iter()
            .any(|m| m.machine_id == state.local_machine_id)
        {
            let enabled = item.editable && config.sources.enabled(item.id);
            item.machines.push(MachineIntegration {
                name: None,
                color: None,
                icon: None,
                machine_id: state.local_machine_id.clone(),
                allowed: enabled,
                status: if enabled || item.access.is_some() {
                    IntegrationStatus::Missing
                } else {
                    IntegrationStatus::Disabled
                },
                last_success_us: None,
                error: None,
            });
        }
    }
    let history = match state.local_store().historical_tools() {
        Ok(tools) => tools,
        Err(e) => return error_response(&store_err(e)),
    };
    for id in history {
        catalog.entry(id).or_insert_with(|| Integration {
            id,
            name: id.as_str().to_owned(),
            color: "#64748B".into(),
            icon: None,
            capabilities: vec![Capability::Usage],
            machines: vec![],
            built_in: false,
            editable: false,
            subscription_provider: None,
            access: None,
            scope_label: None,
        });
    }
    let mut integrations: Vec<_> = registry
        .tools()
        .iter()
        .filter_map(|id| catalog.remove(id))
        .collect();
    integrations.extend(catalog.into_values());
    let rejected = registry.rejected();
    Json(IntegrationsResponse {
        integrations,
        plans: tokonomi_core::config::bundled_plan_catalog(),
        rejected,
        revision,
        local_machine_id: state.local_machine_id.clone(),
    })
    .into_response()
}

#[derive(Serialize, TS)]
#[ts(export)]
struct IntegrationSettings {
    id: Tool,
    enabled: bool,
    dirs: Option<Vec<PathBuf>>,
    manifest: Option<CustomManifest>,
    revision: Option<String>,
    manifest_revision: Option<String>,
}

pub(crate) async fn integration_route(
    State(state): State<HubState>,
    UrlPath(id): UrlPath<Tool>,
) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let Ok(config) = state.config.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let registry = config.registry();
    if !registry.contains(id) {
        return not_found("unknown local integration");
    }
    let manifest = registry.manifest(id).cloned();
    let manifest_revision = manifest
        .as_ref()
        .and_then(|m| serde_json::to_vec(m).ok())
        .map(|v| sha256_hex(&v));
    Json(IntegrationSettings {
        id,
        enabled: config.active.sources.enabled(id),
        dirs: config.active.sources.folders(id).map(<[_]>::to_vec),
        manifest,
        revision: config.revision.clone(),
        manifest_revision,
    })
    .into_response()
}

#[derive(Serialize, TS)]
#[ts(export)]
struct SavedIntegration {
    revision: String,
}

#[derive(Deserialize, TS)]
#[ts(export)]
#[serde(deny_unknown_fields)]
struct UpdateIntegration {
    enabled: bool,
    dirs: Option<Vec<PathBuf>>,
    manifest: Option<CustomManifest>,
    manifest_revision: Option<String>,
    #[ts(optional)]
    create_only: Option<bool>,
}

fn save_pair(
    config: &Path,
    bytes: &[u8],
    definition: Option<(&Path, &[u8])>,
) -> std::io::Result<()> {
    let Some((manifest, data)) = definition else {
        return write_atomic(config, bytes);
    };
    let dir = manifest
        .parent()
        .ok_or_else(|| std::io::Error::other("invalid path"))?;
    let previous = match std::fs::read(manifest) {
        Ok(previous) => Some(previous),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    std::fs::create_dir_all(dir)?;
    write_atomic(manifest, data)?;
    if let Err(err) = write_atomic(config, bytes) {
        if let Some(old) = previous {
            write_atomic(manifest, &old)?;
        } else {
            std::fs::remove_file(manifest)?;
        }
        return Err(err);
    }
    Ok(())
}

pub(crate) async fn update_integration_route(
    State(state): State<HubState>,
    UrlPath(id): UrlPath<Tool>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let Some(revision) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok()) else {
        return StatusCode::PRECONDITION_REQUIRED.into_response();
    };
    let Ok(mut config) = state.config.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let Some(path) = config.path.clone() else {
        return StatusCode::CONFLICT.into_response();
    };
    let revision = revision.trim().trim_start_matches("W/").trim_matches('"');
    if config.error.is_some() || config.disk_digest.as_deref() != Some(revision) {
        return StatusCode::CONFLICT.into_response();
    }
    let req: UpdateIntegration = match serde_json::from_slice(&body) {
        Ok(v) => v,
        Err(e) => return bad_request(e.to_string()),
    };
    let mut registry = config.registry();
    if let Some(expected) = req.manifest_revision {
        let actual = registry
            .manifest(id)
            .and_then(|m| serde_json::to_vec(m).ok())
            .map(|v| sha256_hex(&v));
        if actual.as_deref() != Some(expected.as_str()) {
            return StatusCode::CONFLICT.into_response();
        }
    }
    let root = path.parent().unwrap_or(Path::new(".")).join("integrations");
    let dir = root.join(id.as_str());
    let manifest_path = dir.join("manifest.json");
    let definition = if let Some(manifest) = req.manifest {
        if manifest.id != id
            || root.is_symlink()
            || dir.is_symlink()
            || manifest_path.is_symlink()
            || manifest_path
                .symlink_metadata()
                .is_ok_and(|m| !m.is_file() || m.len() > 128 * 1024)
        {
            return bad_request("invalid manifest location or ID");
        }
        // A portable folder can appear without changing config.json's revision.
        if req.create_only == Some(true) && manifest_path.exists() {
            return StatusCode::CONFLICT.into_response();
        }
        let Ok(data) = serde_json::to_vec_pretty(&manifest) else {
            return bad_request("invalid manifest");
        };
        if data.len() > 128 * 1024 {
            return bad_request("definition too large");
        }
        if let Err(e) = registry.replace_custom(manifest) {
            return bad_request(e);
        }
        Some(data)
    } else {
        None
    };
    let Some(key) = registry.folder_key(id) else {
        return bad_request("unknown local tool");
    };
    let mut candidate = config.active_value.clone();
    let source = &mut candidate["sources"][id.as_str()];
    source["enabled"] = json!(req.enabled);
    if let Some(dirs) = req.dirs {
        if dirs.iter().any(|p| {
            !p.is_absolute()
                || p.parent().is_none()
                || p.components().any(|c| c == std::path::Component::ParentDir)
        }) {
            return bad_request("select an absolute source directory");
        }
        source[key] = json!(dirs);
    } else if serde_json::from_slice::<Value>(&body).is_ok_and(|v| v.get("dirs").is_some())
        && let Some(fields) = source.as_object_mut()
    {
        fields.remove(key);
    }
    let Ok(mut text) = serde_json::to_string_pretty(&candidate) else {
        return bad_request("invalid settings");
    };
    text.push('\n');
    let (active, value) = match config.parse_with(&text, &registry) {
        Ok(v) => v,
        Err(e) => return bad_request(e.message),
    };
    if !std::fs::read(&path).is_ok_and(|v| sha256_hex(&v) == revision) {
        return StatusCode::CONFLICT.into_response();
    }
    if let Err(e) = save_pair(
        &path,
        text.as_bytes(),
        definition
            .as_deref()
            .map(|bytes| (manifest_path.as_path(), bytes)),
    ) {
        return error_response(&store_err(e));
    }
    let digest = sha256_hex(text.as_bytes());
    config.activate(active, value, digest.clone());
    drop(config);
    state.events.send(HubStreamEvent::config_changed(
        format_ts_us(state.clock.now_us()),
        digest.clone(),
    ));
    Json(SavedIntegration { revision: digest }).into_response()
}
