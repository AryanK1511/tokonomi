//! https://docs.grok.com/developers/rest-api-reference/management/billing

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("xai"),
    name: "xAI",
    color: "#514D5F",
    logo: include_bytes!("logo.png"),
    access: "Management key · team prepaid balance",
    scope: "Team ID",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get(
        &format!(
            "https://management-api.x.ai/v1/billing/teams/{}/prepaid/balance",
            ctx.scope
        ),
        Auth::Bearer,
    )?;
    let cents = response["total"]["val"]
        .as_str()
        .ok_or(PollError::Invalid)?
        .parse::<i64>()
        .map_err(|_| PollError::Invalid)?;
    // This API reports credit as a negative number of cents.
    let label = if cents > 0 {
        "Prepaid deficit"
    } else {
        "Prepaid balance"
    };
    Ok(vec![measurement(
        label,
        "USD",
        format_nanos(u128::from(cents.unsigned_abs()) * 10_000_000),
    )])
}
