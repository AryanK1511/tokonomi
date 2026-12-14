use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("roo_code"),
    name: "Roo Code",
    color: "#637892",
    logo: include_bytes!("logo.png"),
    defaults: &[
        "Library/Application Support/Code/User/globalStorage/rooveterinaryinc.roo-cline/tasks",
        ".config/Code/User/globalStorage/rooveterinaryinc.roo-cline/tasks",
        ".vscode-server/data/User/globalStorage/rooveterinaryinc.roo-cline/tasks",
        "AppData/Roaming/Code/User/globalStorage/rooveterinaryinc.roo-cline/tasks",
    ],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| p.ends_with("ui_messages.json"),
    read: |t, p, s| crate::sources::vscode::tasks(t, p, s, true),
};
