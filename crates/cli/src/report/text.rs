use std::fmt::Write as _;

use tokonomi_core::billing::SubscriptionTotals;
use tokonomi_core::pricing::format_usd_from_nanodollars;

use crate::report::breakdown::LocalJsonReport;

fn format_roi_bps(roi_bps: Option<u64>) -> String {
    match roi_bps {
        Some(bps) => {
            let whole = bps / 10_000;
            let hundredths = (bps % 10_000) / 100;
            format!("{whole}.{hundredths:02}x")
        }
        None => "n/a".to_owned(),
    }
}

fn subscription_line(totals: &SubscriptionTotals, included: bool) -> String {
    let price = totals
        .effective_cost_nanodollars
        .map_or_else(|| "n/a".to_owned(), format_usd_from_nanodollars);
    let value = totals.api_value_nanodollars.map_or_else(
        || "n/a".to_owned(),
        |n| format_usd_from_nanodollars(n.into()),
    );
    let ratio = if included {
        format!("ROI {}", format_roi_bps(totals.roi_bps))
    } else {
        "Excluded from ROI".to_owned()
    };
    format!("Effective cost {price} | API-equivalent value {value} | {ratio}")
}

pub(crate) fn render_text_report(report: &LocalJsonReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Tokonomi Local Summary");
    let _ = writeln!(
        out,
        "{} tokens ({} events) | API-equivalent value {}",
        report.total_token_count, report.total_events, report.total_cost_usd,
    );
    let _ = writeln!(
        out,
        "Actual spend {} | Estimated API spend {}",
        report.actual_spend_usd.as_deref().unwrap_or("n/a"),
        report.estimated_api_spend_usd.as_deref().unwrap_or("n/a"),
    );
    let _ = writeln!(out);

    for row in &report.breakdowns {
        let _ = writeln!(
            out,
            "{}  {} tokens (in={} out={} think={} cache_read={} cache_w5m={} cache_w1h={}) | API-equivalent value {}",
            row.key,
            row.total_tokens,
            row.tokens.input_tokens,
            row.tokens.output_tokens,
            row.tokens.thinking_tokens,
            row.tokens.cache_read_tokens,
            row.tokens.cache_write_5m_tokens,
            row.tokens.cache_write_1h_tokens,
            row.cost_usd,
        );
    }

    for (model, count) in &report.auto_review_estimates {
        let unit = if *count == 1 { "event" } else { "events" };
        let _ = writeln!(
            out,
            "Estimated API-equivalent value for {count} codex-auto-review {unit} using {model} rates."
        );
    }
    if !report.unpriced_models.is_empty() {
        let _ = writeln!(
            out,
            "{} unpriced events for models {}",
            report.unpriced_events,
            report.unpriced_models.join(", ")
        );
    }

    let _ = writeln!(
        out,
        "\nSubscriptions for {} ({}){}",
        report.month,
        report.time_zone,
        if report.is_current_month {
            " to date"
        } else {
            ""
        },
    );
    for plan in &report.subscriptions {
        let _ = writeln!(
            out,
            "{} ({}/{})  {}",
            plan.id,
            plan.provider,
            plan.plan,
            subscription_line(&plan.totals, plan.include_in_roi),
        );
    }
    let _ = writeln!(out, "Overall  {}", subscription_line(&report.overall, true));
    out
}
