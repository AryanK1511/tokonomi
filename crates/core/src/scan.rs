use std::sync::{Arc, Mutex};

use serde::Serialize;
use ts_rs::TS;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, TS)]
#[serde(rename_all = "snake_case")]
#[ts(export)]
pub enum ScanStatus {
    Discovering,
    Scanning,
    Complete,
    Failed,
}

#[derive(Clone, Copy, Debug, Serialize, TS)]
#[ts(export)]
pub struct ScanProgress {
    pub status: ScanStatus,
    pub total_files: usize,
    pub checked_files: usize,
    pub skipped_files: usize,
    #[ts(type = "number")]
    pub imported_events: u64,
}

#[derive(Clone, Debug, Default)]
pub struct InitialScan(Arc<Mutex<Option<ScanProgress>>>);

impl InitialScan {
    pub fn start(&self) {
        if let Ok(mut state) = self.0.lock() {
            *state = Some(ScanProgress {
                status: ScanStatus::Discovering,
                total_files: 0,
                checked_files: 0,
                skipped_files: 0,
                imported_events: 0,
            });
        }
    }

    pub fn snapshot(&self) -> Option<ScanProgress> {
        *self.0.lock().ok()?
    }

    fn update(&self, change: impl FnOnce(&mut ScanProgress)) {
        if let Ok(mut state) = self.0.lock()
            && let Some(progress) = state.as_mut()
            && matches!(
                progress.status,
                ScanStatus::Discovering | ScanStatus::Scanning
            )
        {
            change(progress);
        }
    }

    pub fn discovered(&self, total: usize) {
        self.update(|progress| {
            progress.status = ScanStatus::Scanning;
            progress.total_files = total;
        });
    }

    pub fn checked(&self, inserted: Option<u64>) {
        self.update(|progress| {
            progress.checked_files += 1;
            match inserted {
                Some(count) => {
                    progress.imported_events = progress.imported_events.saturating_add(count)
                }
                None => progress.skipped_files += 1,
            }
        });
    }

    pub fn finish(&self, success: bool) {
        self.update(|progress| {
            progress.status = if success {
                ScanStatus::Complete
            } else {
                ScanStatus::Failed
            };
        });
    }
}
