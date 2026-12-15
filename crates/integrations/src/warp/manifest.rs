use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("warp"),
    name: "Warp",
    color: "#3978B5",
    logo: &[],
    defaults: &[
        ".local/state/warp-terminal",
        "Library/Group Containers/2BBY89MBSN.dev.warp/Library/Application Support/dev.warp.Warp-Stable",
    ],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| p.ends_with("warp.sqlite"),
    read: super::reader::read,
};
