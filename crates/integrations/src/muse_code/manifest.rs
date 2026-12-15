use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("muse_code"),
    name: "Muse Code",
    color: "#396CDC",
    logo: include_bytes!("logo.png"),
    defaults: &[".local/share/muse/sessions"],
    setting: "dirs",
    aliases: &[],
    trace: None,
    accepts: |p, _| p.ends_with("session.jsonl"),
    read: super::reader::read,
};
