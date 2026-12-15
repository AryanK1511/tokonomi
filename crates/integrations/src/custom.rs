use crate::icons::{PNG_LIMIT, clean_png, decode_icon};
use crate::reader::{Batch, ReadResult, tail};
use crate::sources::usage::{portable_identifier, provider_id};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use tokonomi_core::model::{
    ParseWarning, TokenCounts, Tool, UsageEvent, compute_event_id, normalize_event, sha256_hex,
};
use tokonomi_store::SourceCursor;
use ts_rs::TS;

const REQUIRED: &[&str] = &[
    "timestamp",
    "session_id",
    "response_id",
    "model",
    "input_tokens",
    "output_tokens",
];
const OPTIONAL: &[&str] = &[
    "provider",
    "project",
    "thinking_tokens",
    "cache_read_tokens",
    "cache_write_5m_tokens",
    "cache_write_1h_tokens",
];

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, TS)]
#[serde(deny_unknown_fields)]
#[ts(export)]
pub struct CustomManifest {
    pub id: Tool,
    pub name: String,
    pub color: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub icon: Option<String>,
    pub fields: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Definition {
    pub(crate) manifest: CustomManifest,
    pub(crate) icon: Option<String>,
}

pub(crate) fn valid_display(name: &str, color: &str) -> bool {
    !name.trim().is_empty()
        && name.chars().count() <= 64
        && !name.contains(char::is_control)
        && !name.contains(['/', '\\'])
        && !tokonomi_core::redact::contains_secret(name)
        && color.len() == 7
        && color.starts_with('#')
        && color.bytes().skip(1).all(|b| b.is_ascii_hexdigit())
}

fn pointer(value: &str) -> bool {
    value.starts_with('/')
        && value.len() <= 512
        && !value.contains(char::is_control)
        && value.split('~').skip(1).all(|s| s.starts_with(['0', '1']))
}

fn file_bytes(path: &Path, limit: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(u64::try_from(limit).ok()? + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= limit).then_some(bytes)
}

impl Definition {
    pub(crate) fn load(folder: &Path) -> Result<Self, String> {
        let raw =
            file_bytes(&folder.join("manifest.json"), 128 * 1024).ok_or("unreadable manifest")?;
        let manifest = serde_json::from_slice(&raw).map_err(|_| "invalid manifest")?;
        Self::validate(manifest, Some(folder))
    }

    pub(crate) fn validate(
        manifest: CustomManifest,
        folder: Option<&Path>,
    ) -> Result<Self, String> {
        if tokonomi_core::redact::contains_secret(manifest.id.as_str()) {
            return Err("invalid integration ID".into());
        }
        if !valid_display(&manifest.name, &manifest.color) {
            return Err("invalid name or color".into());
        }
        if REQUIRED.iter().any(|k| !manifest.fields.contains_key(*k))
            || manifest.fields.iter().any(|(k, v)| {
                (!REQUIRED.contains(&k.as_str()) && !OPTIONAL.contains(&k.as_str())) || !pointer(v)
            })
        {
            return Err("missing or invalid field mapping".into());
        }
        let mut buckets = BTreeSet::new();
        for (key, path) in &manifest.fields {
            if key.ends_with("_tokens") && !buckets.insert(path) {
                return Err("token buckets must use separate fields".into());
            }
            if !key.ends_with("_tokens")
                && path.split('/').any(|field| {
                    matches!(
                        field.to_ascii_lowercase().replace(['_', '-'], "").as_str(),
                        "prompt"
                            | "prompttext"
                            | "completiontext"
                            | "systemprompt"
                            | "credentials"
                            | "clientsecret"
                            | "bearertoken"
                            | "privatekey"
                            | "toolinput"
                            | "tooloutput"
                            | "instructions"
                            | "authorization"
                            | "apikey"
                            | "password"
                            | "secret"
                            | "accesstoken"
                            | "refreshtoken"
                            | "arguments"
                            | "content"
                            | "text"
                            | "completion"
                    )
                })
            {
                return Err("map usage metadata only, without content or credentials".into());
            }
        }
        let icon = manifest
            .icon
            .as_ref()
            .map(|value| {
                if value.starts_with("data:") {
                    return decode_icon(value);
                }
                if value.starts_with('.')
                    || !value.ends_with(".png")
                    || value.contains(['/', '\\', ':'])
                    || value.contains(char::is_control)
                {
                    return None;
                }
                let folder = folder?;
                if folder.is_symlink() || folder.parent()?.is_symlink() {
                    return None;
                }
                clean_png(&file_bytes(&folder.join(value), PNG_LIMIT)?)
            })
            .map(|icon| icon.ok_or("invalid PNG icon"))
            .transpose()?;
        Ok(Self { manifest, icon })
    }
}

#[derive(Serialize, Deserialize)]
struct MappingCheckpoint {
    mapping: String,
    line: usize,
}

impl CustomManifest {
    fn record(&self, v: &Value) -> Option<UsageEvent> {
        if !v.is_object() {
            return None;
        }
        let field = |name: &str| v.pointer(self.fields.get(name)?);
        let string = |name: &str| field(name)?.as_str().filter(|s| !s.trim().is_empty());
        let count = |name: &str| {
            let n = match field(name) {
                Some(n) => n.as_u64()?,
                None if OPTIONAL.contains(&name) => 0,
                None => return None,
            };
            i64::try_from(n).ok().map(|_| n)
        };
        let metadata = |key: &str| string(key).filter(|s| portable_identifier(s));
        let session_id = metadata("session_id")?;
        let key = string("response_id")?;
        Some(UsageEvent {
            event_id: compute_event_id(self.id, session_id, key),
            tool: self.id,
            session_id: session_id.to_owned(),
            model: metadata("model")?.to_owned(),
            provider: field("provider").and_then(provider_id),
            billing_observed_us: None,
            billing_method: None,
            plan: None,
            actual_spend_nanodollars: None,
            response_hash: Some(sha256_hex(key.as_bytes())),
            project: string("project")
                .filter(|p| !tokonomi_core::redact::contains_secret(p))
                .map(str::to_owned),
            timestamp: string("timestamp")?.parse().ok()?,
            tokens: TokenCounts {
                input_tokens: count("input_tokens")?,
                output_tokens: count("output_tokens")?,
                thinking_tokens: count("thinking_tokens")?,
                cache_read_tokens: count("cache_read_tokens")?,
                cache_write_5m_tokens: count("cache_write_5m_tokens")?,
                cache_write_1h_tokens: count("cache_write_1h_tokens")?,
            },
            parent_session_id: None,
            subagent_id: None,
            is_subagent: false,
        })
    }

    pub(crate) fn read(&self, file: &Path, saved: Option<&SourceCursor>) -> ReadResult {
        // Correcting a mapping must recover records previously skipped. Changing
        // presentation metadata alone must not cause a history scan.
        let mapping = sha256_hex(&serde_json::to_vec(&self.fields)?);
        let saved = saved.filter(|cursor| {
            cursor
                .checkpoint_json
                .as_deref()
                .and_then(|s| serde_json::from_str::<MappingCheckpoint>(s).ok())
                .is_some_and(|checkpoint| checkpoint.mapping == mapping)
        });
        let Some((cursor, bytes)) = tail(file, saved)? else {
            return Ok(None);
        };
        let mut batch = Batch {
            cursor,
            ..Default::default()
        };
        let mut number = batch
            .cursor
            .checkpoint_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<MappingCheckpoint>(s).ok())
            .map(|c| c.line)
            .unwrap_or_default();
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if !line.ends_with(b"\n") {
                break;
            }
            number = number.saturating_add(1);
            batch.cursor.byte_offset = batch
                .cursor
                .byte_offset
                .saturating_add(u64::try_from(line.len()).unwrap_or(u64::MAX));
            match serde_json::from_slice(line)
                .ok()
                .and_then(|v| self.record(&v))
            {
                Some(event) => batch.events.extend(normalize_event(event)),
                None => batch.warnings.push(ParseWarning {
                    line: Some(number),
                    message: "invalid mapped usage record".to_owned(),
                }),
            }
        }
        batch.cursor.checkpoint_json = Some(serde_json::to_string(&MappingCheckpoint {
            mapping,
            line: number,
        })?);
        Ok(Some(batch))
    }
}
