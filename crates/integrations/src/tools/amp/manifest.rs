use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("amp"),
    name: "Amp",
    color: "#EF6936",
    logo: include_bytes!("logo.png"),
    defaults: &[".local/share/amp/threads"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| {
        p.extension().is_some_and(|s| s == "json")
            && p.file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("T-"))
    },
    read: super::reader::read,
};
