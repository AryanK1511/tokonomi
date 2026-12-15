use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("opencode"),
    name: "OpenCode",
    color: "#767D90",
    logo: include_bytes!("logo.png"),
    defaults: &[".local/share/opencode"],
    setting: "dirs",
    aliases: &[],
    trace: None,
    accepts: |p, _| crate::sources::opencode::accepts(p, "opencode"),
    read: crate::sources::opencode::read,
};
