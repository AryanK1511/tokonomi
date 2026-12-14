use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("hermes"),
    name: "Hermes Agent",
    color: "#A8794B",
    logo: include_bytes!("logo.png"),
    defaults: &[".hermes/logs", ".hermes/profiles/*/logs"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| p.ends_with("agent.log"),
    read: super::reader::read,
};
