//! https://docs.factory.com/api-reference/analytics

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("droid"),
    name: "Droid",
    color: "#B65317",
    logo: &[],
    access: "Factory Enterprise API key · personal credits",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let url = format!(
        "https://api.factory.ai/api/v1/analytics/cost/me/query?queryKey=headline_daily&startDate={}-01&endDate={}",
        ctx.month,
        ctx.now.strftime("%F")
    );
    let response = ctx.get(&url, Auth::Bearer)?;
    let total = sum_values(
        ctx.daily_rows(&response["data"])?
            .iter()
            .map(|row| nanos(&row["fsc"])),
    )?;
    Ok(vec![ctx.monthly(
        "Factory credits used",
        "FSC",
        format_nanos(total),
    )])
}
