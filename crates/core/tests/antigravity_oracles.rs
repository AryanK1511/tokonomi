use jiff::Timestamp;
use tokonomi_core::model::Tool;
use tokonomi_integrations::parsers::antigravity::{
    AntigravityRowContext, decode_step_timestamp, extract_step_indices, parse_gen_metadata_blob,
};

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

fn build_gen_metadata_blob(
    step_indices: &[u64],
    model_str: Option<&str>,
    usage_fields: &[(u64, u64)],
    response_id: Option<&str>,
    kv_pairs: &[(&str, &str)],
) -> Vec<u8> {
    let mut usage = Vec::new();
    for &(fn_num, val) in usage_fields {
        push_varint_field(&mut usage, fn_num, val);
    }
    if let Some(rid) = response_id {
        push_bytes_field(&mut usage, 7, rid.as_bytes());
    }

    let mut f1 = Vec::new();
    push_varint_field(&mut f1, 3, 1532);
    push_bytes_field(&mut f1, 4, &usage);
    if let Some(m) = model_str {
        push_bytes_field(&mut f1, 19, m.as_bytes());
    }
    for &(k, v) in kv_pairs {
        push_kv_entry(&mut f1, 20, k, v);
    }

    let mut top = Vec::new();
    if !step_indices.is_empty() {
        let mut packed = Vec::new();
        for &idx in step_indices {
            push_varint(&mut packed, idx);
        }
        push_bytes_field(&mut top, 2, &packed);
    }
    push_bytes_field(&mut top, 1, &f1);
    top
}

fn build_step_metadata_blob(created_secs: Option<u64>, completed_secs: Option<u64>) -> Vec<u8> {
    let mut buf = Vec::new();
    if let Some(s) = created_secs {
        let mut ts = Vec::new();
        push_varint_field(&mut ts, 1, s);
        push_varint_field(&mut ts, 2, 0);
        push_bytes_field(&mut buf, 1, &ts);
    }
    if let Some(s) = completed_secs {
        let mut ts = Vec::new();
        push_varint_field(&mut ts, 1, s);
        push_varint_field(&mut ts, 2, 500_000_000);
        push_bytes_field(&mut buf, 8, &ts);
    }
    buf
}

// Covers: R-AG-1 R-AG-2 R-AG-3
#[test]
fn antigravity_decodes_tokens_subagent_and_step_timestamps()
-> Result<(), Box<dyn std::error::Error>> {
    let blob = build_gen_metadata_blob(
        &[1, 2, 3],
        Some("gemini-4-neon"),
        &[
            (1, 1532),
            (2, 6985),
            (3, 2858),
            (5, 53136),
            (9, 501),
            (10, 2357),
        ],
        Some("resp-abc"),
        &[
            ("cascade_id", "conv-child"),
            ("root_cascade_id", "conv-root"),
            ("request_id", "traj-1-0"),
        ],
    );

    let steps = extract_step_indices(&blob).map_err(|w| w.message)?;
    assert_eq!(steps, vec![1, 2, 3]);

    let step_blob = build_step_metadata_blob(Some(1_796_580_882), Some(1_796_580_885));
    let ts = decode_step_timestamp(&step_blob).ok_or("missing timestamp")?;
    assert_eq!(ts.as_second(), 1_796_580_885);

    let step_blob_created_only = build_step_metadata_blob(Some(1_796_580_882), None);
    let ts_created = decode_step_timestamp(&step_blob_created_only).ok_or("missing created ts")?;
    assert_eq!(ts_created.as_second(), 1_796_580_882);

    let fallback_ts = Timestamp::from_second(1_796_000_000)
        .ok()
        .ok_or("invalid ts")?;
    let ctx = AntigravityRowContext {
        row_idx: 0,
        fallback_session_id: "db-stem".to_owned(),
        summary_is_subagent: false,
        summary_parent_id: None,
        fallback_timestamp: fallback_ts,
    };
    let ev = parse_gen_metadata_blob(&blob, Some(ts), &ctx)
        .map_err(|w| w.message)?
        .ok_or("expected UsageEvent")?;

    assert_eq!(ev.tool, Tool::Antigravity);
    assert_eq!(ev.model, "gemini-4-neon");
    assert_eq!(ev.session_id, "conv-child");
    assert!(ev.is_subagent);
    assert_eq!(ev.subagent_id.as_deref(), Some("conv-child"));
    assert_eq!(ev.timestamp, ts);
    assert_eq!(ev.tokens.input_tokens, 6985);
    assert_eq!(ev.tokens.cache_read_tokens, 53136);
    assert_eq!(ev.tokens.output_tokens, 501);
    assert_eq!(ev.tokens.thinking_tokens, 2357);
    assert_eq!(ev.tokens.cache_write_5m_tokens, 0);
    assert_eq!(ev.tokens.cache_write_1h_tokens, 0);

    let ev_fallback = parse_gen_metadata_blob(&blob, None, &ctx)
        .map_err(|w| w.message)?
        .ok_or("expected UsageEvent")?;
    assert_eq!(ev_fallback.timestamp, fallback_ts);
    Ok(())
}

// Covers: R-AG-4
#[test]
fn antigravity_ignores_empty_usage_and_warns_on_corrupt_protobuf()
-> Result<(), Box<dyn std::error::Error>> {
    let fallback_ts = Timestamp::from_second(1_796_000_000)
        .ok()
        .ok_or("invalid ts")?;
    let ctx = AntigravityRowContext {
        row_idx: 5,
        fallback_session_id: "db-empty".to_owned(),
        summary_is_subagent: false,
        summary_parent_id: None,
        fallback_timestamp: fallback_ts,
    };

    let empty_usage = build_gen_metadata_blob(&[0], Some("gemini-4-neon"), &[(1, 1535)], None, &[]);
    let parsed_empty = parse_gen_metadata_blob(&empty_usage, None, &ctx).map_err(|w| w.message)?;
    assert_eq!(parsed_empty, None);

    let corrupt: &[u8] = &[0x0A, 0xFF, 0xFF, 0xFF];
    let parsed_corrupt = parse_gen_metadata_blob(corrupt, None, &ctx);
    assert!(parsed_corrupt.is_err());
    Ok(())
}
