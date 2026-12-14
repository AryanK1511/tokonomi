//! https://github.com/togethercomputer/together-py/blob/main/src/together/resources/organization/usage/costs.py

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("together"),
    name: "Together AI",
    color: "#3F52BB",
    logo: include_bytes!("logo.png"),
    access: "Project API key · itemized usage costs",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let url = format!(
        "https://api.together.ai/v1/billing/usage?month={}&granularity=day&limit=31",
        ctx.month
    );
    let response = ctx.get(&url, Auth::Bearer)?;
    if !response["next_cursor"].is_null() {
        return Err(PollError::Invalid);
    }
    let total = sum_values(ctx.daily_rows(&response["data"])?.iter().map(|day| {
        sum_values(
            rows(&day["line_items"])?
                .iter()
                .map(|row| nanos(&row["cost"])),
        )
    }))?;
    Ok(vec![ctx.monthly(
        "Project usage",
        "USD",
        format_nanos(total),
    )])
}
