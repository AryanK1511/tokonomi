use std::fmt::Write as _;

use tokonomi_core::pricing::format_usd_from_nanodollars;

use crate::report::breakdown::LocalJsonReport;

fn format_money(amount: Option<u128>) -> String {
    match amount {
        Some(n @ 1..10_000_000) => format!("$0.{n:09}").trim_end_matches('0').to_owned(),
        Some(n) => format_usd_from_nanodollars(n),
        None => "n/a".to_owned(),
    }
}

fn api_value(nanodollars: u64, status: &str) -> String {
    match status {
        "unavailable" => "n/a".into(),
        "partial" => format!("{} (partial)", format_money(Some(nanodollars.into()))),
        _ => format_money(Some(nanodollars.into())),
    }
}

fn plural(count: u64) -> &'static str {
    if count == 1 { "" } else { "s" }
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
        api_value(report.cost_nanodollars, &report.pricing_status),
    );
    for tool in &report.unresolved_repairs {
        let _ = writeln!(out, "{} history repair pending", tool.as_str());
    }
    if let Some(amount) = report.actual_spend_nanodollars {
        let _ = writeln!(out, "Reported charges {}", format_money(Some(amount)));
    }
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
            api_value(row.cost_nanodollars, &row.pricing_status),
        );
    }

    for (bucket, n) in &report.missing_tokens {
        let _ = writeln!(out, "Missing rate for {n} {bucket}");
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

    out
}

#[cfg(test)]
mod tests {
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

    // Covers: R-CLI-1 R-CLI-2 R-PR-3 R-BILL-1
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
                "message":{"id":model,"role":"assistant","model":model,
                    "actual_spend_nanodollars":charge,"usage":{"input_tokens":if model == "tiny" { 2 } else { 1 },"output_tokens":0}}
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
                .matches("API-equivalent value $0.000000002 (partial)")
                .count(),
            2,
            "{grouped}"
        );
        assert!(grouped.contains("Reported charges $0.000000001"));
        let by_model = run(&["--by", "model"])?;
        for (model, amount) in [
            ("missing", "n/a"),
            ("free", "$0.00"),
            ("tiny", "$0.000000002"),
        ] {
            assert!(
                by_model
                    .lines()
                    .any(|line| line.starts_with(model) && line.ends_with(amount)),
                "{by_model}"
            );
        }
        let json: Value = serde_json::from_str(&run(&["--json"])?)?;
        assert!(json.get("omitted_groups").is_none());
        assert_eq!(json["cost_nanodollars"], 2);
        assert_eq!(json["unpriced_events"], 1);
        assert!(json["breakdowns"][0].get("unpriced_events").is_none());

        let compact = run(&["--no-scan", "--by", "model", "--json", "--top=2"])?;
        assert_eq!(compact.lines().count(), 1);
        let top: Value = serde_json::from_str(&compact)?;
        assert_eq!(top["omitted_groups"], 1);
        assert_eq!(top["breakdowns"].as_array().map(Vec::len), Some(2));
        assert_eq!(top["breakdowns"][0]["key"], "tiny");
        assert_eq!(top["breakdowns"][1]["key"], "free");
        assert_eq!(top["total_token_count"], 4);
        assert_eq!(top["cost_nanodollars"], 2);
        assert_eq!(top["actual_spend_nanodollars"], 1);
        assert_eq!(top["unpriced_models"], json!(["missing"]));
        let empty = run(&["--no-scan", "--model", "absent", "--json", "--top", "5"])?;
        let empty: Value = serde_json::from_str(&empty)?;
        assert_eq!(empty["omitted_groups"], 0);
        assert_eq!(empty["breakdowns"], json!([]));
        assert!(empty["actual_spend_nanodollars"].is_null());
        assert!(run(&["--top", "1"]).is_err());
        for invalid in ["0", "-1", "many"] {
            assert!(run(&["--json", "--top", invalid]).is_err());
        }
        Ok(())
    }
}
