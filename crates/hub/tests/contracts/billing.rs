use super::*;
use tokonomi_core::model::sha256_hex;

fn account<'a>(body: &'a Value, id: &str) -> Result<&'a Value, Box<dyn Error>> {
    body["accounts"]
        .as_array()
        .ok_or("accounts")?
        .iter()
        .find(|a| a["id"] == id)
        .ok_or_else(|| format!("missing account {id}").into())
}

// Covers: R-PAY-1 R-PAY-2 R-ACCT-1 R-ACCT-2 R-ACCT-3 R-ACCT-4 R-ACCT-5 R-VIEW-5 R-VIEW-6 R-BILL-1 R-BILL-2 R-BILL-3 R-API-13
#[tokio::test]
async fn monthly_billing_reconciles_only_matching_scopes_and_preserves_unknowns() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (m1, auth1) = hub.enroll_with_meta("personal", None, None, None).await?;
    let (m2, auth2) = hub.enroll_with_meta("work", None, None, None).await?;
    let month = Timestamp::from_microsecond(T0)?
        .strftime("%Y-%m")
        .to_string();
    let hash = sha256_hex(b"response");
    let mut settings = json!({
    "accounts":[
    {"id":"own","name":"Personal","payer":"personal","kind":"subscription","provider":"gateway","prices":[{"month":month,"months":3,"nanodollars":"30001"}],"charges":[{"id":"invoice","month":month,"kind":"payment","nanodollars":"30001"},{"id":"extra","month":month,"kind":"overage","nanodollars":"999"}]},
    {"id":"work","name":"Office","payer":"employer","kind":"prepaid","provider":"gateway","charges":[{"id":"top","month":month,"kind":"top_up","nanodollars":"90000"},{"id":"used","month":month,"kind":"consumption","nanodollars":"4000"}]}
    ],
    "assignments":[{"tool":"codex","account":"own"},{"tool":"claude_code","account":"own"},{"machine_id":m2,"tool":"claude_code","account":"work"}],
    "reports":[
    {"account":"own","provider":"gateway","month":month,"tokens":10,"definition":"disjoint","response_hash":hash},
    {"account":"own","provider":"gateway","month":month,"tokens":35,"definition":"disjoint"},
    {"account":"work","provider":"gateway","month":month,"tokens":1,"definition":"disjoint"}
    ]});
    super::integrations::save_config(&hub, |v| v["billing"] = settings.clone()).await?;
    hub.state.set_price_catalog(fixed_catalog("m", 1000000, 0));
    for (secret, tool, id, count, provider) in [
        (&auth1, Tool::Codex, "s1", 10, Some("gateway")),
        (&auth2, Tool::Codex, "s2", 12, Some("gateway")),
        (&auth1, Tool::ClaudeCode, "s3", 8, Some("gateway")),
        (&auth2, Tool::ClaudeCode, "s4", 80, Some("gateway")),
        (&auth1, Tool::Antigravity, "s5", 5, None),
    ] {
        let mut e = event_json(tool, id, id, "m", T0, count, 0, Some("demo"), None, false)?;
        e["provider"] = json!(provider);
        if id == "s1" || id == "s4" {
            e["response_hash"] = json!(hash);
        }
        e["account"] = json!("work");
        assert_eq!(hub.ingest(secret, json!([e])).await?.0, StatusCode::OK);
    }
    let (status, _, data) = hub.json_req("GET", "/api/v1/billing", &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{data}");
    assert_eq!(data["month"], month);
    let own = account(&data, "own")?;
    let work = account(&data, "work")?;
    assert_eq!(own["tokens"], 30);
    assert_eq!(own["matched_responses"], 1);
    assert_eq!(own["unattributed_tokens"], 5);
    assert_eq!(own["actual_spend_nanodollars"], "30001");
    assert_eq!(own["effective_cost_nanodollars"], "11000");
    assert_eq!(own["api_value_nanodollars"], "30000");
    assert_eq!(own["roi_bps"], 27272);
    assert_eq!(work["tokens"], 80);
    assert_eq!(work["matched_responses"], 0);
    assert_eq!(work["actual_spend_nanodollars"], "90000");
    assert_eq!(work["effective_cost_nanodollars"], "4000");
    assert_eq!(work["discrepancy_tokens"], 79);
    assert_eq!(work["unattributed_tokens"], Value::Null);
    assert_eq!(data["personal"]["roi_bps"], 27272);
    assert_eq!(data["employer"]["effective_cost_nanodollars"], "4000");
    assert_eq!(data["unassigned_tokens"], 5);
    for (dim, wants) in [
        (
            "account",
            vec![("own", 30), ("work", 80), ("unattributed", 5)],
        ),
        ("provider", vec![("gateway", 110), ("unattributed", 5)]),
    ] {
        let (status, _, attr) = hub
            .json_req("GET", &format!("/api/v1/attribution?by={dim}"), &[], None)
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(attr["total_tokens"], 115);
        for (key, expected) in wants {
            let row = attr["rows"]
                .as_array()
                .ok_or("rows")?
                .iter()
                .find(|row| row["key"] == key)
                .ok_or("key")?;
            assert_eq!(row["total_tokens"], expected);
        }
    }
    let (_, _, detail) = hub
        .json_req("GET", &format!("/api/v1/sessions/{m1}/s1"), &[], None)
        .await?;
    assert!(detail.to_string().contains("demo"));
    settings["reports"][1]["definition"] = json!("other");
    settings["reports"][0]["provider"] = json!("other");
    settings["assignments"]
        .as_array_mut()
        .ok_or("rules")?
        .push(json!({"tool":"codex","account":"work"}));
    super::integrations::save_config(&hub, |v| v["billing"] = settings).await?;
    let (_, _, ambiguous) = hub.json_req("GET", "/api/v1/billing", &[], None).await?;
    assert_eq!(ambiguous["unassigned_tokens"], 27);
    assert_eq!(
        account(&ambiguous, "own")?["unattributed_tokens"],
        Value::Null
    );
    assert_eq!(account(&ambiguous, "own")?["matched_responses"], 0);
    assert_eq!(
        hub.json_req("GET", "/api/v1/billing?month=2026-13", &[], None)
            .await?
            .0,
        StatusCode::BAD_REQUEST
    );
    Ok(())
}

// Covers: R-BILL-1 R-BILL-2 R-BILL-3 R-BILL-4 R-PAY-1 R-VIEW-6 R-ACCT-5
#[tokio::test]
async fn pricing_history_preserves_nanodollars_payment_periods_and_missing_costs() -> TestResult {
    let hub = ApiHarness::new(None)?;
    super::integrations::save_config(&hub,|v|v["billing"]=json!({"accounts":[
 {"id":"plan","name":"Plan","kind":"subscription","payer":"personal","prices":[
 {"month":"2025-12","months":12,"nanodollars":"120000000001"},
 {"month":"2026-12","months":1,"nanodollars":"14000000000"}],
 "charges":[{"id":"invoice","month":"2025-11","kind":"payment","nanodollars":"120000000001"}]},
 {"id":"local","name":"Local","kind":"self_hosted","payer":"personal"},
 {"id":"free","name":"Free","kind":"free","payer":"personal"},
 {"id":"usage","name":"API","kind":"metered","payer":"employer","charges":[{"id":"m","month":"2026-12","kind":"metered","nanodollars":"9007199254740993"}]}
 ]})).await?;
    for (month, want) in [
        ("2025-11", Value::Null),
        ("2025-12", json!("10000000001")),
        ("2026-01", json!("10000000000")),
        ("2026-12", json!("14000000000")),
    ] {
        let (status, _, report) = hub
            .json_req("GET", &format!("/api/v1/billing?month={month}"), &[], None)
            .await?;
        assert_eq!(status, StatusCode::OK);
        let plan = account(&report, "plan")?;
        assert_eq!(plan["effective_cost_nanodollars"], want);
        assert_eq!(
            plan["actual_spend_nanodollars"],
            if month == "2025-11" {
                json!("120000000001")
            } else {
                Value::Null
            }
        );
        let free = account(&report, "free")?;
        assert_eq!(free["actual_spend_nanodollars"], "0");
        assert_eq!(free["effective_cost_nanodollars"], "0");
        assert_eq!(free["roi_bps"], Value::Null);
        let local = account(&report, "local")?;
        assert_eq!(local["actual_spend_nanodollars"], Value::Null);
        assert_eq!(local["effective_cost_nanodollars"], Value::Null);
        assert_eq!(report["personal"]["roi_bps"], Value::Null);
        if month == "2026-12" {
            assert_eq!(
                account(&report, "usage")?["effective_cost_nanodollars"],
                "9007199254740993"
            );
        }
    }
    Ok(())
}

proptest! {
 #![proptest_config(ProptestConfig::with_cases(12))]
 // Covers: R-ACCT-4 R-BILL-3 R-PAY-2
 #[test]
 fn adding_machines_to_a_shared_plan_never_multiplies_cost(counts in proptest::collection::vec(1u64..1000,1..5), fee in 1_u64..=10_000_000) {
   let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e|TestCaseError::fail(e.to_string()))?;
   let (amount,roi)=runtime.block_on(async {
    let hub=ApiHarness::new(None)?;
    let month=Timestamp::from_microsecond(T0)?.strftime("%Y-%m").to_string();
    let config=json!({"accounts":[{"id":"shared","name":"Shared","payer":"personal","kind":"subscription","prices":[{"month":month,"months":1,"nanodollars":fee.to_string()}]}],"assignments":[{"tool":"codex","account":"shared"}]});
    super::integrations::save_config(&hub,|v|v["billing"]=config).await?;
    hub.state.set_price_catalog(fixed_catalog("m",1000000,0));
    for (i,count) in counts.iter().enumerate(){
     let (_,auth)=hub.enroll_with_meta(&format!("host{i}"),None,None,None).await?;
     let ev=event_json(Tool::Codex,"s","resp","m",T0,*count,0,None,None,false)?;
     let (code,_)=hub.ingest(&auth,json!([ev])).await?;
     assert_eq!(code,StatusCode::OK);
    }
    let (_,_,report)=hub.json_req("GET","/api/v1/billing",&[],None).await?;
    let personal=&report["personal"];
    Ok::<_,Box<dyn Error>>((personal["effective_cost_nanodollars"].clone(),personal["roi_bps"].clone()))
   }).map_err(|e|TestCaseError::fail(e.to_string()))?;
   prop_assert_eq!(amount,json!(fee.to_string()));
   prop_assert_eq!(roi,json!(counts.iter().sum::<u64>()*1000*10_000/fee));
 }
}
