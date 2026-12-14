use std::path::PathBuf;

use tokonomi_core::model::Tool;
use tokonomi_integrations::config::{SourcesSection, parse_tokonomi_config};

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn rejection(raw: &str) -> Result<String, String> {
    match parse_tokonomi_config(raw) {
        Ok(_) => Err(format!("expected rejection for {raw}")),
        Err(err) => Ok(err.message),
    }
}

// Covers: R-INIT-1
#[test]
fn tool_keyed_sources_parse_with_enabled_defaulting_to_true() -> TestResult {
    let parsed = parse_tokonomi_config(
        r#"{
          "sources": {
            "claude_code": { "projects_dirs": ["/a", "/b"] },
            "codex": { "enabled": false, "sessions_dirs": [] },
            "antigravity": { "enabled": true }
          }
        }"#,
    )?;
    assert!(parsed.sources.enabled(Tool::ClaudeCode));
    assert!(!parsed.sources.enabled(Tool::Codex));
    assert!(parsed.sources.enabled(Tool::Antigravity));
    assert_eq!(
        parsed.sources.folders(Tool::ClaudeCode),
        Some([PathBuf::from("/a"), PathBuf::from("/b")].as_slice())
    );
    assert_eq!(parsed.sources.folders(Tool::Codex), Some([].as_slice()));
    assert_eq!(parsed.sources.folders(Tool::Antigravity), None);
    let builtin = tokonomi_integrations::registry::Registry::builtin().tools();
    assert_eq!(
        parsed.capture.tools,
        builtin
            .iter()
            .copied()
            .filter(|t| *t != Tool::Codex)
            .collect::<Vec<_>>()
    );

    let empty = parse_tokonomi_config(r#"{"sources":{}}"#)?;
    assert_eq!(empty.sources, SourcesSection::default());
    for tool in &builtin {
        assert!(empty.sources.enabled(*tool));
        assert_eq!(empty.sources.folders(*tool), None);
    }
    assert_eq!(empty.capture.tools, builtin);

    for (raw, key) in [
        (r#"{"sources":{"cursor":{}}}"#, "cursor"),
        (
            r#"{"sources":{"claude_code":{"sessions_dirs":[]}}}"#,
            "sessions_dirs",
        ),
        (
            r#"{"sources":{"codex":{"projects_dirs":[]}}}"#,
            "projects_dirs",
        ),
        (r#"{"sources":{"antigravity":{"dirs":[]}}}"#, "dirs"),
    ] {
        let message = rejection(raw)?;
        assert!(
            message.contains(key),
            "error `{message}` should name `{key}` for {raw}"
        );
    }
    Ok(())
}
