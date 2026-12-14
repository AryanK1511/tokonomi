//! https://openrouter.ai/docs/api/api-reference/api-keys/get-current-key

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("openrouter"),
    name: "OpenRouter",
    color: "#414681",
    logo: include_bytes!("logo.png"),
    access: "API key · limits and usage",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get("https://openrouter.ai/api/v1/key", Auth::Bearer)?;
    let data = &response["data"];
    let mut measurements = vec![measurement("Key usage", "USD", decimal(&data["usage"])?)];
    if !data["usage_monthly"].is_null() {
        measurements.push(ctx.monthly("Key usage", "USD", decimal(&data["usage_monthly"])?));
    }
    for (key, label) in [("limit", "Limit"), ("limit_remaining", "Remaining")] {
        if !data[key].is_null() {
            let mut item = measurement(label, "USD", decimal(&data[key])?);
            item.reset_interval = data["limit_reset"]
                .as_str()
                .filter(|v| matches!(*v, "daily" | "weekly" | "monthly"))
                .map(str::to_owned);
            measurements.push(item);
        }
    }
    Ok(measurements)
}
