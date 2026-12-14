use crate::registry::Builtin;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Builtin = Builtin {
    id: Tool::literal("qwen_code"),
    name: "Qwen Code",
    color: "#615CED",
    logo: include_bytes!("logo.png"),
    defaults: &[".qwen/usage"],
    setting: "dirs",
    subscription: None,
    aliases: &[],
    trace: None,
    accepts: |p| {
        crate::reader::jsonl(p)
            && p.file_name()
                .is_some_and(|s| s.to_string_lossy().starts_with("token-usage-"))
    },
    read: super::reader::read,
};
