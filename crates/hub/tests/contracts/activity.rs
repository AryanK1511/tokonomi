use super::*;

async fn get(hub: &ApiHarness, url: &str) -> Result<Value, Box<dyn Error>> {
    let (status, _, result) = hub.json_req("GET", url, &[], None).await?;
    assert_eq!(status, StatusCode::OK, "{url}: {result}");
    Ok(result)
}

// Covers: R-RANGE-1 R-RANGE-2 R-API-12 R-API-13 R-API-14 R-API-17
#[tokio::test]
async fn all_activity_endpoints_share_half_open_bounds_and_multi_select_filters() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine, key) = hub.enroll_with_meta("a", None, None, None).await?;
    let (_, other) = hub.enroll_with_meta("b", None, None, None).await?;
    let mut events = vec![];
    for (id, offset, model, provider, tool, amount) in [
        ("before", -4, "a", "p", Tool::Codex, 1),
        ("first", -3, "a", "p", Tool::Codex, 2),
        ("within", -2, "b", "p", Tool::ClaudeCode, 4),
        ("after", -1, "a", "p", Tool::Codex, 8),
        ("model", -2, "c", "p", Tool::Codex, 16),
        ("provider", -2, "a", "other", Tool::Codex, 32),
        ("tool", -2, "b", "p", Tool::Antigravity, 64),
    ] {
        let mut ev = event_json(
            tool,
            id,
            id,
            model,
            T0 + offset,
            amount,
            0,
            Some("git.test/org/repo"),
            None,
            false,
        )?;
        ev["provider"] = json!(provider);
        events.push(ev);
    }
    for auth in [&key, &other] {
        assert_eq!(hub.ingest(auth, json!(events)).await?.0, StatusCode::OK);
    }
    let scope = format!(
        "since_us={}&until_us={}&machine_id={machine}&tool=codex&tool=claude_code&model=a&model=b&provider=p&project=git.test%2Forg%2Frepo",
        T0 - 3,
        T0 - 1
    );
    let data = get(&hub, &format!("/api/v1/overview?{scope}")).await?;
    assert_eq!(data["total_tokens"]["input_tokens"], 6);
    assert_eq!(data["unpriced_events"], 2);
    let data = get(&hub, &format!("/api/v1/attribution?by=model&{scope}")).await?;
    assert_eq!(data["total_tokens"], 6);
    let data = get(&hub, &format!("/api/v1/sessions?{scope}")).await?;
    assert_eq!(data["total"], 2);
    let data = get(&hub, &format!("/api/v1/machines?{scope}")).await?;
    let machines = data["machines"].as_array().ok_or("machine rows")?;
    assert_eq!(machines.len(), 3);
    for row in machines {
        assert_eq!(
            row["total_tokens"],
            if row["machine_id"] == machine { 6 } else { 0 }
        );
    }
    Ok(())
}

// Covers: R-RANGE-3
#[tokio::test]
async fn malformed_windows_and_filters_identify_the_invalid_parameter() -> TestResult {
    let hub = ApiHarness::new(None)?;
    for endpoint in ["overview", "machines", "sessions", "attribution"] {
        for (params, field) in [
            ("since_us=15", "until_us"),
            ("until_us=4", "since_us"),
            ("since_us=15&until_us=15", "until_us"),
            ("since_us=10&until_us=9", "until_us"),
            ("range=24h&since_us=1&until_us=3", "range"),
            ("time_zone=Wrong%2FZone", "time_zone"),
            ("tool=badtool", "tool"),
            ("interval=daily", "interval"),
            ("model=", "model"),
            ("range=nonsense", "range"),
            ("since_us=abc&until_us=30", "since_us"),
            ("subagents=invalid", "subagents"),
        ] {
            let uri = format!("/api/v1/{endpoint}?{params}");
            let (status, _, body) = hub.json_req("GET", &uri, &[], None).await?;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{uri}: {body}");
            assert!(
                body["error"].as_str().is_some_and(|s| s.contains(field)),
                "{uri}: {body}"
            );
        }
    }
    Ok(())
}

// Covers: R-RANGE-4 R-TIME-2
#[tokio::test]
async fn repeated_local_hour_keeps_distinct_clipped_instants_and_monday_weeks() -> TestResult {
    let hub = ApiHarness::new(Some(json!({"reporting_time_zone":"America/Toronto"})))?;
    let (_, key) = hub.enroll_with_meta("box", None, None, None).await?;
    let start = "2026-11-01T05:15:00Z"
        .parse::<Timestamp>()?
        .as_microsecond();
    let end = start + 90 * MIN_US;
    let one = event_json(Tool::Codex, "a", "1", "m", start, 1, 0, None, None, false)?;
    let two = event_json(Tool::Codex, "a", "2", "m", end - 1, 2, 0, None, None, false)?;
    assert_eq!(hub.ingest(&key, json!([one, two])).await?.0, StatusCode::OK);
    let report = get(
        &hub,
        &format!("/api/v1/overview?time_zone=UTC&since_us={start}&until_us={end}&interval=hour"),
    )
    .await?;
    assert_eq!(report["time_zone"], "America/Toronto");
    let points = report["burn_series"].as_array().ok_or("points")?;
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["start_us"], start);
    assert_eq!(points[0]["end_us"], start + 45 * MIN_US);
    assert_eq!(points[1]["start_us"], start + 45 * MIN_US);
    assert_eq!(points[1]["end_us"], end);
    assert_eq!(points[0]["total_tokens"], 1);
    assert_eq!(points[1]["total_tokens"], 2);
    let day = get(
        &hub,
        &format!("/api/v1/attribution?by=day&since_us={start}&until_us={end}"),
    )
    .await?;
    assert_eq!(day["rows"][0]["start_us"], start);
    assert_eq!(day["rows"][0]["end_us"], end);
    assert_eq!(day["rows"][0]["total_tokens"], 3);
    let weeks = get(&hub, "/api/v1/overview?range=all&interval=week").await?;
    let monday = "2026-10-26T04:00:00Z"
        .parse::<Timestamp>()?
        .as_microsecond();
    assert_eq!(weeks["burn_series"][0]["start_us"], monday);
    assert_eq!(
        weeks["burn_series"][0]["end_us"],
        monday + 7 * DAY_US + 60 * MIN_US
    );
    Ok(())
}

// Covers: R-RANGE-5
#[tokio::test]
async fn automatic_intervals_have_inclusive_duration_cutoffs() -> TestResult {
    let hub = ApiHarness::new(None)?;
    for (length, expected) in [
        (120 * MIN_US, "minute"),
        (120 * MIN_US + 1, "hour"),
        (DAY_US, "hour"),
        (DAY_US + 1, "day"),
        (90 * DAY_US, "day"),
        (90 * DAY_US + 1, "month"),
    ] {
        let report = get(
            &hub,
            &format!("/api/v1/overview?since_us={}&until_us={T0}", T0 - length),
        )
        .await?;
        assert_eq!(report["interval"], expected);
    }
    assert_eq!(
        get(&hub, "/api/v1/overview?range=all").await?["interval"],
        "month"
    );
    Ok(())
}

// Covers: R-DRILL-1
#[tokio::test]
async fn project_keys_share_origins_but_keep_equal_local_paths_separate() -> TestResult {
    let hub = ApiHarness::new(None)?;
    for name in ["a", "b"] {
        let (_, key) = hub.enroll_with_meta(name, None, None, None).await?;
        for (id, project, count) in [
            ("origin", Some("git.test/team/app"), 1),
            ("path", Some("~/team/app"), 10),
            ("missing", None, 100),
        ] {
            let event = event_json(
                Tool::Codex,
                id,
                id,
                "m",
                T0 - 1,
                count,
                0,
                project,
                None,
                false,
            )?;
            assert_eq!(hub.ingest(&key, json!([event])).await?.0, StatusCode::OK);
        }
    }
    let data = get(&hub, "/api/v1/attribution?by=project").await?;
    let rows = data["rows"].as_array().ok_or("rows")?;
    assert_eq!(rows.len(), 4);
    let mut counts = vec![];
    for row in rows {
        let key = row["key"].as_str().ok_or("key")?;
        let param = serde_urlencoded::to_string([("project", key)])?;
        let selected = get(&hub, &format!("/api/v1/attribution?{param}")).await?;
        assert_eq!(selected["total_tokens"], row["total_tokens"]);
        counts.push(row["total_tokens"].as_u64().ok_or("tokens")?);
    }
    counts.sort_unstable();
    assert_eq!(counts, [2, 10, 10, 200]);
    Ok(())
}

// Covers: R-DRILL-2 R-DRILL-3 R-RANGE-4
#[tokio::test]
async fn contributors_reconcile_fractional_costs_even_with_only_descendant_activity() -> TestResult
{
    let hub = ApiHarness::new(None)?;
    let (_, key) = hub.enroll_with_meta("a", None, None, None).await?;
    hub.state.set_price_catalog(fixed_catalog("m", 1500, 0));
    let mut events = vec![];
    for (id, parent, amount, when) in [
        ("a", None, 50, T0 - 2 * DAY_US),
        ("child", Some("a"), 1, T0 - 2 * MIN_US),
        ("b", None, 1, T0 - 2 * MIN_US),
        ("c", Some("missing"), 1, T0 - 2 * MIN_US),
        ("x", Some("y"), 4, T0 - MIN_US),
        ("y", Some("x"), 1, T0 - MIN_US),
    ] {
        events.push(event_json(
            Tool::ClaudeCode,
            id,
            id,
            "m",
            when,
            amount,
            0,
            None,
            parent,
            parent.is_some(),
        )?);
    }
    assert_eq!(hub.ingest(&key, json!(events)).await?.0, StatusCode::OK);
    let fixed = format!("since_us={}&until_us={T0}&interval=minute", T0 - 2 * MIN_US);
    let chart = get(&hub, &format!("/api/v1/overview?{fixed}")).await?;
    let points = chart["burn_series"].as_array().ok_or("series")?;
    assert_eq!(points.len(), 2);
    assert_eq!(points[0]["total_nanodollars"], 5);
    assert_eq!(points[1]["total_nanodollars"], 7);
    hub.advance(2 * DAY_US);
    for point in points {
        let list = get(
            &hub,
            &format!(
                "/api/v1/sessions?{fixed}&bucket_start_us={}&measure=cost",
                point["start_us"]
            ),
        )
        .await?;
        let sessions = list["sessions"].as_array().ok_or("groups")?;
        for (field, total) in [
            ("cost_nanodollars", "total_nanodollars"),
            ("total_tokens", "total_tokens"),
        ] {
            assert_eq!(
                sessions
                    .iter()
                    .filter_map(|s| s[field].as_u64())
                    .sum::<u64>(),
                point[total]
            );
        }
        if point["total_tokens"] == 3 {
            assert_eq!(
                sessions
                    .iter()
                    .map(|r| r["session_id"].as_str().unwrap_or_default())
                    .collect::<Vec<_>>(),
                ["a", "b", "c"]
            );
            assert_eq!(sessions[0]["cost_nanodollars"], 2);
            assert_eq!(sessions[0]["contributions"][0]["session_id"], "child");
            assert_eq!(sessions[0]["contributions"][0]["event_count"], 1);
            assert_eq!(sessions[0]["contributions"][0]["unpriced_events"], 0);
            assert_eq!(sessions[1]["cost_nanodollars"], 2);
            assert_eq!(sessions[2]["cost_nanodollars"], 1);
        } else {
            assert_eq!(sessions.len(), 1);
            assert_eq!(sessions[0]["total_tokens"], 5);
        }
    }
    Ok(())
}

// Covers: R-DRILL-4 R-DRILL-5 R-API-15
#[tokio::test]
async fn child_only_transcript_hits_link_to_exact_turn_and_never_multiply_usage() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine, key) = hub.enroll_with_meta("dev", None, None, None).await?;
    let mut events = vec![];
    for (session, parent) in [("top", None), ("worker", Some("top"))] {
        events.push(event_json(
            Tool::ClaudeCode,
            session,
            session,
            "code-fast",
            T0 - 1,
            10,
            0,
            Some("git.test/repo"),
            parent,
            parent.is_some(),
        )?);
    }
    assert_eq!(hub.ingest(&key, json!(events)).await?.0, StatusCode::OK);
    let raw = concat!(
        "{\"type\":\"user\",\"timestamp\":\"2027-01-15T07:59:00Z\",\"message\":{\"role\":\"user\",\"content\":\"Earlier\"}}\n",
        "{\"type\":\"user\",\"timestamp\":\"2027-01-15T07:59:01Z\",\"message\":{\"role\":\"user\",\"content\":\"Rareword one\"}}\n",
        "{\"type\":\"user\",\"timestamp\":\"2027-01-15T07:59:02Z\",\"message\":{\"role\":\"user\",\"content\":\"Rareword two\"}}\n"
    );
    assert_eq!(
        hub.upload_trace(&key, Tool::ClaudeCode, "worker", 0, raw.as_bytes())
            .await?,
        StatusCode::OK
    );
    hub.state.reindex_traces()?;
    for query in ["WORKer", "CODE-fas", "RePo", "rareword"] {
        let data = get(&hub, &format!("/api/v1/sessions?q={query}")).await?;
        assert_eq!(data["total"], 1, "{data}");
        assert_eq!(data["sessions"][0]["session_id"], "top");
        assert_eq!(data["sessions"][0]["total_tokens"], 20);
    }
    let data = get(&hub, "/api/v1/sessions?q=rareword").await?;
    let hits = data["sessions"][0]["matches"].as_array().ok_or("matches")?;
    assert_eq!(hits.len(), 2);
    assert_eq!(data["matches_truncated"], false);
    let transcript = get(
        &hub,
        &format!("/api/v1/traces/sessions/{machine}/worker?tool=claude_code"),
    )
    .await?;
    for hit in hits {
        assert_eq!(hit["session_id"], "worker");
        let turn = hit["turn_index"].as_u64().ok_or("turn")?;
        assert_eq!(
            transcript["turns"][usize::try_from(turn)?]["content"],
            hit["snippet"]
        );
    }
    assert_eq!(get(&hub, "/api/v1/sessions?q=absent").await?["total"], 0);
    assert_eq!(
        get(&hub, "/api/v1/sessions?q=rareword&tool=codex").await?["total"],
        0
    );
    Ok(())
}

// Covers: R-DRILL-4 R-DRILL-5 R-API-15
#[tokio::test]
async fn undated_transcript_turns_use_their_matching_sessions_activity_window() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, key) = hub.enroll_with_meta("dev", None, None, None).await?;
    let trace = b"{\"table\":\"steps\",\"idx\":1,\"fields\":{\"1\":[\"walrus reply\"]}}\n";
    for (id, us) in [("inside", T0 - 2), ("outside", T0 - 12)] {
        let event = event_json(
            Tool::Antigravity,
            id,
            id,
            "gemini",
            us,
            3,
            0,
            None,
            None,
            false,
        )?;
        assert_eq!(hub.ingest(&key, json!([event])).await?.0, StatusCode::OK);
        assert_eq!(
            hub.upload_trace(&key, Tool::Antigravity, id, 0, trace)
                .await?,
            StatusCode::OK
        );
    }
    hub.state.reindex_traces()?;
    let result = get(
        &hub,
        &format!(
            "/api/v1/sessions?q=walrus&since_us={}&until_us={T0}",
            T0 - 10
        ),
    )
    .await?;
    assert_eq!(result["total"], 1);
    assert_eq!(result["sessions"][0]["session_id"], "inside");
    assert_eq!(result["sessions"][0]["matches"][0]["turn_index"], 0);
    let all = get(&hub, "/api/v1/sessions?q=walrus&range=all").await?;
    assert_eq!(all["total"], 2);
    Ok(())
}
