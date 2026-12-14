use crate::custom::{CustomManifest, Definition, valid_display};
use crate::icons::{data_url, decode_icon};
use crate::reader::{Reader, jsonl};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokonomi_core::config::{ConfigError, TokonomiConfig, parse_document};
use tokonomi_core::inventory::{Capability, IntegrationStatus, InventoryItem};
use tokonomi_core::model::Tool;
use tokonomi_store::SourceCursor;
use tools::TOOLS;

#[path = "tools"]
pub(crate) mod tools {
    use super::Builtin;

    macro_rules! register {
        ($($tool:ident),+ $(,)?) => {
            $(
                pub(crate) mod $tool;
                const _: () = assert!($tool::manifest::MANIFEST.id.matches_literal(stringify!($tool)));
            )+
            pub(crate) const TOOLS: &[Builtin] = &[$($tool::manifest::MANIFEST),+];
        };
    }

    register!(
        claude_code,
        codex,
        antigravity,
        muse_code,
        grok_build,
        gemini_cli,
        copilot_cli,
        pi,
        openclaw,
        qwen_code,
        kimi_code,
        amp,
        opencode,
        cline,
        roo_code,
        kilo_code,
        goose,
        hermes,
        warp
    );
}

#[path = "providers"]
pub mod providers {
    macro_rules! register {
        ($($id:ident),+ $(,)?) => {
            $(
                mod $id;
                const _: () = {
                    let id = $id::manifest::MANIFEST.id;
                    assert!(id.matches_literal(stringify!($id)));
                    let mut i = 0;
                    while i < super::TOOLS.len() {
                        assert!(!super::TOOLS[i].id.matches_literal(stringify!($id)));
                        i += 1;
                    }
                };
            )+
            pub const PROVIDERS: &[crate::account::Provider] = &[$($id::manifest::MANIFEST),+];
        };
    }

    register!(
        openrouter, deepseek, ollama, windsurf, cursor, openai, anthropic, minimax, zai, mistral,
        together, fireworks, xai, github, droid
    );
}

pub fn provider(id: &str) -> Option<&'static crate::account::Provider> {
    providers::PROVIDERS.iter().find(|p| p.id.as_str() == id)
}

pub use crate::reader::Batch;

pub use tokonomi_core::model::TraceFormat;

#[derive(Debug)]
pub struct PlanSource {
    pub provider: &'static str,
    pub(crate) detect: Option<fn(&Path) -> Option<&'static str>>,
}

#[derive(Debug)]
pub struct Builtin {
    pub id: Tool,
    pub name: &'static str,
    pub color: &'static str,
    pub logo: &'static [u8],
    pub defaults: &'static [&'static str],
    pub setting: &'static str,
    pub subscription: Option<PlanSource>,
    pub aliases: &'static [&'static str],
    pub trace: Option<TraceFormat>,
    pub(crate) accepts: fn(&Path) -> bool,
    pub(crate) read: Reader,
}

impl Builtin {
    pub fn include_in_initial_config(&self) -> bool {
        self.setting != "dirs"
    }
}

pub fn builtin(id: Tool) -> Option<&'static Builtin> {
    TOOLS.iter().find(|m| m.id == id)
}

pub fn trace_format(id: Tool) -> Option<TraceFormat> {
    builtin(id)?.trace
}

pub fn tool_filter(raw: &str) -> Option<Tool> {
    let name = raw.trim().to_ascii_lowercase();
    TOOLS
        .iter()
        .find(|m| m.aliases.contains(&name.as_str()))
        .map(|m| m.id)
        .or_else(|| name.parse().ok())
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Registry {
    custom: BTreeMap<Tool, Definition>,
    rejected: Vec<String>,
    config_dir: Option<PathBuf>,
}

impl Registry {
    pub fn builtin() -> Self {
        Self::default()
    }

    pub fn discover(config_dir: &Path) -> Self {
        let mut registry = Self {
            config_dir: Some(config_dir.to_path_buf()),
            ..Self::builtin()
        };
        let root = config_dir.join("integrations");
        if root.is_symlink() {
            return registry;
        }
        if let Ok(entries) = std::fs::read_dir(root) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                let folder = entry.path();
                if !folder.is_symlink() && !folder.is_dir() {
                    continue;
                }
                if folder.is_symlink()
                    || Definition::load(&folder)
                        .and_then(|def| {
                            if def.manifest.id.as_str() != name {
                                return Err("manifest ID does not match folder".into());
                            }
                            registry.insert(def)
                        })
                        .is_err()
                {
                    registry.rejected.push(name);
                }
            }
        }
        registry
    }

    pub fn rejected(&self) -> Vec<String> {
        self.rejected
            .iter()
            .map(|name| {
                if name.parse::<Tool>().is_ok() && !tokonomi_core::redact::contains_secret(name) {
                    name.clone()
                } else {
                    "invalid ID".into()
                }
            })
            .collect::<std::collections::BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub fn tools(&self) -> Vec<Tool> {
        TOOLS
            .iter()
            .map(|m| m.id)
            .chain(self.custom.keys().copied())
            .collect()
    }

    pub fn contains(&self, id: Tool) -> bool {
        builtin(id).is_some() || self.custom.contains_key(&id)
    }

    pub fn manifest(&self, id: Tool) -> Option<&CustomManifest> {
        self.custom.get(&id).map(|d| &d.manifest)
    }

    pub fn folder_key(&self, id: Tool) -> Option<&'static str> {
        builtin(id)
            .map(|m| m.setting)
            .or_else(|| self.custom.contains_key(&id).then_some("dirs"))
    }

    pub fn register_jsonl(&mut self, body: &str) -> Result<(), String> {
        let manifest = serde_json::from_str(body).map_err(|_| "invalid manifest")?;
        self.insert(Definition::validate(manifest, None)?)
    }

    pub fn replace_custom(&mut self, manifest: CustomManifest) -> Result<(), String> {
        let id = manifest.id;
        let root = self
            .config_dir
            .as_ref()
            .map(|p| p.join("integrations").join(id.as_str()));
        let def = Definition::validate(manifest, root.as_deref())?;
        if !self.custom.contains_key(&id) {
            return self.insert(def);
        }
        self.custom.insert(id, def);
        Ok(())
    }

    fn insert(&mut self, def: Definition) -> Result<(), String> {
        let id = def.manifest.id;
        if self.contains(id)
            || provider(id.as_str()).is_some()
            || TOOLS.iter().any(|m| m.aliases.contains(&id.as_str()))
        {
            return Err("reserved integration ID".into());
        }
        self.custom.insert(id, def);
        Ok(())
    }

    pub fn parse_config(&self, text: &str, fleet: &[Tool]) -> Result<TokonomiConfig, ConfigError> {
        self.parse_with_history(
            text,
            &tokonomi_store::KnownTools {
                fleet: fleet.to_vec(),
                ..Default::default()
            },
        )
    }

    pub fn parse_with_history(
        &self,
        text: &str,
        known: &tokonomi_store::KnownTools,
    ) -> Result<TokonomiConfig, ConfigError> {
        let inactive =
            |id: Tool| known.local.contains(&id) || self.rejected.iter().any(|s| s == id.as_str());
        let mut config = parse_document(text, &Self::builtin().tools())?;
        for (&id, entry) in &config.sources.entries {
            let key = self
                .folder_key(id)
                .or_else(|| inactive(id).then_some("dirs"))
                .ok_or_else(|| ConfigError::invalid(format!("unknown source {}", id.as_str())))?;
            if let Some(wrong) = entry.directories.keys().find(|k| k.as_str() != key) {
                return Err(ConfigError::invalid(format!(
                    "unknown source field {wrong} for {}",
                    id.as_str()
                )));
            }
        }
        for id in config.hub.logging.tools.iter().chain(
            config
                .hub
                .machines
                .values()
                .filter_map(|m| m.logging.tools.as_ref())
                .flatten(),
        ) {
            if !self.contains(*id) && !inactive(*id) && !known.fleet.contains(id) {
                return Err(ConfigError::invalid(format!(
                    "unknown tool: {}",
                    id.as_str()
                )));
            }
        }
        if !self.custom.is_empty() || !self.rejected.is_empty() {
            config.sources.config_dir.clone_from(&self.config_dir);
        }
        config.capture.tools = self
            .tools()
            .into_iter()
            .filter(|t| config.sources.enabled(*t))
            .collect();
        Ok(config)
    }

    pub fn accepts(&self, tool: Tool, path: &Path) -> bool {
        builtin(tool).map_or_else(
            || self.custom.contains_key(&tool) && jsonl(path),
            |m| (m.accepts)(path),
        )
    }

    pub fn read(
        &self,
        tool: Tool,
        file: &Path,
        saved: Option<&SourceCursor>,
    ) -> Result<Option<Batch>, String> {
        if !self.accepts(tool, file) {
            return Err("unsupported format".into());
        }
        let batch = if let Some(m) = builtin(tool) {
            (m.read)(tool, file, saved)
        } else {
            self.manifest(tool)
                .ok_or("unknown source")?
                .read(file, saved)
        };
        let mut batch = batch.map_err(|_| "source unavailable".to_owned())?;
        if builtin(tool).is_some_and(|m| m.trace.is_none())
            && let Some(batch) = &mut batch
        {
            use crate::sources::usage::portable_identifier;
            batch.events.retain_mut(|e| {
                if e.provider
                    .as_deref()
                    .is_some_and(|p| !portable_identifier(p))
                {
                    e.provider = None;
                }
                if e.project
                    .as_deref()
                    .is_some_and(tokonomi_core::redact::contains_secret)
                {
                    e.project = None;
                }
                portable_identifier(&e.session_id)
                    && portable_identifier(&e.model)
                    && e.parent_session_id
                        .as_deref()
                        .is_none_or(portable_identifier)
                    && e.subagent_id.as_deref().is_none_or(portable_identifier)
            });
        }
        Ok(batch)
    }

    pub fn inventory(&self, tool: Tool, include_builtin_logo: bool) -> Option<InventoryItem> {
        let mut capabilities = vec![Capability::Usage];
        let (name, color, icon) = if let Some(m) = builtin(tool) {
            if m.trace.is_some() {
                capabilities.push(Capability::Traces);
            }
            (
                m.name.to_string(),
                m.color.to_string(),
                (include_builtin_logo && !m.logo.is_empty()).then(|| data_url(m.logo)),
            )
        } else {
            let d = self.custom.get(&tool)?;
            (
                d.manifest.name.clone(),
                d.manifest.color.clone(),
                d.icon.clone(),
            )
        };
        Some(InventoryItem {
            id: tool,
            name,
            color,
            icon,
            capabilities,
            status: IntegrationStatus::Missing,
            last_success_us: None,
            error: None,
        })
    }
}

pub fn validate_inventory(items: &mut [InventoryItem]) -> Result<(), String> {
    let mut seen = std::collections::BTreeSet::new();
    for item in items {
        if !seen.insert(item.id)
            || tokonomi_core::redact::contains_secret(item.id.as_str())
            || !valid_display(&item.name, &item.color)
            || item.capabilities.is_empty()
            || item.capabilities.len() > 3
            || item
                .capabilities
                .iter()
                .enumerate()
                .any(|(i, c)| item.capabilities[..i].contains(c))
            || item
                .last_success_us
                .is_some_and(|t| jiff::Timestamp::from_microsecond(t).is_err())
        {
            return Err("invalid integration inventory".into());
        }
        if let Some(icon) = &item.icon {
            item.icon = Some(decode_icon(icon).ok_or("invalid icon")?);
        }
        if let Some(known) = Registry::builtin()
            .inventory(item.id, false)
            .or_else(|| provider(item.id.as_str()).map(|p| p.inventory(false)))
        {
            item.name = known.name;
            item.color = known.color;
            item.capabilities = known.capabilities;
            item.icon = None;
        } else {
            // Unfamiliar trace codecs cannot be decoded or accepted by this Hub.
            item.capabilities.retain(|c| *c != Capability::Traces);
            if item.capabilities.is_empty() {
                return Err("unsupported trace-only integration".into());
            }
        }
    }
    Ok(())
}

// An inventory entry describes the machine, never the accounts that contributed to it.
pub fn account_inventory(
    store: &tokonomi_store::TokonomiStore,
    billing: &tokonomi_core::billing::Billing,
) -> Result<Vec<InventoryItem>, tokonomi_store::StoreError> {
    use tokonomi_core::{accounts::ConnectionStatus, inventory::IntegrationError};
    let mut items = BTreeMap::new();
    for account in &billing.accounts {
        let Some(p) = account.provider.as_deref().and_then(provider) else {
            continue;
        };
        let Some(row) = store.connection_record(&account.id)? else {
            continue;
        };
        if row.provider != p.id.as_str() || row.scope_id != account.scope_id {
            continue;
        }
        let item = items.entry(p.id).or_insert_with(|| p.inventory(false));
        item.last_success_us = item.last_success_us.max(row.details.last_success_us);
        item.status = match (item.status, row.details.status) {
            (_, ConnectionStatus::Error) => {
                item.error = Some(IntegrationError::AccountUnavailable);
                IntegrationStatus::Error
            }
            (IntegrationStatus::Error, _) => IntegrationStatus::Error,
            (_, ConnectionStatus::Connected) | (IntegrationStatus::Connected, _) => {
                IntegrationStatus::Connected
            }
            (_, ConnectionStatus::Authorized) | (IntegrationStatus::Detected, _) => {
                IntegrationStatus::Detected
            }
            _ => IntegrationStatus::Disabled,
        };
    }
    Ok(items.into_values().collect())
}
