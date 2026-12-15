use rusqlite::Connection;
use tempfile::TempDir;
use tokonomi_core::model::Tool;
use tokonomi_integrations::read_antigravity_conversation_db;

fn push_varint(buf: &mut Vec<u8>, mut val: u64) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        buf.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn push_varint_field(buf: &mut Vec<u8>, field_num: u64, val: u64) {
    push_varint(buf, field_num << 3);
    push_varint(buf, val);
}

fn push_bytes_field(buf: &mut Vec<u8>, field_num: u64, payload: &[u8]) {
    push_varint(buf, (field_num << 3) | 2);
    push_varint(buf, payload.len() as u64);
    buf.extend_from_slice(payload);
}

fn push_kv_entry(buf: &mut Vec<u8>, field_num: u64, k: &str, v: &str) {
    let mut entry = Vec::new();
    push_bytes_field(&mut entry, 1, k.as_bytes());
    push_bytes_field(&mut entry, 2, v.as_bytes());
    push_bytes_field(buf, field_num, &entry);
}

fn make_gen_blob(step_idx: u64, input: u64, out_vis: u64, think: u64, req_id: &str) -> Vec<u8> {
    let mut usage = Vec::new();
    push_varint_field(&mut usage, 1, 1532);
    if input > 0 || out_vis > 0 || think > 0 {
        push_varint_field(&mut usage, 2, input);
        push_varint_field(&mut usage, 3, out_vis + think);
        push_varint_field(&mut usage, 9, out_vis);
        push_varint_field(&mut usage, 10, think);
    }

    let mut f1 = Vec::new();
    push_varint_field(&mut f1, 3, 1532);
    push_bytes_field(&mut f1, 4, &usage);
    push_bytes_field(&mut f1, 19, b"gemini-4-neon");
    push_kv_entry(&mut f1, 20, "cascade_id", "conv-ag-1");
    push_kv_entry(&mut f1, 20, "root_cascade_id", "conv-ag-1");
    push_kv_entry(&mut f1, 20, "request_id", req_id);

    let mut top = Vec::new();
    let mut packed = Vec::new();
    push_varint(&mut packed, step_idx);
    push_bytes_field(&mut top, 2, &packed);
    push_bytes_field(&mut top, 1, &f1);
    top
}

fn make_step_blob(completed_secs: u64) -> Vec<u8> {
    let mut ts = Vec::new();
    push_varint_field(&mut ts, 1, completed_secs);
    let mut step = Vec::new();
    push_bytes_field(&mut step, 8, &ts);
    step
}

// Covers: R-AG-5 R-STOR-5
#[test]
fn antigravity_reader_reads_readonly_incrementally_by_idx() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = TempDir::new()?;
    let conv_dir = dir.path().join("conversations");
    std::fs::create_dir_all(&conv_dir)?;
    let db_path = conv_dir.join("conv-ag-1.db");
    let summaries_path = dir.path().join("conversation_summaries.db");

    {
        let scon = Connection::open(&summaries_path)?;
        scon.execute_batch(
            "CREATE TABLE conversation_summaries (
                conversation_id TEXT PRIMARY KEY,
                last_modified_time DATETIME NOT NULL,
                parent_conversation_id TEXT NOT NULL DEFAULT '',
                nesting_depth INTEGER NOT NULL DEFAULT 0
            );",
        )?;
        scon.execute(
            "INSERT INTO conversation_summaries VALUES (?1, ?2, ?3, ?4)",
            ("conv-ag-1", "2026-12-09T15:00:00Z", "parent-conv-0", 1i64),
        )?;
    }

    {
        let con = Connection::open(&db_path)?;
        con.execute_batch(
            "CREATE TABLE steps (idx INTEGER PRIMARY KEY, metadata BLOB);
             CREATE TABLE gen_metadata (idx INTEGER PRIMARY KEY, data BLOB, size INTEGER NOT NULL DEFAULT 0);",
        )?;
        con.execute(
            "INSERT INTO steps (idx, metadata) VALUES (?1, ?2)",
            (1i64, make_step_blob(1_796_580_900)),
        )?;
        con.execute(
            "INSERT INTO steps (idx, metadata) VALUES (?1, ?2)",
            (2i64, make_step_blob(1_796_580_950)),
        )?;
        con.execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
            (0i64, make_gen_blob(1, 500, 100, 50, "req-0")),
        )?;
        con.execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
            (1i64, make_gen_blob(1, 0, 0, 0, "req-empty")),
        )?;
        con.execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
            (2i64, make_gen_blob(2, 700, 200, 80, "req-2")),
        )?;
    }

    let res1 = read_antigravity_conversation_db(&db_path, Some(&summaries_path), None)?;
    assert_eq!(res1.events.len(), 2);
    assert_eq!(res1.next_row_idx, 2);
    assert_eq!(res1.events[0].tool, Tool::Antigravity);
    assert!(res1.events[0].is_subagent);
    assert_eq!(
        res1.events[0].parent_session_id.as_deref(),
        Some("parent-conv-0")
    );
    assert_eq!(res1.events[0].tokens.input_tokens, 500);
    assert_eq!(res1.events[0].timestamp.as_second(), 1_796_580_900);
    assert_eq!(res1.events[1].tokens.input_tokens, 700);
    assert_eq!(res1.events[1].timestamp.as_second(), 1_796_580_950);

    let res2 =
        read_antigravity_conversation_db(&db_path, Some(&summaries_path), Some(res1.next_row_idx))?;
    assert!(res2.events.is_empty());
    assert_eq!(res2.next_row_idx, 2);

    {
        let con = Connection::open(&db_path)?;
        con.execute(
            "INSERT INTO steps (idx, metadata) VALUES (?1, ?2)",
            (3i64, make_step_blob(1_796_581_000)),
        )?;
        con.execute(
            "INSERT INTO gen_metadata (idx, data) VALUES (?1, ?2)",
            (3i64, make_gen_blob(3, 900, 300, 120, "req-3")),
        )?;
    }

    let res3 =
        read_antigravity_conversation_db(&db_path, Some(&summaries_path), Some(res2.next_row_idx))?;
    assert_eq!(res3.events.len(), 1);
    assert_eq!(res3.next_row_idx, 3);
    assert_eq!(res3.events[0].tokens.input_tokens, 900);
    Ok(())
}

// Covers: R-INT-10 R-INT-11
#[test]
fn compressed_antigravity_database_preserves_conversation_and_row_identity()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let db = dir.path().join("conversation.db");
    let zipped = dir.path().join("conversation.db.zst");
    {
        let conn = Connection::open(&db)?;
        conn.execute_batch("CREATE TABLE steps(idx INTEGER PRIMARY KEY,metadata BLOB);
                            CREATE TABLE gen_metadata(idx INTEGER PRIMARY KEY,data BLOB,size INTEGER DEFAULT 0);")?;
        conn.execute(
            "INSERT INTO steps VALUES (1,?1)",
            [make_step_blob(1_796_580_900)],
        )?;
        conn.execute(
            "INSERT INTO gen_metadata(idx,data) VALUES (1,?1)",
            [make_gen_blob(1, 15, 4, 3, "req-1")],
        )?;
    }
    let registry = tokonomi_integrations::registry::Registry::builtin();
    let live = registry
        .read(Tool::Antigravity, &db, None)?
        .ok_or("missing live batch")?;
    assert_eq!(live.events.len(), 1);
    std::fs::write(
        &zipped,
        tokonomi_core::trace::encode_chunk(&std::fs::read(&db)?)?.compressed,
    )?;
    std::fs::remove_file(db)?;
    let snapshot = registry
        .read(Tool::Antigravity, &zipped, None)?
        .ok_or("missing archived batch")?;
    assert_eq!(snapshot.events, live.events);
    assert!(
        registry
            .read(Tool::Antigravity, &zipped, Some(&snapshot.cursor))?
            .is_none()
    );
    Ok(())
}
