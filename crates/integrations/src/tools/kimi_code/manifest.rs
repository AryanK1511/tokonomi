use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("kimi_code"),
    name: "Kimi Code",
    color: "#2C86FC",
    logo: include_bytes!("logo.png"),
    defaults: &[".kimi-code/sessions"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| {
        p.ends_with("wire.jsonl")
            && p.parent()
                .and_then(std::path::Path::parent)
                .is_some_and(|p| p.ends_with("agents"))
    },
    read: super::reader::read,
};
