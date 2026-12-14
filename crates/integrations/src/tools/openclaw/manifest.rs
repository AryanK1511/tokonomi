use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("openclaw"),
    name: "OpenClaw",
    color: "#E44635",
    logo: include_bytes!("logo.png"),
    defaults: &[".openclaw/agents/*/sessions", ".openclaw/agents/*/agent"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| {
        p.ends_with("openclaw-agent.sqlite")
            || (crate::reader::jsonl(p) && p.parent().is_some_and(|p| p.ends_with("sessions")))
    },
    read: super::reader::read,
};
