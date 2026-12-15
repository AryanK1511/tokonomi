use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("copilot_cli"),
    name: "GitHub Copilot CLI",
    color: "#946BEB",
    logo: include_bytes!("logo.png"),
    defaults: &[".copilot/session-state"],
    setting: "dirs",
    aliases: &[],
    trace: None,
    accepts: |p, _| p.ends_with("events.jsonl"),
    read: super::reader::read,
};
