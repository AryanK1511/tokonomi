use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("pi"),
    name: "Pi",
    color: "#9254DE",
    logo: include_bytes!("logo.png"),
    defaults: &[".pi/agent/sessions"],
    setting: "dirs",
    aliases: &[],
    trace: None,
    accepts: |p, _| crate::reader::jsonl(p),
    read: crate::sources::pi::read,
};
