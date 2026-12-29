use std::str::FromStr;

use crate::QueryClientError;

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum AttributionDim {
    #[default]
    Project,
    Machine,
    Tool,
    Model,
    Provider,
    Subagent,
    Day,
}

impl AttributionDim {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Machine => "machine",
            Self::Tool => "tool",
            Self::Model => "model",
            Self::Provider => "provider",
            Self::Subagent => "subagent",
            Self::Day => "day",
        }
    }
}

impl FromStr for AttributionDim {
    type Err = QueryClientError;

    fn from_str(raw: &str) -> Result<Self, Self::Err> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "project" => Ok(Self::Project),
            "machine" => Ok(Self::Machine),
            "tool" => Ok(Self::Tool),
            "model" => Ok(Self::Model),
            "provider" => Ok(Self::Provider),
            "subagent" => Ok(Self::Subagent),
            "day" => Ok(Self::Day),
            other => Err(QueryClientError::InvalidInput(format!(
                "invalid grouping `{other}`; expected project, machine, tool, model, provider, subagent, or day"
            ))),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ActivityFilter {
    pub range: Option<String>,
    pub since_us: Option<i64>,
    pub until_us: Option<i64>,
    pub interval: Option<String>,
    pub time_zone: Option<String>,
    pub tools: Vec<String>,
    pub machine_ids: Vec<String>,
    pub projects: Vec<String>,
    pub models: Vec<String>,
    pub providers: Vec<String>,
    pub subagents: Vec<String>,
}

impl ActivityFilter {
    pub(crate) fn append_query_pairs(&self, pairs: &mut Vec<(String, String)>) {
        if let Some(ref range) = self.range {
            pairs.push(("range".to_owned(), range.clone()));
        }
        if let Some(since_us) = self.since_us {
            pairs.push(("since_us".to_owned(), since_us.to_string()));
        }
        if let Some(until_us) = self.until_us {
            pairs.push(("until_us".to_owned(), until_us.to_string()));
        }
        if let Some(ref interval) = self.interval {
            pairs.push(("interval".to_owned(), interval.clone()));
        }
        if let Some(ref time_zone) = self.time_zone {
            pairs.push(("time_zone".to_owned(), time_zone.clone()));
        }
        for tool in &self.tools {
            pairs.push(("tool".to_owned(), tool.clone()));
        }
        for machine_id in &self.machine_ids {
            pairs.push(("machine_id".to_owned(), machine_id.clone()));
        }
        for project in &self.projects {
            pairs.push(("project".to_owned(), project.clone()));
        }
        for model in &self.models {
            pairs.push(("model".to_owned(), model.clone()));
        }
        for provider in &self.providers {
            pairs.push(("provider".to_owned(), provider.clone()));
        }
        for subagent in &self.subagents {
            pairs.push(("subagents".to_owned(), subagent.clone()));
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SessionsFilter {
    pub activity: ActivityFilter,
    pub query: Option<String>,
    pub measure: Option<String>,
    pub bucket_start_us: Option<i64>,
}

impl SessionsFilter {
    pub(crate) fn append_query_pairs(&self, pairs: &mut Vec<(String, String)>) {
        self.activity.append_query_pairs(pairs);
        if let Some(ref q) = self.query {
            pairs.push(("q".to_owned(), q.clone()));
        }
        if let Some(ref measure) = self.measure {
            pairs.push(("measure".to_owned(), measure.clone()));
        }
        if let Some(bucket_start_us) = self.bucket_start_us {
            pairs.push(("bucket_start_us".to_owned(), bucket_start_us.to_string()));
        }
    }
}

pub(crate) fn percent_encode(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            out.push(char::from(HEX[usize::from(byte >> 4)]));
            out.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    out
}

pub(crate) fn encode_query(pairs: &[(String, String)]) -> String {
    if pairs.is_empty() {
        return String::new();
    }
    let mut out = String::from("?");
    for (idx, (k, v)) in pairs.iter().enumerate() {
        if idx > 0 {
            out.push('&');
        }
        out.push_str(&percent_encode(k));
        out.push('=');
        out.push_str(&percent_encode(v));
    }
    out
}
