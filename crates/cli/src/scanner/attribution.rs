use std::path::{Path, PathBuf};

use tokonomi_agent::project::{ProjectResolver, SessionProjectTracker};
use tokonomi_agent::trace_source::{extract_jsonl_source_metadata, session_id_for};
use tokonomi_core::model::{Tool, UsageEvent};
use tokonomi_store::error::StoreError;
use tokonomi_store::unified::TokonomiStore;

use super::{ScanStats, scan_sources_with};
use crate::cli::CliError;
use crate::config::{LocalConfig, SourcesConfig, home_dir, resolve_sources};

pub(crate) fn agent_sources(config: &LocalConfig) -> SourcesConfig {
    resolve_sources(
        &config.sources,
        &home_dir().unwrap_or_else(|| PathBuf::from(".")),
    )
}

/// Attributes each Usage Event and trace source to a Project at capture time, letting
/// subagent sessions without a cwd inherit their parent session's Project.
pub(crate) struct ProjectAttribution {
    resolver: ProjectResolver,
    pub(crate) tracker: SessionProjectTracker,
}

impl ProjectAttribution {
    pub(crate) fn new() -> Self {
        Self {
            resolver: ProjectResolver::new(home_dir()),
            tracker: SessionProjectTracker::new(),
        }
    }

    pub(crate) fn hydrate(&mut self, store: &TokonomiStore) -> Result<(), StoreError> {
        let local = store.local_machine_id()?;
        for session in store.list_sessions(Some(&local))? {
            if let (Some(project), None) = (session.project, self.tracker.get(&session.session_id))
            {
                self.tracker
                    .record_session_project(&session.session_id, project);
            }
        }
        Ok(())
    }

    pub(crate) fn attribute(&mut self, event: &mut UsageEvent) {
        let cwd = event.project.take();
        event.project = self.tracker.resolve_for_session(
            &event.session_id,
            event.parent_session_id.as_deref(),
            cwd.as_deref().map(Path::new),
            &mut self.resolver,
        );
    }

    pub(crate) fn jsonl_project(&mut self, tool: Tool, path: &Path) -> Option<String> {
        let session_id = session_id_for(tool, path);
        if let Some(project) = self.tracker.get(&session_id) {
            return Some(project.to_owned());
        }
        let meta = extract_jsonl_source_metadata(tool, path);
        let parent = meta
            .parent_session_id
            .as_deref()
            .or(meta.session_id.as_deref());
        if let Some(project) = self.tracker.resolve_for_session(
            &session_id,
            parent,
            meta.cwd.as_deref().map(Path::new),
            &mut self.resolver,
        ) {
            return Some(project);
        }
        let owned = self.tracker.get(meta.session_id.as_deref()?)?.to_owned();
        self.tracker
            .record_session_project(&session_id, owned.clone());
        Some(owned)
    }
}

/// Scans `sources` into the unified store with capture-time Project attribution.
pub(crate) fn scan_into_store(
    store: &mut TokonomiStore,
    sources: &SourcesConfig,
) -> Result<ScanStats, CliError> {
    let mut attribution = ProjectAttribution::new();
    attribution.hydrate(store)?;
    Ok(scan_sources_with(store, sources, &mut |e| {
        attribution.attribute(e);
    })?)
}
