use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use tokonomi_store::hub::{DeletionReport, HubStore, IndexReport, TraceDeletion};

use crate::{HubError, HubState, store_err};

pub const TRACE_INDEX_INTERVAL: Duration = Duration::from_secs(5);

fn poll_data_version(store: &HubStore, last: &Mutex<Option<i64>>) -> Result<bool, HubError> {
    let current = store.data_version().map_err(store_err)?;
    let mut last = last.lock().map_err(store_err)?;
    Ok(last.replace(current).is_some_and(|prev| prev != current))
}

impl HubState {
    pub fn poll_external_changes(&self) -> Result<bool, HubError> {
        let changed = poll_data_version(&self.store, &self.data_version)?;
        if changed {
            self.events
                .refresh_usage(self.clock.now_us(), &self.local_machine_id);
        }
        Ok(changed)
    }

    pub fn reindex_traces(&self) -> Result<IndexReport, HubError> {
        self.store
            .reindex(self.blobs.as_ref(), self.clock.now_us())
            .map_err(store_err)
    }

    pub fn delete_traces(&self, target: &TraceDeletion) -> Result<DeletionReport, HubError> {
        let report = self
            .store
            .delete_traces(self.blobs.as_ref(), target)
            .map_err(store_err)?;
        if report.chunks_deleted > 0 {
            self.events
                .refresh_usage(self.clock.now_us(), &self.local_machine_id);
        }
        Ok(report)
    }

    pub fn spawn_trace_indexer(&self, interval: Duration) {
        let store: Weak<HubStore> = Arc::downgrade(&self.store);
        let blobs = Arc::clone(&self.blobs);
        let progress = Arc::clone(&self.progress);
        let clock = Arc::clone(&self.clock);
        let events = self.events.clone();
        let data_version = Arc::clone(&self.data_version);
        let local_machine_id = self.local_machine_id.clone();
        std::thread::spawn(move || {
            while let Some(store) = store.upgrade() {
                let indexed = store
                    .index_pending_with(blobs.as_ref(), clock.now_us(), |id, tool, status| {
                        if let Ok(mut p) = progress.lock() {
                            p.indexing.insert((id.to_owned(), tool), status);
                        }
                    })
                    .is_ok_and(|report| report.indexed > 0);
                // SQLite's data_version only changes for writes on other connections.
                let external = poll_data_version(&store, &data_version).unwrap_or(false);
                if indexed || external {
                    events.refresh_usage(clock.now_us(), &local_machine_id);
                }
                drop(store);
                std::thread::sleep(interval);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{HubStreamEvent, SystemClock, router};
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tokio::time::timeout;
    use tokonomi_core::model::Tool;
    use tokonomi_core::trace::encode_chunk;
    use tokonomi_store::hub::{ChunkUpload, NewMachine, SearchFilter};
    use tower::ServiceExt;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    fn pending_chunks(path: &std::path::Path) -> TestResult<HubState> {
        let state = HubState::open(
            path,
            Arc::new(SystemClock),
            Arc::new(Mutex::new(Vec::new())),
        )?;
        state.store.create_machine(&NewMachine {
            machine_id: "m_remote".into(),
            hostname: "remote".into(),
            secret_hash: vec![1; 32],
            created_at_us: 1,
        })?;
        for seq in 0..2 {
            let encoded =
                encode_chunk(br#"{"type":"user","message":{"role":"user","content":"marigold"}}"#)?;
            state.store.put_trace_chunk(
                state.blobs.as_ref(),
                &ChunkUpload {
                    machine_id: "m_remote".into(),
                    tool: Tool::ClaudeCode,
                    session_id: "s1".into(),
                    source_hash: "a".repeat(64),
                    seq,
                    sha256: encoded.sha256,
                    parser_version: 1,
                    compressed: encoded.compressed,
                },
            )?;
        }
        Ok(state)
    }

    async fn next_event(body: &mut Body) -> TestResult<HubStreamEvent> {
        let frame = timeout(Duration::from_secs(2), body.frame())
            .await?
            .ok_or("SSE ended")??;
        let data = frame.into_data().map_err(|_| "missing SSE data")?;
        let json = std::str::from_utf8(&data)?
            .lines()
            .find_map(|line| line.strip_prefix("data:"))
            .ok_or("missing event")?;
        Ok(serde_json::from_str(json)?)
    }

    async fn subscribe(state: &HubState) -> TestResult<Body> {
        let cookie = crate::routes::tests::owner_cookie(state).await?;
        let request = Request::get("/api/v1/stream")
            .header("cookie", cookie)
            .body(Body::empty())?;
        let mut body = router(state.clone()).oneshot(request).await?.into_body();
        assert_eq!(next_event(&mut body).await?.event_type, "ping");
        Ok(body)
    }

    async fn assert_refresh(state: &HubState, body: &mut Body, hits: usize) -> TestResult {
        let event = next_event(body).await?;
        assert_eq!(event.event_type, "usage_updated");
        assert_eq!(event.event_count, Some(0));
        assert_eq!(event.machine_id.as_deref(), Some(state.local_machine_id()));
        let results = state
            .store
            .search_traces("marigold", &SearchFilter::default(), 10)?;
        assert_eq!(results.len(), hits);
        Ok(())
    }

    async fn assert_idle(mut body: Body) {
        assert!(
            timeout(Duration::from_millis(60), body.frame())
                .await
                .is_err()
        );
    }

    // Covers: R-LFT-21, R-API-18, R-HUB-4
    #[tokio::test]
    async fn indexer_refreshes_search_once_per_batch_even_with_external_writes() -> TestResult {
        for external in [false, true] {
            let dir = tempfile::tempdir()?;
            let path = dir.path().join("hub.sqlite");
            let state = pending_chunks(&path)?;
            assert!(!state.poll_external_changes()?);
            if external {
                tokonomi_store::TokonomiStore::open(&path)?
                    .update_local_machine_seen("test", "linux", "arm", "1", 1)?;
            }
            let mut body = subscribe(&state).await?;
            state.spawn_trace_indexer(Duration::from_millis(10));
            assert_refresh(&state, &mut body, 2).await?;
            assert_idle(body).await;
        }
        Ok(())
    }

    // Covers: R-API-16
    #[tokio::test]
    async fn invalid_trace_deletion_explains_targets_and_keeps_chunks() -> TestResult {
        let dir = tempfile::tempdir()?;
        let state = pending_chunks(&dir.path().join("hub.sqlite"))?;
        let chunks = state.store.list_trace_chunks(None)?;
        let cookie = crate::routes::tests::owner_cookie(&state).await?;
        for (query, body) in [
            ("", ""),
            ("?older_than_days=0", ""),
            ("?machine_id=m_remote", ""),
            ("", r#"{"older_than_days":0}"#),
            ("", r#"{"older_than_days":"one"}"#),
        ] {
            let request = Request::delete(format!("/api/v1/traces{query}"))
                .header("cookie", &cookie)
                .header("x-tokonomi-request", "1")
                .body(Body::from(body))?;
            let response = router(state.clone()).oneshot(request).await?;
            assert_eq!(response.status(), axum::http::StatusCode::BAD_REQUEST);
            let json: serde_json::Value =
                serde_json::from_slice(&response.into_body().collect().await?.to_bytes())?;
            let error = json["error"].as_str().ok_or("missing error")?;
            for term in [
                "JSON body",
                "machine_id",
                "project",
                "session_id",
                "optional tool",
                "older_than_days >= 1",
            ] {
                assert!(error.contains(term), "{error}");
            }
            assert_eq!(state.store.list_trace_chunks(None)?, chunks);
        }
        Ok(())
    }

    // Covers: R-API-16, R-API-18, R-VIEW-17
    #[tokio::test]
    async fn deleting_searchable_chunks_refreshes_other_clients_only_when_removed() -> TestResult {
        let dir = tempfile::tempdir()?;
        let state = pending_chunks(&dir.path().join("hub.sqlite"))?;
        state.reindex_traces()?;
        let mut body = subscribe(&state).await?;
        let target = TraceDeletion::Machine {
            machine_id: "m_remote".into(),
        };
        assert_eq!(state.delete_traces(&target)?.chunks_deleted, 2);
        assert_refresh(&state, &mut body, 0).await?;
        assert_eq!(state.delete_traces(&target)?.chunks_deleted, 0);
        assert_idle(body).await;
        Ok(())
    }
}
