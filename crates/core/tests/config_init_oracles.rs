use std::path::PathBuf;

use tokonomi_core::config::{
    AntigravitySource, ClaudeCodeSource, CodexSource, SourcesSection, parse_tokonomi_config,
};
use tokonomi_core::model::Tool;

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
    assert_eq!(
        parsed.sources,
        SourcesSection {
            claude_code: ClaudeCodeSource {
                enabled: true,
                projects_dirs: Some(vec![PathBuf::from("/a"), PathBuf::from("/b")]),
            },
            codex: CodexSource {
                enabled: false,
                sessions_dirs: Some(Vec::new()),
            },
            antigravity: AntigravitySource {
                enabled: true,
                conversations_dirs: None,
            },
        }
    );
    assert_eq!(
        parsed.capture.tools,
        vec![Tool::ClaudeCode, Tool::Antigravity]
    );

    let empty = parse_tokonomi_config(r#"{"sources":{}}"#)?;
    assert_eq!(empty.sources, SourcesSection::default());
    assert!(empty.sources.claude_code.enabled);
    assert!(empty.sources.codex.enabled);
    assert!(empty.sources.antigravity.enabled);
    assert_eq!(
        empty.capture.tools,
        vec![Tool::ClaudeCode, Tool::Codex, Tool::Antigravity]
    );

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
