//! https://docs.fireworks.ai/api-reference/query-usage-costs

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("fireworks"),
    name: "Fireworks AI",
    color: "#683BC6",
    logo: include_bytes!("logo.png"),
    access: "Administrator API key · rated usage subtotal",
    scope: "Account ID",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let url = format!(
        "https://api.fireworks.ai/v1/accounts/{}/usageCosts:query",
        ctx.scope
    );
    let body = serde_json::json!({
        "startTime": ctx.start.to_string(),
        "endTime": ctx.now.to_string(),
        "scope": "ACCOUNT",
        "groupBy": ["DAY"]
    });
    let response = ctx.post(&url, Auth::Bearer, body)?;
    let subtotal = &response["subtotal"];
    let unit = currency(&subtotal["currencyCode"])?;
    let whole = subtotal["units"]
        .as_str()
        .ok_or(PollError::Invalid)?
        .parse::<u64>()
        .map_err(|_| PollError::Invalid)?;
    let fraction = if subtotal.get("nanos").is_none() {
        0
    } else {
        integer(&subtotal["nanos"])?
    };
    if fraction >= 1_000_000_000 {
        return Err(PollError::Invalid);
    }
    let value = u128::from(whole) * 1_000_000_000 + u128::from(fraction);
    Ok(vec![ctx.monthly("Rated usage", unit, format_nanos(value))])
}
