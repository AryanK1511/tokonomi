use serde::{Deserialize, Serialize};

use crate::model::{Tool, sha256_hex};

use super::policy::{ALL_TOOLS, CollectionPolicy, RedactionPolicy, matches_any_pattern};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CapturePolicy {
    pub traces: bool,
    #[serde(skip)]
    pub tools: Vec<Tool>,
    pub exclude_projects: Vec<String>,
    pub exclude_trace_projects: Vec<String>,
    pub redaction: RedactionPolicy,
    pub trace_retention_days: Option<u64>,
}

impl Default for CapturePolicy {
    fn default() -> Self {
        Self {
            traces: true,
            tools: ALL_TOOLS.to_vec(),
            exclude_projects: Vec::new(),
            exclude_trace_projects: Vec::new(),
            redaction: RedactionPolicy::default(),
            trace_retention_days: None,
        }
    }
}

impl CapturePolicy {
    pub fn allows_trace_capture(&self, tool: Tool, project: Option<&str>) -> bool {
        self.traces
            && self.tools.contains(&tool)
            && !matches_any_pattern(project, &self.exclude_projects)
            && !matches_any_pattern(project, &self.exclude_trace_projects)
    }
}

#[derive(Copy, Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SyncPolicy {
    pub usage: bool,
    pub traces: bool,
}

impl Default for SyncPolicy {
    fn default() -> Self {
        Self {
            usage: true,
            traces: true,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EffectiveSyncFilter {
    pub sync_usage: bool,
    pub sync_traces: bool,
    pub tools: Vec<Tool>,
    pub exclude_projects: Vec<String>,
    pub exclude_trace_projects: Vec<String>,
    pub remote_redaction: RedactionPolicy,
}

impl EffectiveSyncFilter {
    pub fn allows_usage(&self, tool: Tool, project: Option<&str>) -> bool {
        self.sync_usage && self.in_scope(tool, project)
    }

    pub fn allows_trace(&self, tool: Tool, project: Option<&str>) -> bool {
        self.sync_traces
            && self.in_scope(tool, project)
            && !matches_any_pattern(project, &self.exclude_trace_projects)
    }

    fn in_scope(&self, tool: Tool, project: Option<&str>) -> bool {
        self.tools.contains(&tool) && !matches_any_pattern(project, &self.exclude_projects)
    }
}

impl RedactionPolicy {
    pub fn capture_pattern_hashes(&self) -> Option<String> {
        self.enabled.then(|| {
            self.extra_patterns
                .iter()
                .map(|p| sha256_hex(p.as_bytes()))
                .collect::<Vec<_>>()
                .join(",")
        })
    }

    pub fn requires_redaction(&self, captured: Option<&str>) -> bool {
        self.enabled
            && captured.is_none_or(|hashes| {
                self.extra_patterns.iter().any(|pattern| {
                    let hash = sha256_hex(pattern.as_bytes());
                    !hashes.split(',').any(|stored| stored == hash)
                })
            })
    }
}

pub fn resolve_effective_sync_filter(
    capture: &CapturePolicy,
    sync: &SyncPolicy,
    remote: &CollectionPolicy,
) -> EffectiveSyncFilter {
    let tools = capture
        .tools
        .iter()
        .copied()
        .filter(|t| remote.tools.contains(t))
        .collect();
    let union = |a: &[String], b: &[String]| -> Vec<String> {
        let mut out = a.to_vec();
        out.extend(b.iter().filter(|p| !a.contains(p)).cloned());
        out
    };
    EffectiveSyncFilter {
        sync_usage: sync.usage,
        sync_traces: sync.traces && remote.traces,
        tools,
        exclude_projects: union(&capture.exclude_projects, &remote.exclude_projects),
        exclude_trace_projects: union(
            &capture.exclude_trace_projects,
            &remote.exclude_trace_projects,
        ),
        remote_redaction: remote.redaction.clone(),
    }
}
