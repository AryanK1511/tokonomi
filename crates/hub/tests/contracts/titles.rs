use super::*;

const TITLES: &str = "/api/v1/agent/traces/titles";

// Covers: R-TITLE-3 R-AUTH-11
#[tokio::test]
async fn heartbeat_advertises_title_support_alongside_policy() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (_, secret) = hub.enroll_with_meta("agent", None, None, None).await?;
    let (status, _, body) = hub
        .json_req(
            "POST",
            "/api/v1/agent/heartbeat",
            &[("authorization", format!("Bearer {secret}"))],
            Some(json!({})),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    assert!(body["collection_policy"].is_object());
    assert_eq!(body["capabilities"]["session_titles"], true);
    Ok(())
}

// Covers: R-TITLE-6 R-TITLE-7 R-TITLE-8 R-AUTH-10 R-API-16
#[tokio::test]
async fn title_updates_are_scoped_ordered_and_cannot_restore_deleted_history() -> TestResult {
    let hub = ApiHarness::new(None)?;
    let (machine, secret) = hub.enroll_with_meta("old-agent", None, None, None).await?;
    let (_, other) = hub.enroll_with_meta("other", None, None, None).await?;
    let auth = [("authorization", format!("Bearer {secret}"))];
    let tool = Tool::ClaudeCode;
    let raw = b"{\"sessionId\":\"s\",\"type\":\"user\"}\n";
    // Old agents only upload the original chunk.
    assert_eq!(
        hub.upload_trace(&secret, tool, "s", 0, raw).await?,
        StatusCode::OK
    );
    let store = hub.state.store();
    let chunk = store
        .list_trace_chunks(Some(&machine))?
        .pop()
        .ok_or("missing chunk")?;
    let current = || store.session_title(&machine, tool, "s");
    assert_eq!(current()?, None);
    let mut update = json!({"tool":"claude_code","session_id":"s","source_hash":chunk.source_hash,
        "seq":0,"sha256":chunk.sha256,"revision":1,"title":"First"});
    assert_eq!(
        hub.json_req("POST", TITLES, &[], Some(update.clone()))
            .await?
            .0,
        StatusCode::UNAUTHORIZED
    );
    let other_auth = [("authorization", format!("Bearer {other}"))];
    let (_, _, reply) = hub
        .json_req("POST", TITLES, &other_auth, Some(update.clone()))
        .await?;
    assert!(reply.get("acknowledged_revision").is_none());
    assert_eq!(current()?, None);
    for (field, value) in [
        ("session_id", json!("other")),
        ("sha256", json!("a".repeat(64))),
        ("title", json!(42)),
    ] {
        let mut bad = update.clone();
        bad[field] = value;
        let (status, _, body) = hub.json_req("POST", TITLES, &auth, Some(bad)).await?;
        assert!(status.is_client_error());
        assert!(!body.to_string().contains("First"));
        assert_eq!(current()?, None);
    }
    let first = update.clone();
    for revision in [1, 1, 2] {
        update["revision"] = json!(revision);
        let text = if revision == 1 { "First" } else { "Renamed" };
        update["title"] = json!(text);
        let (status, _, body) = hub
            .json_req("POST", TITLES, &auth, Some(update.clone()))
            .await?;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["acknowledged_revision"], revision);
        assert_eq!(current()?.as_deref(), Some(text));
    }
    hub.json_req("POST", TITLES, &auth, Some(first)).await?;
    assert_eq!(current()?.as_deref(), Some("Renamed"));
    update["revision"] = json!(3);
    update["title"] = Value::Null;
    let (_, _, reply) = hub
        .json_req("POST", TITLES, &auth, Some(update.clone()))
        .await?;
    assert_eq!(reply["acknowledged_revision"], 3);
    assert_eq!(current()?, None);
    update["revision"] = json!(4);
    update["title"] = json!("Final");
    hub.json_req("POST", TITLES, &auth, Some(update.clone()))
        .await?;
    assert_eq!(current()?.as_deref(), Some("Final"));
    let (status, _, _) = hub
        .json_req(
            "DELETE",
            "/api/v1/traces",
            &[],
            Some(json!({"machine_id":machine,"session_id":"s"})),
        )
        .await?;
    assert_eq!(status, StatusCode::OK);
    let (_, _, reply) = hub.json_req("POST", TITLES, &auth, Some(update)).await?;
    assert_eq!(reply["missing_chunk"], true);
    assert!(store.list_trace_chunks(Some(&machine))?.is_empty());
    assert_eq!(current()?, None);
    Ok(())
}
