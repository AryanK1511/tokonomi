use proptest::prelude::*;
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use tokonomi_core::model::{Tool, compute_event_id, sha256_hex};
use tokonomi_integrations::parsers::claude::{ClaudeParseContext, parse_claude_bytes};
use tokonomi_integrations::parsers::codex::{CodexCheckpoint, parse_codex_bytes};
use tokonomi_integrations::registry::Registry;

const FOURTH: &str = include_str!("fixtures/fourth/manifest.json");
const LOG: &str = include_str!("fixtures/fourth/log.jsonl");
type ResultTest = Result<(), Box<dyn std::error::Error>>;

// Covers: R-INT-1 R-INT-3 R-CFG-9 R-INIT-1
#[test]
fn one_registration_supplies_a_fourth_tool_and_preserves_explicit_allowlists() -> ResultTest {
    let mut registry = Registry::builtin();
    let original = registry.tools();
    assert_eq!(
        original.get(..3),
        Some([Tool::ClaudeCode, Tool::Codex, Tool::Antigravity].as_slice())
    );
    assert_eq!(
        original.len(),
        original
            .iter()
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    );
    registry.register_jsonl(FOURTH)?;
    let fourth: Tool = "fourth".parse()?;
    assert!(registry.tools().contains(&fourth));
    let parsed = registry.parse_config(
        r#"{"sources":{"fourth":{"dirs":["/logs"]}},"hub":{"logging":{"tools":["codex"]}}}"#,
        &[],
    )?;
    assert_eq!(
        parsed.sources.folders(fourth),
        Some([std::path::PathBuf::from("/logs")].as_slice())
    );
    assert!(parsed.capture.tools.contains(&fourth));
    assert_eq!(parsed.hub.logging.tools, [Tool::Codex]);
    assert_eq!(
        registry.parse_config("{}", &[])?.hub.logging.tools,
        original
    );
    assert!(registry.register_jsonl(FOURTH).is_err());
    for bad in [
        "claude_code",
        "codex",
        "antigravity",
        "F",
        "../x",
        "a.b",
        "_x",
        "1",
        "x-",
        "",
        &"x".repeat(65),
    ] {
        assert!(
            Registry::builtin()
                .register_jsonl(&FOURTH.replace("fourth", bad))
                .is_err(),
            "{bad}"
        );
    }
    assert!(
        registry
            .parse_config(r#"{"sources":{"fourth":{"command":"x"}}}"#, &[])
            .is_err()
    );
    assert!(
        registry
            .parse_config(r#"{"hub":{"logging":{"tools":["phantom"]}}}"#, &[])
            .is_err()
    );
    Ok(())
}

// Covers: R-INT-2 R-LFT-5 R-AG-5 R-CX-5
#[test]
fn legacy_registry_batches_match_original_parser_boundaries() -> ResultTest {
    let reg = Registry::builtin();
    let tmp = tempfile::tempdir()?;
    for (tool, bytes) in [
        (
            Tool::ClaudeCode,
            include_bytes!("../../core/tests/fixtures/claude/session_golden.jsonl").as_slice(),
        ),
        (
            Tool::Codex,
            include_bytes!("../../core/tests/fixtures/codex/rollout_golden.jsonl").as_slice(),
        ),
    ] {
        let path = tmp.path().join("session.jsonl");
        fs::write(&path, bytes)?;
        let batch = reg.read(tool, &path, None)?.ok_or("missing batch")?;
        let (events, warnings, offset) = if tool == Tool::Codex {
            let parsed = parse_codex_bytes(bytes, 0, CodexCheckpoint::default());
            assert_eq!(
                batch.cursor.checkpoint_json,
                Some(serde_json::to_string(&parsed.checkpoint)?)
            );
            (parsed.events, parsed.warnings, parsed.next_offset)
        } else {
            let parsed = parse_claude_bytes(bytes, 0, &ClaudeParseContext::default());
            (parsed.events, parsed.warnings, parsed.next_offset)
        };
        assert_eq!(
            (batch.events, batch.warnings, batch.cursor.byte_offset),
            (events, warnings, offset)
        );
        assert!(reg.read(tool, &path, Some(&batch.cursor))?.is_none());
    }
    let db = tmp.path().join("cascade.db");
    rusqlite::Connection::open(&db)?.execute_batch("CREATE TABLE steps(idx INTEGER PRIMARY KEY,metadata BLOB);CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY,data BLOB); INSERT INTO gen_metadata VALUES(2,x'0A0422021001'),(3,x'FF')")?;
    let expected = tokonomi_integrations::read_antigravity_conversation_db(&db, None, None)?;
    let got = reg
        .read(Tool::Antigravity, &db, None)?
        .ok_or("missing AG batch")?;
    assert_eq!(got.events, expected.events);
    assert_eq!(got.warnings, expected.warnings);
    assert_eq!(got.cursor.last_row_idx, Some(3));
    Ok(())
}

// Covers: R-INT-4 R-INT-5 R-INT-6 R-MAN-3 INV-3
#[test]
fn portable_mapping_resumes_after_invalid_records_without_leaking_text() -> ResultTest {
    let mut reg = Registry::builtin();
    reg.register_jsonl(FOURTH)?;
    let tool = "fourth".parse()?;
    let tmp = tempfile::tempdir()?;
    let file = tmp.path().join("events.jsonl");
    fs::write(&file, LOG.trim_end())?;
    let batch = reg.read(tool, &file, None)?.ok_or("no batch")?;
    assert_eq!(batch.events.len(), 1);
    let e = &batch.events[0];
    assert_eq!(e.event_id, compute_event_id(tool, "s", "r1"));
    assert_eq!(e.response_hash, Some(sha256_hex(b"r1")));
    assert_eq!(e.provider.as_deref(), Some("gateway"));
    assert_eq!(e.project.as_deref(), Some("/work/private"));
    assert_eq!(e.timestamp.to_string(), "2026-12-01T12:00:00Z");
    assert_eq!(
        (
            e.tokens.input_tokens,
            e.tokens.output_tokens,
            e.tokens.cache_read_tokens,
            e.tokens.total()
        ),
        (20, 4, 3, 27)
    );
    assert_eq!(batch.warnings.len(), 1);
    assert_eq!(batch.warnings[0].line, Some(2));
    assert!(!format!("{batch:?}").contains("REDACTED_CANARY"));
    assert_eq!(
        usize::try_from(batch.cursor.byte_offset)?,
        LOG.trim_end().rfind('\n').ok_or("newline")? + 1
    );
    let mut out = fs::OpenOptions::new().append(true).open(&file)?;
    writeln!(out)?;
    for bad in ["null", "{}", "{REDACTED_CANARY", r#"{"at":1}"#] {
        writeln!(out, "{bad}")?;
    }
    for invalid in [json!(-1), json!(1.5), json!("10"), json!(u64::MAX)] {
        let mut v: Value = serde_json::from_str(LOG.lines().next().ok_or("fixture")?)?;
        v["usage"]["in"] = invalid;
        writeln!(out, "{v}")?;
    }
    let rest = reg
        .read(tool, &file, Some(&batch.cursor))?
        .ok_or("no tail")?;
    assert_eq!(rest.warnings.len(), 8);
    assert!(!format!("{rest:?}").contains("REDACTED_CANARY"));
    assert_eq!(rest.events.len(), 1);
    assert_eq!(rest.events[0].provider, None);
    assert_eq!(rest.events[0].tokens.total(), 13);
    assert_eq!(rest.cursor.byte_offset, file.metadata()?.len());
    Ok(())
}

fn definition(root: &Path, id: &str, body: &str) -> ResultTest {
    let dir = root.join("integrations").join(id);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("manifest.json"), body)?;
    Ok(())
}

// Covers: R-MAN-1 R-MAN-2 R-MAN-3 R-DISC-1
#[test]
fn discovery_rejects_traversal_collisions_commands_and_symlinks_individually() -> ResultTest {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    assert_eq!(
        Registry::discover(root).tools(),
        Registry::builtin().tools()
    );
    definition(root, "fourth", FOURTH)?;
    definition(root, "mismatch", FOURTH)?;
    definition(root, "codex", &FOURTH.replace("fourth", "codex"))?;
    for (id, key, v) in [
        ("asset", "icon", json!("../logo.png")),
        ("url", "icon", json!("https://example.org/x.png")),
        ("command", "exec", json!("sh")),
        (
            "script",
            "icon",
            json!("data:image/svg+xml,<svg onload=alert(1)>"),
        ),
        ("root", "dirs", json!(["/"])),
        ("badptr", "fields", json!({"model":"{{call()}}"})),
    ] {
        let mut def: Value = serde_json::from_str(FOURTH)?;
        def["id"] = json!(id);
        def[key] = v;
        definition(root, id, &def.to_string())?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        let mut def: Value = serde_json::from_str(FOURTH)?;
        def["id"] = json!("linked");
        def["icon"] = json!("logo.png");
        definition(root, "linked", &def.to_string())?;
        fs::write(root.join("outside"), b"CANARY")?;
        symlink(
            root.join("outside"),
            root.join("integrations/linked/logo.png"),
        )?;
    }
    let reg = Registry::discover(root);
    for id in [
        "mismatch", "codex", "asset", "url", "command", "script", "root", "badptr",
    ] {
        assert!(reg.rejected().contains(&id.to_owned()), "{id}");
    }
    #[cfg(unix)]
    assert!(reg.rejected().contains(&"linked".to_owned()));
    assert!(reg.tools().contains(&Tool::Codex));
    assert!(reg.tools().contains(&"fourth".parse()?));
    assert_eq!(reg.tools().len(), Registry::builtin().tools().len() + 1);
    Ok(())
}

proptest! {
 // Covers: R-INT-1 R-HIST-2 INV-2
 #[test]
 fn valid_uninstalled_ids_survive_wire_roundtrip(s in "[a-z][a-z0-9_]{0,63}"){
   let t:Tool=serde_json::from_value(json!(s)).map_err(|e|TestCaseError::fail(e.to_string()))?;
   prop_assert_eq!(t.as_str(),&s);
   prop_assert_eq!(serde_json::to_value(t).ok(),Some(json!(s)));
 }
}

// Covers: R-INT-3 R-CAT-2 R-VIEW-1
#[test]
fn dashboard_and_scanner_have_no_parallel_closed_tool_lists() -> ResultTest {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for rel in [
        "crates/hub/src/api/overview.rs",
        "crates/hub/src/api/attribution.rs",
        "crates/cli/src/scanner.rs",
        "crates/core/src/config/policy.rs",
        "web/src/pages/OverviewPage.tsx",
        "web/src/pages/AttributionPage.tsx",
        "web/src/lib/format.ts",
    ] {
        let src = fs::read_to_string(root.join(rel))?;
        let production = src.split("#[cfg(test)]").next().ok_or("source")?;
        for banned in [
            "claude_code_nanodollars",
            "antigravity_nanodollars",
            "codex_nanodollars",
            "const ALL_TOOLS",
            "Tool::ClaudeCode",
            "Tool::Antigravity",
            "Tool::Codex",
            "claude_code:",
            "antigravity:",
        ] {
            assert!(!production.contains(banned), "{rel} duplicates {banned}");
        }
    }
    Ok(())
}

// Covers: R-INT-9
#[test]
fn collection_and_inventory_have_no_provider_account_workers() -> ResultTest {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for file in [
        "cli/src/commands/agent.rs",
        "cli/src/commands/hub.rs",
        "agent/src/lib.rs",
        "integrations/src/registry.rs",
    ] {
        let source = fs::read_to_string(crates.join(file))?;
        for retired in [
            "account::worker",
            "account_inventory",
            "mod accounts;",
            "providers::PROVIDERS",
            "poll_due(",
            "SystemVault",
        ] {
            assert!(
                !source.contains(retired),
                "{file} still references {retired}"
            );
        }
    }
    Ok(())
}
