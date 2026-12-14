//! https://cursor.com/docs/account/teams/admin-api

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("cursor"),
    name: "Cursor",
    color: "#4C5263",
    logo: include_bytes!("logo.png"),
    access: "Team Admin API key · team token usage",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let mut total = 0u128;
    let mut count = 0u64;
    let mut declared = None;
    let mut measured = false;
    // Bound the work for one team and reject truncated or moving result sets.
    for page in 1..=60 {
        let body = serde_json::json!({
            "startDate": ctx.start.as_millisecond(),
            "endDate": ctx.now.as_millisecond(),
            "product": "cursor",
            "page": page,
            "pageSize": 1000
        });
        let response = ctx.post(
            "https://api.cursor.com/teams/filtered-usage-events",
            Auth::Basic,
            body,
        )?;
        if let Some(current) = response["pagination"].get("currentPage")
            && integer(current)? != page
        {
            return Err(PollError::Invalid);
        }
        let expected = integer(&response["totalUsageEventsCount"])?;
        if declared.replace(expected).is_some_and(|n| n != expected) {
            return Err(PollError::Invalid);
        }
        for row in rows(&response["usageEvents"])? {
            let stamp = &row["timestamp"];
            let millis = stamp
                .as_i64()
                .or_else(|| stamp.as_str()?.parse().ok())
                .ok_or(PollError::Invalid)?;
            if !(ctx.start.as_millisecond()..=ctx.now.as_millisecond()).contains(&millis)
                || row["product"] != "cursor"
                || !row["isTokenBasedCall"].is_boolean()
            {
                return Err(PollError::Invalid);
            }
            count += 1;
            if row["isTokenBasedCall"] == false {
                continue;
            }
            let usage = &row["tokenUsage"];
            for bucket in [
                "inputTokens",
                "outputTokens",
                "cacheWriteTokens",
                "cacheReadTokens",
            ] {
                total += u128::from(integer(&usage[bucket])?);
            }
            measured = true;
        }
        if response["pagination"]["hasNextPage"] == false {
            if count != expected || (count > 0 && !measured) {
                return Err(PollError::Invalid);
            }
            return Ok(vec![ctx.monthly("Team usage", "tokens", total.to_string())]);
        }
        if response["pagination"]["hasNextPage"] != true {
            return Err(PollError::Invalid);
        }
    }
    Err(PollError::Unavailable)
}
