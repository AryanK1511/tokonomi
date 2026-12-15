use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Mutex;

use jiff::Timestamp;
use proptest::prelude::*;
use sha2::{Digest, Sha256};
use tempfile::TempDir;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, compute_event_id};
use tokonomi_core::trace::{TraceDocKind, blob_key, compute_source_hash, encode_chunk};
use tokonomi_store::hub::{
    BlobError, ChunkBlobStore, ChunkUpload, HubStore, HubStoreError, LocalFsBlobStore, NewMachine,
    PutChunkOutcome, SearchFilter, SessionRollup, TraceDeletion,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

const M_A: &str = "m_AAAAAAAAAAAAAAAAAAAAAA";
const M_B: &str = "m_BBBBBBBBBBBBBBBBBBBBBB";

#[derive(Debug, Default)]
struct MemBlobs {
    objects: Mutex<BTreeMap<String, Vec<u8>>>,
    after_read: Mutex<Option<AfterRead>>,
}

#[derive(Debug)]
enum AfterRead {
    Remove(HubStore, Option<ChunkUpload>),
    Index(HubStore),
}

impl MemBlobs {
    fn raw(&self) -> Result<std::sync::MutexGuard<'_, BTreeMap<String, Vec<u8>>>, BlobError> {
        self.objects
            .lock()
            .map_err(|_| BlobError::Io(std::io::Error::other("poisoned")))
    }

    fn len(&self) -> Result<usize, BlobError> {
        Ok(self.raw()?.len())
    }
}

impl ChunkBlobStore for MemBlobs {
    fn put(&self, key: &str, bytes: &[u8]) -> Result<(), BlobError> {
        let mut map = self.raw()?;
        match map.get(key) {
            Some(existing) if existing == bytes => Ok(()),
            Some(_) => Err(BlobError::AlreadyExists(key.to_owned())),
            None => {
                map.insert(key.to_owned(), bytes.to_vec());
                Ok(())
            }
        }
    }

    fn get(&self, key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        let bytes = self.raw()?.get(key).cloned();
        let hook = self
            .after_read
            .lock()
            .map_err(|_| std::io::Error::other("poisoned"))?
            .take();
        match hook {
            Some(AfterRead::Remove(other, replacement)) => {
                other
                    .delete_traces(
                        self,
                        &TraceDeletion::Machine {
                            machine_id: M_A.into(),
                        },
                    )
                    .map_err(std::io::Error::other)?;
                if let Some(upload) = replacement {
                    other
                        .put_trace_chunk(self, &upload)
                        .map_err(std::io::Error::other)?;
                }
            }
            Some(AfterRead::Index(other)) => {
                assert_eq!(
                    other
                        .index_pending(self, 20)
                        .map_err(std::io::Error::other)?
                        .indexed,
                    1
                );
            }
            None => {}
        }
        Ok(bytes)
    }

    fn delete(&self, key: &str) -> Result<(), BlobError> {
        self.raw()?.remove(key);
        Ok(())
    }

    fn exists(&self, key: &str) -> Result<bool, BlobError> {
        Ok(self.raw()?.contains_key(key))
    }
}

#[derive(Debug)]
struct FailingBlobs;

impl ChunkBlobStore for FailingBlobs {
    fn put(&self, _key: &str, _bytes: &[u8]) -> Result<(), BlobError> {
        Err(BlobError::Io(std::io::Error::other("disk full")))
    }

    fn get(&self, _key: &str) -> Result<Option<Vec<u8>>, BlobError> {
        Ok(None)
    }

    fn delete(&self, _key: &str) -> Result<(), BlobError> {
        Ok(())
    }

    fn exists(&self, _key: &str) -> Result<bool, BlobError> {
        Ok(false)
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn open_hub(dir: &Path) -> Result<HubStore, Box<dyn std::error::Error>> {
    let hub = HubStore::open(&dir.join("tokonomi.sqlite"))?;
    for (i, id) in [M_A, M_B].into_iter().enumerate() {
        hub.create_machine(&NewMachine {
            machine_id: id.to_owned(),
            hostname: format!("host-{i}"),
            secret_hash: vec![u8::try_from(i).unwrap_or(0); 32],
            created_at_us: 1,
        })?;
    }
    Ok(hub)
}

fn ev(
    tool: Tool,
    session: &str,
    key: &str,
    secs: i64,
    input: u64,
    project: Option<&str>,
    parent: Option<&str>,
) -> Result<UsageEvent, Box<dyn std::error::Error>> {
    Ok(UsageEvent {
        provider: None,
        billing_observed_us: None,
        billing_method: None,
        plan: None,
        actual_spend_nanodollars: None,
        response_hash: None,
        event_id: compute_event_id(tool, session, key),
        tool,
        model: "gpt-5".to_owned(),
        session_id: session.to_owned(),
        is_subagent: parent.is_some(),
        subagent_id: parent.map(|_| session.to_owned()),
        timestamp: Timestamp::from_second(secs)?,
        tokens: TokenCounts {
            input_tokens: input,
            output_tokens: input / 2,
            ..TokenCounts::default()
        },
        project: project.map(str::to_owned),
        parent_session_id: parent.map(str::to_owned),
    })
}

fn upload(
    machine: &str,
    tool: Tool,
    session: &str,
    seq: u64,
    raw: &str,
) -> Result<ChunkUpload, Box<dyn std::error::Error>> {
    let encoded = encode_chunk(raw.as_bytes())?;
    Ok(ChunkUpload {
        machine_id: machine.to_owned(),
        tool,
        session_id: session.to_owned(),
        source_hash: compute_source_hash(tool, &format!("/logs/{session}.jsonl"), None, 1),
        seq,
        sha256: encoded.sha256,
        parser_version: 1,
        compressed: encoded.compressed,
    })
}

fn codex_prompt(text: &str, secs: i64) -> String {
    let ts = Timestamp::from_second(secs).unwrap_or(Timestamp::UNIX_EPOCH);
    format!(
        r#"{{"timestamp":"{ts}","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"{text}"}}]}}}}"#
    ) + "\n"
}

fn codex_output(text: &str, secs: i64) -> String {
    let ts = Timestamp::from_second(secs).unwrap_or(Timestamp::UNIX_EPOCH);
    format!(
        r#"{{"timestamp":"{ts}","type":"response_item","payload":{{"type":"function_call_output","call_id":"c1","output":"{text}"}}}}"#
    ) + "\n"
}

fn valid_key(seq: u64) -> String {
    blob_key(M_A, Tool::Codex, &"a".repeat(64), seq)
}

fn walk_files(dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() {
            walk_files(&path, out)?;
        } else {
            out.push(path.to_string_lossy().into_owned());
        }
    }
    Ok(())
}

// Covers: R-STOR-21
#[test]
fn local_fs_put_writes_complete_object_at_key_path_without_temp_leftovers() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = LocalFsBlobStore::new(dir.path());
    let key = valid_key(0);
    blobs.put(&key, b"zstd-bytes")?;
    assert_eq!(std::fs::read(dir.path().join(&key))?, b"zstd-bytes");
    assert_eq!(blobs.get(&key)?, Some(b"zstd-bytes".to_vec()));
    assert_eq!(blobs.get(&valid_key(1))?, None);
    let mut files = Vec::new();
    walk_files(&dir.path().join("traces"), &mut files)?;
    assert_eq!(files.len(), 1);
    assert!(files.iter().all(|f| f.ends_with(".zst")));
    Ok(())
}

// Covers: R-STOR-22
#[test]
fn local_fs_put_is_immutable_and_idempotent_for_identical_bytes() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = LocalFsBlobStore::new(dir.path());
    let key = valid_key(3);
    blobs.put(&key, b"first")?;
    blobs.put(&key, b"first")?;
    assert!(matches!(
        blobs.put(&key, b"second"),
        Err(BlobError::AlreadyExists(_))
    ));
    assert_eq!(blobs.get(&key)?, Some(b"first".to_vec()));
    Ok(())
}

// Covers: R-STOR-23
#[test]
fn local_fs_rejects_keys_outside_the_blob_key_format() -> TestResult {
    let dir = TempDir::new()?;
    let root = dir.path().join("hubdata");
    let blobs = LocalFsBlobStore::new(&root);
    let hash = "a".repeat(64);
    let bad = [
        String::new(),
        "/etc/passwd".to_owned(),
        format!("traces/{M_A}/codex/{hash}/../../../escape.zst"),
        format!("traces//codex/{hash}/00000001.zst"),
        format!("traces/{M_A}/codex/{hash}/1.zst"),
        format!("traces/{M_A}/codex/{hash}/00000001.zip"),
        format!("traces/{M_A}/notatool/{hash}/00000001.zst"),
        format!("traces/{M_A}/codex/nothex/00000001.zst"),
        format!("other/{M_A}/codex/{hash}/00000001.zst"),
        format!("traces/../codex/{hash}/00000001.zst"),
    ];
    for key in &bad {
        assert!(
            matches!(blobs.put(key, b"x"), Err(BlobError::InvalidKey(_))),
            "{key}"
        );
        assert!(
            matches!(blobs.get(key), Err(BlobError::InvalidKey(_))),
            "{key}"
        );
        assert!(
            matches!(blobs.delete(key), Err(BlobError::InvalidKey(_))),
            "{key}"
        );
        assert!(
            matches!(blobs.exists(key), Err(BlobError::InvalidKey(_))),
            "{key}"
        );
    }
    assert!(!root.exists());
    Ok(())
}

// Covers: R-STOR-24
#[test]
fn local_fs_delete_removes_object_and_tolerates_absent_keys() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = LocalFsBlobStore::new(dir.path());
    let key = valid_key(5);
    blobs.put(&key, b"bytes")?;
    assert!(blobs.exists(&key)?);
    blobs.delete(&key)?;
    assert!(!blobs.exists(&key)?);
    assert_eq!(blobs.get(&key)?, None);
    blobs.delete(&key)?;
    Ok(())
}

// Covers: R-STOR-26
#[test]
fn hub_ingest_upserts_monotonically_per_machine_with_merged_metadata() -> TestResult {
    let dir = TempDir::new()?;
    let hub = open_hub(dir.path())?;
    let first = ev(Tool::Codex, "s1", "k1", 100, 50, None, None)?;
    let mut later_lower = ev(Tool::Codex, "s1", "k1", 200, 10, Some("/w/p"), Some("par"))?;
    later_lower.tokens.thinking_tokens = 7;

    let out = hub.ingest_events(M_A, std::slice::from_ref(&first))?;
    assert_eq!(out.inserted, 1);
    hub.ingest_events(M_A, &[later_lower])?;
    hub.ingest_events(M_B, std::slice::from_ref(&first))?;

    let a = hub.list_usage_events(M_A)?;
    assert_eq!(a.len(), 1);
    assert_eq!(a[0].tokens.input_tokens, 50);
    assert_eq!(a[0].tokens.output_tokens, 25);
    assert_eq!(a[0].tokens.thinking_tokens, 7);
    assert_eq!(a[0].timestamp.as_second(), 200);
    assert_eq!(a[0].project.as_deref(), Some("/w/p"));
    assert_eq!(a[0].parent_session_id.as_deref(), Some("par"));

    let b = hub.list_usage_events(M_B)?;
    assert_eq!(b, vec![first]);
    Ok(())
}

type EventSpec = (u8, u8, u64, Option<u8>, Option<u8>);

fn event_strategy() -> impl Strategy<Value = Vec<EventSpec>> {
    proptest::collection::vec(
        (
            0u8..3,
            0u8..6,
            1u64..1_000,
            proptest::option::of(0u8..3),
            proptest::option::of(0u8..2),
        ),
        1..24,
    )
}

fn build_events(spec: &[EventSpec]) -> Result<Vec<UsageEvent>, Box<dyn std::error::Error>> {
    spec.iter()
        .enumerate()
        .map(|(i, (session, key, input, project, parent))| {
            let project = project.map(|p| format!("/w/{p}"));
            let parent = parent.map(|p| format!("par-{p}"));
            let secs = 1_000 + i64::try_from(i)?;
            ev(
                Tool::Codex,
                &format!("s{session}"),
                &format!("k{key}"),
                secs,
                *input,
                project.as_deref(),
                parent.as_deref(),
            )
        })
        .collect()
}

fn expected_rollups(events: &[UsageEvent]) -> Vec<SessionRollup> {
    let mut by_session: BTreeMap<String, Vec<&UsageEvent>> = BTreeMap::new();
    for e in events {
        by_session.entry(e.session_id.clone()).or_default().push(e);
    }
    by_session
        .into_iter()
        .map(|(session_id, mut evs)| {
            evs.sort_by_key(|e| (e.timestamp, e.event_id.clone()));
            let first_known = |f: fn(&UsageEvent) -> &Option<String>| {
                evs.iter()
                    .filter_map(|e| f(e).clone())
                    .find(|s| !s.is_empty())
            };
            SessionRollup {
                machine_id: M_A.to_owned(),
                tool: Tool::Codex,
                session_id,
                project: first_known(|e| &e.project),
                parent_session_id: first_known(|e| &e.parent_session_id),
                is_subagent: evs.iter().any(|e| e.is_subagent),
                first_event_us: evs
                    .iter()
                    .map(|e| e.timestamp.as_microsecond())
                    .min()
                    .unwrap_or(0),
                last_event_us: evs
                    .iter()
                    .map(|e| e.timestamp.as_microsecond())
                    .max()
                    .unwrap_or(0),
                event_count: u64::try_from(evs.len()).unwrap_or(0),
                tokens: evs.iter().fold(TokenCounts::default(), |acc, e| {
                    acc.saturating_add(&e.tokens)
                }),
            }
        })
        .collect()
}

// Covers: R-STOR-26 R-STOR-27
proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn sessions_rollup_equals_aggregate_of_stored_events_and_reingest_is_idempotent(
        spec in event_strategy(),
        batch in 1usize..6,
    ) {
        let fail = |e: Box<dyn std::error::Error>| TestCaseError::fail(e.to_string());
        let dir = TempDir::new().map_err(|e| fail(e.into()))?;
        let hub = open_hub(dir.path()).map_err(fail)?;
        let events = build_events(&spec).map_err(fail)?;
        for chunk in events.chunks(batch) {
            hub.ingest_events(M_A, chunk).map_err(|e| fail(e.into()))?;
        }
        let stored = hub.list_usage_events(M_A).map_err(|e| fail(e.into()))?;
        let sessions = hub.list_sessions(Some(M_A)).map_err(|e| fail(e.into()))?;
        prop_assert_eq!(&sessions, &expected_rollups(&stored));

        hub.ingest_events(M_A, &events).map_err(|e| fail(e.into()))?;
        prop_assert_eq!(&hub.list_usage_events(M_A).map_err(|e| fail(e.into()))?, &stored);
        prop_assert_eq!(&hub.list_sessions(Some(M_A)).map_err(|e| fail(e.into()))?, &sessions);
    }
}

// Covers: R-STOR-28
#[test]
fn checksum_mismatch_returns_400_and_stores_nothing() -> TestResult {
    let dir = TempDir::new()?;
    let hub = open_hub(dir.path())?;
    let blobs = MemBlobs::default();
    let mut up = upload(M_A, Tool::Codex, "s1", 0, &codex_prompt("hello", 100))?;
    up.sha256 = sha256_hex(b"something else");
    let out = hub.put_trace_chunk(&blobs, &up)?;
    assert_eq!(out, PutChunkOutcome::ChecksumMismatch);
    assert_eq!(out.http_status(), 400);
    assert_eq!(blobs.len()?, 0);
    assert!(hub.list_trace_chunks(None)?.is_empty());
    Ok(())
}

// Covers: R-STOR-29
#[test]
fn chunk_retries_are_idempotent_and_conflicting_bytes_get_409() -> TestResult {
    let dir = TempDir::new()?;
    let hub = open_hub(dir.path())?;
    let blobs = MemBlobs::default();
    let up = upload(M_A, Tool::Codex, "s1", 0, &codex_prompt("hello", 100))?;
    assert_eq!(hub.put_trace_chunk(&blobs, &up)?, PutChunkOutcome::Stored);
    let before = hub.list_trace_chunks(None)?;

    let retry = hub.put_trace_chunk(&blobs, &up)?;
    assert_eq!(retry, PutChunkOutcome::AlreadyStored);
    assert_eq!(retry.http_status(), 200);

    let mut other = upload(M_A, Tool::Codex, "s1", 0, &codex_prompt("different", 100))?;
    other.source_hash = up.source_hash.clone();
    let conflict = hub.put_trace_chunk(&blobs, &other)?;
    assert_eq!(conflict, PutChunkOutcome::Conflict);
    assert_eq!(conflict.http_status(), 409);

    assert_eq!(hub.list_trace_chunks(None)?, before);
    let key = blob_key(M_A, Tool::Codex, &up.source_hash, 0);
    assert_eq!(blobs.get(&key)?, Some(up.compressed));
    Ok(())
}

// Covers: R-STOR-30
#[test]
fn new_chunk_writes_blob_then_unindexed_row_before_returning_stored() -> TestResult {
    let dir = TempDir::new()?;
    let hub = open_hub(dir.path())?;
    let blobs = MemBlobs::default();
    let up = upload(M_A, Tool::Codex, "s1", 7, &codex_prompt("hello", 100))?;
    let out = hub.put_trace_chunk(&blobs, &up)?;
    assert_eq!(out, PutChunkOutcome::Stored);
    assert_eq!(out.http_status(), 200);

    let key = blob_key(M_A, Tool::Codex, &up.source_hash, 7);
    assert_eq!(blobs.get(&key)?, Some(up.compressed.clone()));
    let rows = hub.list_trace_chunks(Some(M_A))?;
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(row.machine_id, M_A);
    assert_eq!(row.tool, Tool::Codex);
    assert_eq!(row.session_id, "s1");
    assert_eq!(row.source_hash, up.source_hash);
    assert_eq!(row.seq, 7);
    assert_eq!(row.sha256, up.sha256);
    assert_eq!(row.blob_key, key);
    assert_eq!(row.compressed_bytes, u64::try_from(up.compressed.len())?);
    assert_eq!(row.parser_version, 1);
    assert_eq!(row.indexed_at_us, None);

    let failing = upload(M_A, Tool::Codex, "s1", 8, &codex_prompt("lost", 101))?;
    assert!(hub.put_trace_chunk(&FailingBlobs, &failing).is_err());
    assert_eq!(hub.list_trace_chunks(None)?.len(), 1);
    Ok(())
}

// Covers: R-STOR-31
#[test]
fn index_pending_indexes_documents_and_caps_tool_output_at_4096_bytes() -> TestResult {
    let dir = TempDir::new()?;
    let hub = open_hub(dir.path())?;
    let blobs = MemBlobs::default();
    let long_output = format!("headword {} tailneedle", "x ".repeat(3_000));
    let raw = codex_prompt("please fix the flaky test", 100) + &codex_output(&long_output, 101);
    hub.put_trace_chunk(&blobs, &upload(M_A, Tool::Codex, "s1", 0, &raw)?)?;

    let report = hub.index_pending(&blobs, 5_000)?;
    assert_eq!(report.indexed, 1);
    assert_eq!(hub.list_trace_chunks(None)?[0].indexed_at_us, Some(5_000));
    assert_eq!(hub.index_pending(&blobs, 6_000)?.indexed, 0);

    let all = SearchFilter::default();
    let hits = hub.search_traces("flaky", &all, 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, TraceDocKind::Prompt);
    let hits = hub.search_traces("headword", &all, 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].kind, TraceDocKind::ToolOutput);
    assert!(hub.search_traces("tailneedle", &all, 10)?.is_empty());
    Ok(())
}

fn indexed_hub(dir: &Path, blobs: &MemBlobs) -> Result<HubStore, Box<dyn std::error::Error>> {
    let hub = open_hub(dir)?;
    hub.ingest_events(
        M_A,
        &[
            ev(Tool::Codex, "s1", "k1", 100, 10, Some("/w/one"), None)?,
            ev(Tool::Codex, "s2", "k1", 100, 10, Some("/w/two"), None)?,
        ],
    )?;
    hub.ingest_events(
        M_B,
        &[ev(Tool::Codex, "s1", "k1", 100, 10, Some("/w/one"), None)?],
    )?;
    hub.put_trace_chunk(
        blobs,
        &upload(
            M_A,
            Tool::Codex,
            "s1",
            0,
            &(codex_prompt("fix the flaky test", 100) + &codex_prompt("also check lints", 150)),
        )?,
    )?;
    hub.put_trace_chunk(
        blobs,
        &upload(
            M_A,
            Tool::Codex,
            "s2",
            0,
            &codex_prompt("flaky deploy", 300),
        )?,
    )?;
    hub.put_trace_chunk(
        blobs,
        &upload(
            M_B,
            Tool::Codex,
            "s1",
            0,
            &codex_prompt("flaky network", 500),
        )?,
    )?;
    hub.index_pending(blobs, 1)?;
    Ok(hub)
}

const QUERY_CHARS: &str = r#"[a-zA-Z0-9 "'*():^+\-.,/\\]{0,24}"#;

// Covers: R-STOR-33
proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]
    #[test]
    fn search_accepts_any_query_text_without_error(query in QUERY_CHARS) {
        let fail = |e: Box<dyn std::error::Error>| TestCaseError::fail(e.to_string());
        let dir = TempDir::new().map_err(|e| fail(e.into()))?;
        let blobs = MemBlobs::default();
        let hub = indexed_hub(dir.path(), &blobs).map_err(fail)?;
        let hits = hub.search_traces(&query, &SearchFilter::default(), 10);
        prop_assert!(hits.is_ok());
        if query.trim().is_empty() {
            prop_assert!(hits.map(|h| h.is_empty()).unwrap_or(false));
        }
    }
}

// Covers: R-STOR-33
#[test]
fn search_terms_are_plain_text_and_all_must_match() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let hub = indexed_hub(dir.path(), &blobs)?;
    let all = SearchFilter::default();
    assert!(hub.search_traces("", &all, 10)?.is_empty());
    assert!(hub.search_traces("   ", &all, 10)?.is_empty());
    assert_eq!(hub.search_traces("flaky test", &all, 10)?.len(), 1);
    assert!(hub.search_traces("flaky lints", &all, 10)?.is_empty());
    assert!(hub.search_traces("flaky OR lints", &all, 10)?.is_empty());
    assert!(hub.search_traces("flak*", &all, 10)?.is_empty());
    assert!(hub.search_traces("\"unterminated", &all, 10)?.is_empty());
    Ok(())
}

// Covers: R-STOR-34
#[test]
fn search_filters_orders_deterministically_and_caps_at_200() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let hub = indexed_hub(dir.path(), &blobs)?;
    let all = SearchFilter::default();

    let hits = hub.search_traces("flaky", &all, 10)?;
    assert_eq!(hits.len(), 3);
    assert_eq!(hub.search_traces("flaky", &all, 10)?, hits);
    for h in &hits {
        assert_eq!(h.kind, TraceDocKind::Prompt);
        assert_eq!(h.tool, Tool::Codex);
        assert_eq!(h.seq, 0);
        assert_eq!(h.source_hash.len(), 64);
        assert!(h.snippet.contains("flaky"));
        assert!(!h.snippet.contains('<') && !h.snippet.contains('>'));
    }

    let by = |f: SearchFilter| -> Result<BTreeSet<(String, String)>, HubStoreError> {
        Ok(hub
            .search_traces("flaky", &f, 10)?
            .into_iter()
            .map(|h| (h.machine_id, h.session_id))
            .collect())
    };
    let pair = |m: &str, s: &str| (m.to_owned(), s.to_owned());
    assert_eq!(
        by(SearchFilter {
            machine_id: Some(M_B.to_owned()),
            ..all.clone()
        })?,
        BTreeSet::from([pair(M_B, "s1")])
    );
    assert_eq!(
        by(SearchFilter {
            project: Some("/w/one".to_owned()),
            ..all.clone()
        })?,
        BTreeSet::from([pair(M_A, "s1"), pair(M_B, "s1")])
    );
    assert_eq!(
        by(SearchFilter {
            session_id: Some("s2".to_owned()),
            ..all.clone()
        })?,
        BTreeSet::from([pair(M_A, "s2")])
    );
    assert!(
        by(SearchFilter {
            tool: Some(Tool::ClaudeCode),
            ..all.clone()
        })?
        .is_empty()
    );
    let micros = |s: i64| s * 1_000_000;
    assert_eq!(
        by(SearchFilter {
            since_us: Some(micros(200)),
            until_us: Some(micros(400)),
            ..all.clone()
        })?,
        BTreeSet::from([pair(M_A, "s2")])
    );
    assert_eq!(
        by(SearchFilter {
            since_us: Some(micros(100)),
            until_us: Some(micros(300)),
            ..all.clone()
        })?,
        BTreeSet::from([pair(M_A, "s1")])
    );
    let at_100 = hub.search_traces(
        "flaky",
        &SearchFilter {
            session_id: Some("s1".to_owned()),
            machine_id: Some(M_A.to_owned()),
            ..all.clone()
        },
        10,
    )?;
    assert_eq!(at_100.len(), 1);
    assert_eq!(at_100[0].timestamp_us, Some(micros(100)));

    let many: String = (0..250)
        .map(|i| codex_prompt(&format!("needle number {i}"), 1_000 + i))
        .collect();
    hub.put_trace_chunk(&blobs, &upload(M_A, Tool::Codex, "s3", 0, &many)?)?;
    hub.index_pending(&blobs, 2)?;
    assert_eq!(hub.search_traces("needle", &all, 1_000)?.len(), 200);
    assert_eq!(hub.search_traces("needle", &all, 5)?.len(), 5);
    Ok(())
}

// Covers: R-STOR-35 R-STOR-37
#[test]
fn reindex_rebuilds_from_archive_and_skips_missing_or_corrupt_chunks() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let hub = indexed_hub(dir.path(), &blobs)?;
    let usage_before = (hub.list_usage_events(M_A)?, hub.list_usage_events(M_B)?);
    let sessions_before = hub.list_sessions(None)?;

    let chunks = hub.list_trace_chunks(None)?;
    let s2 = chunks
        .iter()
        .find(|c| c.session_id == "s2")
        .ok_or("s2 chunk")?;
    let b_s1 = chunks
        .iter()
        .find(|c| c.machine_id == M_B)
        .ok_or("m_b chunk")?;
    blobs
        .raw()?
        .insert(s2.blob_key.clone(), b"not zstd".to_vec());
    blobs.raw()?.remove(&b_s1.blob_key);

    let report = hub.reindex(&blobs, 9)?;
    assert_eq!(report.indexed, 1);
    assert_eq!(report.skipped, 2);
    assert_eq!(report.warnings.len(), 2);

    let all = SearchFilter::default();
    let hits = hub.search_traces("flaky", &all, 10)?;
    assert_eq!(hits.len(), 1);
    assert_eq!(
        (hits[0].machine_id.as_str(), hits[0].session_id.as_str()),
        (M_A, "s1")
    );
    assert_eq!(hub.search_traces("lints", &all, 10)?.len(), 1);

    assert_eq!(
        (hub.list_usage_events(M_A)?, hub.list_usage_events(M_B)?),
        usage_before
    );
    assert_eq!(hub.list_sessions(None)?, sessions_before);
    Ok(())
}

fn deletion_hub(dir: &Path, blobs: &MemBlobs) -> Result<HubStore, Box<dyn std::error::Error>> {
    let hub = open_hub(dir)?;
    hub.ingest_events(
        M_A,
        &[
            ev(Tool::Codex, "parent", "k", 100, 10, Some("/w/one"), None)?,
            ev(
                Tool::Codex,
                "child",
                "k",
                110,
                10,
                Some("/w/two"),
                Some("parent"),
            )?,
            ev(Tool::Codex, "other", "k", 120, 10, Some("/w/two"), None)?,
        ],
    )?;
    hub.ingest_events(
        M_B,
        &[ev(
            Tool::Codex,
            "parent",
            "k",
            130,
            10,
            Some("/w/one"),
            None,
        )?],
    )?;
    for (m, s) in [
        (M_A, "parent"),
        (M_A, "child"),
        (M_A, "other"),
        (M_B, "parent"),
    ] {
        let text = format!("marker{} {s}", if m == M_A { "a" } else { "b" });
        hub.put_trace_chunk(
            blobs,
            &upload(m, Tool::Codex, s, 0, &codex_prompt(&text, 100))?,
        )?;
    }
    hub.index_pending(blobs, 1)?;
    Ok(hub)
}

fn remaining(
    hub: &HubStore,
    blobs: &MemBlobs,
) -> Result<BTreeSet<(String, String)>, Box<dyn std::error::Error>> {
    let rows = hub.list_trace_chunks(None)?;
    for r in &rows {
        assert!(blobs.exists(&r.blob_key)?);
    }
    assert_eq!(blobs.len()?, rows.len());
    let searchable: BTreeSet<(String, String)> = hub
        .search_traces("parent", &SearchFilter::default(), 50)?
        .into_iter()
        .chain(hub.search_traces("child", &SearchFilter::default(), 50)?)
        .chain(hub.search_traces("other", &SearchFilter::default(), 50)?)
        .map(|h| (h.machine_id, h.session_id))
        .collect();
    let stored: BTreeSet<(String, String)> = rows
        .into_iter()
        .map(|r| (r.machine_id, r.session_id))
        .collect();
    assert_eq!(searchable, stored);
    Ok(stored)
}

// Covers: R-STOR-36 R-STOR-37
#[test]
fn trace_deletion_by_session_project_or_machine_includes_children_and_keeps_usage() -> TestResult {
    let p = |m: &str, s: &str| (m.to_owned(), s.to_owned());
    let cases = [
        (
            TraceDeletion::Session {
                machine_id: M_A.to_owned(),
                tool: Tool::Codex,
                session_id: "parent".to_owned(),
            },
            BTreeSet::from([p(M_A, "other"), p(M_B, "parent")]),
            2u64,
        ),
        (
            TraceDeletion::Project {
                project: "/w/one".to_owned(),
            },
            BTreeSet::from([p(M_A, "other")]),
            3,
        ),
        (
            TraceDeletion::Machine {
                machine_id: M_B.to_owned(),
            },
            BTreeSet::from([p(M_A, "parent"), p(M_A, "child"), p(M_A, "other")]),
            1,
        ),
    ];
    for (target, want, deleted) in cases {
        let dir = TempDir::new()?;
        let blobs = MemBlobs::default();
        let hub = deletion_hub(dir.path(), &blobs)?;
        let usage_before = (hub.list_usage_events(M_A)?, hub.list_usage_events(M_B)?);
        let sessions_before = hub.list_sessions(None)?;

        let report = hub.delete_traces(&blobs, &target)?;
        assert_eq!(report.chunks_deleted, deleted, "{target:?}");
        assert_eq!(remaining(&hub, &blobs)?, want, "{target:?}");

        hub.index_pending(&blobs, 2)?;
        hub.reindex(&blobs, 3)?;
        assert_eq!(remaining(&hub, &blobs)?, want, "{target:?}");
        assert_eq!(
            (hub.list_usage_events(M_A)?, hub.list_usage_events(M_B)?),
            usage_before
        );
        assert_eq!(hub.list_sessions(None)?, sessions_before);
    }
    Ok(())
}

// Covers: R-DRILL-4 R-STOR-34
#[test]
fn search_filters_the_full_session_key_before_limiting_ranked_hits() -> TestResult {
    let dir = TempDir::new()?;
    let blobs = MemBlobs::default();
    let hub = indexed_hub(dir.path(), &blobs)?;
    let filter = SearchFilter::default();
    let all = hub.search_transcript_turns(&blobs, "flaky", &filter, 3)?;
    assert_eq!(all.len(), 3);
    let last = &all[2].0;
    let scope = BTreeSet::from([(last.machine_id.clone(), last.tool, last.session_id.clone())]);
    assert_eq!(
        hub.search_scoped_turns(&blobs, "flaky", &filter, 1, &scope)?,
        all[2..]
    );
    assert!(
        hub.search_scoped_turns(&blobs, "flaky", &filter, 3, &BTreeSet::new())?
            .is_empty()
    );
    let other_tool = BTreeSet::from([(
        last.machine_id.clone(),
        Tool::ClaudeCode,
        last.session_id.clone(),
    )]);
    assert!(
        hub.search_scoped_turns(&blobs, "flaky", &filter, 3, &other_tool)?
            .is_empty()
    );
    Ok(())
}

// Covers: R-STOR-31 R-STOR-35 R-STOR-36
#[test]
fn indexing_cannot_resurrect_text_removed_or_replaced_after_blob_read() -> TestResult {
    for rebuild in [false, true] {
        for replace in [false, true] {
            let dir = TempDir::new()?;
            let hub = open_hub(dir.path())?;
            let other = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
            let blobs = MemBlobs::default();
            let chunk = |text| upload(M_A, Tool::Codex, "s1", 0, &codex_prompt(text, 100));
            hub.put_trace_chunk(&blobs, &chunk("sensitive")?)?;
            if rebuild {
                hub.index_pending(&blobs, 1)?;
            }
            let replacement = if replace {
                Some(chunk("replacement")?)
            } else {
                None
            };
            *blobs.after_read.lock().unwrap() = Some(AfterRead::Remove(other, replacement));
            let report = if rebuild {
                hub.reindex(&blobs, 10)?
            } else {
                hub.index_pending(&blobs, 10)?
            };
            let search = |term| hub.search_traces(term, &SearchFilter::default(), 10);
            assert!(
                search("sensitive")?.is_empty(),
                "a removed chunk must leave no search hits"
            );
            assert_eq!(report.indexed, 0);
            if replace {
                assert_eq!(hub.index_pending(&blobs, 20)?.indexed, 1);
                assert_eq!(search("replacement")?.len(), 1);
            }
        }
    }
    Ok(())
}

// Covers: R-STOR-31
#[test]
fn competing_indexers_commit_a_chunk_exactly_once() -> TestResult {
    let dir = TempDir::new()?;
    let hub = open_hub(dir.path())?;
    let other = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
    let blobs = MemBlobs::default();
    hub.put_trace_chunk(
        &blobs,
        &upload(M_A, Tool::Codex, "s1", 0, &codex_prompt("unique", 100))?,
    )?;
    *blobs.after_read.lock().unwrap() = Some(AfterRead::Index(other));
    assert_eq!(hub.index_pending(&blobs, 10)?.indexed, 0);
    assert_eq!(hub.list_trace_chunks(None)?[0].indexed_at_us, Some(20));
    assert_eq!(
        hub.search_traces("unique", &SearchFilter::default(), 10)?
            .len(),
        1
    );
    Ok(())
}
