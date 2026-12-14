//! https://developers.openai.com/api/reference/resources/admin/subresources/organization/subresources/usage/methods/completions

use crate::account::*;
use tokonomi_core::model::Tool;

pub(crate) const MANIFEST: Provider = Provider {
    id: Tool::literal("openai"),
    name: "OpenAI",
    color: "#0B8C77",
    logo: include_bytes!("logo.png"),
    access: "Admin API key · organization completions",
    scope: "",
    fetch,
};

fn seconds(v: &serde_json::Value) -> Result<jiff::Timestamp, PollError> {
    jiff::Timestamp::from_second(v.as_i64().ok_or(PollError::Invalid)?)
        .map_err(|_| PollError::Invalid)
}

fn fetch(ctx: &Context<'_>) -> PollResult {
    let url = format!(
        "https://api.openai.com/v1/organization/usage/completions?start_time={}&end_time={}&bucket_width=1d&limit=31",
        ctx.start.as_second(),
        ctx.now.as_second()
    );
    let response = ctx.get(&url, Auth::Bearer)?;
    if response["has_more"] != false || !response["next_page"].is_null() {
        return Err(PollError::Invalid);
    }
    let mut total = 0u128;
    let mut days = std::collections::BTreeSet::new();
    for bucket in rows(&response["data"])? {
        let start = seconds(&bucket["start_time"])?;
        let end = seconds(&bucket["end_time"])?;
        ctx.validate_window(start, end)?;
        if !days.insert(start)
            || start.as_second() % 86400 != 0
            || end.as_second() - start.as_second() > 86400
        {
            return Err(PollError::Invalid);
        }
        for result in rows(&bucket["results"])? {
            // input_tokens already includes cached inputs.
            total += u128::from(integer(&result["input_tokens"])?)
                + u128::from(integer(&result["output_tokens"])?);
        }
    }
    Ok(vec![ctx.monthly(
        "Organization completions",
        "tokens",
        total.to_string(),
    )])
}
