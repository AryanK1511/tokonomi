use std::fmt;
use std::path::Path;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use tokonomi_core::config::default_tokonomi_config_json;
use tokonomi_core::pricing::{ConfiguredPrices, PriceCatalog, PriceHistory};
use tokonomi_store::hub::{ChunkBlobStore, HubStore, LocalFsBlobStore, MachineInfo};

use crate::config::{ConfigState, parse_config};
use crate::sse::{DEFAULT_SSE_PING_INTERVAL, EventBroadcaster};
use crate::{AuditWriter, Clock, HubError, store_err};

#[derive(Default)]
struct CatalogState {
    current: PriceCatalog,
    history: Arc<PriceHistory>,
}

type Refresh = fn() -> Result<Vec<tokonomi_store::PlanUsage>, &'static str>;

#[derive(Clone)]
pub struct HubState {
    pub(crate) claude_refresh: Option<Refresh>,
    pub(crate) refresh_lock: Arc<Mutex<()>>,
    pub(crate) claude_setup: Option<fn(bool) -> &'static str>,
    pub(crate) login_limits: Arc<Mutex<crate::owner::LoginLimits>>,
    pub(crate) store: Arc<HubStore>,
    pub(crate) blobs: Arc<dyn ChunkBlobStore>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(super) audit: AuditWriter,
    pub(super) config: Arc<Mutex<ConfigState>>,
    price_catalog: Arc<RwLock<CatalogState>>,
    pub(crate) progress: Arc<Mutex<crate::api::progress::Progress>>,
    pub(crate) events: EventBroadcaster,
    pub(crate) sse_ping_interval: Duration,
    pub(crate) local_machine_id: String,
    pub(super) data_version: Arc<Mutex<Option<i64>>>,
}

impl fmt::Debug for HubState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubState")
            .field("clock", &self.clock)
            .finish_non_exhaustive()
    }
}

impl HubState {
    pub fn with_claude_refresh(mut self, refresh: Refresh) -> Self {
        self.claude_refresh = Some(refresh);
        self
    }

    /// The CLI provides this only on a local Hub with matching user settings.
    pub fn with_claude_setup(mut self, setup: fn(bool) -> &'static str) -> Self {
        self.claude_setup = Some(setup);
        self
    }

    pub fn open(
        db_path: &Path,
        clock: Arc<dyn Clock>,
        audit: AuditWriter,
    ) -> Result<Self, HubError> {
        let store = HubStore::open(db_path).map_err(store_err)?;
        let local_machine_id = store.local_machine_id().map_err(store_err)?;
        let data_dir = db_path.parent().unwrap_or(Path::new("."));
        let (active, active_value) =
            parse_config(&default_tokonomi_config_json()).map_err(store_err)?;
        let data_version = store.data_version().map_err(store_err)?;
        Ok(Self {
            claude_setup: None,
            claude_refresh: None,
            refresh_lock: Default::default(),
            login_limits: Default::default(),
            store: Arc::new(store),
            blobs: Arc::new(LocalFsBlobStore::new(data_dir)),
            clock,
            audit,
            config: Arc::new(Mutex::new(ConfigState {
                path: None,
                db_path: db_path.to_path_buf(),
                active,
                active_value,
                revision: None,
                disk_digest: None,
                error: None,
            })),
            price_catalog: Arc::new(RwLock::new(CatalogState::default())),
            progress: Default::default(),
            events: EventBroadcaster::new(),
            sse_ping_interval: DEFAULT_SSE_PING_INTERVAL,
            local_machine_id,
            data_version: Arc::new(Mutex::new(Some(data_version))),
        })
    }

    pub fn with_price_catalog(self, catalog: PriceCatalog) -> Self {
        self.set_price_catalog(catalog);
        self
    }

    pub fn local_machine_id(&self) -> &str {
        &self.local_machine_id
    }

    pub fn update_local_machine_seen(
        &self,
        hostname: &str,
        os: &str,
        arch: &str,
        agent_version: &str,
        now_us: i64,
    ) -> Result<(), HubError> {
        self.store.update_local_machine_seen(
            &self.local_machine_id,
            hostname,
            os,
            arch,
            agent_version,
            now_us,
        )?;
        Ok(())
    }

    pub fn set_price_catalog(&self, catalog: PriceCatalog) {
        let mut active = self
            .price_catalog
            .write()
            .unwrap_or_else(|err| err.into_inner());
        let changed = active.current.models != catalog.models;
        match self.store.observe_catalog(&catalog) {
            Ok(history) => active.history = Arc::new(history),
            Err(err) => eprintln!("Unable to persist price history: {err}"),
        }
        active.current = catalog;
        drop(active);
        if changed {
            self.events
                .refresh_usage(self.clock.now_us(), &self.local_machine_id);
        }
    }

    pub fn price_catalog(&self) -> PriceCatalog {
        self.price_catalog
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .current
            .clone()
    }

    pub(crate) fn configured_prices(
        &self,
        config: &tokonomi_core::config::TokonomiConfig,
    ) -> ConfiguredPrices {
        let prices = self.price_catalog.read().unwrap_or_else(|e| e.into_inner());
        config
            .configured_prices(prices.current.clone())
            .with_history(Arc::clone(&prices.history))
    }

    pub fn with_sse_ping_interval(mut self, interval: Duration) -> Self {
        self.sse_ping_interval = interval;
        self
    }

    pub fn store(&self) -> &HubStore {
        &self.store
    }

    pub fn list_machines(&self) -> Result<Vec<MachineInfo>, HubError> {
        self.store.list_machines().map_err(Into::into)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SystemClock;

    fn audit() -> AuditWriter {
        Arc::new(Mutex::new(Vec::<u8>::new()))
    }

    #[test]
    fn debug_output_names_state_without_connection_details() {
        let dir = tempfile::TempDir::new().unwrap();
        let state = HubState::open(
            &dir.path().join("tokonomi.sqlite"),
            Arc::new(SystemClock),
            audit(),
        )
        .unwrap();
        let debug = format!("{state:?}");
        assert!(debug.starts_with("HubState"), "{debug}");
        assert!(debug.contains("SystemClock"), "{debug}");
    }
}
