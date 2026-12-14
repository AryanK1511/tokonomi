use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("codex"),
    name: "OpenAI Codex",
    color: "#10B981",
    logo: include_bytes!("logo.png"),
    defaults: &[".codex/sessions"],
    setting: "sessions_dirs",
    subscription: Some(crate::registry::PlanSource {
        provider: "openai",
        detect: Some(super::plan::detect),
    }),
    aliases: &["openai_codex", "openai-codex"],
    trace: Some(crate::registry::TraceFormat::CodexJsonl),
    accepts: |p| crate::reader::jsonl(p) && !super::parser::is_codex_archived_path(p),
    read: super::reader::read,
};
