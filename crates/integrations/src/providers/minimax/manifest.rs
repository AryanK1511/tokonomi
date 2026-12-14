//! https://platform.minimax.io/docs/api-reference/admin/account/balance

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("minimax"),
    name: "MiniMax",
    color: "#C62850",
    logo: include_bytes!("logo.png"),
    access: "Admin key · balance and vouchers",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.get("https://api.minimax.io/v1/admin/balance", Auth::Bearer)?;
    let unit = currency(&response["currency"])?;
    let mut items = vec![measurement(
        "Available",
        unit,
        decimal(&response["available_amount"])?,
    )];
    for (key, label) in [
        ("cash_balance", "Cash balance"),
        ("voucher_balance", "Voucher balance"),
        ("overdraft_limit", "Overdraft limit"),
        ("owed_amount", "Owed"),
    ] {
        if !response[key].is_null() {
            items.push(measurement(label, unit, decimal(&response[key])?));
        }
    }
    Ok(items)
}
