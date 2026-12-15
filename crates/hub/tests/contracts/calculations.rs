use super::*;
use tokonomi_core::{model::sha256_hex, pricing::parse_litellm_catalog};

async fn get(hub: &ApiHarness, uri: &str) -> Result<Value, Box<dyn Error>> {
    let (status, _, body) = hub.json_req("GET", uri, &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{uri}: {body}");
    Ok(body)
}

async fn overview(hub: &ApiHarness) -> Result<Value, Box<dyn Error>> {
    get(hub, "/api/v1/overview?range=all").await
}

fn measured(session: &str, key: &str, n: u64) -> Result<Value, Box<dyn Error>> {
    let mut ev = event_json(
        Tool::ClaudeCode,
        session,
        key,
        "m",
        T0 - MIN_US,
        n,
        0,
        Some("github.com/team/repo"),
        None,
        false,
    )?;
    ev["response_identity"] = json!(sha256_hex(key.as_bytes()));
    Ok(ev)
}

fn restart(hub: &mut ApiHarness) -> TestResult {
    let audit: AuditWriter = Arc::new(Mutex::new(Vec::new()));
    hub.state = HubState::open(
        &hub.dir.path().join("tokonomi.sqlite"),
        hub.clock.clone(),
        audit,
    )?
    .with_config(&hub.dir.path().join("config.json"))?;
    Ok(())
}

fn sum(body: &Value, array: &str, field: &str) -> Result<u64, Box<dyn Error>> {
    let rows = body[array].as_array().ok_or("missing rows")?;
    rows.iter()
        .map(|v| {
            v[field]
                .as_u64()
                .ok_or_else(|| format!("{array}.{field} missing").into())
        })
        .sum()
}

async fn send(hub: &ApiHarness, secret: &str, events: Value) -> TestResult {
    let (status, body) = hub.ingest(secret, events).await?;
    assert_eq!(status, StatusCode::OK, "{body}");
    Ok(())
}

// Covers: R-API-22 R-STOR-42 R-API-24 R-BILL-1 R-INT-13
#[tokio::test]
async fn first_receipt_owns_copies_across_restart_and_filters_without_losing_charge_or_history()
-> TestResult {
    let mut hub = ApiHarness::new(None)?;
    let (a, sa) = hub.enroll_with_meta("a", None, None, None).await?;
    let (b, sb) = hub.enroll_with_meta("b", None, None, None).await?;
    // Give the lexically later ID the first receipt, so sorting IDs cannot pass.
    let ((first, secret), (second, other)) = if a > b {
        ((a, sa), (b, sb))
    } else {
        ((b, sb), (a, sa))
    };
    let original = measured("original", "pair", 10)?;
    send(&hub, &secret, json!([original])).await?;
    hub.advance(MIN_US);
    let mut copy = measured("fork", "pair", 10)?;
    copy["actual_spend_nanodollars"] = json!(37);
    let new = measured("fork", "new-pair", 10)?;
    send(&hub, &other, json!([copy, new])).await?;
    restart(&mut hub)?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 1_000_000, 0));
    send(&hub, &other, json!([new, copy])).await?;
    send(&hub, &secret, json!([original])).await?;
    let all = overview(&hub).await?;
    assert_eq!(all["total_tokens"]["input_tokens"], 20);
    assert_eq!(all["cost_nanodollars"], 20_000);
    assert_eq!(all["actual_spend_nanodollars"], "37");
    for (id, charge) in [(&first, json!("37")), (&second, Value::Null)] {
        let single = get(&hub, &format!("/api/v1/overview?range=all&machine_id={id}")).await?;
        assert_eq!(single["total_tokens"]["input_tokens"], 10);
        assert_eq!(single["actual_spend_nanodollars"], charge);
    }
    let detail = get(
        &hub,
        &format!("/api/v1/sessions/{second}/fork?tool=claude_code"),
    )
    .await?;
    assert_eq!(detail["steps"].as_array().map(Vec::len), Some(2));
    assert!(
        detail["steps"]
            .as_array()
            .ok_or("steps")?
            .iter()
            .any(|s| s["credited_machine_id"] == first)
    );
    Ok(())
}

// Covers: R-API-22 R-API-24 R-STOR-42
#[tokio::test]
async fn later_proof_of_origin_moves_credit_and_all_breakdowns_reconcile() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, s1) = hub.enroll_with_meta("copy", None, None, None).await?;
    let (origin, s2) = hub.enroll_with_meta("origin", None, None, None).await?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 2_000_000, 0));
    let mut ev = measured("same", "original-pair", 80)?;
    ev["actual_spend_nanodollars"] = json!(7);
    send(&hub, &s1, json!([ev])).await?;
    hub.advance(MIN_US);
    ev["origin_machine_id"] = json!(origin);
    send(&hub, &s2, json!([ev])).await?;
    let owner = get(
        &hub,
        &format!("/api/v1/overview?range=all&machine_id={origin}"),
    )
    .await?;
    assert_eq!(owner["total_tokens"]["input_tokens"], 80);
    let all = overview(&hub).await?;
    assert_eq!(all["actual_spend_nanodollars"], "7");
    assert_eq!(sum(&all, "burn_series", "total_tokens")?, 80);
    assert_eq!(sum(&all, "burn_series", "total_nanodollars")?, 160_000);
    assert_eq!(sum(&all, "by_tool", "cost_nanodollars")?, 160_000);
    for by in ["machine", "project", "model", "tool", "day"] {
        let attr = get(&hub, &format!("/api/v1/attribution?range=all&by={by}")).await?;
        assert_eq!(sum(&attr, "rows", "total_tokens")?, 80);
        assert_eq!(sum(&attr, "rows", "cost_nanodollars")?, 160_000);
    }
    for name in ["machines", "sessions"] {
        let list = get(&hub, &format!("/api/v1/{name}?range=all")).await?;
        assert_eq!(sum(&list, name, "total_tokens")?, 80);
        assert_eq!(sum(&list, name, "cost_nanodollars")?, 160_000);
    }
    Ok(())
}

// Covers: R-INT-14 R-API-22
#[tokio::test]
async fn equal_legacy_keys_and_counts_without_strong_identity_do_not_collapse_across_machines()
-> TestResult {
    let hub = ApiHarness::new(None)?;
    let ev = event_json(
        Tool::Codex,
        "session",
        "seq:0",
        "m",
        T0 - MIN_US,
        17,
        0,
        None,
        None,
        false,
    )?;
    for name in ["one", "two"] {
        let (_, secret) = hub.enroll_with_meta(name, None, None, None).await?;
        send(&hub, &secret, json!([ev, ev])).await?;
    }
    assert_eq!(overview(&hub).await?["total_tokens"]["input_tokens"], 34);
    Ok(())
}

// Covers: R-API-23 R-STOR-40 R-SYNC-4
#[tokio::test]
async fn correction_is_atomic_scoped_to_sender_and_immune_to_delayed_replay() -> TestResult {
    let mut hub = ApiHarness::new(None)?;
    let (_, secret) = hub.enroll_with_meta("repaired", None, None, None).await?;
    let (_, other) = hub.enroll_with_meta("other", None, None, None).await?;
    let old = event_json(
        Tool::Codex,
        "s",
        "seq:0",
        "m",
        T0 - MIN_US,
        12,
        0,
        None,
        None,
        false,
    )?;
    send(&hub, &secret, json!([old])).await?;
    send(&hub, &other, json!([old])).await?;
    let mut x = old.clone();
    let mut y = old.clone();
    x["event_id"] = json!(compute_event_id(Tool::Codex, "s", "a"));
    y["event_id"] = json!(compute_event_id(Tool::Codex, "s", "b"));
    x["tokens"]["input_tokens"] = json!(7);
    y["tokens"]["input_tokens"] = json!(8);
    y["timestamp"] = json!(Timestamp::from_microsecond(T0 - 2 * MIN_US)?.to_string());
    let mut payload = json!({"events":[x],"corrections":[{
        "superseded_event_id":old["event_id"],"replacement_event_ids":[x["event_id"],y["event_id"]]
    }]});
    for complete in [false, true, true] {
        if complete {
            payload["events"] = json!([x, y]);
        }
        let (status, _, _) = hub
            .json_req(
                "POST",
                "/api/v1/agent/ingest",
                &[("authorization", format!("Bearer {secret}"))],
                Some(payload.clone()),
            )
            .await?;
        if complete {
            assert_eq!(status, StatusCode::OK);
        }
        assert_eq!(
            overview(&hub).await?["total_tokens"]["input_tokens"],
            if complete { 27 } else { 24 }
        );
    }
    restart(&mut hub)?;
    send(&hub, &secret, json!([old])).await?;
    assert_eq!(overview(&hub).await?["total_tokens"]["input_tokens"], 27);
    Ok(())
}

fn prices(at: i64, rate: u64) -> Result<PriceCatalog, Box<dyn Error>> {
    let mut catalog = fixed_catalog("m", rate, 0);
    catalog.generated_at = Timestamp::from_microsecond(at)?;
    Ok(catalog)
}

// Covers: R-PR-11 R-STOR-41 R-API-11
#[tokio::test]
async fn backfill_uses_earliest_rate_and_new_prices_apply_only_from_observation() -> TestResult {
    let mut hub = ApiHarness::new(None)?;
    let (_, secret) = hub.enroll_with_meta("laptop", None, None, None).await?;
    hub.state.set_price_catalog(prices(T0, 2_000_000)?);
    let old = measured("old", "old", 1_000_000)?;
    send(&hub, &secret, json!([old])).await?;
    assert_eq!(overview(&hub).await?["cost_nanodollars"], 2_000_000_000u64);
    hub.advance(MIN_US);
    hub.state.set_price_catalog(prices(T0 + MIN_US, 2_000_000)?);
    hub.advance(MIN_US);
    hub.state
        .set_price_catalog(prices(T0 + 2 * MIN_US, 5_000_000)?);
    restart(&mut hub)?;
    hub.state
        .set_price_catalog(prices(T0 + 2 * MIN_US, 5_000_000)?);
    hub.advance(MIN_US);
    let mut late = measured("late", "late", 1_000_000)?;
    late["timestamp"] = json!(Timestamp::from_microsecond(T0 + 1)?.to_string());
    let mut new = measured("new", "new", 1_000_000)?;
    new["timestamp"] = json!(Timestamp::from_microsecond(T0 + 2 * MIN_US)?.to_string());
    send(&hub, &secret, json!([new, late])).await?;
    let report = overview(&hub).await?;
    assert_eq!(report["cost_nanodollars"], 9_000_000_000u64);
    let rates = report["pricing"]["rates"]
        .as_array()
        .ok_or("rate history")?;
    assert!(
        rates
            .iter()
            .any(|r| r["observed_at_us"] == T0 && r["estimated"] == true)
    );
    assert!(!rates.iter().any(|r| r["observed_at_us"] == T0 + MIN_US));
    assert!(rates.iter().any(|r| r["observed_at_us"] == T0 + 2 * MIN_US));
    Ok(())
}

// Covers: R-API-25 R-PR-12 R-PR-13 R-API-12
#[tokio::test]
async fn overview_exposes_partial_missing_and_free_prices_without_losing_tokens() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine, secret) = hub.enroll_with_meta("local", None, None, None).await?;
    let (_, other) = hub.enroll_with_meta("excluded", None, None, None).await?;
    send(&hub, &other, json!([measured("skip", "ignored", 500)?])).await?;
    hub.state.set_price_catalog(parse_litellm_catalog(r#"{
        "m":{"input_cost_per_token":4e-6,"output_cost_per_token":1e-5,"cache_creation_input_token_cost":0}
    }"#,Timestamp::from_microsecond(T0)?)?);
    let query = format!("/api/v1/overview?range=all&machine_id={machine}");
    for (key, input, read, write, status) in [
        ("free", 0, 0, 10, "complete"),
        ("missing", 0, 100, 0, "unavailable"),
        ("mixed", 125, 100, 0, "partial"),
    ] {
        let mut ev = measured(key, key, input)?;
        ev["tokens"]["cache_read_tokens"] = json!(read);
        ev["tokens"]["cache_write_5m_tokens"] = json!(write);
        ev["project"] = json!(format!("github.com/team/{key}"));
        send(&hub, &secret, json!([ev])).await?;
        let report = get(&hub, &format!("{query}&project=github.com/team/{key}")).await?;
        assert_eq!(report["total_tokens"]["cache_read_tokens"], read);
        assert_eq!(report["cost_nanodollars"], input * 4000);
        let p = &report["pricing"];
        assert_eq!(p["status"], status);
        if read > 0 {
            assert_eq!(p["missing_tokens"]["cache_read_tokens"], read);
        }
        let card = &p["rates"][0];
        assert_eq!(card["model"], "m");
        assert_eq!(card["source"], "litellm");
        assert_eq!(card["tier"], "base");
        assert_eq!(card["observed_at_us"], T0);
        assert!(p["last_checked_at_us"].is_number());
        assert_eq!(card["micro_per_mtok"]["input_tokens"], 4_000_000);
        assert_eq!(card["micro_per_mtok"]["cache_write_5m_tokens"], 0);
        assert!(card["micro_per_mtok"]["cache_read_tokens"].is_null());
        assert_eq!(p["components"]["input_tokens"], input * 4000);
        assert_eq!(
            p["components"]
                .as_object()
                .ok_or("components")?
                .values()
                .filter_map(Value::as_u64)
                .sum::<u64>(),
            input * 4000
        );
    }
    Ok(())
}
