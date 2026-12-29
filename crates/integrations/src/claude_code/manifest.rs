use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("claude_code"),
    name: "Claude Code",
    color: "#D97757",
    logo: include_bytes!("logo.png"),
    defaults: &[
        ".claude/projects",
        "Library/Application Support/Claude/local-agent-mode-sessions/*/*/*/.claude/projects",
    ],
    setting: "projects_dirs",
    aliases: &["claude", "claude-code"],
    trace: Some(crate::registry::TraceFormat::ClaudeJsonl),
    accepts: |p, _| crate::reader::jsonl(p),
    read: super::reader::read,
};
