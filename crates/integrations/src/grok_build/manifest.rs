use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("grok_build"),
    name: "Grok Build",
    color: "#757D8B",
    logo: include_bytes!("logo.png"),
    defaults: &[".grok/logs"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| p.ends_with("unified.jsonl"),
    read: super::reader::read,
};
