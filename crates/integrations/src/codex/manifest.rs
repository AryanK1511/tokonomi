use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("codex"),
    name: "OpenAI Codex",
    color: "#10B981",
    logo: include_bytes!("logo.png"),
    defaults: &[".codex/sessions", ".codex/archived_sessions"],
    setting: "sessions_dirs",
    aliases: &["openai_codex", "openai-codex"],
    trace: Some(crate::registry::TraceFormat::CodexJsonl),
    accepts: rollout,
    read: super::reader::read,
};

// Active files can still be waiting for their first line. Archived files
// contribute only complete records. Leave read failures to the scanner.
fn rollout(name: &std::path::Path, path: &std::path::Path) -> bool {
    use std::io::{BufRead, BufReader};
    if !crate::reader::jsonl(name) {
        return false;
    }
    if !super::parser::is_codex_archived_path(path) || crate::history::compressed(path) {
        return true;
    }
    std::fs::File::open(path)
        .and_then(|file| {
            let mut reader = BufReader::new(file);
            loop {
                let buf = reader.fill_buf()?;
                if buf.is_empty() || buf.contains(&b'\n') {
                    return Ok(!buf.is_empty());
                }
                let len = buf.len();
                reader.consume(len);
            }
        })
        .unwrap_or(true)
}
