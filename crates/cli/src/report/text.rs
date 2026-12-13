use std::fmt::Write as _;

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

pub(crate) fn render_text_report(report: &LocalJsonReport) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Tokonomi Local Summary");
    let _ = writeln!(
        out,
        "Total: {} tokens ({} events) | API Cost: {} | Plan: {} | ROI: {}",
        report.total_token_count,
        report.total_events,
        report.total_cost_usd,
        report.plan_price_usd,
        format_roi_bps(report.roi_bps)
    );
    let _ = writeln!(out);

    for row in &report.breakdowns {
        let plan_str = row
            .plan_price_nanodollars
            .map_or_else(|| "n/a".to_owned(), format_usd_from_nanodollars);
        let _ = writeln!(
            out,
            "{}: {} tokens (in={} out={} think={} cache_read={} cache_w5m={} cache_w1h={}) | API Cost: {} | Plan: {} | ROI: {}",
            row.key,
            row.total_tokens,
            row.tokens.input_tokens,
            row.tokens.output_tokens,
            row.tokens.thinking_tokens,
            row.tokens.cache_read_tokens,
            row.tokens.cache_write_5m_tokens,
            row.tokens.cache_write_1h_tokens,
            row.cost_usd,
            plan_str,
            format_roi_bps(row.roi_bps),
        );
    }

    for (model, count) in &report.auto_review_estimates {
        let unit = if *count == 1 { "event" } else { "events" };
        let _ = writeln!(
            out,
            "Estimated API cost for {count} codex-auto-review {unit} using {model} rates."
        );
    }

    if !report.unpriced_models.is_empty() {
        let _ = writeln!(out);
        let _ = writeln!(
            out,
            "Warning: {} unpriced events for models: {}",
            report.unpriced_events,
            report.unpriced_models.join(", ")
        );
    }

    out
}
