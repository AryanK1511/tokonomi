use super::machines::machine_status;
use crate::{HubState, error_response, store_err};
use axum::{
    Json,
    extract::State,
    response::{IntoResponse, Response},
};
use serde::Serialize;
use std::collections::BTreeMap;
use tokonomi_core::{
    model::Tool,
    progress::{CollectionProgress, SourceCounts, StageStatus, ToolProgress},
};
use ts_rs::TS;

#[derive(Default)]
pub(crate) struct Progress {
    pub(crate) reports: BTreeMap<String, (i64, CollectionProgress)>,
    pub(crate) indexing: BTreeMap<(String, Tool), StageStatus>,
}

impl HubState {
    pub fn update_local_progress(&self, report: CollectionProgress) {
        self.record_progress(self.local_machine_id(), report);
    }

    pub(crate) fn record_progress(&self, id: &str, report: CollectionProgress) {
        if let Ok(mut progress) = self.progress.lock() {
            progress
                .reports
                .insert(id.to_owned(), (self.clock.now_us(), report));
        }
    }
}

#[derive(Serialize, TS)]
#[ts(export)]
struct ToolStages {
    #[serde(flatten)]
    collected: ToolProgress,
    indexing: StageStatus,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct MachineProgress {
    machine_id: String,
    status: &'static str,
    updated_at_us: Option<i64>,
    usage: SourceCounts,
    capture: SourceCounts,
    tools: BTreeMap<Tool, ToolStages>,
}

#[derive(Serialize, TS)]
#[ts(export)]
struct ProgressResponse {
    machines: Vec<MachineProgress>,
}

pub(crate) async fn progress_route(State(state): State<HubState>) -> Response {
    let records = match state.store.list_machine_records() {
        Ok(rows) => rows,
        Err(e) => return error_response(&store_err(e)),
    };
    let progress = match state.progress.lock() {
        Ok(progress) => progress,
        Err(e) => return error_response(&store_err(e)),
    };
    let now = state.clock.now_us();
    let mut machines = Vec::new();
    for row in records {
        let report = progress.reports.get(&row.machine_id);
        let mut machine = MachineProgress {
            status: machine_status(&row, now),
            machine_id: row.machine_id,
            updated_at_us: report.map(|r| r.0),
            usage: SourceCounts::default(),
            capture: SourceCounts::default(),
            tools: BTreeMap::new(),
        };
        if let Some((_, report)) = report {
            for (&tool, entry) in &report.tools {
                let mut collected = entry.clone();
                if machine.machine_id == state.local_machine_id() {
                    collected.usage_sync = None;
                    collected.trace_sync = None;
                }
                for (sum, part) in [
                    (&mut machine.usage, entry.usage),
                    (&mut machine.capture, entry.capture),
                ] {
                    sum.processed = sum.processed.saturating_add(part.processed);
                    sum.total = sum.total.saturating_add(part.total);
                }
                let indexing = if tool.archive_format().is_none() {
                    StageStatus::Disabled
                } else {
                    progress
                        .indexing
                        .get(&(machine.machine_id.clone(), tool))
                        .copied()
                        .unwrap_or_default()
                };
                machine.tools.insert(
                    tool,
                    ToolStages {
                        collected,
                        indexing,
                    },
                );
            }
        }
        machines.push(machine);
    }
    Json(ProgressResponse { machines }).into_response()
}
