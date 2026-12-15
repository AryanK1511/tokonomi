use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("goose"),
    name: "Goose",
    color: "#965EB5",
    logo: include_bytes!("logo.png"),
    defaults: &[
        ".local/share/goose/sessions",
        "Library/Application Support/goose/sessions",
    ],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| p.ends_with("sessions.db"),
    read: super::reader::read,
};
