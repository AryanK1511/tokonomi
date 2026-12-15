use std::fmt::Write as _;

use tokonomi_core::billing::SubscriptionTotals;
use tokonomi_core::pricing::format_usd_from_nanodollars;

use crate::report::breakdown::LocalJsonReport;

fn format_money(amount: Option<u128>) -> String {
    match amount {
        Some(n @ 1..10_000_000) => format!("$0.{n:09}").trim_end_matches('0').to_owned(),
        Some(n) => format_usd_from_nanodollars(n),
        None => "n/a".to_owned(),
    }
}

fn api_value(nanodollars: u64, unpriced: u64, events: u64) -> String {
    if unpriced > 0 && unpriced == events {
        return "n/a".to_owned();
    }
    let mut value = format_money(Some(nanodollars.into()));
    if unpriced > 0 {
        value.push_str(" (partial)");
    }
    value
}

fn plural(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
}

fn format_roi_bps(roi_bps: Option<u64>) -> String {
    let Some(bps) = roi_bps else {
        return "n/a".to_owned();
    };
    // The dashboard rounds exact half-hundredths to the nearest even digit.
    let mut hundredths = bps / 100;
    let remainder = bps % 100;
    if remainder > 50 || (remainder == 50 && hundredths % 2 == 1) {
        hundredths += 1;
    }
    format!("{}.{:02}×", hundredths / 100, hundredths % 100)
}

fn subscription_line(totals: &SubscriptionTotals, included: bool) -> String {
    let price = format_money(totals.effective_cost_nanodollars);
    let value = format_money(totals.api_value_nanodollars.map(u128::from));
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
        "{} token{} ({} event{}) | API-equivalent value {}",
        report.total_token_count,
        plural(report.total_token_count),
        report.total_events,
        plural(report.total_events),
        api_value(
            report.cost_nanodollars,
            report.unpriced_events,
            report.total_events
        ),
    );
    let _ = writeln!(
        out,
        "Actual spend {} | Estimated API spend {}",
        format_money(report.spend.actual_spend_nanodollars),
        format_money(report.spend.estimated_api_spend_nanodollars.map(u128::from)),
    );
    let _ = writeln!(out);

    for row in &report.breakdowns {
        let _ = writeln!(
            out,
            "{}  {} token{} (in={} out={} think={} cache_read={} cache_w5m={} cache_w1h={}) | API-equivalent value {}",
            row.key,
            row.total_tokens,
            plural(row.total_tokens),
            row.tokens.input_tokens,
            row.tokens.output_tokens,
            row.tokens.thinking_tokens,
            row.tokens.cache_read_tokens,
            row.tokens.cache_write_5m_tokens,
            row.tokens.cache_write_1h_tokens,
            api_value(row.cost_nanodollars, row.unpriced_events, row.event_count),
        );
    }

    for (model, count) in &report.auto_review_estimates {
        let _ = writeln!(
            out,
            "Estimated API-equivalent value for {count} codex-auto-review event{} using {model} rates.",
            plural(*count),
        );
    }
    if !report.unpriced_models.is_empty() {
        let _ = writeln!(
            out,
            "{} unpriced event{} for {}",
            report.unpriced_events,
            plural(report.unpriced_events),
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

#[cfg(test)]
mod tests {
    use super::format_roi_bps;
    use crate::cli::run_cli_with_fetcher;
    use crate::pricing_cache::{CatalogFetcher, FetchOutcome};
    use serde_json::{Value, json};
    use std::{fs, time::Duration};

    struct Offline;
    impl CatalogFetcher for Offline {
        fn fetch(&self, _: &str, _: Option<&str>, _: Duration) -> FetchOutcome {
            FetchOutcome::Failed("offline".into())
        }
    }

    // Covers: R-CLI-1 R-CLI-2 R-PR-3 R-BILL-1 R-BILL-6
    #[test]
    fn local_report_distinguishes_unpriced_free_partial_and_subcent_values()
    -> Result<(), Box<dyn std::error::Error>> {
        let home = tempfile::tempdir()?;
        let config = home.path().join("config.json");
        let rates = |input| {
            json!({"base":{
                "input_micro_per_mtok":input,"output_micro_per_mtok":0,"thinking_micro_per_mtok":0,
                "cache_read_micro_per_mtok":0,"cache_write_5m_micro_per_mtok":0,"cache_write_1h_micro_per_mtok":0
            }})
        };
        fs::write(
            &config,
            json!({
                "db_path":home.path().join("db.sqlite"),
                "sources":{"claude_code":{"projects_dirs":[home.path()]}},
                "pricing_overrides":{"free":rates(0),"tiny":rates(1000)}
            })
            .to_string(),
        )?;
        let mut log = String::new();
        for (model, charge) in [("missing", Some(1)), ("free", None), ("tiny", None)] {
            log.push_str(&json!({
                "type":"assistant","timestamp":"2026-01-03T10:00:00Z","sessionId":"s","requestId":model,
                "message":{"id":model,"role":"assistant","model":model,"billing_method":"api",
                    "actual_spend_nanodollars":charge,"usage":{"input_tokens":1,"output_tokens":0}}
            }).to_string());
            log.push('\n');
        }
        fs::write(home.path().join("s.jsonl"), log)?;
        let path = config.to_string_lossy();
        let now = "2026-01-04T00:00:00Z".parse()?;
        let run = |args: &[&str]| {
            run_cli_with_fetcher(
                [
                    "tokonomi",
                    "local",
                    "--config",
                    &path,
                    "--tool",
                    "claude_code",
                ]
                .into_iter()
                .chain(args.iter().copied()),
                home.path(),
                &Offline,
                now,
            )
        };
        let single = run(&["--model", "missing"])?;
        assert!(
            single.contains("1 token (1 event) | API-equivalent value n/a"),
            "{single}"
        );
        assert!(single.contains("1 unpriced event ") && !single.contains("1 unpriced events"));
        let grouped = run(&[])?;
        assert_eq!(
            grouped
                .matches("API-equivalent value $0.000000001 (partial)")
                .count(),
            2,
            "{grouped}"
        );
        assert!(grouped.contains("Actual spend $0.000000001 | Estimated API spend $0.000000001"));
        let by_model = run(&["--by", "model"])?;
        for (model, amount) in [
            ("missing", "n/a"),
            ("free", "$0.00"),
            ("tiny", "$0.000000001"),
        ] {
            assert!(
                by_model
                    .lines()
                    .any(|line| line.starts_with(model) && line.ends_with(amount)),
                "{by_model}"
            );
        }
        let json: Value = serde_json::from_str(&run(&["--json"])?)?;
        assert_eq!(json["cost_nanodollars"], 1);
        assert_eq!(json["unpriced_events"], 1);
        assert!(json["breakdowns"][0].get("unpriced_events").is_none());
        Ok(())
    }

    // Covers: R-CLI-1 R-BILL-3 R-PR-4
    #[test]
    fn roi_rounds_to_even_like_the_dashboard_without_overflow() {
        assert_eq!(format_roi_bps(None), "n/a");
        assert_eq!(format_roi_bps(Some(0)), "0.00×");
        assert_eq!(format_roi_bps(Some(12_250)), "1.22×");
        assert_eq!(format_roi_bps(Some(12_350)), "1.24×");
        assert_eq!(format_roi_bps(Some(19_999)), "2.00×");
        assert_eq!(format_roi_bps(Some(u64::MAX)), "1844674407370955.16×");
    }
}
