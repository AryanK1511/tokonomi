//! https://github.com/zai-org/zai-coding-plugins/blob/main/plugins/glm-plan-usage/skills/usage-query-skill/scripts/query-usage.mjs

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("zai"),
    name: "Z.ai",
    color: "#47516F",
    logo: include_bytes!("logo.png"),
    access: "GLM Coding Plan key · token quota",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get("https://api.z.ai/api/monitor/usage/quota/limit", Auth::Raw)?;
    let mut items = Vec::new();
    for row in rows(&response["data"]["limits"])? {
        if row["type"] != "TOKENS_LIMIT" {
            continue;
        }
        let value = nanos(&row["percentage"])?;
        if value > 100_000_000_000 {
            return Err(PollError::Invalid);
        }
        let mut item = measurement("Token quota used", "%", format_nanos(value));
        if let Some(ms) = row["nextResetTime"].as_i64() {
            item.reset_at = Some(
                jiff::Timestamp::from_millisecond(ms)
                    .map_err(|_| PollError::Invalid)?
                    .to_string(),
            );
        }
        items.push(item);
    }
    Ok(items)
}
