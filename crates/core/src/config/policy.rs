use serde::{Deserialize, Serialize};

use crate::model::Tool;

pub(super) const ALL_TOOLS: [Tool; 3] = [Tool::ClaudeCode, Tool::Codex, Tool::Antigravity];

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

pub(super) fn matches_any_pattern(project: Option<&str>, patterns: &[String]) -> bool {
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
