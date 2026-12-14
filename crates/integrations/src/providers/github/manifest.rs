//! https://docs.github.com/en/rest/billing/usage

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("github"),
    name: "GitHub Copilot",
    color: "#333A4F",
    logo: include_bytes!("logo.png"),
    access: "Personal access token with Plan read access · net AI credits",
    scope: "GitHub username",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let year = ctx.start.strftime("%Y").to_string();
    let month = ctx
        .start
        .strftime("%m")
        .to_string()
        .parse::<u64>()
        .map_err(|_| PollError::Invalid)?;
    let url = format!(
        "https://api.github.com/users/{}/settings/billing/ai_credit/usage?year={year}&month={month}",
        ctx.scope
    );
    let response = ctx.request(
        &url,
        Auth::Bearer,
        &[
            ("X-GitHub-Api-Version", "2026-03-10"),
            ("Accept", "application/vnd.github+json"),
            ("User-Agent", "Tokonomi"),
        ],
        None,
    )?;
    if integer(&response["timePeriod"]["month"])? != month
        || integer(&response["timePeriod"]["year"])?.to_string() != year
    {
        return Err(PollError::Invalid);
    }
    let total = sum_values(rows(&response["usageItems"])?.iter().map(|row| {
        if row["unitType"] != "ai-credits" {
            return Err(PollError::Invalid);
        }
        nanos(&row["netQuantity"])
    }))?;
    Ok(vec![ctx.monthly(
        "Net AI credits",
        "credits",
        format_nanos(total),
    )])
}
