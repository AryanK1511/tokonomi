//! https://platform.claude.com/docs/en/manage-claude/usage-cost-analytics-api

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("anthropic"),
    name: "Anthropic",
    color: "#B55930",
    logo: include_bytes!("logo.png"),
    access: "Console Admin or Enterprise analytics key · organization usage",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let url = format!(
        "https://api.anthropic.com/v1/organizations/analytics/usage?starting_at={}&ending_at={}",
        ctx.start, ctx.now
    );
    let response = ctx.request(
        &url,
        Auth::ApiKey,
        &[
            ("anthropic-version", "2026-10-21"),
            ("anthropic-beta", "analytics-usage-cost-2026-08-24"),
        ],
        None,
    )?;
    if response["has_more"] != false || !response["next_page"].is_null() {
        return Err(PollError::Invalid);
    }
    // No grouping or time buckets were requested, so at most one organization row is valid.
    let total = match rows(&response["data"])? {
        [] => 0,
        [row] => {
            let parse = |key: &str| {
                row[key]
                    .as_str()
                    .and_then(|s| s.parse().ok())
                    .ok_or(PollError::Invalid)
            };
            ctx.validate_window(parse("starting_at")?, parse("ending_at")?)?;
            integer(&row["usage"]["total_tokens"])?
        }
        _ => return Err(PollError::Invalid),
    };
    Ok(vec![ctx.monthly(
        "Organization usage",
        "tokens",
        total.to_string(),
    )])
}
