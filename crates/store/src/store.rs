use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokonomi_core::model::Tool;
use tokonomi_core::trace::compute_source_hash;

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub checkpoint_json: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
    pub next_seq: u64,
    pub source_hash: String,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum SubagentFilter {
    #[default]
    All,
    OnlySubagents,
    ExcludeSubagents,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueryFilter {
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
    pub tool: Option<Tool>,
    pub model: Option<String>,
    pub subagents: SubagentFilter,
}

pub fn effective_trace_cursor(
    tool: Tool,
    source_path: &str,
    saved: Option<&TraceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
    now_us: i64,
) -> TraceCursor {
    if let Some(prev) = saved {
        let replaced = prev.file_id.as_deref() != current_file_id;
        if !replaced && current_size >= prev.byte_offset {
            return prev.clone();
        }
    }
    TraceCursor {
        source_path: source_path.to_owned(),
        file_id: current_file_id.map(str::to_owned),
        byte_offset: 0,
        last_row_idx: None,
        last_meta_idx: None,
        next_seq: 0,
        source_hash: compute_source_hash(tool, source_path, current_file_id, now_us),
    }
}

pub fn effective_jsonl_cursor(
    source_path: &str,
    saved: Option<&SourceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
) -> SourceCursor {
    let Some(prev) = saved else {
        return SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        };
    };

    let file_id_changed = match (prev.file_id.as_deref(), current_file_id) {
        (Some(old), Some(cur)) => old != cur,
        _ => false,
    };
    let shrunk = current_size < prev.byte_offset;

    if file_id_changed || shrunk {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        }
    } else {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id
                .map(str::to_owned)
                .or_else(|| prev.file_id.clone()),
            byte_offset: prev.byte_offset,
            last_row_idx: prev.last_row_idx,
            checkpoint_json: prev.checkpoint_json.clone(),
        }
    }
}
