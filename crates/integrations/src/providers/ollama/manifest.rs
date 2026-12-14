//! https://docs.ollama.com/api/balance

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("ollama"),
    name: "Ollama",
    color: "#505560",
    logo: include_bytes!("logo.png"),
    access: "Cloud API key · included and purchased balances",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get("https://ollama.com/api/balance", Auth::Bearer)?;
    let mut balances = Vec::new();
    for (field, key, label) in [
        ("included", "balance_usd", "Included balance"),
        ("included", "allowance_usd", "Allowance"),
        ("purchased", "balance_usd", "Purchased balance"),
    ] {
        let row = &response[field];
        if !row[key].is_null() {
            let mut item = measurement(label, "USD", decimal(&row[key])?);
            item.reset_at = reset(&row["period"]["until"])?;
            balances.push(item);
        }
    }
    Ok(balances)
}
