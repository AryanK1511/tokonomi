use super::*;

impl ApiHarness {
    async fn progress(&self) -> Result<Vec<Value>, Box<dyn Error>> {
        let (status, _, body) = self.json_req("GET", "/api/v1/progress", &[], None).await?;
        assert_eq!(status, StatusCode::OK, "{body}");
        Ok(body["machines"]
            .as_array()
            .ok_or("missing machines")?
            .clone())
    }

    async fn report(&self, secret: &str, body: Value) -> TestResult {
        let (status, _, response) = self
            .json_req(
                "POST",
                "/api/v1/agent/heartbeat",
                &[("authorization", format!("Bearer {secret}"))],
                Some(body),
            )
            .await?;
        assert_eq!(status, StatusCode::OK, "{response}");
        assert!(response["collection_policy"].is_object());
        Ok(())
    }
}

fn machine_progress<'a>(rows: &'a [Value], id: &str) -> Result<&'a Value, Box<dyn Error>> {
    Ok(rows
        .iter()
        .find(|row| row["machine_id"] == id)
        .ok_or("missing machine")?)
}

fn report_body(processed: u64) -> Value {
    json!({"progress":{"tools":{
        "claude_code":{"usage":{"processed":processed,"total":4},"capture":{"processed":1,"total":3},
            "usage_sync":"running","trace_sync":"error"},
        "antigravity":{"usage":{"processed":1,"total":1},"capture":{"processed":0,"total":1},
            "usage_sync":"idle","trace_sync":"disabled"}
    }}})
}

// Covers: R-PROG-2, R-PROG-3, R-PROG-4, R-PROG-7
#[tokio::test]
async fn progress_sums_tools_and_isolates_authenticated_reports() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (a, secret) = hub.enroll_with_meta("first", None, None, None).await?;
    let (b, _) = hub.enroll_with_meta("second", None, None, None).await?;
    let initial = hub.progress().await?;
    assert_eq!(initial.len(), 3);
    for id in [hub.state.local_machine_id(), &a, &b] {
        let row = machine_progress(&initial, id)?;
        assert_eq!(row.get("updated_at_us"), Some(&Value::Null));
        assert_eq!(row["tools"], json!({}));
    }
    let (status, _, _) = hub
        .json_req("POST", "/api/v1/agent/heartbeat", &[], Some(report_body(4)))
        .await?;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let unchanged = hub.progress().await?;
    for id in [hub.state.local_machine_id(), &a, &b] {
        assert_eq!(
            machine_progress(&unchanged, id)?,
            machine_progress(&initial, id)?
        );
    }
    for processed in [0, 2, 4, 1] {
        let body = report_body(processed);
        hub.report(&secret, body.clone()).await?;
        let rows = hub.progress().await?;
        for id in [hub.state.local_machine_id(), &b] {
            assert_eq!(
                machine_progress(&rows, id)?,
                machine_progress(&initial, id)?
            );
        }
        let row = machine_progress(&rows, &a)?;
        assert_eq!(row["usage"], json!({"processed":processed+1,"total":5}));
        assert_eq!(row["capture"], json!({"processed":1,"total":4}));
        for tool in ["claude_code", "antigravity"] {
            let mut expected = body["progress"]["tools"][tool].clone();
            expected["indexing"] = json!("idle");
            assert_eq!(row["tools"][tool], expected);
        }
    }
    Ok(())
}

// Covers: R-PROG-2, R-PROG-6, R-PROG-7, R-API-17
#[tokio::test]
async fn offline_progress_survives_silence_and_only_fresh_reports_replace_it() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (id, secret) = hub.enroll_with_meta("laptop", None, None, None).await?;
    hub.report(&secret, report_body(2)).await?;
    let mut expected = machine_progress(&hub.progress().await?, &id)?.clone();
    assert_eq!(expected["status"], "online");
    assert_eq!(expected["updated_at_us"], T0);
    hub.advance(10 * MIN_US + 1);
    expected["status"] = json!("offline");
    assert_eq!(machine_progress(&hub.progress().await?, &id)?, &expected);
    hub.report(&secret, json!({})).await?;
    expected["status"] = json!("online");
    assert_eq!(machine_progress(&hub.progress().await?, &id)?, &expected);
    hub.advance(1);
    hub.report(&secret, report_body(4)).await?;
    let rows = hub.progress().await?;
    let fresh = machine_progress(&rows, &id)?;
    assert_eq!(fresh["status"], "online");
    assert_eq!(fresh["updated_at_us"], T0 + 10 * MIN_US + 2);
    assert_eq!(fresh["tools"]["claude_code"]["usage"]["processed"], 4);
    Ok(())
}

async fn check_totals(counts: [u32; 8]) -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (id, secret) = hub.enroll_with_meta("agent", None, None, None).await?;
    let mut body = report_body(0);
    let mut usage = (0, 0);
    let mut capture = (0, 0);
    for (tool, sample) in ["claude_code", "antigravity"]
        .iter()
        .zip(counts.as_chunks::<4>().0)
    {
        let processed = u64::from(sample[0]);
        let total = processed + u64::from(sample[1]);
        let captured = u64::from(sample[2]);
        let selected = captured + u64::from(sample[3]);
        let entry = &mut body["progress"]["tools"][*tool];
        entry["usage"] = json!({"processed":processed,"total":total});
        entry["capture"] = json!({"processed":captured,"total":selected});
        usage.0 += processed;
        usage.1 += total;
        capture.0 += captured;
        capture.1 += selected;
    }
    hub.report(&secret, body).await?;
    let rows = hub.progress().await?;
    let row = machine_progress(&rows, &id)?;
    assert_eq!(row["usage"], json!({"processed":usage.0,"total":usage.1}));
    assert_eq!(
        row["capture"],
        json!({"processed":capture.0,"total":capture.1})
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 12, failure_persistence: None, ..ProptestConfig::default() })]
    // Covers: R-PROG-3
    #[test]
    fn machine_counts_sum_different_tool_passes(counts in prop::array::uniform8(0u32..10_000)) {
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        runtime.block_on(check_totals(counts)).map_err(|e| TestCaseError::fail(e.to_string()))?;
    }
}
