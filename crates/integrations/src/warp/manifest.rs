use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("warp"),
    name: "Warp",
    color: "#3978B5",
    logo: include_bytes!("logo.png"),
    defaults: &[
        ".local/state/warp-terminal",
        "Library/Group Containers/2BBY89MBSN.dev.warp/Library/Application Support/dev.warp.Warp-Stable",
    ],
    setting: "dirs",
    aliases: &[],
    trace: None,
    accepts: |p, _| p.ends_with("warp.sqlite"),
    read: super::reader::read,
};
