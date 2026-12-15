use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::Path;
use tokonomi_core::model::TraceFormat;

use rusqlite::{Connection, params};
use serde_json::Value;
use tokonomi_core::model::Tool;
use tokonomi_integrations::parsers::{claude::is_claude_subagent_path, codex::parent_thread_id};

pub fn session_id_for(tool: Tool, path: &Path) -> String {
    if matches!(
        tool.archive_format(),
        Some(TraceFormat::ClaudeJsonl | TraceFormat::CodexJsonl)
    ) {
        return extract_jsonl_source_metadata(tool, path).session_id_for(tool, path);
    }
    filename_id(tool, path)
}

fn filename_id(tool: Tool, path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    // Codex names rollouts `rollout-<timestamp>-<session uuid>.jsonl`.
    match (tool.archive_format(), stem.char_indices().rev().nth(35)) {
        (Some(TraceFormat::CodexJsonl), Some((start, _))) => stem[start..].to_owned(),
        _ => stem,
    }
}

pub(crate) fn table_has_column(
    conn: &Connection,
    table: &str,
    column: &str,
) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let names = stmt.query_map([], |row| row.get::<_, String>(1))?;
    for name in names {
        if name? == column {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn rows_after(
    conn: &Connection,
    table: &str,
    column: &str,
    after: Option<i64>,
) -> Result<Vec<(i64, Vec<u8>)>, rusqlite::Error> {
    if !table_has_column(conn, table, column)? {
        return Ok(Vec::new());
    }
    let mut stmt = conn.prepare(&format!(
        "SELECT idx, {column} FROM {table} WHERE idx > ?1 ORDER BY idx"
    ))?;
    let rows = stmt.query_map(params![after.unwrap_or(i64::MIN)], |r| {
        Ok((r.get(0)?, r.get(1)?))
    })?;
    rows.collect()
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct JsonlSourceMetadata {
    pub session_id: Option<String>,
    pub parent_session_id: Option<String>,
    pub cwd: Option<String>,
}

impl JsonlSourceMetadata {
    pub(crate) fn session_id_for(&self, tool: Tool, path: &Path) -> String {
        self.session_id
            .clone()
            .or_else(|| {
                if tool.archive_format() == Some(TraceFormat::ClaudeJsonl) {
                    self.parent_session_id.clone()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| filename_id(tool, path))
    }
}

fn non_empty_json_str(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

pub fn extract_jsonl_source_metadata(tool: Tool, path: &Path) -> JsonlSourceMetadata {
    let mut meta = JsonlSourceMetadata::default();
    if tool.archive_format() == Some(TraceFormat::ClaudeJsonl) && is_claude_subagent_path(path) {
        meta.parent_session_id = path
            .parent()
            .and_then(Path::parent)
            .and_then(Path::file_name)
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
    }
    let Ok(file) = fs::File::open(path) else {
        return meta;
    };
    let reader = BufReader::new(file);
    for line in reader.lines().take(256).flatten() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match tool.archive_format() {
            Some(TraceFormat::ClaudeJsonl) => {
                if meta.cwd.is_none() {
                    meta.cwd = non_empty_json_str(val.get("cwd"));
                }
                if meta.session_id.is_none() {
                    meta.session_id = non_empty_json_str(val.get("sessionId"));
                }
                if meta.cwd.is_some() && meta.session_id.is_some() {
                    break;
                }
            }
            Some(TraceFormat::CodexJsonl) => {
                if val.get("type").and_then(Value::as_str) == Some("session_meta")
                    && let Some(payload) = val.get("payload")
                {
                    meta.session_id = non_empty_json_str(payload.get("id"))
                        .or_else(|| non_empty_json_str(payload.get("session_id")));
                    meta.parent_session_id = parent_thread_id(payload).map(str::to_owned);
                    meta.cwd = non_empty_json_str(payload.get("cwd"));
                    break;
                }
            }
            _ => break,
        }
    }
    meta
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use tokonomi_core::fs::file_identity;

    #[cfg(unix)]
    #[test]
    fn file_identity_distinguishes_files() -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, "x")?;
        fs::write(&b, "x")?;
        let id_a = file_identity(&fs::metadata(&a)?);
        assert_eq!(id_a, file_identity(&fs::metadata(&a)?));
        assert_ne!(id_a, file_identity(&fs::metadata(&b)?));
        assert!(id_a.is_some_and(|id| id.contains(':')));
        Ok(())
    }

    #[test]
    fn extract_jsonl_source_metadata_handles_claude_codex_subagents_and_missing_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = TempDir::new()?;

        let claude = dir.path().join("sess-1.jsonl");
        std::fs::write(
            &claude,
            "\nnot-json\n{\"type\":\"user\",\"sessionId\":\"s-1\"}\n{\"type\":\"assistant\",\"cwd\":\"/work/app\"}\n",
        )?;
        assert_eq!(
            extract_jsonl_source_metadata(Tool::ClaudeCode, &claude),
            JsonlSourceMetadata {
                session_id: Some("s-1".to_owned()),
                parent_session_id: None,
                cwd: Some("/work/app".to_owned()),
            }
        );

        let sub_dir = dir.path().join("parent-sess/subagents");
        std::fs::create_dir_all(&sub_dir)?;
        let sub_file = sub_dir.join("agent-1.jsonl");
        std::fs::write(&sub_file, "{\"type\":\"user\",\"message\":{}}\n")?;
        assert_eq!(
            extract_jsonl_source_metadata(Tool::ClaudeCode, &sub_file),
            JsonlSourceMetadata {
                session_id: None,
                parent_session_id: Some("parent-sess".to_owned()),
                cwd: None,
            }
        );

        let codex = dir.path().join("rollout.jsonl");
        std::fs::write(
            &codex,
            "{\"type\":\"session_meta\",\"payload\":{\"id\":\"cx-1\",\"parent_thread_id\":\"cx-parent\",\"cwd\":\"/work/cx\"}}\n",
        )?;
        assert_eq!(
            extract_jsonl_source_metadata(Tool::Codex, &codex),
            JsonlSourceMetadata {
                session_id: Some("cx-1".to_owned()),
                parent_session_id: Some("cx-parent".to_owned()),
                cwd: Some("/work/cx".to_owned()),
            }
        );

        assert_eq!(
            extract_jsonl_source_metadata(Tool::Antigravity, &codex),
            JsonlSourceMetadata::default()
        );
        assert_eq!(
            extract_jsonl_source_metadata(Tool::ClaudeCode, &dir.path().join("missing.jsonl")),
            JsonlSourceMetadata::default()
        );
        Ok(())
    }
}
