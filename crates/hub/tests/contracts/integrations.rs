use super::*;

fn catalog_item<'a>(body: &'a Value, id: &str) -> Result<&'a Value, Box<dyn Error>> {
    body["integrations"]
        .as_array()
        .ok_or("catalog")?
        .iter()
        .find(|row| row["id"] == id)
        .ok_or_else(|| format!("missing {id}").into())
}

pub(super) async fn save_config(hub: &ApiHarness, edit: impl FnOnce(&mut Value)) -> TestResult {
    let (_, headers, mut body) = hub.json_req("GET", "/api/v1/config", &[], None).await?;
    edit(&mut body["config"]);
    let (status, _, response) = hub
        .json_req(
            "PUT",
            "/api/v1/config",
            &[("if-match", headers["etag"].to_str()?.to_owned())],
            Some(body["config"].clone()),
        )
        .await?;
    assert_eq!(status, StatusCode::OK, "{response}");
    Ok(())
}

fn inventory_item(id: &str) -> Value {
    json!({"id":id,"name":"Fourth Studio","color":"#2694B8","capabilities":["usage"],"status":"detected","last_success_us":T0,"error":null})
}

// Covers: R-ACCT-6 R-CAT-1 R-CAT-3 R-CAT-4 R-DISC-4 R-CFG-9 R-VIEW-1 R-VIEW-3 R-INT-1 R-INT-3
#[tokio::test]
async fn authenticated_inventory_is_data_only_and_only_its_machine_can_use_it() -> TestResult {
    let hub = ApiHarness::new(Some(json!({"logging":{"tools":["codex"]}})))?;
    let (machine, secret) = hub.enroll_with_meta("laptop", None, None, None).await?;
    let (_, second) = hub.enroll_with_meta("other", None, None, None).await?;
    let auth = [("authorization", format!("Bearer {secret}"))];
    let endpoint = "/api/v1/agent/heartbeat";
    let payload = json!({"integrations":[inventory_item("fourth"),inventory_item("codex")]});
    assert_eq!(
        hub.json_req("POST", endpoint, &[], Some(payload.clone()))
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    let before = hub.state.active_revision();
    let (status, _, beat) = hub.json_req("POST", endpoint, &auth, Some(payload)).await?;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(beat["collection_policy"]["tools"], json!(["codex"]));
    assert_eq!(hub.state.active_revision(), before);
    assert_eq!(
        hub.json_req("POST", endpoint, &auth, Some(json!({"os":"Linux"})))
            .await?
            .0,
        StatusCode::OK
    );
    for (key, bad) in [
        ("id", "../x"),
        ("color", "url(secret)"),
        ("icon", "https://example.org/external"),
        ("name", "/Users/secret"),
        ("command", "secret"),
        ("error", "/path/secret"),
    ] {
        let mut malformed = inventory_item("malformed");
        malformed[key] = json!(bad);
        let (code, _, _) = hub
            .json_req(
                "POST",
                endpoint,
                &auth,
                Some(json!({"integrations":[malformed]})),
            )
            .await?;
        assert_eq!(code, StatusCode::BAD_REQUEST, "{key}");
    }
    let (code, _, catalog) = hub
        .json_req("GET", "/api/v1/integrations", &[], None)
        .await?;
    assert_eq!(code, StatusCode::OK);
    assert!(catalog.get("plans").is_none());
    assert!(
        catalog["integrations"]
            .as_array()
            .ok_or("integrations")?
            .iter()
            .all(|item| item.get("subscription_provider").is_none())
    );
    for (id, color) in [
        ("claude_code", "#D97757"),
        ("codex", "#10B981"),
        ("antigravity", "#818CF8"),
    ] {
        let item = catalog_item(&catalog, id)?;
        assert_eq!(item["color"], color);
        assert_ne!(item["name"], "Fourth Studio");
        assert!(
            item["icon"]
                .as_str()
                .is_some_and(|s| s.starts_with("data:image/"))
        );
        assert!(
            item["capabilities"]
                .as_array()
                .is_some_and(|a| a.contains(&json!("traces")))
        );
    }
    let item = catalog_item(&catalog, "fourth")?;
    assert_eq!(item["name"], "Fourth Studio");
    let status = item["machines"]
        .as_array()
        .ok_or("machines")?
        .iter()
        .find(|s| s["machine_id"] == machine)
        .ok_or("remote status")?;
    assert_eq!(status["last_success_us"], T0);
    assert_eq!(status["status"], "detected");
    assert_eq!(status["allowed"], false);
    assert_eq!(item["capabilities"], json!(["usage"]));
    assert!(catalog_item(&catalog, "malformed").is_err());
    let serialized = catalog.to_string();
    for bad in [
        secret.as_str(),
        "manifest.json",
        "/Users/secret",
        "example.org",
        "projects_dirs",
    ] {
        assert!(!serialized.contains(bad));
    }
    let fourth: Tool = "fourth".parse()?;
    let e = event_json(
        fourth,
        "s",
        "key",
        "test-model",
        T0,
        10,
        2,
        None,
        None,
        false,
    )?;
    assert_eq!(hub.ingest(&secret, json!([e])).await?.0, StatusCode::OK);
    assert!(
        hub.state
            .store()
            .query_usage_events(&Default::default())?
            .is_empty()
    );
    save_config(&hub, |v| {
        v["hub"]["logging"]["tools"] = json!(["codex", "fourth"])
    })
    .await?;
    let _ = hub.ingest(&second, json!([e])).await?;
    assert!(
        hub.state
            .store()
            .query_usage_events(&Default::default())?
            .is_empty()
    );
    assert_eq!(hub.ingest(&secret, json!([e])).await?.0, StatusCode::OK);
    assert_eq!(
        hub.state
            .store()
            .query_usage_events(&Default::default())?
            .len(),
        1
    );
    assert_eq!(
        hub.upload_trace(&secret, fourth, "s", 0, b"redacted\n")
            .await?,
        StatusCode::BAD_REQUEST
    );
    let reopened = HubState::open(
        &hub.dir.path().join("tokonomi.sqlite"),
        hub.clock.clone(),
        Arc::new(Mutex::new(Vec::new())),
    )?
    .with_config(&hub.dir.path().join("config.json"))?;
    assert_eq!(
        reopened
            .store()
            .query_usage_events(&Default::default())?
            .len(),
        1
    );
    let (_, _, summary) = hub
        .json_req("GET", "/api/v1/overview?tool=fourth", &[], None)
        .await?;
    assert_eq!(summary["total_tokens"]["input_tokens"], 10);
    assert_eq!(
        summary["burn_series"][0]["by_tool_nanodollars"]["fourth"],
        0
    );
    Ok(())
}

// Covers: R-CAT-2 R-API-12 R-API-13 R-VIEW-2 R-INT-3
#[tokio::test]
async fn repeated_tool_union_and_dynamic_maps_reconcile_to_exact_integer_totals() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, secret) = hub.enroll_with_meta("laptop", None, None, None).await?;
    hub.state.set_price_catalog(fixed_catalog("m", 1500, 0));
    let mut events = vec![];
    for (i, tool) in ["codex", "muse_code", "pi", "gemini_cli"]
        .into_iter()
        .enumerate()
    {
        events.push(event_json(
            tool.parse()?,
            "s",
            tool,
            "m",
            T0,
            if i == 3 { 999 } else { 1 },
            0,
            Some("project"),
            None,
            false,
        )?);
    }
    assert_eq!(hub.ingest(&secret, json!(events)).await?.0, StatusCode::OK);
    for (resource, rows, total) in [
        ("overview", "burn_series", "cost_nanodollars"),
        ("attribution", "rows", "total_cost_nanodollars"),
    ] {
        let url = format!("/api/v1/{resource}?tool=muse_code&tool=pi&tool=codex&tool=pi");
        let (status, _, data) = hub.json_req("GET", &url, &[], None).await?;
        assert_eq!(status, StatusCode::OK, "{data}");
        assert_eq!(data[total], 5);
        let row = &data[rows][0];
        let map = row["by_tool_nanodollars"]
            .as_object()
            .ok_or("by_tool map")?;
        assert_eq!(map.len(), 3);
        for id in ["codex", "pi", "muse_code"] {
            assert!(map.contains_key(id));
        }
        assert_eq!(map.values().filter_map(Value::as_u64).sum::<u64>(), 5);
        assert_eq!(row["total_tokens"], 3);
        assert!(row.get("codex_nanodollars").is_none());
    }
    assert_eq!(
        hub.json_req("GET", "/api/v1/attribution?tool=pi&made_up=x", &[], None)
            .await?
            .0,
        StatusCode::BAD_REQUEST
    );
    Ok(())
}

// Covers: R-CAT-5 R-VIEW-4 R-MAN-1 R-MAN-2 R-LFT-8
#[tokio::test]
async fn local_setup_is_revision_guarded_validates_first_and_preserves_other_settings() -> TestResult
{
    let hub = ApiHarness::new(None)?;
    let base = "/api/v1/integrations/fourth";
    let root = hub.dir.path();
    let def: Value = serde_json::from_str(include_str!(
        "../../../integrations/tests/fixtures/fourth/manifest.json"
    ))?;
    let setup = json!({"enabled":true,"dirs":[root.join("private")],"manifest":def});
    let revision = || {
        [(
            "if-match",
            format!("\"{}\"", hub.state.active_revision().unwrap_or_default()),
        )]
    };
    let old = revision();
    assert_eq!(
        hub.json_req("PUT", base, &[], Some(setup.clone())).await?.0,
        StatusCode::PRECONDITION_REQUIRED
    );
    let (status, _, result) = hub.json_req("PUT", base, &old, Some(setup.clone())).await?;
    assert_eq!(status, StatusCode::OK, "{result}");
    assert_eq!(
        hub.json_req("PUT", base, &old, Some(setup.clone()))
            .await?
            .0,
        StatusCode::CONFLICT
    );
    let manifest = root.join("integrations/fourth/manifest.json");
    let config = root.join("config.json");
    let snapshot =
        || -> std::io::Result<_> { Ok((std::fs::read(&manifest)?, std::fs::read(&config)?)) };
    let initial = snapshot()?;
    let (_, _, data) = hub.json_req("GET", base, &[], None).await?;
    assert_eq!(data["manifest"]["fields"], def["fields"]);
    assert_eq!(data["dirs"], setup["dirs"]);
    let (_, _, inventory) = hub
        .json_req("GET", "/api/v1/integrations", &[], None)
        .await?;
    assert_eq!(catalog_item(&inventory, "fourth")?["name"], "Fourth Studio");
    assert!(!inventory.to_string().contains("private"));
    for (key, value) in [
        ("exec", json!("anything")),
        ("color", json!("bad")),
        ("fields", json!({})),
        ("icon", json!("../x")),
        ("id", json!("codex")),
    ] {
        let mut bad = setup.clone();
        bad["manifest"][key] = value;
        bad["enabled"] = json!(false);
        assert_eq!(
            hub.json_req("PUT", base, &revision(), Some(bad)).await?.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(snapshot()?, initial);
    }
    let mut edit = setup.clone();
    edit["manifest"]["name"] = json!("Renamed");
    edit["enabled"] = json!(false);
    assert_eq!(
        hub.json_req("PUT", base, &revision(), Some(edit)).await?.0,
        StatusCode::OK
    );
    let (_, _, data) = hub.json_req("GET", base, &[], None).await?;
    assert_eq!(data["manifest"]["name"], "Renamed");
    assert_eq!(data["enabled"], false);
    let mut builtin = setup;
    builtin["manifest"]["id"] = json!("codex");
    assert_eq!(
        hub.json_req(
            "PUT",
            "/api/v1/integrations/codex",
            &revision(),
            Some(builtin)
        )
        .await?
        .0,
        StatusCode::BAD_REQUEST
    );
    Ok(())
}
