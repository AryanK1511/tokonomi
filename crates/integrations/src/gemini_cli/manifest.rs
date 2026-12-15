use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("gemini_cli"),
    name: "Gemini CLI",
    color: "#4285F4",
    logo: include_bytes!("logo.png"),
    defaults: &[".gemini/tmp/*/chats"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| {
        p.file_name().and_then(|s| s.to_str()).is_some_and(|s| {
            s.starts_with("session-") && (s.ends_with(".jsonl") || s.ends_with(".json"))
        })
    },
    read: super::reader::read,
};
