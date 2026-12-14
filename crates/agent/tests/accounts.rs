use serde_json::{Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
};
use tokonomi_agent::accounts::{
    AccountTransport, CredentialStore, connect, connection, disconnect, poll_due,
};
use tokonomi_integrations::config::parse_tokonomi_config;
use tokonomi_store::TokonomiStore;

type TestResult = Result<(), Box<dyn std::error::Error>>;
const SECRET: &str = "REDACTED_FIXTURE_KEY";

#[derive(Default)]
struct Vault {
    keys: RefCell<BTreeMap<String, String>>,
    reads: Cell<usize>,
}

impl CredentialStore for Vault {
    fn store(&self, k: &str, v: &str) -> Result<(), String> {
        self.keys.borrow_mut().insert(k.to_string(), v.to_string());
        Ok(())
    }
    fn load(&self, k: &str) -> Result<String, String> {
        self.reads.set(self.reads.get() + 1);
        self.keys
            .borrow()
            .get(k)
            .cloned()
            .ok_or_else(|| "missing".to_string())
    }
    fn remove(&self, k: &str) -> Result<(), String> {
        self.keys.borrow_mut().remove(k);
        Ok(())
    }
}

struct Sample {
    fixture: Value,
    calls: Cell<usize>,
    code: Cell<u16>,
}

impl AccountTransport for Sample {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Option<&str>,
    ) -> Result<(u16, String), String> {
        self.calls.set(self.calls.get() + 1);
        let f = &self.fixture;
        assert_eq!(method, f["method"]);
        assert!(
            url.starts_with(f["url"].as_str().ok_or("fixture url")?),
            "{url}"
        );
        assert!(!url.contains(SECRET));
        let header = |name: &str| {
            headers
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v.as_str())
                .unwrap_or("")
        };
        match f["auth"].as_str() {
            Some("service_key") => {
                let parsed: Value =
                    serde_json::from_str(body.ok_or("body")?).map_err(|e| e.to_string())?;
                assert_eq!(parsed["service_key"], SECRET);
            }
            Some("basic") => assert_eq!(
                header("Authorization"),
                "Basic UkVEQUNURURfRklYVFVSRV9LRVk6"
            ),
            Some("raw") => assert_eq!(header("Authorization"), SECRET),
            Some("key") => assert_eq!(header("x-api-key"), SECRET),
            _ => assert_eq!(header("Authorization"), format!("Bearer {SECRET}")),
        }
        let response = if self.code.get() == 200 {
            f["response"].to_string()
        } else {
            format!("CANARY {SECRET}")
        };
        Ok((self.code.get(), response))
    }
}

fn samples() -> serde_json::Result<Vec<Value>> {
    serde_json::from_str(include_str!("fixtures/account_responses.json"))
}

// Covers: R-CONN-1 R-CONN-2 R-CONN-3 R-CONN-4 R-VIEW-5 INV-3
#[test]
fn consent_scopes_each_provider_and_disconnection_keeps_last_known_observation() -> TestResult {
    let now: jiff::Timestamp = "2026-01-15T12:00:00Z".parse()?;
    for fixture in samples()? {
        let provider = fixture["provider"].clone();
        let account = json!({"id":"one","kind":"metered","name":"Local","provider":provider,"scope_id":fixture["scope_id"],"payer":"personal"});
        let config = parse_tokonomi_config(&json!({"billing":{"accounts":[account]}}).to_string())?;
        let temp = tempfile::tempdir()?;
        let path = temp.path().join("s.db");
        let mut db = TokonomiStore::open(&path)?;
        let vault = Vault::default();
        let mut mock = Sample {
            fixture,
            calls: Cell::new(0),
            code: Cell::new(200),
        };
        let tick = |db: &mut TokonomiStore, t: &Sample, h: i64| -> TestResult {
            poll_due(
                db,
                &vault,
                t,
                &config,
                jiff::Timestamp::from_second(now.as_second() + h * 7200)?,
            )?;
            Ok(())
        };
        tick(&mut db, &mock, 0)?;
        assert_eq!((vault.reads.get(), mock.calls.get()), (0, 0));
        assert!(connect(&mut db, &vault, &config, "unknown", SECRET).is_err());
        assert!(connect(&mut db, &vault, &config, "one", "malformed\nkey").is_err());
        connect(&mut db, &vault, &config, "one", SECRET)?;
        assert_eq!(vault.keys.borrow().len(), 1);
        drop(db);
        let mut db = TokonomiStore::open(&path)?;
        tick(&mut db, &mock, 0)?;
        tick(&mut db, &mock, 0)?;
        assert_eq!(mock.calls.get(), 1, "{provider}");
        let data = connection(&db, "one")?;
        assert_eq!(data["status"], "connected", "{provider} {data}");
        let expected = mock.fixture["measurement"]
            .as_object()
            .ok_or("measurement")?;
        assert!(
            data["measurements"]
                .as_array()
                .is_some_and(|a| a.iter().any(|m| expected.iter().all(|(k, v)| m[k] == *v))),
            "{provider} {data}"
        );
        assert!(!data.to_string().contains("CANARY"));
        assert!(!data.to_string().contains(SECRET));
        assert!(db.list_usage_events(None)?.is_empty());
        mock.fixture["response"] = json!({"error":SECRET});
        tick(&mut db, &mock, 1)?;
        let failed = connection(&db, "one")?;
        assert_eq!(failed["status"], "error", "{provider}");
        assert_eq!(failed["measurements"], data["measurements"]);
        assert!(!failed.to_string().contains(SECRET));
        mock.code.set(401);
        tick(&mut db, &mock, 2)?;
        let reads = vault.reads.get();
        tick(&mut db, &mock, 3)?;
        assert_eq!(vault.reads.get(), reads);
        assert_eq!(mock.calls.get(), 3);
        let expired = connection(&db, "one")?;
        assert_eq!(expired["status"], "disconnected");
        assert_eq!(expired["measurements"], data["measurements"]);
        connect(&mut db, &vault, &config, "one", SECRET)?;
        disconnect(&mut db, &vault, "one")?;
        assert!(vault.keys.borrow().is_empty());
        tick(&mut db, &mock, 4)?;
        assert_eq!(mock.calls.get(), 3);
        assert_eq!(
            connection(&db, "one")?["measurements"],
            data["measurements"]
        );
        drop(db);
        for entry in std::fs::read_dir(temp.path())? {
            let bytes = std::fs::read(entry?.path())?;
            assert!(
                !bytes
                    .windows(SECRET.len())
                    .any(|window| window == SECRET.as_bytes())
            );
        }
    }
    Ok(())
}

// Covers: R-CONN-1 R-CONN-2 R-CONN-3
#[test]
fn one_expired_account_does_not_prevent_another_from_polling_or_retarget_keys() -> TestResult {
    let mut db = TokonomiStore::open_in_memory()?;
    let vault = Vault::default();
    let now: jiff::Timestamp = "2026-01-15T12:00:00Z".parse()?;
    let config = |provider: &str| {
        parse_tokonomi_config(
            &json!({"billing":{"accounts":[
            {"id":"a","name":"First","kind":"free","payer":"personal","provider":"openrouter"},
            {"id":"b","name":"Next","kind":"metered","payer":"employer","provider":provider}
            ]}})
            .to_string(),
        )
    };
    let cfg = config("openrouter")?;
    connect(&mut db, &vault, &cfg, "a", SECRET)?;
    connect(&mut db, &vault, &cfg, "b", "SECOND")?;
    struct Mixed;
    impl AccountTransport for Mixed {
        fn request(
            &self,
            _method: &str,
            url: &str,
            headers: &[(&str, String)],
            _body: Option<&str>,
        ) -> Result<(u16, String), String> {
            assert_eq!(url, "https://openrouter.ai/api/v1/key");
            if headers.iter().any(|(_, v)| v == "Bearer SECOND") {
                Ok((200,r#"{"data":{"usage":0,"limit":null,"limit_remaining":null,"limit_reset":null}}"#.into()))
            } else {
                Ok((403, String::new()))
            }
        }
    }
    poll_due(&mut db, &vault, &Mixed, &cfg, now)?;
    assert_eq!(connection(&db, "a")?["status"], "disconnected");
    assert_eq!(connection(&db, "b")?["status"], "connected");
    let reads = vault.reads.get();
    poll_due(
        &mut db,
        &vault,
        &Mixed,
        &config("deepseek")?,
        "2026-01-16T12:00:00Z".parse()?,
    )?;
    assert_eq!(vault.reads.get(), reads);
    Ok(())
}
