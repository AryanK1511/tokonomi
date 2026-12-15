use super::integrations::save_config;
use super::*;

fn subscription<'a>(report: &'a Value, id: &str) -> Result<&'a Value, Box<dyn Error>> {
    report["subscriptions"]
        .as_array()
        .ok_or("subscriptions")?
        .iter()
        .find(|row| row["id"] == id)
        .ok_or_else(|| format!("missing subscription {id}").into())
}

async fn report(hub: &ApiHarness) -> Result<Value, Box<dyn Error>> {
    let (status, _, data) = hub.json_req("GET", "/api/v1/billing", &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(
        data["month"],
        Timestamp::from_microsecond(T0)?
            .strftime("%Y-%m")
            .to_string()
    );
    Ok(data)
}

// Covers: R-ACCT-5
#[tokio::test]
async fn billing_rejects_invalid_calendar_months() -> TestResult {
    let hub = ApiHarness::new(None)?;
    for month in ["2026-13", "2026-00", "2026-1", "invalid"] {
        let uri = format!("/api/v1/billing?month={month}");
        assert_eq!(
            hub.json_req("GET", &uri, &[], None).await?.0,
            StatusCode::BAD_REQUEST,
            "{month}"
        );
    }
    Ok(())
}

// Covers: R-TIME-2 R-BILL-3 R-ACCT-5
#[tokio::test]
async fn month_boundaries_use_requested_zone_unless_hub_overrides_it() -> TestResult {
    let hub = ApiHarness::new(Some(json!({
        "subscriptions":[{"id":"one","provider":"openai","plan":"plus"}],
        "usage_mappings":[{"tool":"codex","subscription_id":"one"}]
    })))?;
    let (_, auth) = hub.enroll_with_meta("box", None, None, None).await?;
    for (when, count) in [
        ("2026-11-01T03:59:59.999999Z", 1),
        ("2026-11-01T04:00:00Z", 2),
        ("2026-12-01T04:59:59.999999Z", 4),
        ("2026-12-01T05:00:00Z", 8),
    ] {
        let event = event_json(
            Tool::Codex,
            "s",
            when,
            "m",
            when.parse::<Timestamp>()?.as_microsecond(),
            count,
            0,
            None,
            None,
            false,
        )?;
        assert_eq!(hub.ingest(&auth, json!([event])).await?.0, StatusCode::OK);
    }
    for (url, expected) in [
        ("/api/v1/billing?month=2026-11", 3),
        (
            "/api/v1/billing?month=2026-11&time_zone=America%2FToronto",
            6,
        ),
    ] {
        let (status, _, data) = hub.json_req("GET", url, &[], None).await?;
        assert_eq!(status, StatusCode::OK, "{data}");
        assert_eq!(subscription(&data, "one")?["tokens"], expected);
        assert_eq!(data["is_current_month"], false);
    }
    save_config(&hub, |v| {
        v["reporting_time_zone"] = json!("America/Toronto")
    })
    .await?;
    let (status, _, data) = hub
        .json_req(
            "GET",
            "/api/v1/billing?month=2026-11&time_zone=UTC",
            &[],
            None,
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(data["time_zone"], "America/Toronto");
    assert_eq!(subscription(&data, "one")?["tokens"], 6);
    Ok(())
}

// Covers: R-BILL-3 R-BILL-5 R-BILL-6 R-BILL-7 R-ACCT-1
#[tokio::test]
async fn explicit_evidence_wins_and_missing_rates_never_yield_a_false_zero() -> TestResult {
    let hub = ApiHarness::new(Some(json!({
        "subscriptions":[
            {"id":"one","provider":"openai","plan":"plus"},
            {"id":"two","provider":"openai","plan":"go","include_in_roi":false}
        ],
        "usage_mappings":[{"tool":"codex","subscription_id":"one"}]
    })))?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 1_000_000, 0));
    let (_, auth) = hub.enroll_with_meta("box", None, None, None).await?;
    for (id, tool, model, method, plan, tokens) in [
        ("explicit-api", Tool::Codex, "m", Some("api"), None, 10),
        (
            "source-plan",
            Tool::Codex,
            "m",
            Some("subscription"),
            Some("go"),
            20,
        ),
        ("unknown", Tool::ClaudeCode, "m", None, None, 40),
        (
            "unassigned",
            Tool::ClaudeCode,
            "m",
            Some("subscription"),
            None,
            80,
        ),
        ("unpriced", Tool::Codex, "unknown", None, None, 160),
    ] {
        let mut event = event_json(tool, "s", id, model, T0 - 1, tokens, 0, None, None, false)?;
        event["billing_method"] = json!(method);
        event["plan"] = json!(plan);
        event["provider"] = json!("openai");
        assert_eq!(hub.ingest(&auth, json!([event])).await?.0, StatusCode::OK);
    }
    let future = event_json(
        Tool::Codex,
        "s",
        "future",
        "m",
        T0 + 1,
        320,
        0,
        None,
        None,
        false,
    )?;
    assert_eq!(hub.ingest(&auth, json!([future])).await?.0, StatusCode::OK);
    let data = report(&hub).await?;
    let one = subscription(&data, "one")?;
    assert_eq!(one["tokens"], 160);
    assert_eq!(one["unpriced_events"], 1);
    assert_eq!(one.get("roi_bps"), Some(&Value::Null));
    assert_eq!(subscription(&data, "two")?["tokens"], 20);
    assert_eq!(data["overall"].get("roi_bps"), Some(&Value::Null));
    assert_eq!(data["unknown_billing_tokens"], 40);
    assert_eq!(data["unassigned_tokens"], 120);
    assert_eq!(data["estimated_api_spend_nanodollars"], "10000");
    assert_eq!(data.get("actual_spend_nanodollars"), Some(&Value::Null));
    let mut unpriced = event_json(
        Tool::Codex,
        "s",
        "api-unpriced",
        "unknown",
        T0 - 1,
        5,
        0,
        None,
        None,
        false,
    )?;
    unpriced["billing_method"] = json!("api");
    assert_eq!(
        hub.ingest(&auth, json!([unpriced])).await?.0,
        StatusCode::OK
    );
    assert_eq!(
        report(&hub).await?.get("estimated_api_spend_nanodollars"),
        Some(&Value::Null)
    );
    Ok(())
}

// Covers: R-ACCT-1 R-API-13
#[tokio::test]
async fn provider_groups_keep_unknowns_even_when_the_model_is_identical() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine, secret) = hub.enroll_with_meta("box", None, None, None).await?;
    for (id, count, provider) in [
        ("a", 10, Some("gateway")),
        ("b", 20, Some("openai")),
        ("c", 5, None),
    ] {
        let mut event = event_json(
            Tool::Codex,
            "s",
            id,
            "gpt-5.2-codex",
            T0 - 1,
            count,
            0,
            Some("demo"),
            None,
            false,
        )?;
        event["provider"] = json!(provider);
        assert_eq!(hub.ingest(&secret, json!([event])).await?.0, StatusCode::OK);
    }
    let (status, _, data) = hub
        .json_req("GET", "/api/v1/attribution?by=provider", &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(data["total_tokens"], 35);
    let rows = data["rows"].as_array().ok_or("rows")?;
    for (key, count) in [("gateway", 10), ("openai", 20), ("unattributed", 5)] {
        let row = rows
            .iter()
            .find(|row| row["key"] == key)
            .ok_or("missing provider")?;
        assert_eq!(row["total_tokens"], count);
    }
    let (status, _, detail) = hub
        .json_req("GET", &format!("/api/v1/sessions/{machine}/s"), &[], None)
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(detail.to_string().contains("demo"));
    Ok(())
}

// Covers: R-PAY-2 R-PAY-3 R-ACCT-4 R-ACCT-5 R-BILL-7 R-BILL-8
#[tokio::test]
async fn overall_roi_includes_unused_fees_and_excludes_both_sides_of_opted_out_plans() -> TestResult
{
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 1_000_000, 0));
    save_config(&hub, |v| {
        v["subscriptions"] = json!([
            {"id":"shared","provider":"openai","plan":"plus"},
            {"id":"unused","provider":"openai","plan":"go"},
            {"id":"excluded","provider":"anthropic","plan":"pro","include_in_roi":false}
        ]);
        v["usage_mappings"] = json!([
            {"tool":"codex","subscription_id":"shared"},
            {"tool":"claude_code","subscription_id":"excluded"}
        ]);
    })
    .await?;
    save_config(&hub, |v| {
        assert_eq!(v["subscriptions"][2]["include_in_roi"], false);
        v["reporting_time_zone"] = json!("UTC");
    })
    .await?;
    for (name, tool, count) in [
        ("a", Tool::Codex, 18_000_000),
        ("b", Tool::Codex, 10_000_000),
        ("c", Tool::ClaudeCode, 40_000_000),
    ] {
        let (_, auth) = hub.enroll_with_meta(name, None, None, None).await?;
        let event = event_json(tool, "s", name, "m", T0 - 1, count, 0, None, None, false)?;
        assert_eq!(hub.ingest(&auth, json!([event])).await?.0, StatusCode::OK);
    }
    let data = report(&hub).await?;
    let shared = subscription(&data, "shared")?;
    assert_eq!(shared["effective_cost_nanodollars"], "20000000000");
    assert_eq!(shared["api_value_nanodollars"], "28000000000");
    assert_eq!(shared["roi_bps"], 14_000);
    let excluded = subscription(&data, "excluded")?;
    assert_eq!(excluded["include_in_roi"], false);
    assert_eq!(excluded["api_value_nanodollars"], "40000000000");
    assert_eq!(excluded["effective_cost_nanodollars"], "20000000000");
    assert_eq!(excluded.get("roi_bps"), Some(&Value::Null));
    assert_eq!(data["overall"]["effective_cost_nanodollars"], "28000000000");
    assert_eq!(data["overall"]["api_value_nanodollars"], "28000000000");
    assert_eq!(data["overall"]["roi_bps"], 10_000);
    Ok(())
}

// Covers: R-ACCT-1 R-BILL-5 R-PAY-5
#[tokio::test]
async fn mappings_require_every_selector_and_ties_are_order_independent() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine, auth) = hub.enroll_with_meta("box", None, None, None).await?;
    for (id, provider, count) in [("a", Some("openai"), 10), ("b", None, 20)] {
        let mut ev = event_json(
            Tool::Codex,
            "s",
            id,
            "m",
            T0 - 1,
            count,
            0,
            None,
            None,
            false,
        )?;
        ev["provider"] = json!(provider);
        assert_eq!(hub.ingest(&auth, json!([ev])).await?.0, StatusCode::OK);
    }
    let mut rules = vec![
        json!({"tool":"codex","api":true}),
        json!({"machine_id":machine,"tool":"codex","subscription_id":"one"}),
        json!({"provider":"openai","tool":"codex","api":true}),
    ];
    for _ in 0..2 {
        save_config(&hub, |v| {
            v["subscriptions"] = json!([{"id":"one","provider":"openai","plan":"plus"}]);
            v["usage_mappings"] = json!(rules);
        })
        .await?;
        let data = report(&hub).await?;
        assert_eq!(subscription(&data, "one")?["tokens"], 20);
        assert_eq!(data["unassigned_tokens"], 10);
        rules.reverse();
    }
    Ok(())
}

// Covers: R-BILL-1 R-BILL-5 R-BILL-6 R-STOR-38
#[tokio::test]
async fn recorded_api_charges_survive_replay_and_only_missing_charges_are_estimated() -> TestResult
{
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 1_000_000, 0));
    let (_, auth) = hub.enroll_with_meta("box", None, None, None).await?;
    for (id, tokens, charge) in [
        ("zero", 10, Some(0u64)),
        ("paid", 20, Some(9_007_199_254_740_993)),
        ("missing", 30, None),
    ] {
        let mut ev = event_json(
            Tool::Codex,
            "s",
            id,
            "m",
            T0 - 2,
            tokens,
            0,
            None,
            None,
            false,
        )?;
        ev["billing_method"] = json!("api");
        if let Some(value) = charge {
            ev["actual_spend_nanodollars"] = json!(value);
        }
        for _ in 0..2 {
            assert_eq!(hub.ingest(&auth, json!([ev])).await?.0, StatusCode::OK);
        }
        if id == "zero" {
            assert_eq!(report(&hub).await?["actual_spend_nanodollars"], "0");
        }
    }
    let data = report(&hub).await?;
    assert_eq!(data["actual_spend_nanodollars"], "9007199254740993");
    assert_eq!(data["estimated_api_spend_nanodollars"], "30000");
    let mut correction = event_json(
        Tool::Codex,
        "s",
        "paid",
        "m",
        T0 - 2,
        20,
        0,
        None,
        None,
        false,
    )?;
    assert_eq!(
        hub.ingest(&auth, json!([correction])).await?.0,
        StatusCode::OK
    );
    assert_eq!(
        report(&hub).await?["actual_spend_nanodollars"],
        "9007199254740993"
    );
    correction["timestamp"] = json!(Timestamp::from_microsecond(T0 - 1)?.to_string());
    correction["actual_spend_nanodollars"] = json!(42);
    assert_eq!(
        hub.ingest(&auth, json!([correction])).await?.0,
        StatusCode::OK
    );
    assert_eq!(report(&hub).await?["actual_spend_nanodollars"], "42");
    Ok(())
}

// Covers: R-BILL-2 R-BILL-3 R-BILL-4 R-ACCT-5
#[tokio::test]
async fn calendar_months_use_current_annual_price_and_free_plans_have_no_ratio() -> TestResult {
    let hub = ApiHarness::new(None)?;
    save_config(&hub,|v| v["subscriptions"]=json!([
        {"id":"annual","provider":"openai","plan":"plus","period":"annual","price_usd":120.000000001},
        {"id":"free","provider":"openai","plan":"free"}
    ])).await?;
    for (month, want) in [
        ("2025-12", "10000000000"),
        ("2026-01", "10000000001"),
        ("2026-02", "10000000000"),
    ] {
        let (status, _, data) = hub
            .json_req("GET", &format!("/api/v1/billing?month={month}"), &[], None)
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(data["month"], month);
        assert_eq!(
            subscription(&data, "annual")?["effective_cost_nanodollars"],
            want
        );
        let free = subscription(&data, "free")?;
        assert_eq!(free["effective_cost_nanodollars"], "0");
        assert_eq!(free.get("roi_bps"), Some(&Value::Null));
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases:12, failure_persistence:None, ..ProptestConfig::default() })]
    // Covers: R-ACCT-4 R-PAY-2 R-PR-4
    #[test]
    fn shared_fee_is_independent_of_machine_count(counts in proptest::collection::vec(1u64..1_000_000,1..5), fee in 1_u64..=100) {
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        let data=runtime.block_on(async {
            let hub=ApiHarness::new(Some(json!({
                "subscriptions":[{"id":"shared","provider":"openai","plan":"plus","price_usd":fee}],
                "usage_mappings":[{"tool":"codex","subscription_id":"shared"}]
            })))?;
            hub.state.set_price_catalog(fixed_catalog("m",1_000_000,0));
            for (i,count) in counts.iter().enumerate(){
                let (_,auth)=hub.enroll_with_meta(&format!("host{i}"),None,None,None).await?;
                let ev=event_json(Tool::Codex,"s","resp","m",T0-1,*count,0,None,None,false)?;
                assert_eq!(hub.ingest(&auth,json!([ev])).await?.0,StatusCode::OK);
            }
            report(&hub).await
        }).map_err(|e|TestCaseError::fail(e.to_string()))?;
        let amount=fee*1_000_000_000;
        let value=counts.iter().sum::<u64>()*1000;
        prop_assert_eq!(&data["overall"]["effective_cost_nanodollars"],&json!(amount.to_string()));
        prop_assert_eq!(&data["overall"]["roi_bps"],&json!(value*10_000/amount));
    }
}
