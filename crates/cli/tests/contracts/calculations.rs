use super::*;
use serde_json::{Value, json};
use std::{error::Error, fs};

type ResultTest<T = ()> = Result<T, Box<dyn Error>>;

fn usage(session: &str, msg: &str, request: Option<&str>) -> Value {
    json!({"type":"assistant","sessionId":session,"timestamp":"2026-03-10T10:00:00Z","requestId":request,
        "message":{"id":msg,"model":"claude-opus-5-5","actual_spend_nanodollars":7,
        "usage":{"input_tokens":1000,"output_tokens":200,"cache_read_input_tokens":8000}}})
}

fn seed(root: &Path, records: &[Value]) -> ResultTest {
    let folder = root.join("claude/project");
    fs::create_dir_all(&folder)?;
    for (i, record) in records.iter().enumerate() {
        fs::write(
            folder.join(format!("part-{i}.jsonl")),
            format!("{record}\n"),
        )?;
    }
    write_config(root)?;
    Ok(())
}

fn report(root: &Path, fetcher: &MockFetcher, when: Timestamp) -> ResultTest<Value> {
    Ok(serde_json::from_str(&run_cli_with_fetcher(
        [
            "tokonomi",
            "local",
            "--config",
            &root.join("config.json").to_string_lossy(),
            "--json",
        ],
        &root.join("cache"),
        fetcher,
        when,
    )?)?)
}

// Covers: R-CL-1 R-INT-12 R-INT-13 R-INT-14 R-BILL-1 R-BILL-9
#[test]
fn a_fork_counts_inherited_message_request_pairs_only_once_but_keeps_new_work() -> ResultTest {
    let dir = TempDir::new()?;
    let mut inherited = usage("a", "msg", Some("req"));
    inherited["message"]
        .as_object_mut()
        .ok_or("message")?
        .remove("actual_spend_nanodollars");
    seed(
        dir.path(),
        &[
            inherited,
            usage("b", "msg", Some("req")),
            usage("b", "next", Some("next-req")),
            usage("c", "weak", None),
            usage("d", "weak", None),
            usage("e", "msg", Some("different")),
        ],
    )?;
    for _ in 0..2 {
        let r = report(dir.path(), &MockFetcher::ok_fixtures(), ts(1_796_810_600))?;
        assert_eq!(r["total_events"], 5);
        assert_eq!(r["total_token_count"], 46_000);
        assert_eq!(r["actual_spend_nanodollars"], 35);
        // Each response costs 0.015 + 0.015 + 0.012 dollars.
        assert_eq!(r["cost_nanodollars"], 210_000_000);
    }
    Ok(())
}

fn feed(price: &str) -> MockFetcher {
    MockFetcher::new(
        FetchOutcome::Updated {
            etag: Some(format!("\"{price}\"")),
            body: format!(
                r#"{{"claude-opus-5-5":{{"input_cost_per_token":{price},"output_cost_per_token":1e-5}}}}"#
            ),
        },
        FetchOutcome::Failed("offline".into()),
    )
}

// Covers: R-PR-12 R-PR-6 R-CLI-1 R-CLI-2
#[test]
fn missing_cache_price_keeps_known_money_and_explicit_charge_and_counts_missing_tokens()
-> ResultTest {
    let dir = TempDir::new()?;
    let root = dir.path();
    seed(root, &[usage("s", "m", Some("r"))])?;
    let fetcher = feed("4e-6");
    let now = ts(1_796_810_600);
    let r = report(root, &fetcher, now)?;
    assert_eq!(r["total_token_count"], 9200);
    assert_eq!(r["cost_nanodollars"], 6_000_000);
    assert_eq!(r["breakdowns"][0]["cost_nanodollars"], 6_000_000);
    assert_eq!(r["actual_spend_nanodollars"], 7);
    assert_eq!(r["missing_tokens"]["cache_read_tokens"], 8000);
    let text = run_cli_with_fetcher(
        [
            "tokonomi",
            "local",
            "--config",
            &root.join("config.json").to_string_lossy(),
            "--no-scan",
        ],
        &root.join("cache"),
        &fetcher,
        now,
    )?;
    assert!(text.to_lowercase().contains("partial"), "{text}");
    Ok(())
}

// Covers: R-PR-11 R-STOR-41 R-CLI-5
#[test]
fn cli_keeps_first_rate_after_not_modified_price_change_and_offline_restart() -> ResultTest {
    let dir = TempDir::new()?;
    let root = dir.path();
    let first = 1_796_810_600;
    let mut event = usage("s", "m", Some("r"));
    event["message"]["usage"]["cache_read_input_tokens"] = json!(0);
    seed(root, &[event])?;
    let unchanged = MockFetcher::new(
        FetchOutcome::NotModified,
        FetchOutcome::Failed("offline".into()),
    );
    let unavailable = MockFetcher::new(
        FetchOutcome::Failed("offline".into()),
        FetchOutcome::Failed("offline".into()),
    );
    for (day, fetcher) in [
        (0, feed("4e-6")),
        (1, unchanged),
        (2, feed("9e-6")),
        (3, unavailable),
    ] {
        let r = report(root, &fetcher, ts(first + day * 86_401))?;
        assert_eq!(r["cost_nanodollars"], 6_000_000, "day {day}");
        assert!(
            fetcher
                .recorded_calls()
                .iter()
                .all(|c| c.url == CatalogEndpoints::default().litellm_url
                    || c.url == CatalogEndpoints::default().models_dev_url)
        );
    }
    Ok(())
}

// Covers: R-PR-13 R-PR-12
#[test]
fn old_cached_multiplier_is_not_proof_of_an_explicit_cache_rate() -> ResultTest {
    let dir = TempDir::new()?;
    let root = dir.path();
    seed(root, &[usage("s", "m", Some("r"))])?;
    let cache = root.join("cache");
    fs::create_dir_all(&cache)?;
    let now = ts(1_796_810_600);
    let legacy = json!({"checked_at":now,"etag":"old","catalog":{"generated_at":now,"models":{
    "claude-opus-5-5":{"tier_mode":"whole_request","above_200k":null,"base":{
        "input_micro_per_mtok":4_000_000,"output_micro_per_mtok":10_000_000,"thinking_micro_per_mtok":10_000_000,
        "cache_read_micro_per_mtok":400_000,"cache_write_5m_micro_per_mtok":5_000_000,"cache_write_1h_micro_per_mtok":8_000_000
    }}}}});
    fs::write(cache.join("litellm.json"), legacy.to_string())?;
    let offline = MockFetcher::new(
        FetchOutcome::Failed("offline".into()),
        FetchOutcome::Failed("offline".into()),
    );
    let r = report(root, &offline, now)?;
    assert_eq!(r["cost_nanodollars"], 6_000_000);
    assert_eq!(r["missing_tokens"]["cache_read_tokens"], 8000);
    Ok(())
}

// Covers: R-CX-8 R-INT-12 R-INT-13 R-INT-14
#[test]
fn codex_fork_copies_the_parent_prefix_but_a_sibling_with_equal_counts_is_independent() -> ResultTest
{
    let dir = TempDir::new()?;
    let root = dir.path();
    let folder = root.join("codex");
    fs::create_dir_all(&folder)?;
    write_config(root)?;
    let session = |id: &str, parent: Option<&str>| json!({"type":"session_meta","payload":{"id":id,"forked_from_id":parent}});
    let model = json!({"type":"turn_context","payload":{"model":"gpt-5.2-codex"}});
    let response = |second: u32, ordinal: u32| {
        json!({"type":"event_msg","timestamp":format!("2026-01-01T10:00:{second:02}Z"),
        "payload":{"type":"token_count","info":{
            "last_token_usage":{"input_tokens":100,"total_tokens":100},
            "total_token_usage":{"input_tokens":ordinal*100,"total_tokens":ordinal*100}
        }}})
    };
    let prefix = response(1, 1);
    for (id, parent, second) in [
        ("fork", Some("original"), 3),
        ("original", None, 2),
        ("independent", None, 3),
    ] {
        let meta = session(id, parent);
        let next = response(second, 2);
        fs::write(
            folder.join(format!("{id}.jsonl")),
            format!("{meta}\n{model}\n{prefix}\n{next}\n"),
        )?;
    }
    let r = report(root, &MockFetcher::ok_fixtures(), ts(1_796_810_600))?;
    assert_eq!(r["total_events"], 5);
    assert_eq!(r["total_token_count"], 500);
    assert_eq!(r["cost_nanodollars"], 1_000_000);
    Ok(())
}
