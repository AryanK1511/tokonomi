use crate::reader::ReadResult;
use crate::sources::usage::*;
use jiff::Timestamp;
use std::path::Path;
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::SourceCursor;

use tokonomi_core::protobuf::{WireValue, read_field};

struct Message<'a>(&'a [u8]);

impl<'a> Message<'a> {
    fn bytes(&self, tag: u64) -> Option<Vec<Self>> {
        let mut found = Vec::new();
        let mut pos = 0;
        while pos < self.0.len() {
            let (index, wire) = read_field(self.0, &mut pos).ok()?;
            if tag == index {
                let WireValue::Bytes(b) = wire else {
                    return None;
                };
                found.push(Self(b));
            }
        }
        Some(found)
    }
    fn one(&self, tag: u64) -> Option<Self> {
        let mut fields = self.bytes(tag)?;
        if fields.len() != 1 {
            return None;
        }
        fields.pop()
    }
    fn string(&self, tag: u64) -> Option<&'a str> {
        std::str::from_utf8(self.one(tag)?.0)
            .ok()
            .filter(|s| !s.is_empty())
    }
    fn number(&self, tag: u64) -> Option<u64> {
        let mut pos = 0;
        while pos < self.0.len() {
            let (index, wire) = read_field(self.0, &mut pos).ok()?;
            if index == tag {
                let WireValue::Varint(n) = wire else {
                    return None;
                };
                return Some(n);
            }
        }
        Some(0)
    }
}

// Task.messages[].request_metadata in warp-proto-apis, multi_agent/v1/task.proto.
// Multiple generation spans or multiple model charges represent an aggregate.
fn response(tool: Tool, session: &str, msg: Message<'_>) -> Option<UsageEvent> {
    let md = msg.one(30)?;
    if md.number(3)? != 0 || md.number(4)? > 1 || md.one(1)?.bytes(3)?.len() != 1 {
        return None;
    }
    let charge = md.one(2)?.one(1)?.one(2)?;
    if !charge.bytes(3)?.is_empty() {
        return None;
    }
    let mut models = Vec::new();
    for field in [1, 2, 7] {
        models.extend(charge.bytes(field)?);
    }
    let [entry] = models.as_slice() else {
        return None;
    };
    let model = entry.string(1)?;
    let usage = entry.one(2)?.one(1)?;
    let buckets = tokens(
        usage.number(1)?,
        usage.number(2)?,
        usage.number(3)?,
        usage.number(4)?,
        0,
    );
    let stamp = msg.one(14)?;
    let at = Timestamp::new(
        i64::try_from(stamp.number(1)?).ok()?,
        i32::try_from(stamp.number(2)?).ok()?,
    )
    .ok()?;
    measured(
        tool,
        session,
        msg.string(13).or_else(|| msg.string(1))?,
        model,
        at,
        buckets,
    )
}

pub(crate) fn read(tool: Tool, path: &Path, saved: Option<&SourceCursor>) -> ReadResult {
    crate::reader::database(path, saved, |db| {
        let mut query = db.prepare(
            "SELECT conversation_id,task FROM agent_tasks ORDER BY conversation_id,task_id",
        )?;
        let mut events = Vec::new();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            if let (Ok(id), Ok(bytes)) = (row.get::<_, String>(0), row.get_ref(1)?.as_blob())
                && let Some(messages) = Message(bytes).bytes(5)
            {
                events.extend(messages.into_iter().filter_map(|m| response(tool, &id, m)));
            }
        }
        Ok(events)
    })
}
