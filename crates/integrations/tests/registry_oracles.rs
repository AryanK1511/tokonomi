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
// Covers: R-INT-1
#[test]
fn valid_uninstalled_ids_survive_wire_roundtrip(s in "[a-z][a-z0-9_]{0,63}"){
   let t:Tool=serde_json::from_value(json!(s)).map_err(|e|TestCaseError::fail(e.to_string()))?;
   prop_assert_eq!(t.as_str(),&s);
   prop_assert_eq!(serde_json::to_value(t).ok(),Some(json!(s)));
 }
}

// Covers: R-INT-3
#[test]
fn dashboard_and_scanner_have_no_parallel_closed_tool_lists() -> ResultTest {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for rel in [
        "crates/hub/src/api/overview.rs",
        "crates/hub/src/api/attribution.rs",
        "crates/agent/src/scanner.rs",
        "crates/core/src/config/policy.rs",
        "web/src/pages/OverviewPage.tsx",
        "web/src/pages/AnalyticsPage.tsx",
        "web/src/pages/ProjectsPage.tsx",
        "web/src/components/activity/Breakdown.tsx",
        "web/src/components/charts/tool-series.ts",
        "web/src/components/sessions/SessionRows.tsx",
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

// Covers: R-INT-8 R-CX-1 R-CX-4 R-CX-5
#[test]
fn codex_carries_turn_metadata_across_checkpoint_without_importing_plans() -> ResultTest {
    let prefix = concat!(
        r#"{"type":"session_meta","payload":{"id":"child","model_provider":"openai","source":{"subagent":{"thread_spawn":{"parent_thread_id":"parent","agent_nickname":"Scout"}}}}}"#,
        "\n",
        r#"{"type":"turn_context","payload":{"model":"gpt-5"}}"#,
        "\n",
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"team"},"info":{"last_token_usage":{"input_tokens":8}}}}"#,
        "\n",
        r#"{"type":"turn_context","payload":{"model":"other","model_provider":"openrouter"}}"#,
        "\n",
    );
    let suffix = concat!(
        r#"{"type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":2}}}}"#,
        "\n",
        r#"{"type":"event_msg","payload":{"type":"token_count","rate_limits":{"plan_type":"private@example.com"},"info":{"last_token_usage":{"input_tokens":7}}}}"#,
        "\n",
    );
    let full = format!("{prefix}{suffix}");
    let events = parse_codex_bytes(full.as_bytes(), 0, CodexCheckpoint::default()).events;
    let mut partial = parse_codex_bytes(prefix.as_bytes(), 0, CodexCheckpoint::default());
    partial
        .events
        .extend(parse_codex_bytes(full.as_bytes(), partial.next_offset, partial.checkpoint).events);
    assert_eq!(partial.events, events);
    assert_eq!(events.len(), 3);
    assert_eq!(events[0].provider.as_deref(), Some("openai"));
    assert_eq!(events[0].model, "gpt-5");
    for event in &events[1..] {
        assert_eq!(event.provider.as_deref(), Some("openrouter"));
        assert_eq!(event.model, "other");
    }
    for (seq, event) in events.iter().enumerate() {
        assert_eq!(
            event.event_id,
            compute_event_id(Tool::Codex, "child", &format!("seq:{seq}"))
        );
        assert!(event.is_subagent);
        assert_eq!(event.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(event.subagent_id.as_deref(), Some("Scout"));
        assert_eq!(event.actual_spend_nanodollars, None);
    }
    Ok(())
}

// Covers: R-BILL-1 R-INT-8
#[test]
fn claude_only_reports_explicit_response_charges_and_keeps_zero() -> ResultTest {
    let mut log = String::new();
    for (n,evidence) in [
        json!({"provider":"anthropic","billing_method":"api","actual_spend_nanodollars":0}),
        json!({"provider":"bedrock","billing_method":"api","actual_spend_nanodollars":136}),
        json!({"costUSD":5.0,"service_tier":"standard","plan":"private@example.com"}),
        json!({"provider":"https://user:password@example.com","billing_method":"custom","actual_spend_nanodollars":-10}),
    ].into_iter().enumerate() {
        let mut msg=evidence;
        msg["id"]=json!(format!("msg-{n}"));
        msg["model"]=json!("claude-opus-4");
        msg["usage"]=json!({"input_tokens":12});
        log.push_str(&format!("{}\n",json!({"type":"assistant","sessionId":"s","message":msg})));
    }
    let events = parse_claude_bytes(log.as_bytes(), 0, &ClaudeParseContext::default()).events;
    assert_eq!(events.len(), 4);
    for (e, provider, charge) in [(&events[0], "anthropic", 0), (&events[1], "bedrock", 136)] {
        assert_eq!(e.provider.as_deref(), Some(provider));
        assert_eq!(e.actual_spend_nanodollars, Some(charge));
    }
    for e in &events[2..] {
        assert_eq!(e.provider, None);
        assert_eq!(e.actual_spend_nanodollars, None);
    }
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-CL-2
#[test]
fn compressed_and_rotated_subagent_logs_preserve_usage_and_reject_unrelated_files() -> ResultTest {
    let dir = tempfile::tempdir()?;
    let sub = dir.path().join("parent/subagents");
    fs::create_dir_all(&sub)?;
    let registry = Registry::builtin();
    let tool = Tool::ClaudeCode;
    for name in [
        "notes.txt.zst",
        "agent.jsonl.zip",
        "agent.jsonl.0",
        "agent.jsonl.gz.2",
        "agent.jsonl.bak",
        "agent.jsonl.1.tar.gz",
    ] {
        assert!(!registry.accepts(tool, &sub.join(name)), "{name}");
    }
    let plain = sub.join("agent-child.jsonl");
    fs::write(
        &plain,
        concat!(
            r#"{"type":"assistant","sessionId":"child","requestId":"r1","timestamp":"2026-02-11T00:00:00Z","message":{"id":"m1","model":"claude-opus-4","actual_spend_nanodollars":120,"usage":{"input_tokens":7,"output_tokens":3}}}"#,
            "\n"
        ),
    )?;
    let expected = registry
        .read(tool, &plain, None)?
        .ok_or("missing plain log")?;
    assert_eq!(expected.events.len(), 1);
    assert!(expected.events[0].is_subagent);
    assert_eq!(expected.events[0].actual_spend_nanodollars, Some(120));
    for name in [
        "agent-child.jsonl.2",
        "agent-child.jsonl.2026-02-11",
        "agent-child.jsonl.gz",
        "agent-child.jsonl.1.gz",
    ] {
        let path = sub.join(name);
        if name.ends_with(".gz") {
            fs::write(&path, include_bytes!("fixtures/claude/subagent.jsonl.gz"))?;
        } else {
            fs::copy(&plain, &path)?;
        }
        let actual = registry.read(tool, &path, None)?.ok_or("missing history")?;
        assert_eq!(actual.events, expected.events, "{name}");
        assert!(registry.read(tool, &path, Some(&actual.cursor))?.is_none());
    }
    Ok(())
}

// Covers: R-PLAN-6 R-DISC-8
#[test]
fn completed_codex_archive_backfills_limits_once_without_replaying_usage() -> ResultTest {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("rollout.jsonl.zst");
    let log = concat!(
        r#"{"type":"session_meta","payload":{"id":"s"}}"#,
        "\n",
        r#"{"type":"turn_context","payload":{"model":"gpt-5"}}"#,
        "\n",
        r#"{"timestamp":"2026-01-01T00:00:00Z","type":"event_msg","payload":{"type":"token_count","info":{"last_token_usage":{"input_tokens":10,"output_tokens":5,"total_tokens":15}},"rate_limits":{"primary":{"window_minutes":300,"used_percent":41.25,"resets_at":1767229200}}}}"#,
        "\n"
    );
    fs::write(
        &path,
        tokonomi_core::trace::encode_chunk(log.as_bytes())?.compressed,
    )?;
    let registry = Registry::builtin();
    let initial = registry
        .read(Tool::Codex, &path, None)?
        .ok_or("initial scan")?;
    assert_eq!(initial.events.len(), 1);
    let mut saved = initial.cursor;
    let mut checkpoint: Value =
        serde_json::from_str(saved.checkpoint_json.as_deref().ok_or("checkpoint")?)?;
    assert_eq!(checkpoint["identity_version"], 2);
    checkpoint
        .as_object_mut()
        .ok_or("object")?
        .remove("limits_scanned");
    saved.checkpoint_json = Some(checkpoint.to_string());
    let backfill = registry
        .read(Tool::Codex, &path, Some(&saved))?
        .ok_or("missing backfill")?;
    assert!(backfill.events.is_empty());
    assert_eq!(backfill.cursor.byte_offset, saved.byte_offset);
    assert_eq!(backfill.limits.len(), 1);
    assert_eq!(backfill.limits[0].used_bps, 4125);
    assert!(
        registry
            .read(Tool::Codex, &path, Some(&backfill.cursor))?
            .is_none()
    );

    let replacement = log.replace("41.25", "55").replace("00:00:00Z", "00:01:00Z");
    fs::remove_file(&path)?;
    fs::write(
        &path,
        tokonomi_core::trace::encode_chunk(replacement.as_bytes())?.compressed,
    )?;
    let updated = registry
        .read(Tool::Codex, &path, Some(&backfill.cursor))?
        .ok_or("replacement archive skipped")?;
    assert_eq!(updated.events.len(), 1);
    assert_eq!(updated.limits[0].used_bps, 5500);
    Ok(())
}
