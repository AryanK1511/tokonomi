use std::collections::BTreeMap;

use jiff::Timestamp;

use tokonomi_core::model::{
    ParseWarning, TokenCounts, Tool, UsageEvent, compute_event_id, normalize_event,
};
use tokonomi_core::protobuf::{WireValue, read_field, read_varint, varint_to_i64, varint_warning};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AntigravityRowContext {
    pub row_idx: i64,
    pub fallback_session_id: String,
    pub summary_is_subagent: bool,
    pub summary_parent_id: Option<String>,
    pub fallback_timestamp: Timestamp,
}

pub fn extract_step_indices(gen_metadata_blob: &[u8]) -> Result<Vec<i64>, ParseWarning> {
    let mut pos = 0;
    let mut indices = Vec::new();
    while pos < gen_metadata_blob.len() {
        let (field_num, value) = read_field(gen_metadata_blob, &mut pos)?;
        if field_num == 2 {
            match value {
                WireValue::Varint(v) => indices.push(varint_to_i64(v)),
                WireValue::Bytes(packed) => {
                    let mut p = 0;
                    while p < packed.len() {
                        let v = read_varint(packed, &mut p).map_err(varint_warning)?;
                        indices.push(varint_to_i64(v));
                    }
                }
                _ => {}
            }
        }
    }
    Ok(indices)
}

fn decode_proto_timestamp(blob: &[u8]) -> Option<Timestamp> {
    let mut pos = 0;
    let mut seconds: Option<i64> = None;
    let mut nanos: u32 = 0;
    while pos < blob.len() {
        let (field_num, value) = read_field(blob, &mut pos).ok()?;
        match (field_num, value) {
            (1, WireValue::Varint(v)) => seconds = Some(varint_to_i64(v)),
            (2, WireValue::Varint(v)) => {
                nanos = u32::try_from(v).ok()?;
            }
            _ => {}
        }
    }
    let secs = seconds?;
    if nanos >= 1_000_000_000 {
        return None;
    }
    Timestamp::new(secs, i32::try_from(nanos).ok()?).ok()
}

pub fn decode_step_timestamp(step_metadata_blob: &[u8]) -> Option<Timestamp> {
    let mut pos = 0;
    let mut created: Option<Timestamp> = None;
    let mut completed: Option<Timestamp> = None;
    while pos < step_metadata_blob.len() {
        let (field_num, value) = read_field(step_metadata_blob, &mut pos).ok()?;
        if let WireValue::Bytes(sub) = value {
            match field_num {
                1 => created = decode_proto_timestamp(sub),
                8 => completed = decode_proto_timestamp(sub),
                _ => {}
            }
        }
    }
    completed.or(created)
}

#[derive(Default)]
struct DecodedUsage {
    input_tokens: Option<u64>,
    total_output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    response_id: Option<String>,
    non_thinking_output_tokens: Option<u64>,
    thinking_tokens: Option<u64>,
}

fn decode_usage(blob: &[u8]) -> Result<DecodedUsage, ParseWarning> {
    let mut pos = 0;
    let mut usage = DecodedUsage::default();
    while pos < blob.len() {
        let (field_num, value) = read_field(blob, &mut pos)?;
        match (field_num, value) {
            (2, WireValue::Varint(v)) => usage.input_tokens = Some(v),
            (3, WireValue::Varint(v)) => usage.total_output_tokens = Some(v),
            (5, WireValue::Varint(v)) => usage.cache_read_tokens = Some(v),
            (7, WireValue::Bytes(b)) => {
                if let Ok(s) = std::str::from_utf8(b) {
                    usage.response_id = Some(s.to_owned());
                }
            }
            (9, WireValue::Varint(v)) => usage.non_thinking_output_tokens = Some(v),
            (10, WireValue::Varint(v)) => usage.thinking_tokens = Some(v),
            _ => {}
        }
    }
    Ok(usage)
}

fn decode_kv_entry(blob: &[u8]) -> Result<Option<(String, String)>, ParseWarning> {
    let mut pos = 0;
    let mut key: Option<String> = None;
    let mut val: Option<String> = None;
    while pos < blob.len() {
        let (field_num, value) = read_field(blob, &mut pos)?;
        if let WireValue::Bytes(b) = value
            && let Ok(s) = std::str::from_utf8(b)
        {
            match field_num {
                1 => key = Some(s.to_owned()),
                2 => val = Some(s.to_owned()),
                _ => {}
            }
        }
    }
    Ok(key.map(|k| (k, val.unwrap_or_default())))
}

pub fn parse_gen_metadata_blob(
    gen_metadata_blob: &[u8],
    resolved_timestamp: Option<Timestamp>,
    ctx: &AntigravityRowContext,
) -> Result<Option<UsageEvent>, ParseWarning> {
    let mut pos = 0;
    let mut inner_blob: Option<&[u8]> = None;
    while pos < gen_metadata_blob.len() {
        let (field_num, value) = read_field(gen_metadata_blob, &mut pos)?;
        if field_num == 1
            && let WireValue::Bytes(b) = value
        {
            inner_blob = Some(b);
        }
    }

    let Some(f1) = inner_blob else {
        return Ok(None);
    };

    let mut f1_pos = 0;
    let mut model_enum_num: Option<u64> = None;
    let mut usage: Option<DecodedUsage> = None;
    let mut model_str: Option<String> = None;
    let mut kv: BTreeMap<String, String> = BTreeMap::new();

    while f1_pos < f1.len() {
        let (field_num, value) = read_field(f1, &mut f1_pos)?;
        match (field_num, value) {
            (3, WireValue::Varint(v)) => model_enum_num = Some(v),
            (4, WireValue::Bytes(b)) => usage = Some(decode_usage(b)?),
            (19, WireValue::Bytes(b)) => {
                if let Ok(s) = std::str::from_utf8(b)
                    && !s.is_empty()
                {
                    model_str = Some(s.to_owned());
                }
            }
            (20, WireValue::Bytes(b)) => {
                if let Some((k, v)) = decode_kv_entry(b)? {
                    kv.insert(k, v);
                }
            }
            _ => {}
        }
    }

    let Some(usage) = usage else {
        return Ok(None);
    };

    let thinking_tokens = usage.thinking_tokens.unwrap_or(0);
    let output_tokens = match usage.non_thinking_output_tokens {
        Some(v) => v,
        None => usage
            .total_output_tokens
            .unwrap_or(0)
            .saturating_sub(thinking_tokens),
    };
    let tokens = TokenCounts {
        input_tokens: usage.input_tokens.unwrap_or(0),
        output_tokens,
        thinking_tokens,
        cache_read_tokens: usage.cache_read_tokens.unwrap_or(0),
        cache_write_5m_tokens: 0,
        cache_write_1h_tokens: 0,
    };

    if tokens.is_zero() {
        return Ok(None);
    }

    let model = model_str
        .or_else(|| kv.get("model_enum").filter(|s| !s.is_empty()).cloned())
        .or_else(|| model_enum_num.map(|n| format!("model-{n}")))
        .unwrap_or_else(|| "unknown".to_owned());

    let cascade_id = kv.get("cascade_id").filter(|s| !s.is_empty()).cloned();
    let root_cascade_id = kv.get("root_cascade_id").filter(|s| !s.is_empty()).cloned();

    let session_id = cascade_id
        .clone()
        .unwrap_or_else(|| ctx.fallback_session_id.clone());

    let native_key = kv
        .get("request_id")
        .filter(|s| !s.is_empty())
        .cloned()
        .or_else(|| usage.response_id.filter(|s| !s.is_empty()))
        .unwrap_or_else(|| format!("idx:{}", ctx.row_idx));

    let cascade_differs = match (&cascade_id, &root_cascade_id) {
        (Some(c), Some(r)) => c != r,
        _ => false,
    };
    let is_subagent = ctx.summary_is_subagent || cascade_differs;
    let parent_session_id = if cascade_differs {
        root_cascade_id.clone()
    } else {
        ctx.summary_parent_id.clone().filter(|s| !s.is_empty())
    };
    let subagent_id = if is_subagent {
        cascade_id.or_else(|| {
            if ctx.fallback_session_id.is_empty() {
                None
            } else {
                Some(ctx.fallback_session_id.clone())
            }
        })
    } else {
        None
    };

    let event = UsageEvent {
        provider: None,
        billing_observed_us: None,
        actual_spend_nanodollars: None,
        response_hash: (!native_key.starts_with("idx:"))
            .then(|| compute_event_id(Tool::Antigravity, "", &native_key)),
        event_id: compute_event_id(Tool::Antigravity, &session_id, &native_key),
        tool: Tool::Antigravity,
        model,
        session_id,
        is_subagent,
        subagent_id,
        timestamp: resolved_timestamp.unwrap_or(ctx.fallback_timestamp),
        tokens,
        project: None,
        parent_session_id,
    };

    Ok(normalize_event(event))
}
