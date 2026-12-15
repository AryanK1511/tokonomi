use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("kilo_code"),
    name: "Kilo Code",
    color: "#C18516",
    logo: include_bytes!("logo.png"),
    defaults: &[
        ".local/share/kilo",
        "Library/Application Support/Code/User/globalStorage/kilocode.kilo-code/tasks",
        ".config/Code/User/globalStorage/kilocode.kilo-code/tasks",
        ".vscode-server/data/User/globalStorage/kilocode.kilo-code/tasks",
        "AppData/Roaming/Code/User/globalStorage/kilocode.kilo-code/tasks",
    ],
    setting: "dirs",
    aliases: &[],
    trace: None,
    accepts: |p, _| p.ends_with("ui_messages.json") || crate::sources::opencode::accepts(p, "kilo"),
    read: |t, p, s| {
        if crate::history::original(p).ends_with("ui_messages.json") {
            crate::sources::vscode::tasks(t, p, s, true)
        } else {
            crate::sources::opencode::read(t, p, s)
        }
    },
};
