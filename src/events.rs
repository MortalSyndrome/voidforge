use std::path::PathBuf;

use crate::models::{GitSnapshot, SystemMetrics, UpdateInfo};
use crate::wizard::{StageOutcome, UpdatePlan, VersionCandidate};

#[derive(Clone, Debug)]
pub enum NoticeLevel {
    Info,
    Success,
    Warning,
    Error,
}

#[derive(Clone, Debug)]
pub enum UiEvent {
    BuildLog {
        build_id: i64,
        line: String,
    },
    BuildFinished {
        build_id: i64,
        status: String,
        code: Option<i32>,
        duration_seconds: i64,
        log_path: PathBuf,
    },
    Metrics(SystemMetrics),
    Notice {
        level: NoticeLevel,
        message: String,
    },
    GitSnapshot {
        workspace_id: i64,
        request: u64,
        snapshot: GitSnapshot,
    },
    UpdateInfo(UpdateInfo),
    WizardDiscovered {
        request: u64,
        package: String,
        candidates: Vec<VersionCandidate>,
        notes: Vec<String>,
    },
    WizardPrepared {
        request: u64,
        package: String,
        version: String,
        result: std::result::Result<UpdatePlan, String>,
    },
    WizardStages {
        request: u64,
        package: String,
        version: String,
        log_path: PathBuf,
        outcome: StageOutcome,
    },
}
