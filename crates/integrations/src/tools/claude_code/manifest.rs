use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("claude_code"),
    name: "Claude Code",
    color: "#D97757",
    logo: include_bytes!("logo.png"),
    defaults: &[".claude/projects"],
    setting: "projects_dirs",
    subscription: Some(crate::registry::PlanSource {
        provider: "anthropic",
        detect: Some(super::plan::detect),
    }),
    aliases: &["claude", "claude-code"],
    trace: Some(crate::registry::TraceFormat::ClaudeJsonl),
    accepts: crate::reader::jsonl,
    read: super::reader::read,
};
