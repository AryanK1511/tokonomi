//! https://api-docs.deepseek.com/api/get-user-balance/

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("deepseek"),
    name: "DeepSeek",
    color: "#4D6BFE",
    logo: include_bytes!("logo.png"),
    access: "API key · balances",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get("https://api.deepseek.com/user/balance", Auth::Bearer)?;
    let mut balances = Vec::new();
    for row in rows(&response["balance_infos"])? {
        let unit = currency(&row["currency"])?;
        balances.push(measurement(
            "Balance",
            unit,
            decimal(&row["total_balance"])?,
        ));
        for (key, label) in [
            ("granted_balance", "Granted"),
            ("topped_up_balance", "Prepaid"),
        ] {
            if !row[key].is_null() {
                balances.push(measurement(label, unit, decimal(&row[key])?));
            }
        }
    }
    Ok(balances)
}
