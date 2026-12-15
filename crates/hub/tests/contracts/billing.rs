use super::*;

async fn report(hub: &ApiHarness) -> Result<Value, Box<dyn Error>> {
    let (status, _, data) = hub.json_req("GET", "/api/v1/overview", &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{data}");
    Ok(data)
}

// Covers: R-ACCT-6
#[tokio::test]
async fn billing_endpoint_is_retired() -> TestResult {
    let hub = ApiHarness::new(None)?;
    for uri in ["/api/v1/billing", "/api/v1/billing?month=2026-11"] {
        assert_eq!(
            hub.req("GET", uri, &[], None).await?.0,
            StatusCode::NOT_FOUND
        );
    }
    Ok(())
}

// Covers: R-ACCT-1 R-BILL-1 R-BILL-9 R-PR-3 R-API-12
#[tokio::test]
async fn all_machines_count_even_without_prices_or_charges() -> TestResult {
    let hub = ApiHarness::new(None)?;
    hub.state
        .set_price_catalog(fixed_catalog("m", 1_000_000, 0));
    for (name, model, tokens, charge) in [("one", "m", 12, None), ("two", "unknown", 7, Some(123))]
    {
        let (_, secret) = hub.enroll_with_meta(name, None, None, None).await?;
        let mut event = event_json(
            Tool::ClaudeCode,
            "s",
            name,
            model,
            T0 - 1,
            tokens,
            0,
            None,
            None,
            false,
        )?;
        if let Some(charge) = charge {
            event["actual_spend_nanodollars"] = json!(charge);
        }
        assert_eq!(hub.ingest(&secret, json!([event])).await?.0, StatusCode::OK);
    }
    let data = report(&hub).await?;
    assert_eq!(data["total_tokens"]["input_tokens"], 19);
    assert_eq!(data["unpriced_events"], 1);
    assert_eq!(data["cost_nanodollars"], 12000);
    assert_eq!(data["actual_spend_nanodollars"], "123");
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
    for key in ["billing_method", "plan", "subscription_id"] {
        assert!(!detail.to_string().contains(&format!("\"{key}\":")));
    }
    Ok(())
}

// Covers: R-BILL-1 R-BILL-9 R-STOR-38
#[tokio::test]
async fn recorded_charges_survive_replay_and_missing_charges_stay_missing() -> TestResult {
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
    assert!(data.get("estimated_api_spend_nanodollars").is_none());
    assert_eq!(data["cost_nanodollars"], 60000);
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
