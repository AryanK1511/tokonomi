use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("cline"),
    name: "Cline",
    color: "#4169B0",
    logo: include_bytes!("logo.png"),
    defaults: &[
        ".cline/data/sessions",
        "Library/Application Support/Code/User/globalStorage/saoudrizwan.claude-dev/tasks",
        ".config/Code/User/globalStorage/saoudrizwan.claude-dev/tasks",
        ".vscode-server/data/User/globalStorage/saoudrizwan.claude-dev/tasks",
        "AppData/Roaming/Code/User/globalStorage/saoudrizwan.claude-dev/tasks",
    ],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| {
        p.ends_with("ui_messages.json")
            || p.file_name()
                .is_some_and(|n| n.to_string_lossy().ends_with(".messages.json"))
    },
    read: super::reader::read,
};
