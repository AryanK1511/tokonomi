use crate::reader::ReadResult;
use crate::sources::usage::*;
use serde_json::Value;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

fn event(tool: Tool, path: &Path, v: &Value) -> Option<UsageEvent> {
    if v["type"] != "usage.record" || v["usageScope"] != "turn" {
        return None;
    }
    let agent = path.parent()?.file_name()?.to_str()?;
    if text(&v["agentId"])? != agent {
        return None;
    }
    let session = path.parent()?.parent()?.parent()?.file_name()?.to_str()?;
    let u = &v["usage"];
    let counts = tokens(
        optional(&u["inputOther"])?,
        optional(&u["output"])?,
        optional(&u["inputCacheRead"])?,
        optional(&u["inputCacheCreation"])?,
        0,
    );
    let at = time_ms(&v["time"])?;
    let model = text(&v["model"])?;
    // Session totals can be removed or rewritten before a recorded turn.
    let key = match &v["turnStep"] {
        Value::String(step) if !step.trim().is_empty() => format!("{agent}:{step}:{at}"),
        Value::Number(step) => format!("{agent}:{step}:{at}"),
        _ => format!("{agent}:{at}:{model}"),
    };
    let mut e = measured(tool, session, &key, model, at, counts)?;
    if agent != "main" {
        e.is_subagent = true;
        e.subagent_id = Some(agent.into());
    }
    Some(e)
}
pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::json_lines(path, saved, |_: &mut (), v, _, events| {
        events.extend(event(tool, path, v))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    // Covers: R-INT-7 R-INT-8
    #[test]
    fn simultaneous_turns_keep_distinct_native_steps()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("session/agents/main");
        fs::create_dir_all(&root)?;
        let file = root.join("wire.jsonl");
        let tool = "kimi_code".parse()?;
        let turn = r#"{"type":"usage.record","usageScope":"turn","time":1767225601000,"agentId":"main","model":"m","turnStep":1,"usage":{"output":3}}"#;
        let next = turn.replace("\"turnStep\":1", "\"turnStep\":2");
        fs::write(&file, format!("{turn}\n{next}\n"))?;
        let batch = read(tool, &file, None)?.ok_or("missing turns")?;
        assert_eq!(batch.events.len(), 2);
        assert_ne!(batch.events[0].event_id, batch.events[1].event_id);
        fs::write(&file, format!("{next}\n{turn}\n"))?;
        let reordered = read(tool, &file, None)?.ok_or("missing reordered turns")?;
        assert_eq!(batch.events[0].event_id, reordered.events[1].event_id);
        Ok(())
    }

    // Covers: R-INT-7 R-ST-3 INV-2 INV-5
    #[test]
    fn moving_a_turn_past_ignored_rows_preserves_its_identity()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let root = dir.path().join("session/agents/main");
        fs::create_dir_all(&root)?;
        let file = root.join("wire.jsonl");
        let tool = "kimi_code".parse()?;
        let turn = r#"{"type":"usage.record","usageScope":"turn","time":1767225601000,"agentId":"main","model":"m","usage":{"output":3}}"#;
        let total = turn.replace("turn", "session");
        fs::write(&file, format!("{total}\n{turn}\n"))?;
        let first = read(tool, &file, None)?.ok_or("missing first batch")?;
        assert_eq!(first.events.len(), 1);
        fs::write(&file, format!("{turn}\n"))?;
        let replay = read(tool, &file, Some(&first.cursor))?.ok_or("missing replay")?;
        assert_eq!(replay.events, first.events);
        Ok(())
    }
}
