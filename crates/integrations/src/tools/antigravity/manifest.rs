use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("antigravity"),
    name: "Antigravity",
    color: "#818CF8",
    logo: include_bytes!("logo.png"),
    defaults: &[
        ".gemini/antigravity-cli/conversations",
        "Library/Application Support/orca/agy-sessions/*/conversations",
    ],
    setting: "conversations_dirs",
    subscription: Some(crate::registry::PlanSource {
        provider: "google",
        detect: None,
    }),
    aliases: &["agy"],
    trace: Some(crate::registry::TraceFormat::AntigravityDb),
    accepts: |p| {
        p.extension().is_some_and(|e| e == "db") && !p.ends_with("conversation_summaries.db")
    },
    read: super::reader::read,
};
