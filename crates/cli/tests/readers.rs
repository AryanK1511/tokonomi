use rusqlite::Connection;
use serde_json::{Value, json};
use std::fs;
use std::io::Write;
use std::path::Path;
use tokonomi_cli::{config::resolve_sources, scanner::scan_sources};
use tokonomi_core::model::UsageEvent;
use tokonomi_integrations::config::parse_tokonomi_config;
use tokonomi_store::TokonomiStore;

type TestResult = Result<(), Box<dyn std::error::Error>>;

fn scan(
    home: &Path,
    store: &mut TokonomiStore,
) -> Result<Vec<UsageEvent>, Box<dyn std::error::Error>> {
    let sources = resolve_sources(&parse_tokonomi_config("{}")?.sources, home);
    scan_sources(store, &sources)?;
    let once = store.list_local_unsynced_events(99)?;
    scan_sources(store, &sources)?;
    assert_eq!(store.list_local_unsynced_events(99)?, once);
    Ok(once)
}

fn check_compressed_copy(home: &Path, original: &Path, expected: &[UsageEvent]) -> TestResult {
    let packed = tokonomi_core::trace::encode_chunk(&fs::read(original)?)?;
    let mut name = original.as_os_str().to_owned();
    name.push(".1.zst");
    fs::write(name, packed.compressed)?;
    // A fresh store must get the same result even after the original disappears.
    fs::remove_file(original)?;
    let events = scan(home, &mut TokonomiStore::open_in_memory()?)?;
    assert_eq!(events, expected, "rotated {}", original.display());
    Ok(())
}

fn buckets(e: &UsageEvent) -> [u64; 6] {
    let t = e.tokens;
    [
        t.input_tokens,
        t.output_tokens,
        t.thinking_tokens,
        t.cache_read_tokens,
        t.cache_write_5m_tokens,
        t.cache_write_1h_tokens,
    ]
}

// Covers: R-INT-7 R-DISC-1 R-INT-4 INV-1 INV-2 INV-5
#[test]
fn real_roots_disjoint_buckets_checkpoints_and_mirror_rejection() -> TestResult {
    let fixtures: Vec<Value> = serde_json::from_str(include_str!("fixtures/local_sources.json"))?;
    for case in fixtures {
        let home = tempfile::tempdir()?;
        let path = home.path().join(case["path"].as_str().ok_or("path")?);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        let mut partial = TokonomiStore::open_in_memory()?;
        if let Some(rows) = case["rows"].as_array() {
            let mut file = fs::File::create(&path)?;
            writeln!(file, "{}", rows[0])?;
            assert!(scan(home.path(), &mut partial)?.is_empty());
            for row in &rows[1..] {
                writeln!(file, "{row}")?;
            }
            write!(file, "{{\"unfinished\":")?;
        } else {
            fs::write(&path, case["snapshot"].to_string())?;
        }
        let incremental = scan(home.path(), &mut partial)?;
        let full = scan(home.path(), &mut TokonomiStore::open_in_memory()?)?;
        assert_eq!(full, incremental, "{}", case["tool"]);
        assert_eq!(full.len(), 1, "{}", case["tool"]);
        let e = &full[0];
        assert_eq!(e.tool.as_str(), case["tool"]);
        assert_eq!(e.session_id, "s");
        assert_eq!(e.timestamp.as_millisecond(), 1767225601000);
        assert_eq!(e.model, "m");
        assert_eq!(json!(e.provider), case["provider"]);
        assert_eq!(json!(buckets(e)), case["tokens"], "{}", case["tool"]);
        assert!(!e.is_subagent);
        if e.tool.as_str() == "grok_build" {
            let body = fs::read_to_string(&path)?
                .replace("00:00:00Z", "00:00:03Z")
                .replace("00:00:01Z", "00:00:04Z");
            fs::write(&path, body)?;
            assert_eq!(scan(home.path(), &mut partial)?.len(), 2);
        }
    }
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-INT-7 R-DISC-2 INV-5
#[test]
fn mutable_opencode_and_kilo_sqlite_assistant_snapshots_update_existing_identity() -> TestResult {
    for (id, relative) in [
        ("opencode", ".local/share/opencode/opencode.db"),
        ("kilo_code", ".local/share/kilo/kilo.db"),
    ] {
        let home = tempfile::tempdir()?;
        let path = home.path().join(relative);
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        let db = Connection::open(&path)?;
        db.execute_batch("CREATE TABLE message(id TEXT PRIMARY KEY,session_id TEXT,time_updated INTEGER,data TEXT);INSERT INTO message VALUES('noise','s',1,'{}'),('bad','s',2,'{');")?;
        let mut store = TokonomiStore::open_in_memory()?;
        assert!(scan(home.path(), &mut store)?.is_empty());
        let mut key = None;
        for output in [10, 11] {
            let data = json!({"role":"assistant","modelID":"m","providerID":"openrouter","time":{"created":1767225601000_i64},"path":{"cwd":"/work"},"tokens":{"input":33,"output":output,"reasoning":2,"cache":{"read":7,"write":3}}});
            db.execute(
                "INSERT OR REPLACE INTO message VALUES('msg','s',3,?1)",
                [data.to_string()],
            )?;
            let events = scan(home.path(), &mut store)?;
            assert_eq!(events.len(), 1, "{id}");
            let e = &events[0];
            assert_eq!(e.tool.as_str(), id);
            assert_eq!(e.timestamp.as_millisecond(), 1767225601000);
            assert_eq!(e.model, "m");
            assert_eq!(e.provider.as_deref(), Some("openrouter"));
            assert_eq!(e.project.as_deref(), Some("/work"));
            assert_eq!(buckets(e), [33, output, 2, 7, 3, 0]);
            assert_eq!(&e.event_id, key.get_or_insert_with(|| e.event_id.clone()));
        }
        drop(db);
        check_compressed_copy(home.path(), &path, &store.list_local_unsynced_events(99)?)?;
    }
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-INT-7 R-INT-4
#[test]
fn goose_ledger_excludes_reconciliation_and_openclaw_mirrors_collapse() -> TestResult {
    for (path,sql,total) in [
 (".local/share/goose/sessions/sessions.db","CREATE TABLE usage_ledger(id INTEGER PRIMARY KEY,session_id TEXT,created_timestamp INTEGER,model TEXT,input_tokens INTEGER,output_tokens INTEGER,total_tokens INTEGER,cache_read_tokens INTEGER,cache_write_tokens INTEGER);
 INSERT INTO usage_ledger VALUES(1,'s',1767225601,'m',8,3,11,2,1),(2,'s',1767225601,NULL,1000,0,1000,0,0);",11),
 (".openclaw/agents/main/agent/openclaw-agent.sqlite",r#"CREATE TABLE transcript_events(session_id TEXT,seq INTEGER,event_json TEXT,created_at INTEGER);
 INSERT INTO transcript_events VALUES('s',1,'{"type":"message","id":"m","message":{"role":"assistant","timestamp":1767225601000,"provider":"p","model":"m","usage":{"input":8,"output":3}}}',1767225601),('s',2,'{}',1767225601);"#,11)
 ]{
 let temp=tempfile::tempdir()?;
 let db=temp.path().join(path);fs::create_dir_all(db.parent().ok_or("parent")?)?;
 Connection::open(&db)?.execute_batch(sql)?;
 let events=scan(temp.path(),&mut TokonomiStore::open_in_memory()?)?;
 assert_eq!(events.len(),1,"{path}");
 assert_eq!(events[0].tokens.total(),total);
 assert_eq!(events[0].timestamp.as_millisecond(),1767225601000);
 check_compressed_copy(temp.path(), &db, &events)?;
 }
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-INT-7 R-INT-4
#[test]
fn vscode_task_snapshots_distinguish_cached_input_by_format() -> TestResult {
    for (extension, tool, input) in [
        ("saoudrizwan.claude-dev", "cline", 8),
        ("rooveterinaryinc.roo-cline", "roo_code", 5),
        ("kilocode.kilo-code", "kilo_code", 5),
    ] {
        let temp = tempfile::tempdir()?;
        let path = temp
            .path()
            .join("Library/Application Support/Code/User/globalStorage")
            .join(extension)
            .join("tasks/s/ui_messages.json");
        fs::create_dir_all(path.parent().ok_or("parent")?)?;
        let row = json!({"type":"say","say":"api_req_started","ts":1767225601000_i64,"modelInfo":{"providerId":"anthropic","modelId":"m"},"text":json!({"tokensIn":8,"tokensOut":3,"cacheReads":2,"cacheWrites":1}).to_string()});
        fs::write(&path,json!([row,{"type":"say","say":"api_req_started","text":"bad"},{"type":"ask","text":"REDACTED"}]).to_string())?;
        let events = scan(temp.path(), &mut TokonomiStore::open_in_memory()?)?;
        assert_eq!(events.len(), 1, "{extension}");
        assert_eq!(events[0].tool.as_str(), tool);
        assert_eq!(buckets(&events[0]), [input, 3, 0, 2, 1, 0]);
        assert_eq!(events[0].model, "m");
        check_compressed_copy(temp.path(), &path, &events)?;
    }
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-INT-7 R-INT-4
#[test]
fn hermes_only_counts_measured_api_calls_with_session_context() -> TestResult {
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join(".hermes/logs");
    fs::create_dir_all(&dir)?;
    fs::write(
        dir.join("agent.log"),
        "2026-11-05 16:38:13,024 INFO [s] agent.conversation_loop: API call #3: model=m provider=anthropic in=8 out=3 total=11 latency=1.1s cache=2/8 (25%) write=1 id=msg_redacted\n2026-11-05 16:38:13,024 INFO [s] agent.conversation_loop: API call #4: model=m provider=anthropic in=? out=? usage=unavailable\n",
    )?;
    let events = scan(temp.path(), &mut TokonomiStore::open_in_memory()?)?;
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].session_id, "s");
    assert_eq!(buckets(&events[0]), [5, 3, 0, 2, 1, 0]);
    assert_eq!(events[0].provider.as_deref(), Some("anthropic"));
    check_compressed_copy(temp.path(), &dir.join("agent.log"), &events)?;
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-INT-7 R-INT-4
#[test]
fn warp_counts_only_individual_generation_metadata() -> TestResult {
    // warp-proto-apis c70916a6, Task.messages.request_metadata. Second row has two spans.
    let temp = tempfile::tempdir()?;
    let dir = temp.path().join(".local/state/warp-terminal");
    fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("warp.sqlite"))?;
    db.execute_batch("CREATE TABLE agent_tasks(conversation_id TEXT,task_id TEXT,task BLOB);
 INSERT INTO agent_tasks VALUES
 ('s','root',X'0a04726f6f742a690a016d5a04726f6f746a017272060883f2d6ca06f201520a240a100a060880f2d6ca0612060883f2d6ca061a100a060880f2d6ca0612060881f2d6ca0612280a260a0d7072696d6172795f6167656e7412150a130a056861696b75120a0a0808081003180220012001'),
 ('aggregate','root',X'0a04726f6f742a7b0a016d5a04726f6f746a017272060883f2d6ca06f201640a360a100a060880f2d6ca0612060883f2d6ca061a100a060880f2d6ca0612060881f2d6ca061a100a060881f2d6ca0612060882f2d6ca0612280a260a0d7072696d6172795f6167656e7412150a130a056861696b75120a0a0808081003180220012001');")?;
    let events = scan(temp.path(), &mut TokonomiStore::open_in_memory()?)?;
    assert_eq!(events.len(), 1);
    let event = &events[0];
    assert_eq!(
        (event.session_id.as_str(), event.model.as_str()),
        ("s", "haiku")
    );
    assert_eq!(event.timestamp.as_second(), 1767225603);
    assert_eq!(buckets(event), [8, 3, 0, 2, 1, 0]);
    drop(db);
    check_compressed_copy(temp.path(), &dir.join("warp.sqlite"), &events)?;
    Ok(())
}

// Covers: R-INT-8 R-BILL-1 INV-2
#[test]
fn opencode_switches_provider_and_model_per_response_without_inventing_charges() -> TestResult {
    use tokonomi_core::model::{Tool, compute_event_id};
    let home = tempfile::tempdir()?;
    let dir = home.path().join(".local/share/opencode/storage/message/s");
    fs::create_dir_all(&dir)?;
    let mut store = TokonomiStore::open_in_memory()?;
    for (id, model) in [
        (
            "a",
            json!({"modelID":"claude-sonnet-4","providerID":"anthropic"}),
        ),
        (
            "b",
            json!({"model":{"id":"gpt-5","providerID":"openrouter"}}),
        ),
        ("c", json!({"modelID":"claude-sonnet-4"})),
        (
            "d",
            json!({"modelID":"gpt-5","providerID":"https://user:secret@host/api"}),
        ),
    ] {
        let mut data = json!({"id":id,"sessionID":"s","role":"assistant","time":{"created":1767225601000_i64},"tokens":{"input":10,"output":5},"cost":12.5});
        for (key, value) in model.as_object().ok_or("model fields")? {
            data[key] = value.clone();
        }
        fs::write(dir.join(format!("{id}.json")), data.to_string())?;
    }
    let events = scan(home.path(), &mut store)?;
    assert_eq!(events.len(), 4);
    let tool: Tool = serde_json::from_value(json!("opencode"))?;
    for (id, provider, model) in [
        ("a", Some("anthropic"), "claude-sonnet-4"),
        ("b", Some("openrouter"), "gpt-5"),
        ("c", None, "claude-sonnet-4"),
        ("d", None, "gpt-5"),
    ] {
        let event = events
            .iter()
            .find(|e| e.event_id == compute_event_id(tool, "s", id))
            .ok_or("response identity")?;
        assert_eq!(event.provider.as_deref(), provider);
        assert_eq!(event.model, model);
        assert_eq!(event.actual_spend_nanodollars, None);
    }
    Ok(())
}

// Covers: R-CL-2 R-AGNT-13 R-STOR-3 INV-2
#[test]
fn claude_nested_session_uses_parent_path_only_for_distinct_child_ids() -> TestResult {
    use tokonomi_core::model::{Tool, compute_event_id};
    let home = tempfile::tempdir()?;
    let dir = home.path().join(".claude/projects/work/parent/subagents");
    fs::create_dir_all(&dir)?;
    for (file, session) in [("worker", "child"), ("inline", "parent")] {
        let data = json!({"type":"assistant","sessionId":session,"agentId":file,"requestId":"req","message":{"id":file,"model":"claude-opus-4","usage":{"input_tokens":3,"output_tokens":4}}});
        fs::write(dir.join(format!("{file}.jsonl")), format!("{data}\n"))?;
    }
    let events = scan(home.path(), &mut TokonomiStore::open_in_memory()?)?;
    assert_eq!(events.len(), 2);
    for (file, session, parent) in [
        ("worker", "child", Some("parent")),
        ("inline", "parent", None),
    ] {
        let e = events
            .iter()
            .find(|e| e.session_id == session)
            .ok_or("session")?;
        assert!(e.is_subagent);
        assert_eq!(e.subagent_id.as_deref(), Some(file));
        assert_eq!(e.parent_session_id.as_deref(), parent);
        assert_eq!(
            e.event_id,
            compute_event_id(Tool::ClaudeCode, session, &format!("{file}:req"))
        );
    }
    Ok(())
}

// Covers: R-INT-10 R-INT-11 R-INT-12
#[test]
fn archived_snapshots_and_line_logs_match_each_live_reader() -> TestResult {
    let fixtures: Vec<Value> = serde_json::from_str(include_str!("fixtures/local_sources.json"))?;
    let mut missing = Vec::new();
    for case in fixtures {
        let home = tempfile::tempdir()?;
        let path = home
            .path()
            .join(case["path"].as_str().ok_or("missing path")?);
        fs::create_dir_all(path.parent().ok_or("missing parent")?)?;
        if let Some(rows) = case["rows"].as_array() {
            let mut file = fs::File::create(&path)?;
            for row in rows {
                writeln!(file, "{row}")?;
            }
        } else {
            fs::write(&path, case["snapshot"].to_string())?;
        }
        let live = scan(home.path(), &mut TokonomiStore::open_in_memory()?)?;
        assert_eq!(live.len(), 1, "{}", case["tool"]);
        let packed = tokonomi_core::trace::encode_chunk(&fs::read(&path)?)?;
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".2026-01-02.zst");
        fs::write(rotated, packed.compressed)?;
        assert_eq!(
            scan(home.path(), &mut TokonomiStore::open_in_memory()?)?,
            live
        );
        fs::remove_file(path)?;
        if scan(home.path(), &mut TokonomiStore::open_in_memory()?)? != live {
            missing.push(case["tool"].clone());
        }
    }
    assert!(missing.is_empty(), "history differs for {missing:?}");
    Ok(())
}
