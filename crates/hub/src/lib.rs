mod api;
mod sse;

use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock, Weak};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Path as UrlPath, State};
use axum::http::header::{AUTHORIZATION, ETAG, IF_MATCH};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use thiserror::Error;
use tokonomi_core::config::{
    CollectionPolicy, ConfigError, HubConfig, default_hub_config_json,
    default_tokonomi_config_json, parse_hub_config, parse_tokonomi_config,
};
use tokonomi_core::model::UsageEvent;
use tokonomi_core::pricing::{PriceCatalog, bundled_price_catalog};

use tokonomi_hub_store::schema::{join_tokens, machines};
use tokonomi_hub_store::{ChunkBlobStore, ChunkUpload, HubStore, LocalFsBlobStore};
pub use tokonomi_hub_store::{DeletionReport, IndexReport, TraceDeletion};
use tokonomi_store::unified::TokonomiStore;

use crate::api::format_ts_us;
pub use crate::sse::HubStreamEvent;
use crate::sse::{DEFAULT_SSE_PING_INTERVAL, EventBroadcaster};

const JOIN_TOKEN_TTL_US: i64 = 900_000_000;
const JOIN_TOKEN_PREFIX: &str = "tkj_";
const MACHINE_SECRET_PREFIX: &str = "tks_";
const MACHINE_ID_PREFIX: &str = "m_";
const SECRET_BYTES: usize = 32;
const MACHINE_ID_BYTES: usize = 16;
const MAX_HOSTNAME_BYTES: usize = 255;
const CONFIG_POLL_INTERVAL: Duration = Duration::from_millis(500);
pub const TRACE_INDEX_INTERVAL: Duration = Duration::from_secs(5);

pub trait Clock: Send + Sync + fmt::Debug {
    fn now_us(&self) -> i64;
}

#[derive(Copy, Clone, Debug, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_us(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_micros()).unwrap_or(i64::MAX))
    }
}

pub type AuditWriter = Arc<Mutex<dyn Write + Send>>;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
enum ConfigFormat {
    Hub,
    Tokonomi,
}

const AGENT_OWNED_CONFIG_KEYS: [&str; 5] = ["db_path", "sources", "watcher", "capture", "sync"];

impl ConfigFormat {
    fn default_text(self) -> String {
        match self {
            Self::Hub => default_hub_config_json(),
            Self::Tokonomi => default_tokonomi_config_json(),
        }
    }

    fn parse(self, text: &str) -> Result<(HubConfig, Value), ConfigError> {
        let config = match self {
            Self::Hub => parse_hub_config(text)?,
            Self::Tokonomi => parse_tokonomi_config(text)?.hub_config(),
        };
        let value = serde_json::from_str(text)?;
        Ok((config, value))
    }

    fn machines_mut(self, root: &mut serde_json::Map<String, Value>) -> Option<&mut Value> {
        let parent = match self {
            Self::Hub => root,
            Self::Tokonomi => root
                .entry("hub")
                .or_insert_with(|| json!({}))
                .as_object_mut()?,
        };
        Some(parent.entry("machines").or_insert_with(|| json!({})))
    }
}

#[derive(Debug)]
struct ConfigState {
    format: ConfigFormat,
    path: Option<PathBuf>,
    active: HubConfig,
    active_value: Value,
    revision: Option<String>,
    disk_digest: Option<String>,
    error: Option<String>,
}

impl ConfigState {
    fn activate(&mut self, active: HubConfig, value: Value, digest: String) {
        self.active = active;
        self.active_value = value;
        self.revision = Some(digest.clone());
        self.disk_digest = Some(digest);
        self.error = None;
    }
}

fn hex_digest(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".tmp-{}", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

fn create_no_clobber(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp_name = path.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".init-{}", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    std::fs::write(&tmp, bytes)?;
    let linked = std::fs::hard_link(&tmp, path);
    let _ = std::fs::remove_file(&tmp);
    match linked {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
        _ => Ok(()),
    }
}

fn reload_config(config: &Mutex<ConfigState>, events: &EventBroadcaster, clock: &dyn Clock) {
    let activated_digest = {
        let Ok(mut state) = config.lock() else {
            return;
        };
        let Some(path) = state.path.clone() else {
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let digest = hex_digest(&bytes);
        if state.disk_digest.as_deref() == Some(digest.as_str()) {
            return;
        }
        let format = state.format;
        let parsed = std::str::from_utf8(&bytes)
            .map_err(|e| e.to_string())
            .and_then(|text| format.parse(text).map_err(|e| e.message));
        match parsed {
            Ok((active, value)) => {
                let changed = state.revision.as_deref() != Some(digest.as_str());
                state.activate(active, value, digest.clone());
                changed.then_some(digest)
            }
            Err(err) => {
                state.disk_digest = Some(digest);
                state.error = Some(err);
                None
            }
        }
    };
    if let Some(rev) = activated_digest {
        events.send(HubStreamEvent::config_changed(
            format_ts_us(clock.now_us()),
            rev,
        ));
    }
}

#[derive(Clone)]
pub struct HubState {
    pub(crate) store: Arc<HubStore>,
    pub(crate) blobs: Arc<dyn ChunkBlobStore>,
    pub(crate) clock: Arc<dyn Clock>,
    audit: AuditWriter,
    config: Arc<Mutex<ConfigState>>,
    price_catalog: Arc<RwLock<PriceCatalog>>,
    pub(crate) events: EventBroadcaster,
    pub(crate) sse_ping_interval: Duration,
    pub(crate) local_machine_id: Option<String>,
    data_version: Arc<Mutex<Option<i64>>>,
}

impl fmt::Debug for HubState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubState")
            .field("clock", &self.clock)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Queryable)]
pub struct MachineInfo {
    pub machine_id: String,
    pub hostname: String,
    pub created_at_us: i64,
    pub revoked_at_us: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuedJoinToken {
    pub join_token: String,
    pub expires_at_us: i64,
    pub machine_id: Option<String>,
    pub join_command: String,
}

#[derive(Debug, Error)]
pub enum HubError {
    #[error("machine not found: {0}")]
    MachineNotFound(String),
    #[error("hub store error: {0}")]
    Store(String),
}

enum EnrollOutcome {
    Created {
        machine_id: String,
        machine_secret: String,
        hostname: String,
    },
    Unauthorized,
    BadRequest,
    SelfEnrollment,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct CreateJoinTokenRequest {
    machine_id: Option<String>,
}

pub(crate) fn store_err(err: impl fmt::Display) -> HubError {
    HubError::Store(err.to_string())
}

fn random_base64url(len: usize) -> Result<String, HubError> {
    let mut buf = vec![0u8; len];
    getrandom::fill(&mut buf).map_err(store_err)?;
    Ok(URL_SAFE_NO_PAD.encode(buf))
}

fn digest(value: &str) -> Vec<u8> {
    Sha256::digest(value.as_bytes()).to_vec()
}

fn poll_data_version(
    store: &HubStore,
    last: &Mutex<Option<i64>>,
    events: &EventBroadcaster,
    clock: &dyn Clock,
    local_machine_id: &str,
) -> Result<bool, HubError> {
    let current = store.data_version().map_err(store_err)?;
    let mut last = last.lock().map_err(store_err)?;
    let changed = last.is_some_and(|prev| prev != current);
    *last = Some(current);
    drop(last);
    if changed {
        events.send(HubStreamEvent::usage_updated(
            format_ts_us(clock.now_us()),
            local_machine_id.to_owned(),
            0,
        ));
    }
    Ok(changed)
}

impl HubState {
    fn from_store(
        store: HubStore,
        data_dir: &Path,
        clock: Arc<dyn Clock>,
        audit: AuditWriter,
        format: ConfigFormat,
        local_machine_id: Option<String>,
    ) -> Result<Self, HubError> {
        let (active, active_value) = format.parse(&format.default_text()).map_err(store_err)?;
        let data_version = match local_machine_id {
            Some(_) => Some(store.data_version().map_err(store_err)?),
            None => None,
        };
        Ok(Self {
            store: Arc::new(store),
            blobs: Arc::new(LocalFsBlobStore::new(data_dir)),
            clock,
            audit,
            config: Arc::new(Mutex::new(ConfigState {
                format,
                path: None,
                active,
                active_value,
                revision: None,
                disk_digest: None,
                error: None,
            })),
            price_catalog: Arc::new(RwLock::new(bundled_price_catalog())),
            events: EventBroadcaster::new(),
            sse_ping_interval: DEFAULT_SSE_PING_INTERVAL,
            local_machine_id,
            data_version: Arc::new(Mutex::new(data_version)),
        })
    }

    pub fn open(
        db_path: &Path,
        clock: Arc<dyn Clock>,
        audit: AuditWriter,
    ) -> Result<Self, HubError> {
        let store = HubStore::open(db_path).map_err(store_err)?;
        let data_dir = db_path.parent().unwrap_or(Path::new("."));
        Self::from_store(store, data_dir, clock, audit, ConfigFormat::Hub, None)
    }

    pub fn open_unified(
        db_path: &Path,
        clock: Arc<dyn Clock>,
        audit: AuditWriter,
    ) -> Result<Self, HubError> {
        let local_machine_id = TokonomiStore::open(db_path)
            .and_then(|store| store.local_machine_id())
            .map_err(store_err)?;
        let store = HubStore::open_unified(db_path).map_err(store_err)?;
        let data_dir = db_path.parent().unwrap_or(Path::new("."));
        Self::from_store(
            store,
            data_dir,
            clock,
            audit,
            ConfigFormat::Tokonomi,
            Some(local_machine_id),
        )
    }

    fn load_config_file(
        self,
        config_path: &Path,
        format: ConfigFormat,
    ) -> Result<Self, ConfigError> {
        let io_err = |e: std::io::Error| ConfigError {
            message: format!("{}: {e}", config_path.display()),
            line: None,
            column: None,
        };
        if !config_path.exists() {
            if let Some(parent) = config_path.parent() {
                std::fs::create_dir_all(parent).map_err(io_err)?;
            }
            create_no_clobber(config_path, format.default_text().as_bytes()).map_err(io_err)?;
        }
        let bytes = std::fs::read(config_path).map_err(io_err)?;
        let text = std::str::from_utf8(&bytes).map_err(|e| ConfigError {
            message: e.to_string(),
            line: None,
            column: None,
        })?;
        let (active, value) = format.parse(text)?;
        if let Ok(mut state) = self.config.lock() {
            state.format = format;
            state.path = Some(config_path.to_path_buf());
            state.activate(active, value, hex_digest(&bytes));
        }
        Ok(self)
    }

    pub fn with_config(self, config_path: &Path) -> Result<Self, ConfigError> {
        self.load_config_file(config_path, ConfigFormat::Hub)
    }

    pub fn with_tokonomi_config(self, config_path: &Path) -> Result<Self, ConfigError> {
        self.load_config_file(config_path, ConfigFormat::Tokonomi)
    }

    pub fn watch_config(&self) {
        let config: Weak<Mutex<ConfigState>> = Arc::downgrade(&self.config);
        let events = self.events.clone();
        let clock = Arc::clone(&self.clock);
        std::thread::spawn(move || {
            while let Some(config) = config.upgrade() {
                reload_config(&config, &events, clock.as_ref());
                drop(config);
                std::thread::sleep(CONFIG_POLL_INTERVAL);
            }
        });
    }

    pub fn active_revision(&self) -> Option<String> {
        self.config.lock().ok().and_then(|s| s.revision.clone())
    }

    pub fn with_price_catalog(self, catalog: PriceCatalog) -> Self {
        self.set_price_catalog(catalog);
        self
    }

    pub fn local_machine_id(&self) -> Result<String, HubError> {
        self.local_machine_id.clone().ok_or_else(|| {
            HubError::Store("hub was not opened on a unified Tokonomi Store".to_owned())
        })
    }

    pub fn update_local_machine_seen(
        &self,
        hostname: &str,
        os: &str,
        arch: &str,
        agent_version: &str,
        now_us: i64,
    ) -> Result<(), HubError> {
        let local_id = self.local_machine_id()?;
        diesel::update(machines::table.find(&local_id))
            .set(machines::hostname.eq(hostname))
            .execute(&mut *self.conn()?)
            .map_err(store_err)?;
        self.store
            .record_machine_seen(&local_id, now_us, Some(os), Some(arch), Some(agent_version))
            .map_err(store_err)
    }

    pub fn poll_external_changes(&self) -> Result<bool, HubError> {
        let local_id = self.local_machine_id()?;
        poll_data_version(
            &self.store,
            &self.data_version,
            &self.events,
            self.clock.as_ref(),
            &local_id,
        )
    }

    pub fn set_price_catalog(&self, catalog: PriceCatalog) {
        match self.price_catalog.write() {
            Ok(mut guard) => *guard = catalog,
            Err(poisoned) => *poisoned.into_inner() = catalog,
        }
    }

    pub fn price_catalog(&self) -> PriceCatalog {
        match self.price_catalog.read() {
            Ok(guard) => guard.clone(),
            Err(poisoned) => poisoned.into_inner().clone(),
        }
    }

    pub fn with_sse_ping_interval(mut self, interval: Duration) -> Self {
        self.sse_ping_interval = interval;
        self
    }

    pub fn bind_addr(&self) -> String {
        self.with_active(HubConfig::bind_addr)
    }

    pub(crate) fn with_active<T>(&self, f: impl FnOnce(&HubConfig) -> T) -> T {
        reload_config(&self.config, &self.events, self.clock.as_ref());
        match self.config.lock() {
            Ok(state) => f(&state.active),
            Err(poisoned) => f(&poisoned.into_inner().active),
        }
    }

    fn collection_policy(&self, machine_id: &str) -> CollectionPolicy {
        self.with_active(|c| c.collection_policy(machine_id))
    }

    fn ensure_machine_entry(&self, machine_id: &str, hostname: &str) -> Result<(), HubError> {
        reload_config(&self.config, &self.events, self.clock.as_ref());
        let mut state = self.config.lock().map_err(store_err)?;
        let Some(path) = state.path.clone() else {
            return Ok(());
        };
        if state.error.is_some() || state.active.machines.contains_key(machine_id) {
            return Ok(());
        }
        let format = state.format;
        let mut value = state.active_value.clone();
        let Some(root) = value.as_object_mut() else {
            return Ok(());
        };
        if let Some(map) = format.machines_mut(root).and_then(Value::as_object_mut) {
            map.insert(machine_id.to_owned(), json!({ "hostname": hostname }));
        }
        let mut text = serde_json::to_string_pretty(&value).map_err(store_err)?;
        text.push('\n');
        let (active, value) = format.parse(&text).map_err(store_err)?;
        write_atomic(&path, text.as_bytes()).map_err(store_err)?;
        state.activate(active, value, hex_digest(text.as_bytes()));
        Ok(())
    }

    fn store_events(&self, machine_id: &str, events: &[UsageEvent]) -> Result<(), HubError> {
        self.store
            .ingest_events(machine_id, events)
            .map(|_| ())
            .map_err(store_err)
    }

    pub fn store(&self) -> &HubStore {
        &self.store
    }

    fn conn(&self) -> Result<MutexGuard<'_, SqliteConnection>, HubError> {
        self.store.connection().map_err(store_err)
    }

    fn audit(&self, event: &str, machine_id: Option<&str>, outcome: &str) {
        let line = json!({
            "ts_us": self.clock.now_us(),
            "event": event,
            "machine_id": machine_id,
            "outcome": outcome,
        });
        if let Ok(mut writer) = self.audit.lock() {
            let _ = writeln!(writer, "{line}");
            let _ = writer.flush();
        }
    }

    pub fn create_join_token(&self, machine_id: Option<&str>) -> Result<IssuedJoinToken, HubError> {
        let now = self.clock.now_us();
        let join_token = format!("{JOIN_TOKEN_PREFIX}{}", random_base64url(SECRET_BYTES)?);
        let expires_at_us = now.saturating_add(JOIN_TOKEN_TTL_US);
        let mut conn = self.conn()?;
        if let Some(id) = machine_id {
            let exists: i64 = machines::table
                .find(id)
                .count()
                .get_result(&mut *conn)
                .map_err(store_err)?;
            if exists == 0 {
                return Err(HubError::MachineNotFound(id.to_owned()));
            }
        }
        diesel::insert_into(join_tokens::table)
            .values((
                join_tokens::token_hash.eq(digest(&join_token)),
                join_tokens::machine_id.eq(machine_id),
                join_tokens::created_at_us.eq(now),
                join_tokens::expires_at_us.eq(expires_at_us),
            ))
            .execute(&mut *conn)
            .map_err(store_err)?;
        drop(conn);
        let server_url = self.with_active(|c| c.server_url.clone());
        Ok(IssuedJoinToken {
            join_command: format!("tokonomi agent enroll {server_url} {join_token}"),
            join_token,
            expires_at_us,
            machine_id: machine_id.map(str::to_owned),
        })
    }

    pub fn list_machines(&self) -> Result<Vec<MachineInfo>, HubError> {
        machines::table
            .select((
                machines::machine_id,
                machines::hostname,
                machines::created_at_us,
                machines::revoked_at_us,
            ))
            .order(machines::created_at_us.asc())
            .load(&mut *self.conn()?)
            .map_err(store_err)
    }

    pub fn reindex_traces(&self) -> Result<IndexReport, HubError> {
        self.store
            .reindex(self.blobs.as_ref(), self.clock.now_us())
            .map_err(store_err)
    }

    pub fn delete_traces(&self, target: &TraceDeletion) -> Result<DeletionReport, HubError> {
        self.store
            .delete_traces(self.blobs.as_ref(), target)
            .map_err(store_err)
    }

    pub fn spawn_trace_indexer(&self, interval: Duration) {
        let store: Weak<HubStore> = Arc::downgrade(&self.store);
        let blobs = Arc::clone(&self.blobs);
        let clock = Arc::clone(&self.clock);
        let events = self.events.clone();
        let data_version = Arc::clone(&self.data_version);
        let local_machine_id = self.local_machine_id.clone();
        std::thread::spawn(move || {
            while let Some(store) = store.upgrade() {
                let _ = store.index_pending(blobs.as_ref(), clock.now_us());
                if let Some(local_id) = &local_machine_id {
                    let _ =
                        poll_data_version(&store, &data_version, &events, clock.as_ref(), local_id);
                }
                drop(store);
                std::thread::sleep(interval);
            }
        });
    }

    pub fn revoke_machine(&self, machine_id: &str) -> Result<(), HubError> {
        let now = self.clock.now_us();
        {
            let mut conn = self.conn()?;
            let updated = diesel::update(
                machines::table
                    .find(machine_id)
                    .filter(machines::revoked_at_us.is_null()),
            )
            .set(machines::revoked_at_us.eq(Some(now)))
            .execute(&mut *conn)
            .map_err(store_err)?;
            if updated == 0 {
                let exists: i64 = machines::table
                    .find(machine_id)
                    .count()
                    .get_result(&mut *conn)
                    .map_err(store_err)?;
                if exists == 0 {
                    return Err(HubError::MachineNotFound(machine_id.to_owned()));
                }
            }
        }
        self.audit("revoke", Some(machine_id), "success");
        Ok(())
    }

    fn enroll(&self, body: &[u8]) -> Result<EnrollOutcome, HubError> {
        let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        let Some(join_token) = request.get("join_token").and_then(Value::as_str) else {
            self.audit("auth_failure", None, "unauthorized");
            return Ok(EnrollOutcome::Unauthorized);
        };
        let hostname = request
            .get("hostname")
            .and_then(Value::as_str)
            .filter(|h| !h.is_empty() && h.len() <= MAX_HOSTNAME_BYTES);
        let os = request.get("os").and_then(Value::as_str);
        let arch = request.get("arch").and_then(Value::as_str);
        let agent_version = request.get("agent_version").and_then(Value::as_str);
        let claimed_local_id = request.get("local_machine_id").and_then(Value::as_str);
        if claimed_local_id.is_some() && claimed_local_id == self.local_machine_id.as_deref() {
            self.audit("enroll", claimed_local_id, "self_enrollment_rejected");
            return Ok(EnrollOutcome::SelfEnrollment);
        }
        let token_hash = digest(join_token);
        let new_machine_id = format!("{MACHINE_ID_PREFIX}{}", random_base64url(MACHINE_ID_BYTES)?);
        let machine_secret = format!("{MACHINE_SECRET_PREFIX}{}", random_base64url(SECRET_BYTES)?);
        let secret_hash = digest(&machine_secret);
        let now = self.clock.now_us();

        let outcome = self
            .conn()?
            .immediate_transaction(|conn| -> QueryResult<EnrollOutcome> {
                let row: Option<(Option<String>, i64, Option<i64>)> = join_tokens::table
                    .find(&token_hash)
                    .select((
                        join_tokens::machine_id,
                        join_tokens::expires_at_us,
                        join_tokens::consumed_at_us,
                    ))
                    .first(conn)
                    .optional()?;
                let target = match row {
                    Some((target, expires_at_us, None)) if now < expires_at_us => target,
                    _ => return Ok(EnrollOutcome::Unauthorized),
                };
                let Some(hostname) = hostname else {
                    return Ok(EnrollOutcome::BadRequest);
                };
                let consumed = diesel::update(
                    join_tokens::table
                        .find(&token_hash)
                        .filter(join_tokens::consumed_at_us.is_null()),
                )
                .set(join_tokens::consumed_at_us.eq(Some(now)))
                .execute(conn)?;
                if consumed != 1 {
                    return Ok(EnrollOutcome::Unauthorized);
                }
                let machine_id = match target {
                    Some(id) => {
                        diesel::update(machines::table.find(&id))
                            .set((
                                machines::hostname.eq(hostname),
                                machines::secret_hash.eq(&secret_hash),
                                machines::revoked_at_us.eq(None::<i64>),
                            ))
                            .execute(conn)?;
                        id
                    }
                    None => {
                        diesel::insert_into(machines::table)
                            .values((
                                machines::machine_id.eq(&new_machine_id),
                                machines::hostname.eq(hostname),
                                machines::secret_hash.eq(&secret_hash),
                                machines::created_at_us.eq(now),
                            ))
                            .execute(conn)?;
                        new_machine_id.clone()
                    }
                };
                Ok(EnrollOutcome::Created {
                    machine_id,
                    machine_secret: machine_secret.clone(),
                    hostname: hostname.to_owned(),
                })
            })
            .map_err(store_err)?;

        match &outcome {
            EnrollOutcome::Created { machine_id, .. } => {
                self.store
                    .record_machine_seen(machine_id, now, os, arch, agent_version)
                    .map_err(store_err)?;
                self.audit("enroll", Some(machine_id), "success");
            }
            EnrollOutcome::Unauthorized => self.audit("auth_failure", None, "unauthorized"),
            EnrollOutcome::BadRequest | EnrollOutcome::SelfEnrollment => {}
        }
        Ok(outcome)
    }

    fn authenticate(&self, headers: &HeaderMap) -> Result<Option<String>, HubError> {
        let Some(secret) = headers
            .get(AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.strip_prefix("Bearer "))
            .map(str::trim)
        else {
            self.audit("auth_failure", None, "unauthorized");
            return Ok(None);
        };
        let presented = digest(secret);
        let row: Option<(String, Vec<u8>, Option<i64>)> = machines::table
            .filter(machines::secret_hash.eq(&presented))
            .select((
                machines::machine_id,
                machines::secret_hash,
                machines::revoked_at_us,
            ))
            .first(&mut *self.conn()?)
            .optional()
            .map_err(store_err)?;
        match row {
            Some((machine_id, stored, revoked_at_us))
                if bool::from(stored.as_slice().ct_eq(presented.as_slice())) =>
            {
                if revoked_at_us.is_none() {
                    Ok(Some(machine_id))
                } else {
                    self.audit("auth_failure", Some(&machine_id), "unauthorized");
                    Ok(None)
                }
            }
            _ => {
                self.audit("auth_failure", None, "unauthorized");
                Ok(None)
            }
        }
    }
}

pub(crate) fn error_response(err: &HubError) -> Response {
    let status = match err {
        HubError::MachineNotFound(_) => StatusCode::NOT_FOUND,
        HubError::Store(_) => StatusCode::INTERNAL_SERVER_ERROR,
    };
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

async fn create_join_token_route(State(state): State<HubState>, body: Bytes) -> Response {
    let request = if body.iter().all(u8::is_ascii_whitespace) {
        CreateJoinTokenRequest::default()
    } else {
        match serde_json::from_slice::<CreateJoinTokenRequest>(&body) {
            Ok(request) => request,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.to_string() })),
                )
                    .into_response();
            }
        }
    };
    match state.create_join_token(request.machine_id.as_deref()) {
        Ok(issued) => (StatusCode::CREATED, Json(issued)).into_response(),
        Err(err) => error_response(&err),
    }
}

async fn revoke_machine_route(
    State(state): State<HubState>,
    UrlPath(machine_id): UrlPath<String>,
) -> Response {
    match state.revoke_machine(&machine_id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(err) => error_response(&err),
    }
}

async fn enroll_route(State(state): State<HubState>, body: Bytes) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    match state.enroll(&body) {
        Ok(EnrollOutcome::Created {
            machine_id,
            machine_secret,
            hostname,
        }) => {
            if let Err(err) = state.ensure_machine_entry(&machine_id, &hostname) {
                return error_response(&err);
            }
            let policy = state.collection_policy(&machine_id);
            (
                StatusCode::CREATED,
                Json(json!({
                    "machine_id": machine_id,
                    "machine_secret": machine_secret,
                    "collection_policy": policy,
                })),
            )
                .into_response()
        }
        Ok(EnrollOutcome::Unauthorized) => StatusCode::UNAUTHORIZED.into_response(),
        Ok(EnrollOutcome::SelfEnrollment) => (
            StatusCode::CONFLICT,
            Json(json!({ "error": "a Hub cannot enroll its own Local Machine" })),
        )
            .into_response(),
        Ok(EnrollOutcome::BadRequest) => (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "hostname must be 1 to 255 bytes" })),
        )
            .into_response(),
        Err(err) => error_response(&err),
    }
}

fn authenticated(state: &HubState, headers: &HeaderMap) -> Result<String, Response> {
    match state.authenticate(headers) {
        Ok(Some(machine_id)) => Ok(machine_id),
        Ok(None) => Err(StatusCode::UNAUTHORIZED.into_response()),
        Err(err) => Err(error_response(&err)),
    }
}

fn policy_response(policy: &CollectionPolicy) -> Response {
    (StatusCode::OK, Json(json!({ "collection_policy": policy }))).into_response()
}

#[derive(Default, Deserialize)]
struct HeartbeatRequest {
    os: Option<String>,
    arch: Option<String>,
    agent_version: Option<String>,
}

async fn heartbeat_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let machine_id = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let req = if body.iter().all(u8::is_ascii_whitespace) {
        HeartbeatRequest::default()
    } else {
        match serde_json::from_slice::<HeartbeatRequest>(&body) {
            Ok(req) => req,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.to_string() })),
                )
                    .into_response();
            }
        }
    };
    let now = state.clock.now_us();
    if let Err(err) = state.store.record_machine_seen(
        &machine_id,
        now,
        req.os.as_deref(),
        req.arch.as_deref(),
        req.agent_version.as_deref(),
    ) {
        return error_response(&store_err(err));
    }
    state.events.send(HubStreamEvent::machine_heartbeat(
        format_ts_us(now),
        machine_id.clone(),
    ));
    policy_response(&state.collection_policy(&machine_id))
}

#[derive(Deserialize)]
struct IngestRequest {
    #[serde(default)]
    events: Vec<UsageEvent>,
}

async fn ingest_route(State(state): State<HubState>, headers: HeaderMap, body: Bytes) -> Response {
    let machine_id = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let request: IngestRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(json!({ "error": err.to_string() })),
            )
                .into_response();
        }
    };
    let now = state.clock.now_us();
    if let Err(err) = state
        .store
        .record_machine_seen(&machine_id, now, None, None, None)
    {
        return error_response(&store_err(err));
    }
    let policy = state.collection_policy(&machine_id);
    let allowed: Vec<UsageEvent> = request
        .events
        .into_iter()
        .filter(|e| {
            policy.allows_tool(e.tool)
                && !api::is_project_excluded(e.project.as_deref(), &policy.exclude_projects)
        })
        .collect();
    match state.store_events(&machine_id, &allowed) {
        Ok(()) => {
            if !allowed.is_empty() {
                state.events.send(HubStreamEvent::usage_updated(
                    format_ts_us(now),
                    machine_id,
                    u64::try_from(allowed.len()).unwrap_or(u64::MAX),
                ));
            }
            policy_response(&policy)
        }
        Err(err) => error_response(&err),
    }
}

const TRACE_PARSER_VERSION: i64 = 1;

fn chunk_upload(machine_id: &str, headers: &HeaderMap, body: Bytes) -> Option<ChunkUpload> {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|v| !v.is_empty())
    };
    let sha256 = header("x-tokonomi-sha256")?;
    let source_hash = header("x-tokonomi-source-hash")?;
    let is_hex64 = |v: &str| {
        v.len() == 64
            && v.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    };
    if !is_hex64(sha256) || !is_hex64(source_hash) {
        return None;
    }
    Some(ChunkUpload {
        machine_id: machine_id.to_owned(),
        tool: header("x-tokonomi-tool")?.parse().ok()?,
        session_id: header("x-tokonomi-session-id")?.to_owned(),
        source_hash: source_hash.to_owned(),
        seq: header("x-tokonomi-seq")?.parse().ok()?,
        sha256: sha256.to_owned(),
        parser_version: TRACE_PARSER_VERSION,
        compressed: body.to_vec(),
    })
}

async fn trace_chunks_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let machine_id = match authenticated(&state, &headers) {
        Ok(id) => id,
        Err(response) => return response,
    };
    let now = state.clock.now_us();
    if let Err(err) = state
        .store
        .record_machine_seen(&machine_id, now, None, None, None)
    {
        return error_response(&store_err(err));
    }
    let policy = state.collection_policy(&machine_id);
    if !policy.traces {
        return policy_response(&policy);
    }
    let Some(upload) = chunk_upload(&machine_id, &headers, body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "missing or malformed trace chunk headers" })),
        )
            .into_response();
    };
    if !policy.allows_tool(upload.tool) {
        return policy_response(&policy);
    }
    match state.store.put_trace_chunk(state.blobs.as_ref(), &upload) {
        Ok(outcome) if outcome.http_status() == 200 => policy_response(&policy),
        Ok(outcome) => (
            StatusCode::from_u16(outcome.http_status()).unwrap_or(StatusCode::BAD_REQUEST),
            Json(json!({ "error": format!("{outcome:?}") })),
        )
            .into_response(),
        Err(err) => error_response(&store_err(err)),
    }
}

async fn get_config_route(State(state): State<HubState>) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let Ok(config) = state.config.lock() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let body = json!({
        "config": config.active_value,
        "revision": config.revision,
        "error": config.error,
    });
    let mut response = (StatusCode::OK, Json(body)).into_response();
    if let Some(etag) = config
        .revision
        .as_ref()
        .and_then(|r| format!("\"{r}\"").parse().ok())
    {
        response.headers_mut().insert(ETAG, etag);
    }
    response
}

fn preserve_agent_owned_fields(format: ConfigFormat, text: &str, current: &Value) -> String {
    if format != ConfigFormat::Tokonomi {
        return text.to_owned();
    }
    let (Ok(Value::Object(mut incoming)), Value::Object(current)) =
        (serde_json::from_str::<Value>(text), current)
    else {
        return text.to_owned();
    };
    let mut changed = false;
    for key in AGENT_OWNED_CONFIG_KEYS {
        if let (false, Some(existing)) = (incoming.contains_key(key), current.get(key)) {
            incoming.insert(key.to_owned(), existing.clone());
            changed = true;
        }
    }
    if !changed {
        return text.to_owned();
    }
    let mut merged =
        serde_json::to_string_pretty(&Value::Object(incoming)).unwrap_or_else(|_| text.to_owned());
    merged.push('\n');
    merged
}

async fn put_config_route(
    State(state): State<HubState>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    reload_config(&state.config, &state.events, state.clock.as_ref());
    let Some(if_match) = headers.get(IF_MATCH).and_then(|v| v.to_str().ok()) else {
        return StatusCode::PRECONDITION_REQUIRED.into_response();
    };
    let if_match = if_match.trim().trim_start_matches("W/").trim_matches('"');
    let digest = {
        let Ok(mut config) = state.config.lock() else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        let Some(path) = config.path.clone() else {
            return StatusCode::CONFLICT.into_response();
        };
        if config.error.is_some() || config.disk_digest.as_deref() != Some(if_match) {
            return StatusCode::CONFLICT.into_response();
        }
        let format = config.format;
        let text = match std::str::from_utf8(&body) {
            Ok(text) => preserve_agent_owned_fields(format, text, &config.active_value),
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.to_string() })),
                )
                    .into_response();
            }
        };
        let (active, value) = match format.parse(&text) {
            Ok(parsed) => parsed,
            Err(err) => {
                return (
                    StatusCode::BAD_REQUEST,
                    Json(json!({ "error": err.message })),
                )
                    .into_response();
            }
        };
        if let Err(err) = write_atomic(&path, text.as_bytes()) {
            return error_response(&store_err(err));
        }
        let digest = hex_digest(text.as_bytes());
        config.activate(active, value, digest.clone());
        digest
    };
    state.events.send(HubStreamEvent::config_changed(
        format_ts_us(state.clock.now_us()),
        digest.clone(),
    ));
    let mut response = (StatusCode::OK, Json(json!({ "revision": digest }))).into_response();
    if let Ok(etag) = format!("\"{digest}\"").parse() {
        response.headers_mut().insert(ETAG, etag);
    }
    response
}

// shortcut: Diesel calls run on the async worker behind one mutex; move to spawn_blocking if Hub latency matters.
pub fn router(state: HubState) -> Router {
    Router::new()
        .route("/api/v1/join-tokens", post(create_join_token_route))
        .route("/api/v1/machines", get(api::machines_route))
        .route(
            "/api/v1/machines/{machine_id}",
            delete(revoke_machine_route),
        )
        .route("/api/v1/overview", get(api::overview_route))
        .route("/api/v1/attribution", get(api::attribution_route))
        .route("/api/v1/sessions", get(api::sessions_route))
        .route(
            "/api/v1/sessions/{machine_id}/{session_id}",
            get(api::session_detail_route),
        )
        .route("/api/v1/traces/search", get(api::trace_search_route))
        .route(
            "/api/v1/traces/sessions/{machine_id}/{session_id}",
            get(api::trace_session_route),
        )
        .route("/api/v1/traces", delete(api::delete_traces_route))
        .route("/api/v1/stream", get(sse::stream_route))
        .route("/api/v1/agent/enroll", post(enroll_route))
        .route("/api/v1/agent/heartbeat", post(heartbeat_route))
        .route("/api/v1/agent/ingest", post(ingest_route))
        .route("/api/v1/agent/traces/chunks", post(trace_chunks_route))
        .route(
            "/api/v1/config",
            get(get_config_route).put(put_config_route),
        )
        .fallback(api::spa_fallback_route)
        .with_state(state)
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        () = ctrl_c => {}
        () = terminate => {}
    }
}

pub async fn serve_with_shutdown<F>(
    listener: tokio::net::TcpListener,
    state: HubState,
    shutdown: F,
) -> Result<(), HubError>
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
        .map_err(store_err)
}

pub fn serve(state: HubState) -> Result<(), HubError> {
    let addr = state.bind_addr();
    state.watch_config();
    state.spawn_trace_indexer(TRACE_INDEX_INTERVAL);
    let runtime = tokio::runtime::Runtime::new().map_err(store_err)?;
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(&addr)
            .await
            .map_err(|e| HubError::Store(format!("failed to bind {addr}: {e}")))?;
        serve_with_shutdown(listener, state, shutdown_signal()).await
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicI64, Ordering};

    #[derive(Debug)]
    struct ManualClock(AtomicI64);

    impl Clock for ManualClock {
        fn now_us(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    fn audit() -> AuditWriter {
        Arc::new(Mutex::new(Vec::<u8>::new()))
    }

    #[test]
    fn system_clock_reports_current_unix_microseconds() {
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_micros())
            .unwrap_or_default();
        let now = u128::try_from(SystemClock.now_us()).unwrap_or_default();
        assert!(
            now >= before && now - before < 60_000_000,
            "{now} vs {before}"
        );
    }

    #[test]
    fn debug_output_names_state_without_connection_details() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = HubState::open(
            &dir.path().join("hub.sqlite"),
            Arc::new(SystemClock),
            audit(),
        )
        .unwrap();
        let debug = format!("{state:?}");
        assert!(debug.starts_with("HubState"), "{debug}");
        assert!(debug.contains("SystemClock"), "{debug}");
    }

    #[test]
    fn join_token_is_rejected_at_its_exact_expiry() {
        let dir = tempfile::TempDir::new().unwrap();
        let clock = Arc::new(ManualClock(AtomicI64::new(1_000)));
        let state = HubState::open(&dir.path().join("hub.sqlite"), clock.clone(), audit()).unwrap();
        let issued = state.create_join_token(None).unwrap();
        clock.0.store(issued.expires_at_us, Ordering::SeqCst);
        let body = json!({ "join_token": issued.join_token, "hostname": "laptop" }).to_string();
        assert!(matches!(
            state.enroll(body.as_bytes()).unwrap(),
            EnrollOutcome::Unauthorized
        ));
    }

    #[test]
    fn serve_binds_the_configured_address_and_reports_bind_failures() {
        let dir = tempfile::TempDir::new().unwrap();
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = taken.local_addr().unwrap().to_string();
        let config_path = dir.path().join("hub.json");
        std::fs::write(
            &config_path,
            json!({ "server": { "url": format!("http://{addr}") } }).to_string(),
        )
        .unwrap();
        let state = HubState::open(
            &dir.path().join("hub.sqlite"),
            Arc::new(SystemClock),
            audit(),
        )
        .unwrap()
        .with_config(&config_path)
        .unwrap();
        assert_eq!(state.bind_addr(), addr);
        let err = serve(state).unwrap_err().to_string();
        assert!(err.contains(&addr), "{err}");
    }
}
