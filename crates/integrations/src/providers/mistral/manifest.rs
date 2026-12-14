//! https://docs.mistral.ai/admin/admin-api/usage-metrics

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("mistral"),
    name: "Mistral AI",
    color: "#CF5412",
    logo: include_bytes!("logo.png"),
    access: "Admin key · monthly completion limit",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get("https://api.mistral.ai/v1/admin/spend-limit", Auth::ApiKey)?;
    let limits = &response["limits"];
    let unit = currency(&limits["currency"])?;
    let completion = &limits["completion"];
    let mut items = vec![ctx.monthly(
        "Completion usage",
        unit,
        decimal(&completion["total_usage"])?,
    )];
    if completion["no_monthly_limit"] == false {
        items.push(ctx.monthly("Monthly limit", unit, decimal(&completion["usage_limit"])?));
    }
    Ok(items)
}
