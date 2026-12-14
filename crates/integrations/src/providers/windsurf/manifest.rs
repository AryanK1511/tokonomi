//! https://docs.windsurf.com/windsurf/accounts/api-reference/get-team-credit-balance

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("windsurf"),
    name: "Windsurf",
    color: "#05736D",
    logo: include_bytes!("logo.png"),
    access: "Enterprise service key · team credit balance",
    scope: "",
    fetch,
};

fn fetch(ctx: &Context<'_>) -> PollResult {
    let response = ctx.post(
        "https://server.codeium.com/api/v1/GetTeamCreditBalance",
        Auth::ServiceKey,
        serde_json::json!({"service_key":ctx.secret}),
    )?;
    let reset_at = reset(&response["billingCycleEnd"])?;
    let mut credits = Vec::new();
    for (key, label) in [
        ("addOnCreditsAvailable", "Add-on credits available"),
        ("addOnCreditsUsed", "Add-on credits used"),
        ("promptCreditsPerSeat", "Prompt credits per seat"),
    ] {
        if !response[key].is_null() {
            let mut item = measurement(label, "credits", integer(&response[key])?.to_string());
            item.reset_at.clone_from(&reset_at);
            credits.push(item);
        }
    }
    Ok(credits)
}
