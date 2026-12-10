use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const DEFAULT_BACKFILL_BYTES_PER_SEC: u64 = 1_048_576;
pub const MAX_INGEST_BATCH_SIZE: usize = 500;

static STATE_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CollectionPolicy {
    #[serde(default = "default_traces_enabled")]
    pub traces_enabled: bool,
    #[serde(default, alias = "extra_redaction_patterns")]
    pub extra_patterns: Vec<String>,
    #[serde(default = "default_backfill_rate")]
    pub backfill_rate_limit_bytes_per_sec: u64,
    #[serde(default = "default_max_batch_size")]
    pub max_batch_size: usize,
    #[serde(default)]
    pub policy_version: Option<String>,
}

fn default_traces_enabled() -> bool {
    true
}

fn default_backfill_rate() -> u64 {
    DEFAULT_BACKFILL_BYTES_PER_SEC
}

fn default_max_batch_size() -> usize {
    MAX_INGEST_BATCH_SIZE
}

impl Default for CollectionPolicy {
    fn default() -> Self {
        Self {
            traces_enabled: default_traces_enabled(),
            extra_patterns: Vec::new(),
            backfill_rate_limit_bytes_per_sec: default_backfill_rate(),
            max_batch_size: default_max_batch_size(),
            policy_version: None,
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_step_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
    pub next_seq: u64,
    pub source_hash: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct AgentState {
    #[serde(default)]
    pub collection_policy: CollectionPolicy,
    #[serde(default)]
    pub trace_cursors: BTreeMap<String, TraceCursor>,
    #[serde(default)]
    pub revoked: bool,
}

#[derive(Debug, Error)]
pub enum PolicyStateError {
    #[error("agent state I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("agent state JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn load_agent_state(path: &Path) -> Result<AgentState, PolicyStateError> {
    if !path.exists() {
        return Ok(AgentState::default());
    }
    let raw = fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn save_agent_state(path: &Path, state: &AgentState) -> Result<(), PolicyStateError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent)?;
        }
    }
    let payload = serde_json::to_vec_pretty(state)?;
    let seq = STATE_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("agent-state.json");
    let tmp_path = path.with_file_name(format!(".{name}.{pid}.{seq}.tmp"));

    if let Err(err) = fs::write(&tmp_path, payload) {
        let _ = fs::remove_file(&tmp_path);
        return Err(PolicyStateError::Io(err));
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(PolicyStateError::Io(err));
    }
    Ok(())
}

pub fn extract_policy_from_response(body: &[u8]) -> Option<CollectionPolicy> {
    let val: serde_json::Value = serde_json::from_slice(body).ok()?;
    let policy_val = val.get("collection_policy").or_else(|| val.get("policy"))?;
    if !policy_val.is_object() {
        return None;
    }
    serde_json::from_value::<CollectionPolicy>(policy_val.clone()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn agent_state_round_trip_and_policy_extraction_edge_cases()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let path = dir.path().join("sub/state.json");
        let missing = load_agent_state(&path)?;
        assert_eq!(missing, AgentState::default());

        let mut state = AgentState::default();
        state.collection_policy.traces_enabled = false;
        state.revoked = true;
        save_agent_state(&path, &state)?;
        assert_eq!(load_agent_state(&path)?, state);

        assert_eq!(extract_policy_from_response(b"not json"), None);
        assert_eq!(extract_policy_from_response(b"{}"), None);
        assert_eq!(extract_policy_from_response(b"{\"policy\":123}"), None);
        let from_alias = extract_policy_from_response(
            br#"{"policy":{"traces_enabled":false,"extra_redaction_patterns":["FOO_[0-9]+"]}}"#,
        );
        let parsed = from_alias.ok_or("expected policy")?;
        assert!(!parsed.traces_enabled);
        assert_eq!(parsed.extra_patterns, vec!["FOO_[0-9]+"]);
        assert_eq!(
            parsed.backfill_rate_limit_bytes_per_sec,
            DEFAULT_BACKFILL_BYTES_PER_SEC
        );
        assert_eq!(parsed.max_batch_size, MAX_INGEST_BATCH_SIZE);
        Ok(())
    }
}
