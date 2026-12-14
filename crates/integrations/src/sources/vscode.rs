use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

use std::collections::BTreeMap;

fn event(
    tool: Tool,
    session: &str,
    v: &Value,
    sequence: &mut BTreeMap<i64, usize>,
    gross: bool,
) -> Option<UsageEvent> {
    if v["type"] != "say" || v["say"] != "api_req_started" {
        return None;
    }
    let ts = v["ts"].as_i64()?;
    let occurrence = sequence.entry(ts).or_default();
    let key = format!("{ts}:{occurrence}");
    *occurrence += 1;
    let u: Value = serde_json::from_str(text(&v["text"])?).ok()?;
    let model = &v["modelInfo"];
    let provider = text(&model["providerId"]);
    let input = count(&u["tokensIn"])?;
    let read = optional(&u["cacheReads"])?;
    let write = optional(&u["cacheWrites"])?;
    // Roo and Kilo switched non-OpenAI providers from net to inclusive counts in November 2025.
    let includes_cache =
        gross && (ts >= 1_762_041_600_000 || provider.is_some_and(|s| s.starts_with("openai")));
    let input = if includes_cache {
        net_input(input, read, write)?
    } else {
        input
    };
    let buckets = tokens(input, count(&u["tokensOut"])?, read, write, 0);
    let mut event = measured(
        tool,
        session,
        &key,
        text(&model["modelId"])?,
        time_ms(&v["ts"])?,
        buckets,
    )?;
    event.provider = provider.map(str::to_owned);
    Some(event)
}

pub(crate) fn tasks(
    tool: Tool,
    path: &Path,
    saved: Option<&SourceCursor>,
    gross: bool,
) -> ReadResult {
    crate::reader::snapshot(path, saved, |v| {
        let session = path.parent()?.file_name()?.to_str()?;
        let mut sequence = BTreeMap::new();
        Some(
            v.as_array()?
                .iter()
                .filter_map(|row| event(tool, session, row, &mut sequence, gross))
                .collect(),
        )
    })
}
