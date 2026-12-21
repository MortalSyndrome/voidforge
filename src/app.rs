use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::{channel, Receiver};
use std::thread;
use std::time::SystemTime;

use sysinfo::{Disks, System};

use crate::build::BuildManager;
use crate::db::{self, Db};
use crate::error::{invalid, Result};
use crate::events::{NoticeLevel, UiEvent};
use crate::models::{
    BuildFlags, BuildOp, BuildRecord, CheckMode, Dependency, Finding, GitSnapshot, HostInfo,
    OutputPackage, PackageEntry, Severity, SystemMetrics, TemplateInfo, ToolStatus, Workspace,
};
use crate::settings::{Settings, ThemeName};
use crate::system::{self, ToolScope};
use crate::{
    deps, diagnostics, editor, git, inspect, lint, package, patches, release, source, template,
    update, wizard, workspace,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Dashboard,
    Workspaces,
    Packages,
    Template,
    Dependencies,
    Patches,
    BuildCenter,
    Diagnostics,
    Git,
    Settings,
}

impl Screen {
    pub const ALL: [Screen; 10] = [
        Screen::Dashboard,
        Screen::Workspaces,
        Screen::Packages,
        Screen::Template,
        Screen::Dependencies,
        Screen::Patches,
        Screen::BuildCenter,
        Screen::Diagnostics,
        Screen::Git,
        Screen::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Workspaces => "Workspaces",
            Self::Packages => "Packages",
            Self::Template => "Template",
            Self::Dependencies => "Dependencies",
            Self::Patches => "Patches",
            Self::BuildCenter => "Build Center",
            Self::Diagnostics => "Diagnostics",
            Self::Git => "Git & Repos",
            Self::Settings => "Settings",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Dashboard => "Host, toolchain, resources and recent activity",
            Self::Workspaces => "Register and validate void-packages repositories",
            Self::Packages => "Browse srcpkgs templates from disk",
            Self::Template => "Static validation and external editor integration",
            Self::Dependencies => "Dependency evidence, duplicates and cycles",
            Self::Patches => "Inspect, generate, apply and revert patches",
            Self::BuildCenter => "Official xbps-src phases with streamed logs",
            Self::Diagnostics => "Real log evidence with inferred causes",
            Self::Git => "Status, branches, diffs and remote operations",
            Self::Settings => "Theme, jobs, editor and safety preferences",
        }
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    RemoveWorkspace(i64),
    RenamePackage(String, String),
    RemovePatch(PathBuf),
    ApplyPatch { patch: PathBuf, reverse: bool },
    GitPull { remote: String, branch: String },
    GitPush { remote: String, branch: String },
    CleanBuild(String),
    Quit,
}

#[derive(Clone, Debug)]
pub struct Confirm {
    pub title: String,
    pub detail: String,
    pub action: Action,
}

pub enum KeyOutcome {
    Continue,
    Edit(PathBuf),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WizardFocus {
    Version,
    Candidates,
    Preview,
}

/// UI state for the interactive update wizard.
#[derive(Clone, Debug)]
pub struct WizardState {
    pub open: bool,
    pub package: String,
    pub template_path: Option<PathBuf>,
    pub old_version: String,
    pub old_revision: String,
    pub version_input: String,
    pub cursor: usize,
    pub candidates: Vec<wizard::VersionCandidate>,
    pub selected_candidate: usize,
    pub notes: Vec<String>,
    pub discovery_running: bool,
    pub prepare_running: bool,
    pub plan: Option<wizard::UpdatePlan>,
    pub error: Option<String>,
    pub applied_version: Option<String>,
    pub applied_commit: Option<String>,
    pub staging: bool,
    pub focus: WizardFocus,
    pub discovery_id: u64,
    pub prepare_id: u64,
    pub stage_id: u64,
    pub last_workspace: Option<Workspace>,
}

impl Default for WizardState {
    fn default() -> Self {
        Self {
            open: false,
            package: String::new(),
            template_path: None,
            old_version: String::new(),
            old_revision: String::new(),
            version_input: String::new(),
            cursor: 0,
            candidates: Vec::new(),
            selected_candidate: 0,
            notes: Vec::new(),
            discovery_running: false,
            prepare_running: false,
            plan: None,
            error: None,
            applied_version: None,
            applied_commit: None,
            staging: false,
            focus: WizardFocus::Version,
            discovery_id: 0,
            prepare_id: 0,
            stage_id: 0,
            last_workspace: None,
        }
    }
}

impl WizardState {
    pub fn reset(
        &mut self,
        package: &str,
        template_path: PathBuf,
        old_version: &str,
        old_revision: &str,
    ) {
        *self = Self {
            open: true,
            package: package.to_string(),
            template_path: Some(template_path),
            old_version: old_version.to_string(),
            old_revision: old_revision.to_string(),
            version_input: old_version.to_string(),
            cursor: old_version.chars().count(),
            ..Self::default()
        };
    }

    pub fn byte_cursor(&self) -> usize {
        self.version_input
            .char_indices()
            .nth(self.cursor)
            .map(|(index, _)| index)
            .unwrap_or(self.version_input.len())
    }

    pub fn insert_char(&mut self, ch: char) {
        let byte = self.byte_cursor();
        self.version_input.insert(byte, ch);
        self.cursor += 1;
        self.plan = None;
        self.applied_version = None;
        self.applied_commit = None;
        self.error = None;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let start = self
            .version_input
            .char_indices()
            .nth(self.cursor - 1)
            .map(|(index, _)| index)
            .unwrap_or(0);
        let end = self.byte_cursor();
        self.version_input.replace_range(start..end, "");
        self.cursor -= 1;
        self.plan = None;
        self.applied_version = None;
        self.applied_commit = None;
        self.error = None;
    }

    pub fn left(&mut self) {
        self.cursor = self.cursor.saturating_sub(1);
    }

    pub fn right(&mut self) {
        if self.cursor < self.version_input.chars().count() {
            self.cursor += 1;
        }
    }

    pub fn home(&mut self) {
        self.cursor = 0;
    }

    pub fn end(&mut self) {
        self.cursor = self.version_input.chars().count();
    }

    pub fn set_version(&mut self, version: &str) {
        self.version_input = version.to_string();
        self.cursor = version.chars().count();
        self.plan = None;
        self.error = None;
        self.applied_version = None;
        self.applied_commit = None;
    }

    pub fn next_focus(&mut self, delta: isize) {
        let order = [
            WizardFocus::Version,
            WizardFocus::Candidates,
            WizardFocus::Preview,
        ];
        let current = order
            .iter()
            .position(|item| *item == self.focus)
            .unwrap_or(0) as isize;
        let next = (current + delta).rem_euclid(order.len() as isize) as usize;
        self.focus = order[next];
    }
}

/// A scrollable text overlay for `xbps-src` query and inspection output.
#[derive(Clone, Debug)]
pub struct InspectView {
    pub title: String,
    pub text: String,
}

pub struct App {
    pub database: Db,
    pub settings: Settings,
    pub host: HostInfo,
    pub metrics: SystemMetrics,
    pub tools: Vec<ToolStatus>,
    pub workspaces: Vec<Workspace>,
    pub active_ws: Option<usize>,
    pub packages: Vec<PackageEntry>,
    pub package_index: usize,
    pub filter: String,
    pub template: Option<TemplateInfo>,
    pub findings: Vec<Finding>,
    pub diagnostic_index: usize,
    pub dependencies: Vec<Dependency>,
    pub patches: Vec<PathBuf>,
    pub patch_index: usize,
    pub builds: Vec<BuildRecord>,
    pub build_index: usize,
    pub build_op_index: usize,
    pub build_logs: Vec<String>,
    /// Incremented whenever `build_logs` is appended to. The UI uses this to
    /// append wrapped rows incrementally instead of re-wrapping the whole log.
    pub build_log_revision: u64,
    /// Incremented whenever `build_logs` is replaced wholesale (start, clear,
    /// load from disk, or ring-buffer trim) so the UI knows to rewrap.
    pub build_log_epoch: u64,
    /// When the active build started, for the live elapsed-time indicator.
    pub build_started: Option<std::time::Instant>,
    pub git: GitSnapshot,
    pub git_index: usize,
    pub outputs: Vec<OutputPackage>,
    pub screen: Screen,
    pub command: String,
    pub command_mode: bool,
    pub message: Option<(NoticeLevel, String)>,
    pub confirm: Option<Confirm>,
    pub help: bool,
    pub running: bool,
    pub events_rx: Receiver<UiEvent>,
    pub builds_manager: BuildManager,
    pub active_build_id: Option<i64>,
    pub edit_request: Option<PathBuf>,
    /// Whether the expensive workspace scan has been done in this session.
    workspace_data_loaded: bool,
    /// Parsed template and the file state it came from, so navigation does not
    /// re-parse the same template over and over.
    template_cache: Option<(PathBuf, SystemTime, u64)>,
    /// Cached tool detection results, keyed by the active workspace path.
    tools_cache: Option<(Option<PathBuf>, Vec<ToolStatus>)>,
    /// Cached filtered package list, invalidated when packages or filter change.
    filtered_cache: Option<(String, usize, Vec<PackageEntry>)>,
    /// Whether a background git snapshot is currently running.
    pub git_loading: bool,
    /// Monotonic id of the latest git snapshot request so stale results from a
    /// previous workspace or older request are ignored.
    git_request: u64,
    /// Cached repository package names, keyed by workspace path, so dependency
    /// checks do not rescan `srcpkgs` on every selection change.
    repo_cache: Option<(PathBuf, HashSet<String>)>,
    /// Upstream update-check results, keyed by package name. Populated on demand
    /// (see [`App::request_update_check`]) and kept for the session.
    pub updates: HashMap<String, crate::models::UpdateInfo>,
    /// Whether an update check is currently running in the background.
    pub update_loading: bool,
    /// Built-in template/patch editor session.
    pub editor: Option<editor::EditorSession>,
    /// Second Esc discards unsaved editor changes.
    pub editor_discard_armed: bool,
    /// Interactive update wizard state.
    pub wizard: WizardState,
    /// Last template backup created by the update wizard (for undo).
    pub last_backup: Option<wizard::Backup>,
    /// Output overlay for xbps-src queries and .xbps inspection.
    pub inspect: Option<InspectView>,
}

impl App {
    pub fn new() -> Result<Self> {
        Self::with_database(Db::open()?)
    }

    /// Build an application around an already-open database. Keeping this
    /// separate makes the UI testable with an in-memory database.
    pub fn with_database(database: Db) -> Result<Self> {
        let settings = Settings::load(database.conn())?;
        let host = system::detect_host();
        let mut sys = System::new_all();
        let mut disks = Disks::new_with_refreshed_list();
        let metrics = system::sample_metrics(&mut sys, &mut disks);
        let workspaces = db::workspaces(database.conn())?;
        let (tx, rx) = channel();
        let mut app = Self {
            database,
            settings,
            host,
            metrics,
            tools: Vec::new(),
            workspaces,
            active_ws: None,
            packages: Vec::new(),
            package_index: 0,
            filter: String::new(),
            template: None,
            findings: Vec::new(),
            diagnostic_index: 0,
            dependencies: Vec::new(),
            patches: Vec::new(),
            patch_index: 0,
            builds: Vec::new(),
            build_index: 0,
            build_op_index: BuildOp::default_index(),
            build_logs: Vec::new(),
            build_log_revision: 0,
            build_log_epoch: 0,
            build_started: None,
            git: GitSnapshot::default(),
            git_index: 0,
            outputs: Vec::new(),
            screen: Screen::Dashboard,
            command: String::new(),
            command_mode: false,
            message: None,
            confirm: None,
            help: false,
            running: true,
            events_rx: rx,
            builds_manager: BuildManager::new(tx),
            active_build_id: None,
            edit_request: None,
            workspace_data_loaded: false,
            template_cache: None,
            tools_cache: None,
            filtered_cache: None,
            git_loading: false,
            git_request: 0,
            repo_cache: None,
            updates: HashMap::new(),
            update_loading: false,
            editor: None,
            editor_discard_armed: false,
            wizard: WizardState::default(),
            last_backup: None,
            inspect: None,
        };
        if !app.workspaces.is_empty() {
            app.active_ws = Some(0);
        }
        app.refresh_light();
        Ok(app)
    }

    pub fn active_workspace(&self) -> Option<&Workspace> {
        self.active_ws.and_then(|index| self.workspaces.get(index))
    }

    pub fn filtered_packages(&self) -> Vec<PackageEntry> {
        // Return cached result when the filter and package list haven't changed.
        if let Some((ref cached_filter, cached_len, ref cached)) = self.filtered_cache {
            if *cached_filter == self.filter && cached_len == self.packages.len() {
                return cached.clone();
            }
        }
        self.compute_filtered_packages()
    }

    fn compute_filtered_packages(&self) -> Vec<PackageEntry> {
        let query = self.filter.trim().to_ascii_lowercase();
        self.packages
            .iter()
            .filter(|item| {
                query.is_empty()
                    || item.name.to_ascii_lowercase().contains(&query)
                    || item
                        .description
                        .as_deref()
                        .unwrap_or("")
                        .to_ascii_lowercase()
                        .contains(&query)
            })
            .cloned()
            .collect()
    }

    pub fn selected_package(&self) -> Option<PackageEntry> {
        let filtered = self.filtered_packages();
        filtered.get(self.package_index).cloned()
    }

    pub fn selected_op(&self) -> BuildOp {
        BuildOp::all()[self.build_op_index % BuildOp::all().len()]
    }

    /// Light reload: workspaces, tool availability and build history. This is
    /// cheap enough to run at startup; the expensive template scan is deferred
    /// until the user actually needs package data.
    fn refresh_light(&mut self) {
        self.workspaces = db::workspaces(self.database.conn()).unwrap_or_default();
        if self.workspaces.is_empty() {
            self.active_ws = None;
        } else {
            self.active_ws = Some(self.active_ws.unwrap_or(0).min(self.workspaces.len() - 1));
        }
        self.refresh_tools();
        self.builds = db::builds(self.database.conn(), 100).unwrap_or_default();
        self.refresh_selection();
    }

    /// Refresh tool detection only when the workspace changed, using a cache.
    fn refresh_tools(&mut self) {
        let ws_path = self.active_workspace().map(|ws| ws.path.clone());
        let cache_valid = self
            .tools_cache
            .as_ref()
            .is_some_and(|(cached_path, _)| *cached_path == ws_path);
        if !cache_valid {
            let scopes: Vec<ToolScope> = ws_path
                .as_ref()
                .map(|p| vec![ToolScope::Workspace(p.clone())])
                .unwrap_or_default();
            self.tools = system::detect_tools(&scopes);
            self.tools_cache = Some((ws_path, self.tools.clone()));
        }
    }

    /// Full reload: settings, workspaces, package index, git state and the
    /// selected package. Used after commands that change data.
    pub fn refresh_all(&mut self) {
        self.workspaces = db::workspaces(self.database.conn()).unwrap_or_default();
        if self.workspaces.is_empty() {
            self.active_ws = None;
        } else {
            self.active_ws = Some(self.active_ws.unwrap_or(0).min(self.workspaces.len() - 1));
        }
        self.refresh_tools();
        self.builds = db::builds(self.database.conn(), 100).unwrap_or_default();
        self.filtered_cache = None; // invalidate package filter cache
        self.rescan_workspace_data();
        self.refresh_selection();
        self.spawn_git_snapshot();
    }

    /// Re-read everything that lives inside the selected `void-packages`
    /// tree. This is the expensive part (thousands of templates plus git),
    /// so navigation keys must never call it.
    fn rescan_workspace_data(&mut self) {
        self.template_cache = None;
        self.repo_cache = None;
        if let Some(ws) = self.active_workspace().cloned() {
            match package::scan(&ws) {
                Ok(packages) => self.packages = packages,
                Err(error) => {
                    self.packages.clear();
                    self.notify(
                        NoticeLevel::Warning,
                        format!("could not scan packages: {error}"),
                    );
                }
            }
            // Git snapshot is now loaded asynchronously to avoid blocking.
            match release::list(&ws) {
                Ok(outputs) => self.outputs = outputs,
                Err(error) => {
                    self.outputs.clear();
                    self.notify(
                        NoticeLevel::Warning,
                        format!("could not list built packages: {error}"),
                    );
                }
            }
        } else {
            self.packages.clear();
            self.outputs.clear();
            self.git = GitSnapshot::default();
        }
        self.workspace_data_loaded = true;
    }

    /// Spawn a background thread to collect git data without blocking the UI.
    /// Each request has an id; only the newest result for the active workspace
    /// is applied, so switching workspaces or refreshing can never resurrect
    /// stale data.
    fn spawn_git_snapshot(&mut self) {
        let Some(ws) = self.active_workspace().cloned() else {
            self.git = GitSnapshot::default();
            self.git_loading = false;
            return;
        };
        self.git_request += 1;
        let request = self.git_request;
        self.git_loading = true;
        let tx = self.builds_manager.event_sender();
        thread::spawn(move || {
            let snapshot = git::snapshot(&ws.path).unwrap_or_default();
            let _ = tx.send(UiEvent::GitSnapshot {
                workspace_id: ws.id,
                request,
                snapshot,
            });
        });
    }

    /// Load the expensive workspace data only when a screen or command needs
    /// it. On a real `void-packages` tree this avoids scanning ~15k templates
    /// before the first frame is drawn.
    fn ensure_workspace_data(&mut self) {
        if !self.workspace_data_loaded && self.active_workspace().is_some() {
            self.rescan_workspace_data();
        }
    }

    /// Cheap refresh of the currently selected package only. Safe to call on
    /// every selection change or screen switch.
    fn refresh_selection(&mut self) {
        // Prime the filtered-package cache once, then reuse it everywhere.
        let cache_valid = self
            .filtered_cache
            .as_ref()
            .is_some_and(|(f, len, _)| *f == self.filter && *len == self.packages.len());
        if !cache_valid {
            let result = self.compute_filtered_packages();
            self.filtered_cache = Some((self.filter.clone(), self.packages.len(), result));
        }
        let filtered_len = self.filtered_cache.as_ref().unwrap().2.len();
        self.package_index = self.package_index.min(filtered_len.saturating_sub(1));
        if let Some(ws) = self.active_workspace().cloned() {
            if let Some(pkg) = self.selected_package() {
                let path = pkg.path.join("template");
                let cache_key = fs::metadata(&path)
                    .ok()
                    .and_then(|meta| Some((path.clone(), meta.modified().ok()?, meta.len())));
                if cache_key != self.template_cache {
                    self.template = package::parse_template(&path).ok();
                    self.template_cache = cache_key;
                    // Findings belong to the previously selected template.
                    self.findings.clear();
                    self.diagnostic_index = 0;
                }
                if let Some(info) = &self.template {
                    let cache_valid = self
                        .repo_cache
                        .as_ref()
                        .is_some_and(|(path, _)| *path == ws.path);
                    if !cache_valid {
                        let names = deps::repository_names(&ws);
                        self.repo_cache = Some((ws.path.clone(), names));
                    }
                    let repo = &self.repo_cache.as_ref().expect("cache just populated").1;
                    self.dependencies =
                        deps::for_package_with_repo(info, self.settings.check_installed, repo)
                            .unwrap_or_default();
                } else {
                    self.dependencies.clear();
                }
                self.patches = patches::list(&ws, &pkg.name).unwrap_or_default();
            } else {
                self.template = None;
                self.template_cache = None;
                self.dependencies.clear();
                self.patches.clear();
            }
        } else {
            self.template = None;
            self.template_cache = None;
            self.dependencies.clear();
            self.patches.clear();
        }
        self.patch_index = self.patch_index.min(self.patches.len().saturating_sub(1));
        self.diagnostic_index = self
            .diagnostic_index
            .min(self.findings.len().saturating_sub(1));
        self.git_index = self.git_index.min(self.git.changes.len().saturating_sub(1));
    }

    pub fn switch_screen(&mut self, screen: Screen) {
        if matches!(
            screen,
            Screen::Packages
                | Screen::Template
                | Screen::Dependencies
                | Screen::Patches
                | Screen::BuildCenter
                | Screen::Git
        ) {
            self.ensure_workspace_data();
        }
        self.screen = screen;
        self.refresh_selection();
    }

    pub fn move_screen(&mut self, delta: isize) {
        let len = Screen::ALL.len() as isize;
        let index = (self.screen as isize + delta).rem_euclid(len);
        self.switch_screen(Screen::ALL[index as usize]);
    }

    pub fn select_screen(&mut self, screen: Screen) {
        self.switch_screen(screen);
    }

    // ---- selection helpers -------------------------------------------------
    // The input layer uses these instead of reaching into App fields, so the
    // rules for "what changes when the selection changes" live in one place.

    pub fn move_workspace(&mut self, delta: isize) {
        let len = self.workspaces.len();
        if len == 0 {
            return;
        }
        let current = self.active_ws.unwrap_or(0) as isize;
        let next = (current + delta).clamp(0, len as isize - 1) as usize;
        self.select_workspace(next);
    }

    pub fn select_workspace(&mut self, index: usize) {
        if self.workspaces.is_empty() {
            self.active_ws = None;
            return;
        }
        let index = index.min(self.workspaces.len() - 1);
        if self.active_ws == Some(index) {
            return;
        }
        self.active_ws = Some(index);
        self.package_index = 0;
        self.filtered_cache = None;
        self.template_cache = None;
        self.repo_cache = None;
        self.git = GitSnapshot::default();
        self.git_loading = false;
        // Switching repository is the only case that needs a deep rescan.
        self.rescan_workspace_data();
        self.refresh_selection();
        self.spawn_git_snapshot();
    }

    /// Reload workspaces from the database, optionally selecting one by id,
    /// and rebuild everything that depends on the active workspace.
    fn reload_workspaces_selecting(&mut self, select_id: Option<i64>) {
        self.workspaces = db::workspaces(self.database.conn()).unwrap_or_default();
        if let Some(id) = select_id {
            if let Some(index) = self.workspaces.iter().position(|item| item.id == id) {
                self.active_ws = Some(index);
            }
        }
        if self.workspaces.is_empty() {
            self.active_ws = None;
        } else {
            self.active_ws = Some(self.active_ws.unwrap_or(0).min(self.workspaces.len() - 1));
        }
        self.package_index = 0;
        self.filtered_cache = None;
        self.template_cache = None;
        self.repo_cache = None;
        self.git = GitSnapshot::default();
        self.git_loading = false;
        self.refresh_all();
    }

    pub fn move_package(&mut self, delta: isize) {
        let len = self.filtered_packages().len();
        if len == 0 {
            return;
        }
        let current = self.package_index as isize;
        let next = (current + delta).clamp(0, len as isize - 1) as usize;
        self.select_package(next);
    }

    pub fn select_package(&mut self, index: usize) {
        let len = self.filtered_packages().len();
        if len == 0 {
            self.package_index = 0;
        } else {
            self.package_index = index.min(len - 1);
        }
        self.refresh_selection();
    }

    pub fn move_patch(&mut self, delta: isize) {
        let len = self.patches.len();
        if len == 0 {
            return;
        }
        let next = (self.patch_index as isize + delta).clamp(0, len as isize - 1) as usize;
        self.patch_index = next;
    }

    pub fn select_patch(&mut self, index: usize) {
        if self.patches.is_empty() {
            self.patch_index = 0;
        } else {
            self.patch_index = index.min(self.patches.len() - 1);
        }
    }

    pub fn move_op(&mut self, delta: isize) {
        let len = BuildOp::all().len();
        let next = (self.build_op_index as isize + delta).rem_euclid(len as isize) as usize;
        self.build_op_index = next;
    }

    pub fn select_op(&mut self, index: usize) {
        let len = BuildOp::all().len();
        self.build_op_index = index % len;
    }

    pub fn move_build(&mut self, delta: isize) {
        let len = self.builds.len();
        if len == 0 {
            return;
        }
        let next = (self.build_index as isize + delta).clamp(0, len as isize - 1) as usize;
        self.build_index = next;
    }

    pub fn select_build(&mut self, index: usize) {
        if self.builds.is_empty() {
            self.build_index = 0;
        } else {
            self.build_index = index.min(self.builds.len() - 1);
        }
    }

    pub fn move_finding(&mut self, delta: isize) {
        let len = self.findings.len();
        if len == 0 {
            return;
        }
        let next = (self.diagnostic_index as isize + delta).clamp(0, len as isize - 1) as usize;
        self.diagnostic_index = next;
    }

    pub fn select_finding(&mut self, index: usize) {
        if self.findings.is_empty() {
            self.diagnostic_index = 0;
        } else {
            self.diagnostic_index = index.min(self.findings.len() - 1);
        }
    }

    pub fn move_git(&mut self, delta: isize) {
        let len = self.git.changes.len();
        if len == 0 {
            return;
        }
        let next = (self.git_index as isize + delta).clamp(0, len as isize - 1) as usize;
        self.git_index = next;
    }

    pub fn select_git(&mut self, index: usize) {
        if self.git.changes.is_empty() {
            self.git_index = 0;
        } else {
            self.git_index = index.min(self.git.changes.len() - 1);
        }
    }

    pub fn clear_build_logs(&mut self) {
        self.build_logs.clear();
        self.build_log_revision += 1;
        self.build_log_epoch += 1;
    }

    pub fn load_build_log(&mut self, index: usize) -> Result<()> {
        let build = self
            .builds
            .get(index)
            .cloned()
            .ok_or_else(|| invalid("build record not found"))?;
        let path = build
            .log_path
            .ok_or_else(|| invalid("this build has no log"))?;
        self.build_logs = std::fs::read_to_string(path)?
            .lines()
            .rev()
            .take(5000)
            .map(str::to_string)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        self.build_log_revision += 1;
        self.build_log_epoch += 1;
        Ok(())
    }

    /// Force the next refresh to re-read the selected template from disk and
    /// update its package-list row. Used after closing the external editor.
    pub fn reload_selected_template(&mut self) {
        self.template_cache = None;
        self.findings.clear();
        self.diagnostic_index = 0;
        if let Some(pkg) = self.selected_package() {
            if let Ok(info) = package::parse_template(&pkg.path.join("template")) {
                if let Some(entry) = self.packages.iter_mut().find(|item| item.path == pkg.path) {
                    entry.version = info.get("version").map(str::to_string);
                    entry.description = info.get("short_desc").map(str::to_string);
                    entry.build_style = info.get("build_style").map(str::to_string);
                }
            }
        }
        self.filtered_cache = None;
        self.refresh_selection();
        self.spawn_git_snapshot();
    }

    pub fn cancel_active_build(&mut self) -> Result<()> {
        let id = self
            .active_build_id
            .ok_or_else(|| invalid("no active build"))?;
        self.builds_manager.cancel(id)
    }

    pub fn toggle_theme(&mut self) -> Result<()> {
        let next = match self.settings.theme {
            ThemeName::Dark => ThemeName::Light,
            ThemeName::Light => ThemeName::Dark,
        };
        self.settings.theme = next;
        self.settings.save(self.database.conn())?;
        Ok(())
    }

    pub fn notify(&mut self, level: NoticeLevel, message: impl Into<String>) {
        let text = message.into();
        let _ = db::record_activity(self.database.conn(), "notice", &text);
        self.message = Some((level, text));
    }

    pub fn confirm(&mut self, title: impl Into<String>, detail: impl Into<String>, action: Action) {
        self.confirm = Some(Confirm {
            title: title.into(),
            detail: detail.into(),
            action,
        });
    }

    /// Single exit path shared by `q`, `:quit` and `Ctrl+C`.
    pub fn request_quit(&mut self) {
        if self.builds_manager.active() > 0 {
            if self.settings.confirm_dangerous {
                self.confirm(
                    "Quit with active build?",
                    "The running xbps-src process will be terminated.",
                    Action::Quit,
                );
            } else {
                let _ = self.apply_action(Action::Quit);
            }
        } else {
            self.running = false;
        }
    }

    /// Run an action immediately when confirmations are disabled, otherwise
    /// open the confirmation dialog for it.
    fn confirm_or_apply(
        &mut self,
        title: &str,
        detail: impl Into<String>,
        action: Action,
    ) -> Result<String> {
        if self.settings.confirm_dangerous {
            self.confirm(title, detail, action);
            Ok("confirmation required".into())
        } else {
            self.apply_action(action)
        }
    }

    fn workspace_mut(&mut self) -> Result<Workspace> {
        self.active_workspace()
            .cloned()
            .ok_or_else(|| invalid("no active workspace"))
    }

    fn selected_template(&self) -> Result<(Workspace, PackageEntry, TemplateInfo)> {
        let ws = self
            .active_workspace()
            .cloned()
            .ok_or_else(|| invalid("no active workspace"))?;
        let pkg = self
            .selected_package()
            .ok_or_else(|| invalid("no package selected"))?;
        let info = package::parse_template(&pkg.path.join("template"))?;
        Ok((ws, pkg, info))
    }

    /// Path of the selected template, for the external editor.
    pub fn selected_template_for_edit(&self) -> Result<PathBuf> {
        let (_, pkg, _) = self.selected_template()?;
        Ok(pkg.path.join("template"))
    }

    /// The cached update-check result for a package, if one has been computed.
    pub fn update_for(&self, name: &str) -> Option<&crate::models::UpdateInfo> {
        self.updates.get(name)
    }

    /// Look up the upstream project for a package and compare versions on a
    /// background thread. `name` defaults to the currently selected package.
    pub fn request_update_check(&mut self, name: Option<String>) -> Result<()> {
        if self.update_loading {
            return Err(invalid("an update check is already running"));
        }
        let info = match name {
            Some(name) => {
                let pkg = self
                    .packages
                    .iter()
                    .find(|item| item.name == name)
                    .cloned()
                    .ok_or_else(|| invalid(format!("package not found: {name}")))?;
                package::parse_template(&pkg.path.join("template"))?
            }
            None => self.selected_template()?.2,
        };
        let tx = self.builds_manager.event_sender();
        self.update_loading = true;
        thread::spawn(move || {
            let info = update::check(&info);
            let _ = tx.send(UiEvent::UpdateInfo(info));
        });
        Ok(())
    }

    /// Open the selected package's upstream GitHub page in the system browser.
    pub fn open_github(&mut self) -> Result<String> {
        let info = self.selected_template()?.2;
        let url = update::extract_github(&info)
            .ok_or_else(|| invalid("no GitHub repository found for this package"))?;
        open_url(&url)?;
        Ok(format!("opened {url}"))
    }

    // ---- Built-in editor ---------------------------------------------------

    /// Open the selected package's template in the built-in editor.
    pub fn open_template_editor(&mut self) -> Result<String> {
        let (ws, pkg, _) = self.selected_template()?;
        let path = pkg.path.join("template");
        let session = editor::EditorSession::open_template(&ws, &pkg.name, &path)?;
        self.editor = Some(session);
        self.editor_discard_armed = false;
        self.screen = Screen::Template;
        Ok(format!("editing {} in the built-in editor", path.display()))
    }

    /// Open a patch in the built-in editor. `name` defaults to the selected
    /// patch on the Patches screen.
    pub fn open_patch_editor(&mut self, name: Option<String>) -> Result<String> {
        let (ws, pkg, _) = self.selected_template()?;
        let patch_name = match name {
            Some(name) => name,
            None => self
                .patches
                .get(self.patch_index)
                .and_then(|path| path.file_name())
                .and_then(|value| value.to_str())
                .map(str::to_string)
                .ok_or_else(|| invalid("no patch selected"))?,
        };
        let path = patches::patch_path(&ws, &pkg.name, &patch_name)?;
        if !path.is_file() {
            return Err(invalid(format!("patch not found: {patch_name}")));
        }
        let session = editor::EditorSession::open_patch(&pkg.name, &path)?;
        self.editor = Some(session);
        self.editor_discard_armed = false;
        Ok(format!("editing {} in the built-in editor", path.display()))
    }

    pub fn close_editor(&mut self, force: bool) -> Result<String> {
        let Some(session) = self.editor.as_ref() else {
            return Ok(String::new());
        };
        if session.dirty && !force && !self.editor_discard_armed {
            self.editor_discard_armed = true;
            let message = "unsaved changes — press Esc again to discard or Ctrl+S to save";
            if let Some(session) = self.editor.as_mut() {
                session.message = Some(message.into());
            }
            return Ok("unsaved changes".into());
        }
        let package = session.package.clone();
        self.editor = None;
        self.editor_discard_armed = false;
        if self
            .selected_package()
            .is_some_and(|pkg| pkg.name == package)
        {
            self.reload_selected_template();
        }
        Ok("editor closed".into())
    }

    /// Save the editor buffer to disk (with a timestamped backup).
    pub fn editor_save(&mut self) -> Result<String> {
        let ws = self.workspace_mut()?;
        let Some(session) = self.editor.as_mut() else {
            return Err(invalid("no editor session open"));
        };
        let backup = session.save(&ws)?;
        let package = session.package.clone();
        let message = match backup {
            Some(path) => format!(
                "saved {} — backup {}",
                session.path.display(),
                path.display()
            ),
            None => format!("saved {}", session.path.display()),
        };
        if let Some(session) = self.editor.as_mut() {
            session.message = Some(message.clone());
        }
        self.editor_discard_armed = false;
        self.notify(NoticeLevel::Success, message.clone());
        if self
            .selected_package()
            .is_some_and(|pkg| pkg.name == package)
        {
            self.reload_selected_template();
        }
        Ok(message)
    }

    /// Run `xlint` on the open template (or the selected template) and show
    /// line-numbered findings on Diagnostics.
    pub fn lint_template(&mut self, staged: bool, package: Option<String>) -> Result<String> {
        let ws = self
            .active_workspace()
            .cloned()
            .ok_or_else(|| invalid("no active workspace"))?;
        let target = match (staged, package.clone()) {
            (true, None) => lint::LintTarget::AllStaged,
            (true, Some(_)) => lint::LintTarget::Staged,
            (false, _) => lint::LintTarget::Template,
        };
        let pkgname = match package {
            Some(name) => name,
            None => {
                self.selected_package()
                    .ok_or_else(|| invalid("no package selected"))?
                    .name
            }
        };
        let messages = lint::run(&ws.path, &pkgname, target)?;
        let heading = match target {
            lint::LintTarget::Template => format!("xlint srcpkgs/{pkgname}/template"),
            lint::LintTarget::Staged => format!("xlint :{pkgname}"),
            lint::LintTarget::AllStaged => "xlint :".to_string(),
        };
        let count = messages.len();
        self.findings = lint::findings(&messages, &heading);
        self.findings.extend(template_auto_findings(&ws, &pkgname));
        self.diagnostic_index = 0;
        self.screen = Screen::Diagnostics;
        self.notify(
            if count == 0 {
                NoticeLevel::Success
            } else {
                NoticeLevel::Warning
            },
            format!("{heading}: {count} finding(s)"),
        );
        Ok(format!("{heading}: {count} finding(s)"))
    }

    // ---- Update wizard -----------------------------------------------------

    /// Open the guided update wizard for `package` (default: selected).
    pub fn open_update_wizard(&mut self, package: Option<String>) -> Result<String> {
        let (ws, pkg, info) = match package {
            Some(name) => {
                let ws = self
                    .active_workspace()
                    .cloned()
                    .ok_or_else(|| invalid("no active workspace"))?;
                let pkg = self
                    .packages
                    .iter()
                    .find(|item| item.name == name)
                    .cloned()
                    .ok_or_else(|| invalid(format!("package not found: {name}")))?;
                let info = package::parse_template(&pkg.path.join("template"))?;
                (ws, pkg, info)
            }
            None => self.selected_template()?,
        };
        let old_version = info.version().unwrap_or("").to_string();
        let old_revision = info.get("revision").unwrap_or("").to_string();
        let template_path = pkg.path.join("template");
        self.wizard
            .reset(&pkg.name, template_path, &old_version, &old_revision);
        self.wizard.last_workspace = Some(ws);
        self.wizard_start_discovery();
        Ok(format!("update wizard opened for {}", pkg.name))
    }

    /// Spawn background version discovery (GitHub API + update-check).
    pub fn wizard_start_discovery(&mut self) {
        if !self.wizard.open || self.wizard.discovery_running {
            return;
        }
        let Some(ws) = self.wizard.last_workspace.clone() else {
            return;
        };
        let Some(path) = self.wizard.template_path.clone() else {
            return;
        };
        let Ok(info) = package::parse_template(&path) else {
            self.wizard.error = Some("could not parse the template".into());
            return;
        };
        self.wizard.discovery_id += 1;
        let request = self.wizard.discovery_id;
        let package = self.wizard.package.clone();
        self.wizard.discovery_running = true;
        self.wizard.notes.clear();
        let tx = self.builds_manager.event_sender();
        thread::spawn(move || {
            let (candidates, notes) = wizard::discover(&ws, &info);
            let _ = tx.send(UiEvent::WizardDiscovered {
                request,
                package,
                candidates,
                notes,
            });
        });
    }

    /// Prepare the update plan in the background: rewrite URLs, download the
    /// new distfiles and compute checksums.
    pub fn wizard_prepare(&mut self) -> Result<String> {
        if !self.wizard.open {
            return Err(invalid("update wizard is not open"));
        }
        if self.wizard.prepare_running || self.wizard.staging {
            return Err(invalid("the wizard is already busy"));
        }
        let version = self.wizard.version_input.trim().to_string();
        if version.is_empty() || version.contains(char::is_whitespace) {
            return Err(invalid("enter a single non-empty version"));
        }
        let ws = self
            .wizard
            .last_workspace
            .clone()
            .or_else(|| self.active_workspace().cloned())
            .ok_or_else(|| invalid("no active workspace"))?;
        let path = self
            .wizard
            .template_path
            .clone()
            .ok_or_else(|| invalid("no template selected"))?;
        let info = package::parse_template(&path)?;
        self.wizard.prepare_id += 1;
        let request = self.wizard.prepare_id;
        let package = self.wizard.package.clone();
        self.wizard.prepare_running = true;
        self.wizard.error = None;
        let tx = self.builds_manager.event_sender();
        let thread_package = package.clone();
        let thread_version = version.clone();
        thread::spawn(move || {
            let result = wizard::prepare(&ws.path, &info, &thread_version)
                .map_err(|error| error.to_string());
            let _ = tx.send(UiEvent::WizardPrepared {
                request,
                package: thread_package,
                version: thread_version,
                result,
            });
        });
        Ok(format!("preparing update plan for {package} {version}..."))
    }

    /// Write the prepared update to disk (creating a backup first).
    pub fn wizard_apply(&mut self) -> Result<String> {
        let ws = self
            .wizard
            .last_workspace
            .clone()
            .or_else(|| self.active_workspace().cloned())
            .ok_or_else(|| invalid("no active workspace"))?;
        let plan = self
            .wizard
            .plan
            .clone()
            .ok_or_else(|| invalid("prepare the update plan first"))?;
        let backup = wizard::apply_plan(&ws, &plan)?;
        self.last_backup = Some(backup);
        self.wizard.applied_version = Some(plan.new_version.clone());
        self.wizard.staging = true;
        self.wizard.error = None;
        self.wizard.stage_id += 1;
        let request = self.wizard.stage_id;
        let package = plan.package.clone();
        let version = plan.new_version.clone();
        let log_dir = self.settings.log_dir()?;
        std::fs::create_dir_all(&log_dir)?;
        let log_path = log_dir.join(format!(
            "wizard-{}-{}.log",
            package,
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        ));
        let flags = self.settings.build_flags.clone();
        let thread_workspace = ws.clone();
        let tx = self.builds_manager.event_sender();
        let thread_package = package.clone();
        let thread_version = version.clone();
        thread::spawn(move || {
            let outcome =
                wizard::run_prepare_stages(&thread_workspace, &thread_package, &flags, &log_path);
            let _ = tx.send(UiEvent::WizardStages {
                request,
                package: thread_package,
                version: thread_version,
                log_path,
                outcome,
            });
        });
        self.reload_selected_template();
        Ok(format!(
            "applied {package} {version}; running fetch, extract and patch..."
        ))
    }

    /// Restore the template from the wizard's backup.
    pub fn wizard_undo(&mut self) -> Result<String> {
        let backup = self
            .last_backup
            .clone()
            .ok_or_else(|| invalid("no wizard backup available"))?;
        wizard::restore_backup(&backup)?;
        self.last_backup = None;
        self.wizard.plan = None;
        self.wizard.applied_version = None;
        self.wizard.error = None;
        self.wizard.staging = false;
        if self
            .selected_package()
            .is_some_and(|pkg| pkg.name == backup.package)
        {
            self.reload_selected_template();
        }
        Ok(format!(
            "restored {} (was {} {}) from {}",
            backup.template_path.display(),
            backup.package,
            backup.old_version,
            backup.backup_path.display()
        ))
    }

    /// Commit the updated template with the standard
    /// `pkgname: update to x.y.z` message.
    pub fn wizard_commit(&mut self) -> Result<String> {
        let ws = self
            .wizard
            .last_workspace
            .clone()
            .or_else(|| self.active_workspace().cloned())
            .ok_or_else(|| invalid("no active workspace"))?;
        let package = self.wizard.package.clone();
        let version = self
            .wizard
            .applied_version
            .clone()
            .or_else(|| {
                self.wizard
                    .plan
                    .as_ref()
                    .map(|plan| plan.new_version.clone())
            })
            .ok_or_else(|| invalid("nothing has been applied yet"))?;
        let relative = format!("srcpkgs/{package}/template");
        git::stage(&ws.path, &relative)?;
        let message = wizard::commit_message(&package, &version);
        let output = git::commit(&ws.path, &message)?;
        self.wizard.applied_commit = Some(message.clone());
        let _ = db::record_git(
            self.database.conn(),
            Some(ws.id),
            "commit",
            &message,
            "success",
        );
        self.spawn_git_snapshot();
        Ok(output
            .lines()
            .next()
            .unwrap_or("commit created")
            .to_string())
    }

    // ---- xbps-src queries and package inspection ----------------------------

    /// Run one of the read-only `xbps-src` query targets for a package and
    /// show the output in the inspect overlay.
    pub fn run_xbps_query(&mut self, target: &str, package: Option<String>) -> Result<String> {
        let ws = self
            .active_workspace()
            .cloned()
            .ok_or_else(|| invalid("no active workspace"))?;
        let pkgname = match package {
            Some(name) => name,
            None => {
                self.selected_package()
                    .ok_or_else(|| invalid("no package selected"))?
                    .name
            }
        };
        let executable = ws.path.join("xbps-src");
        if !executable.is_file() {
            return Err(invalid("xbps-src not found in the workspace"));
        }
        let flags = self.settings.build_flags.clone();
        let mut args = vec!["-j".to_string(), "1".to_string()];
        args.extend(flags.args());
        args.push(target.to_string());
        args.push(pkgname.clone());
        let output = Command::new(&executable)
            .current_dir(&ws.path)
            .args(&args)
            .output()?;
        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let mut text = String::new();
        text.push_str(&format!(
            "$ xbps-src {} {target} {pkgname}\n\n",
            flags.describe()
        ));
        if stdout.trim().is_empty() {
            text.push_str("(no output)\n");
        } else {
            text.push_str(stdout.trim_end());
            text.push('\n');
        }
        if !stderr.trim().is_empty() {
            text.push_str("\nstderr\n");
            text.push_str(stderr.trim_end());
            text.push('\n');
        }
        if !output.status.success() {
            text.push_str(&format!("\nexit status: {:?}\n", output.status.code()));
        }
        self.inspect = Some(InspectView {
            title: format!("xbps-src {target} {pkgname}"),
            text,
        });
        Ok(format!("xbps-src {target} {pkgname}"))
    }

    /// Build a report for a built `.xbps` archive (path or package name).
    pub fn inspect_built(&mut self, name: Option<String>) -> Result<String> {
        let ws = self
            .active_workspace()
            .cloned()
            .ok_or_else(|| invalid("no active workspace"))?;
        let output = match name {
            Some(name) if name.ends_with(".xbps") => {
                let path = PathBuf::from(&name);
                return self.show_inspect_file(&ws, &path);
            }
            Some(name) => self
                .outputs
                .iter()
                .rev()
                .find(|item| {
                    item.name == name
                        || item.name.starts_with(&format!("{name}-rev"))
                        || item.location.contains(&name)
                })
                .cloned()
                .ok_or_else(|| invalid(format!("no built .xbps found for `{name}`")))?,
            None => self
                .outputs
                .first()
                .cloned()
                .ok_or_else(|| invalid("no built packages found; run a pkg build first"))?,
        };
        let report = inspect::xbps_report(&ws, &output);
        self.inspect = Some(InspectView {
            title: format!("{} — {}", output.name, output.version),
            text: report,
        });
        self.screen = Screen::BuildCenter;
        Ok(format!("inspected {}", output.path.display()))
    }

    fn show_inspect_file(&mut self, ws: &Workspace, path: &std::path::Path) -> Result<String> {
        let report = inspect::xbps_file_report(ws, path)?;
        self.inspect = Some(InspectView {
            title: format!("{}", path.display()),
            text: report,
        });
        self.screen = Screen::BuildCenter;
        Ok(format!("inspected {}", path.display()))
    }

    /// Test-install a built package locally (solver dry-run + sandbox root).
    pub fn test_local_install(&mut self, name: Option<String>) -> Result<String> {
        let ws = self
            .active_workspace()
            .cloned()
            .ok_or_else(|| invalid("no active workspace"))?;
        let output = match name {
            Some(name) => self
                .outputs
                .iter()
                .rev()
                .find(|item| {
                    item.name == name
                        || item.name.starts_with(&format!("{name}-rev"))
                        || item.location.contains(&name)
                })
                .cloned()
                .ok_or_else(|| invalid(format!("no built .xbps found for `{name}`")))?,
            None => self
                .outputs
                .first()
                .cloned()
                .ok_or_else(|| invalid("no built packages found; run a pkg build first"))?,
        };
        let sandbox = self
            .settings
            .log_dir()
            .unwrap_or_else(|_| std::env::temp_dir())
            .join("install-sandbox");
        let result = inspect::local_install_test(&ws, &output, &sandbox);
        let title = format!("local install test — {}", output.name);
        self.inspect = Some(InspectView {
            title,
            text: result.report,
        });
        self.screen = Screen::BuildCenter;
        Ok(format!("local install test for {}", output.name))
    }

    pub fn handle_event(&mut self, event: UiEvent) {
        match event {
            UiEvent::Metrics(metrics) => {
                self.set_metrics(metrics);
            }
            UiEvent::GitSnapshot {
                workspace_id,
                request,
                snapshot,
            } => {
                let active_id = self.active_workspace().map(|ws| ws.id);
                if active_id == Some(workspace_id) && request == self.git_request {
                    self.git = snapshot;
                    self.git_loading = false;
                }
            }
            UiEvent::BuildLog { build_id, line } => {
                if self.active_build_id == Some(build_id) {
                    self.build_logs.push(line);
                    self.build_log_revision += 1;
                    // Bound memory on very long builds. The full log is always
                    // on disk; the in-memory tail is for live viewing.
                    if self.build_logs.len() > 5000 {
                        let excess = self.build_logs.len() - 5000;
                        self.build_logs.drain(..excess);
                        self.build_log_epoch += 1;
                    }
                }
            }
            UiEvent::BuildFinished {
                build_id,
                status,
                code,
                duration_seconds,
                log_path,
            } => {
                let _ = db::record_build_finish(
                    self.database.conn(),
                    build_id,
                    &status,
                    &log_path.to_string_lossy(),
                    duration_seconds,
                );
                if self.active_build_id == Some(build_id) {
                    self.active_build_id = None;
                    self.build_started = None;
                }
                self.builds = db::builds(self.database.conn(), 100).unwrap_or_default();
                if status == "failed" {
                    match diagnostics::analyze(&log_path) {
                        Ok(found) => {
                            self.findings = found;
                            self.diagnostic_index = 0;
                            self.screen = Screen::Diagnostics;
                            self.notify(
                                NoticeLevel::Error,
                                format!("build failed (exit {:?}), diagnostics opened", code),
                            );
                        }
                        Err(error) => self.notify(
                            NoticeLevel::Error,
                            format!(
                                "build failed (exit {:?}); log analysis failed: {error}",
                                code
                            ),
                        ),
                    }
                } else {
                    self.notify(
                        NoticeLevel::Success,
                        format!("build finished successfully in {}s", duration_seconds),
                    );
                }
            }
            UiEvent::Notice { level, message } => self.notify(level, message),
            UiEvent::UpdateInfo(info) => {
                let name = info.name.clone();
                let status = info.status;
                self.updates.insert(name.clone(), info);
                self.update_loading = false;
                self.notify(
                    if status == crate::models::UpdateStatus::NeedsUpdate {
                        NoticeLevel::Warning
                    } else {
                        NoticeLevel::Info
                    },
                    format!("update check for {name}: {}", status.label()),
                );
            }
            UiEvent::WizardDiscovered {
                request,
                package,
                candidates,
                notes,
            } => {
                if !self.wizard.open
                    || self.wizard.discovery_id != request
                    || self.wizard.package != package
                {
                    return;
                }
                self.wizard.discovery_running = false;
                self.wizard.notes = notes.clone();
                let current = self.wizard.old_version.trim().to_string();
                let first = candidates
                    .iter()
                    .position(|item| item.version != current)
                    .unwrap_or(0);
                self.wizard.candidates = candidates;
                self.wizard.selected_candidate = first;
                if let Some(candidate) = self.wizard.candidates.get(first) {
                    self.wizard.set_version(&candidate.version.clone());
                }
                let summary = if self.wizard.candidates.is_empty() {
                    format!(
                        "no newer version reported; type one manually ({})",
                        notes.len()
                    )
                } else {
                    format!(
                        "{} candidate version(s) for {package}",
                        self.wizard.candidates.len()
                    )
                };
                self.notify(NoticeLevel::Info, summary);
            }
            UiEvent::WizardPrepared {
                request,
                package,
                version,
                result,
            } => {
                if !self.wizard.open
                    || self.wizard.prepare_id != request
                    || self.wizard.package != package
                    || self.wizard.version_input.trim() != version
                {
                    return;
                }
                self.wizard.prepare_running = false;
                match result {
                    Ok(plan) => {
                        let ready = plan.ready;
                        let errors = plan.errors.len();
                        self.wizard.error = None;
                        self.wizard.plan = Some(plan);
                        self.wizard.focus = WizardFocus::Preview;
                        self.notify(
                            if ready {
                                NoticeLevel::Success
                            } else {
                                NoticeLevel::Warning
                            },
                            if ready {
                                format!("update preview ready for {package} {version}")
                            } else {
                                format!("update preview for {package} has {errors} error(s)")
                            },
                        );
                    }
                    Err(error) => {
                        self.wizard.plan = None;
                        self.wizard.error = Some(error.clone());
                        self.notify(NoticeLevel::Error, format!("prepare failed: {error}"));
                    }
                }
            }
            UiEvent::WizardStages {
                request,
                package,
                version,
                log_path,
                outcome,
            } => {
                if !self.wizard.open
                    || self.wizard.stage_id != request
                    || self.wizard.package != package
                {
                    return;
                }
                self.wizard.staging = false;
                let stage_findings = outcome.findings.clone();
                if outcome.ok {
                    self.reload_selected_template();
                    self.findings = stage_findings.clone();
                    self.diagnostic_index = 0;
                    let warnings = stage_findings.len();
                    let mut flags = self.settings.build_flags.clone();
                    if flags.check == CheckMode::Off {
                        flags.check = CheckMode::Target;
                    }
                    match self.start_build_with_flags(&package, BuildOp::Package, &flags) {
                        Ok(()) => {
                            self.wizard.open = false;
                            let note = if warnings > 0 {
                                format!(
                                    "; {warnings} xlint/validation finding(s) recorded on Diagnostics"
                                )
                            } else {
                                String::new()
                            };
                            self.message = Some((
                                NoticeLevel::Success,
                                format!(
                                    "checked and staged {package} {version}; building with -Q pkg{note}"
                                ),
                            ));
                        }
                        Err(error) => {
                            self.wizard.error = Some(format!("build not started: {error}"));
                            self.notify(
                                NoticeLevel::Error,
                                format!("stages succeeded but build could not start: {error}"),
                            );
                        }
                    }
                } else {
                    let stage = outcome
                        .failed_stage
                        .clone()
                        .unwrap_or_else(|| "fetch".into());
                    let mut findings = stage_findings;
                    if let Ok(analyzed) = diagnostics::analyze(&log_path) {
                        findings.extend(analyzed);
                    }
                    if !findings
                        .iter()
                        .any(|finding| finding.severity == Severity::Error)
                    {
                        findings.push(Finding::error(
                            format!("xbps-src {stage} failed"),
                            outcome.detail.clone(),
                        ));
                    }
                    self.findings = findings;
                    self.diagnostic_index = 0;
                    self.wizard.error = Some(format!("{stage} failed: {}", outcome.detail));
                    self.wizard.open = false;
                    self.screen = Screen::Diagnostics;
                    self.notify(
                        NoticeLevel::Error,
                        format!(
                            "xbps-src {stage} failed for {package}; diagnostics opened (log: {})",
                            log_path.display()
                        ),
                    );
                }
            }
        }
    }

    fn set_metrics(&mut self, metrics: SystemMetrics) {
        self.metrics = metrics;
    }

    pub fn start_build(&mut self, package_name: &str, op: BuildOp) -> Result<()> {
        let flags = self.settings.build_flags.clone();
        self.start_build_with_flags(package_name, op, &flags)
    }

    /// Start an xbps-src phase with explicit flags (`-Q`, `-K`, `-f`, `-g`,
    /// `-o`, `-m`, `-a`, `-t`, `-r`).
    pub fn start_build_with_flags(
        &mut self,
        package_name: &str,
        op: BuildOp,
        flags: &BuildFlags,
    ) -> Result<()> {
        if self.active_build_id.is_some() {
            return Err(invalid(
                "a build is already running; cancel it before starting another",
            ));
        }
        let ws = self.workspace_mut()?;
        if !ws.path.join("srcpkgs").join(package_name).is_dir() {
            return Err(invalid(format!("package not found: {package_name}")));
        }
        let log_dir = self.settings.log_dir()?;
        let id =
            db::record_build_start(self.database.conn(), Some(ws.id), package_name, op.as_str())?;
        let path = match self.builds_manager.start(
            id,
            &ws,
            package_name,
            op,
            self.settings.jobs,
            flags,
            &log_dir,
        ) {
            Ok(path) => path,
            Err(error) => {
                let _ = db::delete_build(self.database.conn(), id);
                self.builds = db::builds(self.database.conn(), 100).unwrap_or_default();
                return Err(error);
            }
        };
        self.active_build_id = Some(id);
        self.build_started = Some(std::time::Instant::now());
        self.build_logs = vec![format!(
            "Started {} {} with -j{} {} — log: {}",
            op.as_str(),
            package_name,
            self.settings.jobs,
            flags.describe(),
            path.display()
        )];
        self.build_log_revision += 1;
        self.build_log_epoch += 1;
        self.screen = Screen::BuildCenter;
        self.notify(
            NoticeLevel::Info,
            format!(
                "{} {} started ({})",
                op.as_str(),
                package_name,
                flags.describe()
            ),
        );
        Ok(())
    }

    pub(crate) fn apply_action(&mut self, action: Action) -> Result<String> {
        match action {
            Action::RemoveWorkspace(id) => {
                let active_id = self.active_workspace().map(|ws| ws.id);
                workspace::remove(self.database.conn(), id)?;
                if active_id == Some(id) {
                    self.active_ws = None;
                }
                self.reload_workspaces_selecting(None);
                Ok("workspace removed from database (files were not touched)".into())
            }
            Action::RenamePackage(old, new) => {
                let ws = self.workspace_mut()?;
                let path = package::rename(&ws, &old, &new)?;
                self.refresh_all();
                Ok(format!("renamed {old} to {new} at {}", path.display()))
            }
            Action::RemovePatch(path) => {
                patches::remove(&path)?;
                self.refresh_selection();
                self.spawn_git_snapshot();
                Ok("patch removed".into())
            }
            Action::ApplyPatch { patch, reverse } => {
                let (ws, _, info) = self.selected_template()?;
                let backups = patches::apply(&ws, &info, &patch, reverse)?;
                self.refresh_selection();
                self.spawn_git_snapshot();
                let verb = if reverse { "reverted" } else { "applied" };
                if backups.is_empty() {
                    Ok(format!(
                        "patch {} {verb}; no existing files were backed up",
                        patch.display()
                    ))
                } else {
                    Ok(format!(
                        "patch {} {verb}; {} backup(s) created next to the modified files",
                        patch.display(),
                        backups.len()
                    ))
                }
            }
            Action::GitPull { remote, branch } => {
                let ws = self.workspace_mut()?;
                let output = git::pull(&ws.path, &remote, &branch)?;
                db::record_git(
                    self.database.conn(),
                    Some(ws.id),
                    "pull",
                    &format!("{remote}/{branch}"),
                    "success",
                )?;
                self.refresh_all();
                Ok(format!(
                    "pulled {remote}/{branch}: {}",
                    output.lines().next().unwrap_or("ok")
                ))
            }
            Action::GitPush { remote, branch } => {
                let ws = self.workspace_mut()?;
                let output = git::push(&ws.path, &remote, &branch)?;
                db::record_git(
                    self.database.conn(),
                    Some(ws.id),
                    "push",
                    &format!("{remote}/{branch}"),
                    "success",
                )?;
                Ok(format!(
                    "pushed {remote}/{branch}: {}",
                    output.lines().next().unwrap_or("ok")
                ))
            }
            Action::CleanBuild(name) => {
                // start_build already notifies; a second notice would be noise.
                self.start_build(&name, BuildOp::Clean)?;
                Ok(String::new())
            }
            Action::Quit => {
                // Make the confirmation honest: terminate the process group
                // before leaving so no xbps-src child is left behind.
                self.builds_manager.cancel_all();
                if let Some(id) = self.active_build_id.take() {
                    let _ = db::record_build_finish(self.database.conn(), id, "cancelled", "", 0);
                }
                self.running = false;
                Ok("exiting".into())
            }
        }
    }

    pub fn execute_command(&mut self, raw: &str) -> Result<String> {
        let input = raw.trim().trim_start_matches(':').trim();
        let tokens = tokenize(input);
        if tokens.is_empty() {
            return Ok(String::new());
        }
        if matches!(
            tokens[0].as_str(),
            "pkg"
                | "template"
                | "deps"
                | "patch"
                | "build"
                | "source"
                | "git"
                | "release"
                | "update"
                | "lint"
                | "flags"
                | "xbps"
        ) {
            self.ensure_workspace_data();
        }
        match tokens[0].as_str() {
            "help" | "?" => {
                self.help = true;
                Ok("help opened".into())
            }
            "quit" | "q" => {
                self.request_quit();
                if self.confirm.is_some() {
                    Ok("confirmation required".into())
                } else {
                    Ok("exiting".into())
                }
            }
            "clear" => {
                self.message = None;
                Ok(String::new())
            }
            "filter" => {
                self.filter = tokens[1..].join(" ");
                self.package_index = 0;
                self.filtered_cache = None; // invalidate cache
                self.refresh_selection();
                Ok(format!("filter: {}", self.filter))
            }
            "theme" => match tokens.get(1).map(String::as_str) {
                None | Some("toggle") => {
                    self.toggle_theme()?;
                    Ok(format!("theme toggled to {}", self.settings.theme.as_str()))
                }
                Some(value) => {
                    let theme = ThemeName::parse_checked(value)
                        .ok_or_else(|| invalid("theme must be dark, light or toggle"))?;
                    self.settings.theme = theme;
                    self.settings.save(self.database.conn())?;
                    Ok(format!("theme set to {}", theme.as_str()))
                }
            },
            "confirm" => {
                let value = parse_switch(tokens.get(1), self.settings.confirm_dangerous)?;
                self.settings.confirm_dangerous = value;
                self.settings.save(self.database.conn())?;
                Ok(format!(
                    "dangerous-action confirmations {}",
                    if value { "enabled" } else { "disabled" }
                ))
            }
            "check-installed" => {
                let value = parse_switch(tokens.get(1), self.settings.check_installed)?;
                self.settings.check_installed = value;
                self.settings.save(self.database.conn())?;
                self.refresh_selection();
                Ok(format!(
                    "installed-package checks {}",
                    if value { "enabled" } else { "disabled" }
                ))
            }
            "settings" => {
                self.switch_screen(Screen::Settings);
                Ok("settings opened".into())
            }
            "jobs" => {
                let jobs: usize = tokens
                    .get(1)
                    .ok_or_else(|| invalid("usage: jobs <1-64>"))?
                    .parse()
                    .map_err(|_| invalid("jobs must be a number"))?;
                if !(1..=64).contains(&jobs) {
                    return Err(invalid("jobs must be between 1 and 64"));
                }
                self.settings.jobs = jobs;
                self.settings.save(self.database.conn())?;
                Ok(format!("parallel jobs set to {jobs}"))
            }
            "editor" => {
                let editor = tokens[1..].join(" ");
                if editor.trim().is_empty() {
                    return Err(invalid("usage: editor <command>"));
                }
                self.settings.editor = editor.clone();
                self.settings.save(self.database.conn())?;
                Ok(format!("editor set to {editor}"))
            }
            "workspace" => self.command_workspace(&tokens),
            "pkg" => self.command_package(&tokens),
            "template" => self.command_template(&tokens),
            "deps" => {
                let ws = self.workspace_mut()?;
                if tokens.get(1).map(String::as_str) == Some("cycles") {
                    self.findings = deps::possible_cycles(&ws)
                        .into_iter()
                        .map(|cycle| {
                            Finding::warning(
                                "possible dependency cycle",
                                format!("cycle: {}", cycle.join(" -> ")),
                            )
                        })
                        .collect();
                    if self.findings.is_empty() {
                        self.findings.push(Finding::info(
                            "no cycles",
                            "No runtime dependency cycle was detected",
                        ));
                    }
                    self.diagnostic_index = 0;
                    self.screen = Screen::Diagnostics;
                    Ok("cycle analysis complete".into())
                } else {
                    self.screen = Screen::Dependencies;
                    Ok(format!("{} dependencies loaded", self.dependencies.len()))
                }
            }
            "patch" => self.command_patch(&tokens),
            "build" => self.command_build(&tokens),
            "source" => self.command_source(&tokens),
            "diagnose" => self.command_diagnose(&tokens),
            "git" => self.command_git(&tokens),
            "release" => self.command_release(&tokens),
            "update" => self.command_update(&tokens),
            "lint" => self.command_lint(&tokens),
            "flags" => self.command_flags(&tokens),
            "xbps" => self.command_xbps(&tokens),
            "view" => {
                let screen = tokens
                    .get(1)
                    .and_then(|value| screen_from_name(value))
                    .ok_or_else(|| invalid("unknown screen"))?;
                self.switch_screen(screen);
                Ok(format!("viewing {}", screen.label()))
            }
            other => Err(invalid(format!("unknown command `{other}`; run :help"))),
        }
    }

    fn command_workspace(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("add") => {
                let path = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: workspace add <path>"))?;
                let ws = workspace::add(self.database.conn(), path)?;
                self.reload_workspaces_selecting(Some(ws.id));
                Ok(format!("workspace {} added (valid={})", ws.name, ws.valid))
            }
            Some("clone") => {
                let url = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: workspace clone <url> [name]"))?;
                let ws =
                    workspace::clone(self.database.conn(), url, tokens.get(3).map(String::as_str))?;
                self.reload_workspaces_selecting(Some(ws.id));
                Ok(format!("cloned into {}", ws.path.display()))
            }
            Some("use") => {
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: workspace use <name>"))?;
                let index = self
                    .workspaces
                    .iter()
                    .position(|item| item.name == *name || item.path.to_string_lossy() == *name)
                    .ok_or_else(|| invalid("workspace not found"))?;
                let label = self.workspaces[index].name.clone();
                if self.active_ws != Some(index) {
                    self.select_workspace(index);
                }
                Ok(format!("active workspace: {label}"))
            }
            Some("remove") => {
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: workspace remove <name>"))?;
                let ws = self
                    .workspaces
                    .iter()
                    .find(|item| item.name == *name)
                    .cloned()
                    .ok_or_else(|| invalid("workspace not found"))?;
                self.confirm_or_apply(
                    "Remove workspace?",
                    "Only the database entry is removed; repository files stay on disk.",
                    Action::RemoveWorkspace(ws.id),
                )
            }
            Some("validate") => {
                let ws = self.workspace_mut()?;
                let findings = workspace::validate(&ws.path);
                let errors = findings
                    .iter()
                    .filter(|item| item.severity == Severity::Error)
                    .count();
                self.findings = findings;
                self.diagnostic_index = 0;
                self.screen = Screen::Diagnostics;
                Ok(format!("workspace validation: {errors} error(s)"))
            }
            Some("refresh") | None => {
                let ws = self.workspace_mut()?;
                let updated = workspace::refresh(self.database.conn(), &ws)?;
                if let Some(index) = self.active_ws {
                    self.workspaces[index] = updated;
                }
                self.refresh_all();
                Ok("workspace refreshed".into())
            }
            Some(other) => Err(invalid(format!("unknown workspace command: {other}"))),
        }
    }

    fn command_package(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("list") => {
                self.screen = Screen::Packages;
                Ok(format!("{} packages", self.packages.len()))
            }
            Some("new") => {
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: pkg new <name>"))?;
                let ws = self.workspace_mut()?;
                let path = package::create(&ws, name)?;
                self.refresh_all();
                Ok(format!("created {}", path.display()))
            }
            Some("duplicate") => {
                let source = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: pkg duplicate <src> <dst>"))?;
                let target = tokens
                    .get(3)
                    .ok_or_else(|| invalid("usage: pkg duplicate <src> <dst>"))?;
                let ws = self.workspace_mut()?;
                let path = package::duplicate(&ws, source, target)?;
                self.refresh_all();
                Ok(format!("duplicated into {}", path.display()))
            }
            Some("rename") => {
                let source = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: pkg rename <old> <new>"))?;
                let target = tokens
                    .get(3)
                    .ok_or_else(|| invalid("usage: pkg rename <old> <new>"))?;
                self.confirm_or_apply(
                    "Rename package?",
                    format!("{source} -> {target}; the directory will be moved on disk."),
                    Action::RenamePackage(source.clone(), target.clone()),
                )
            }
            Some("open") => {
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: pkg open <name>"))?;
                let index = self
                    .filtered_packages()
                    .iter()
                    .position(|item| item.name == *name)
                    .ok_or_else(|| invalid("package not found"))?;
                self.select_package(index);
                self.switch_screen(Screen::Template);
                Ok(format!("opened {name}"))
            }
            _ => Err(invalid("usage: pkg list|new|duplicate|rename|open")),
        }
    }

    fn command_template(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("edit") => {
                let (_, pkg, _) = self.selected_template()?;
                let path = pkg.path.join("template");
                self.edit_request = Some(path.clone());
                Ok(format!(
                    "opening {} in {}",
                    path.display(),
                    self.settings.editor
                ))
            }
            Some("studio") | Some("open") => self.open_template_editor(),
            Some("validate") | None => {
                let (ws, _, info) = self.selected_template()?;
                self.findings = template::validate(&info, &ws);
                self.diagnostic_index = 0;
                self.screen = Screen::Template;
                let errors = self
                    .findings
                    .iter()
                    .filter(|item| item.severity == Severity::Error)
                    .count();
                Ok(format!("static validation: {errors} error(s)"))
            }
            Some(other) => Err(invalid(format!("unknown template command: {other}"))),
        }
    }

    fn command_patch(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("list") => {
                self.screen = Screen::Patches;
                Ok(format!("{} patches", self.patches.len()))
            }
            Some("studio") | Some("edit") => {
                let name = tokens.get(2).cloned();
                self.open_patch_editor(name)
            }
            Some("new") => {
                let (ws, pkg, _) = self.selected_template()?;
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: patch new <name>.patch"))?;
                let path = patches::create_draft(&ws, &pkg.name, name)?;
                self.refresh_selection();
                self.spawn_git_snapshot();
                Ok(format!("draft created: {}", path.display()))
            }
            Some("from-git") => {
                let (ws, _, info) = self.selected_template()?;
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: patch from-git <name>.patch [file]"))?;
                let file = tokens.get(3).map(String::as_str);
                let path = patches::from_git_diff(&ws, &info, name, file)?;
                self.refresh_selection();
                self.spawn_git_snapshot();
                Ok(format!("patch written: {}", path.display()))
            }
            Some("apply") | Some("revert") => {
                let reverse = tokens[1] == "revert";
                let patch_name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: patch apply <name>"))?;
                let ws = self.workspace_mut()?;
                let package_name = self
                    .selected_package()
                    .ok_or_else(|| invalid("no package"))?
                    .name;
                let patch = patches::patch_path(&ws, &package_name, patch_name)?;
                if !patch.is_file() {
                    return Err(invalid("patch not found"));
                }
                self.confirm_or_apply(
                    if reverse {
                        "Revert patch?"
                    } else {
                        "Apply patch?"
                    },
                    "Backups of affected files will be created before modification.",
                    Action::ApplyPatch { patch, reverse },
                )
            }
            Some("remove") => {
                let patch_name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: patch remove <name>"))?;
                let ws = self.workspace_mut()?;
                let package_name = self
                    .selected_package()
                    .ok_or_else(|| invalid("no package"))?
                    .name;
                let patch = patches::patch_path(&ws, &package_name, patch_name)?;
                self.confirm_or_apply(
                    "Remove patch?",
                    "The patch file will be deleted from srcpkgs.",
                    Action::RemovePatch(patch),
                )
            }
            _ => Err(invalid(
                "usage: patch list|new|from-git|apply|revert|remove",
            )),
        }
    }

    fn command_build(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("cancel") => {
                let id = self
                    .active_build_id
                    .ok_or_else(|| invalid("no active build"))?;
                self.builds_manager.cancel(id)?;
                Ok("termination signal sent to active build".into())
            }
            Some("logs") => {
                let index = parse_index(tokens, 0)?;
                self.load_build_log(index)?;
                self.screen = Screen::BuildCenter;
                Ok(format!("loaded {} log lines", self.build_logs.len()))
            }
            Some(op) => {
                let build_op = BuildOp::parse(op).ok_or_else(|| invalid("unknown build phase"))?;
                let package_name = tokens
                    .get(2)
                    .map(String::as_str)
                    .map(str::to_string)
                    .or_else(|| self.selected_package().map(|item| item.name))
                    .ok_or_else(|| invalid("no package selected"))?;
                if build_op == BuildOp::Clean {
                    return self.confirm_or_apply(
                        "Clean package build directory?",
                        format!("xbps-src clean {package_name} removes build artifacts."),
                        Action::CleanBuild(package_name),
                    );
                }
                self.start_build(&package_name, build_op)?;
                Ok("build started".into())
            }
            None => {
                self.screen = Screen::BuildCenter;
                Ok("build center opened".into())
            }
        }
    }

    fn command_source(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("verify") => {
                let ws = self.workspace_mut()?;
                let (_, _, info) = self.selected_template()?;
                let results = source::verify(&ws.path, &info);
                let summary = results
                    .iter()
                    .map(|(item, actual, matches)| {
                        format!(
                            "{}: {} ({})",
                            item.filename,
                            if *matches { "verified" } else { "mismatch" },
                            actual.as_deref().unwrap_or("missing")
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(" | ");
                if summary.is_empty() {
                    Ok("no distfiles declared".into())
                } else {
                    Ok(summary)
                }
            }
            Some("download") => {
                let ws = self.workspace_mut()?;
                let (_, _, info) = self.selected_template()?;
                let index = parse_index(tokens, 0)?;
                let path = source::download(&ws.path, &info, index)?;
                Ok(format!("downloaded {}", path.display()))
            }
            Some("extract") => {
                let ws = self.workspace_mut()?;
                let (_, _, info) = self.selected_template()?;
                let filename = tokens
                    .get(2)
                    .map(String::as_str)
                    .map(str::to_string)
                    .or_else(|| {
                        source::distfiles(&info)
                            .first()
                            .map(|item| item.filename.clone())
                    })
                    .ok_or_else(|| invalid("no archive specified"))?;
                let path = source::extract(&ws.path, &info, &filename)?;
                Ok(format!("extracted into {}", path.display()))
            }
            Some("github") => {
                let url = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: source github <url>"))?;
                let tag = source::github_latest(url)?;
                Ok(format!("latest upstream tag: {tag}"))
            }
            _ => Err(invalid("usage: source verify|download|extract|github")),
        }
    }

    fn command_diagnose(&mut self, tokens: &[String]) -> Result<String> {
        let record = match tokens.get(1).map(String::as_str) {
            Some("last") | None => self
                .builds
                .first()
                .cloned()
                .ok_or_else(|| invalid("no build history"))?,
            Some(id) => {
                let id: i64 = id
                    .parse()
                    .map_err(|_| invalid("build id must be numeric"))?;
                self.builds
                    .iter()
                    .find(|item| item.id == id)
                    .cloned()
                    .ok_or_else(|| invalid("build not found"))?
            }
        };
        let path = record
            .log_path
            .map(PathBuf::from)
            .ok_or_else(|| invalid("this build has no stored log"))?;
        self.findings = diagnostics::analyze(&path)?;
        self.diagnostic_index = 0;
        self.screen = Screen::Diagnostics;
        Ok(format!(
            "analyzed {} finding(s) from #{}",
            self.findings.len(),
            record.id
        ))
    }

    fn command_git(&mut self, tokens: &[String]) -> Result<String> {
        self.ensure_workspace_data();
        let ws = self.workspace_mut()?;
        match tokens.get(1).map(String::as_str) {
            Some("status") => {
                self.spawn_git_snapshot();
                self.screen = Screen::Git;
                Ok("git status loading in background...".into())
            }
            Some("diff") => {
                // The snapshot includes the working-tree diff. Loading it in
                // the background keeps huge repositories from freezing the UI.
                self.spawn_git_snapshot();
                self.screen = Screen::Git;
                Ok("git diff loading in background...".into())
            }
            Some("stage") => {
                let path = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: git stage <path>"))?;
                git::stage(&ws.path, path)?;
                self.spawn_git_snapshot();
                Ok(format!("staged {path}"))
            }
            Some("unstage") => {
                let path = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: git unstage <path>"))?;
                git::unstage(&ws.path, path)?;
                self.spawn_git_snapshot();
                Ok(format!("unstaged {path}"))
            }
            Some("commit") => {
                let message = tokens[2..].join(" ");
                let output = git::commit(&ws.path, &message)?;
                db::record_git(
                    self.database.conn(),
                    Some(ws.id),
                    "commit",
                    &message,
                    "success",
                )?;
                self.spawn_git_snapshot();
                Ok(output
                    .lines()
                    .next()
                    .unwrap_or("commit created")
                    .to_string())
            }
            Some("branch") => Ok(git::branches(&ws.path)?.join(" | ")),
            Some("checkout") => {
                let branch = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: git checkout <branch>"))?;
                git::checkout(&ws.path, branch)?;
                self.refresh_all();
                Ok(format!("switched to {branch}"))
            }
            Some("branch-new") => {
                let branch = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: git branch-new <name>"))?;
                git::create_branch(&ws.path, branch)?;
                if let Ok(updated) = workspace::refresh(self.database.conn(), &ws) {
                    if let Some(index) = self.workspaces.iter().position(|item| item.id == ws.id) {
                        self.workspaces[index] = updated;
                    }
                }
                self.spawn_git_snapshot();
                Ok(format!("created and switched to branch {branch}"))
            }
            Some("fetch") => {
                let remote = tokens.get(2).cloned().unwrap_or_else(|| {
                    default_fetch_remote(&ws, &self.git.branch)
                });
                let output = git::fetch(&ws.path, &remote)?;
                db::record_git(
                    self.database.conn(),
                    Some(ws.id),
                    "fetch",
                    &remote,
                    "success",
                )?;
                self.spawn_git_snapshot();
                Ok(format!(
                    "fetched {remote}: {}",
                    output.lines().next().unwrap_or("ok")
                ))
            }
            Some("pull") => {
                let branch = tokens
                    .get(3)
                    .cloned()
                    .unwrap_or_else(|| current_branch_or(&ws, &self.git.branch));
                if branch == "detached" || branch.is_empty() {
                    return Err(invalid("check out a branch before pulling"));
                }
                let remote = tokens
                    .get(2)
                    .cloned()
                    .unwrap_or_else(|| default_fetch_remote(&ws, &branch));
                self.confirm_or_apply(
                    "Pull from remote?",
                    format!("Fetch and merge {remote}/{branch} into the current branch."),
                    Action::GitPull { remote, branch },
                )
            }
            Some("push") => {
                let branch = tokens
                    .get(3)
                    .cloned()
                    .unwrap_or_else(|| current_branch_or(&ws, &self.git.branch));
                if branch == "detached" || branch.is_empty() {
                    return Err(invalid("check out a branch before pushing"));
                }
                let remote = tokens
                    .get(2)
                    .cloned()
                    .unwrap_or_else(|| default_push_remote(&ws, &branch));
                self.confirm_or_apply(
                    "Push to remote?",
                    format!("This will update {remote}/{branch} externally."),
                    Action::GitPush { remote, branch },
                )
            }
            Some("tag") => Ok(git::tags(&ws.path)?.join(" | ")),
            _ => Err(invalid(
                "usage: git status|diff|stage|unstage|commit|branch|checkout|branch-new|fetch|pull|push|tag",
            )),
        }
    }

    fn command_release(&mut self, tokens: &[String]) -> Result<String> {
        self.ensure_workspace_data();
        match tokens.get(1).map(String::as_str) {
            Some("list") => {
                self.screen = Screen::BuildCenter;
                Ok(format!(
                    "{} package(s) in hostdir/binpkgs",
                    self.outputs.len()
                ))
            }
            Some("index") => {
                let ws = self.workspace_mut()?;
                let output = release::index(&ws)?;
                Ok(format!("repository indexed: {output}"))
            }
            Some("info") => {
                let ws = self.workspace_mut()?;
                let name = tokens
                    .get(2)
                    .ok_or_else(|| invalid("usage: release info <name>"))?;
                let info = release::metadata(&ws, name)?;
                Ok(info)
            }
            _ => Err(invalid("usage: release list|index|info")),
        }
    }

    fn command_update(&mut self, tokens: &[String]) -> Result<String> {
        match tokens.get(1).map(String::as_str) {
            Some("check") | None => {
                let name = tokens.get(2).cloned();
                self.request_update_check(name.clone())?;
                self.screen = Screen::Packages;
                Ok(format!(
                    "checking upstream for {}...",
                    name.unwrap_or_else(|| "selected package".into())
                ))
            }
            Some("open") => {
                self.screen = Screen::Packages;
                self.open_github()
            }
            Some("wizard") => {
                let name = tokens.get(2).cloned();
                self.open_update_wizard(name)
            }
            Some(other) => Err(invalid(format!(
                "unknown update command: {other}; usage: update check [name]|open|wizard [pkg]"
            ))),
        }
    }

    fn command_lint(&mut self, tokens: &[String]) -> Result<String> {
        let mut staged = false;
        let mut package: Option<String> = None;
        for token in &tokens[1..] {
            if token == "staged" || token == "--staged" {
                staged = true;
            } else if token.starts_with('-') {
                return Err(invalid("usage: lint [staged] [package]"));
            } else if package.is_none() {
                package = Some(token.clone());
            } else {
                return Err(invalid("usage: lint [staged] [package]"));
            }
        }
        // `:lint staged <pkg>` uses the git-index version; `:lint <pkg>` checks
        // the working-tree template.
        if staged && package.is_none() {
            if let Some(pkg) = self.selected_package() {
                package = Some(pkg.name);
            }
        }
        self.lint_template(staged, package)
    }

    fn command_flags(&mut self, tokens: &[String]) -> Result<String> {
        if tokens.len() == 1 {
            let flags = &self.settings.build_flags;
            return Ok(format!(
                "flags: {} (check={}, force={}, debug={}, options={}, masterdir={}, cross={}, temp={}, repo={})",
                flags.describe(),
                flags.check.label(),
                flags.force,
                flags.debug_pkgs,
                if flags.options.is_empty() { "-" } else { &flags.options },
                if flags.masterdir.is_empty() { "-" } else { &flags.masterdir },
                if flags.cross.is_empty() { "-" } else { &flags.cross },
                flags.temp_masterdir,
                if flags.alt_repo.is_empty() { "-" } else { &flags.alt_repo },
            ));
        }
        let mut flags = self.settings.build_flags.clone();
        let mut index = 1;
        if tokens[index] == "clear" || tokens[index] == "reset" {
            flags.clear();
            index += 1;
        }
        while index < tokens.len() {
            let token = tokens[index].as_str();
            let value = |index: &mut usize, name: &str| -> Result<String> {
                *index += 1;
                tokens
                    .get(*index)
                    .cloned()
                    .ok_or_else(|| invalid(format!("{name} requires a value")))
            };
            match token {
                "-Q" => flags.check = CheckMode::Target,
                "-K" => flags.check = CheckMode::Full,
                "-f" => flags.force = true,
                "-g" => flags.debug_pkgs = true,
                "-t" => flags.temp_masterdir = true,
                "-o" | "--option" | "-m" | "--masterdir" | "-a" | "--arch" | "-r" | "--repo" => {
                    let label = token;
                    let val = value(&mut index, label)?;
                    match token {
                        "-o" | "--option" => flags.options = val,
                        "-m" | "--masterdir" => flags.masterdir = val,
                        "-a" | "--arch" => flags.cross = val,
                        _ => flags.alt_repo = val,
                    }
                }
                other => {
                    if let Some(rest) = other.strip_prefix("-o") {
                        flags.options = rest.to_string();
                    } else if let Some(rest) = other.strip_prefix("-m") {
                        flags.masterdir = rest.to_string();
                    } else if let Some(rest) = other.strip_prefix("-a") {
                        flags.cross = rest.to_string();
                    } else if let Some(rest) = other.strip_prefix("-r") {
                        flags.alt_repo = rest.to_string();
                    } else if let Some(mode) = other.strip_prefix("check=") {
                        flags.check = CheckMode::parse(mode)
                            .ok_or_else(|| invalid("check must be off, -Q or -K"))?;
                    } else {
                        return Err(invalid(format!(
                            "unknown flag `{other}`; usage: flags [clear|-Q|-K|-f|-g|-o ...|-m ...|-a ...|-t|-r ...]"
                        )));
                    }
                }
            }
            index += 1;
        }
        self.settings.build_flags = flags;
        self.settings.save(self.database.conn())?;
        Ok(format!(
            "build flags: {}",
            self.settings.build_flags.describe()
        ))
    }

    fn command_xbps(&mut self, tokens: &[String]) -> Result<String> {
        const TARGETS: &[&str] = &[
            "show",
            "show-files",
            "show-options",
            "show-makedepends",
            "show-shlib-provides",
            "show-shlib-requires",
            "show-deps",
            "show-avail",
            "consistency-check",
        ];
        match tokens.get(1).map(String::as_str) {
            Some("show") if tokens.get(2).map(String::as_str) == Some("files") => self
                .run_xbps_query("show-files", tokens.get(3).cloned()),
            Some("show") if tokens.get(2).map(String::as_str) == Some("options") => self
                .run_xbps_query("show-options", tokens.get(3).cloned()),
            Some("inspect") => self.inspect_built(tokens.get(2).cloned()),
            Some("install-test") | Some("test-install") => {
                self.test_local_install(tokens.get(2).cloned())
            }
            Some(target) if TARGETS.contains(&target) => {
                self.run_xbps_query(target, tokens.get(2).cloned())
            }
            None => {
                if let Some(output) = self.outputs.first().cloned() {
                    let ws = self
                        .active_workspace()
                        .cloned()
                        .ok_or_else(|| invalid("no active workspace"))?;
                    let report = inspect::xbps_report(&ws, &output);
                    self.inspect = Some(InspectView {
                        title: format!("{} — {}", output.name, output.version),
                        text: report,
                    });
                    return Ok(format!("inspected {}", output.path.display()));
                }
                Err(invalid(
                    "usage: xbps show|show-files|show-options|show-deps|show-shlib-provides|show-shlib-requires|consistency-check [pkg] | inspect [pkg|file.xbps] | install-test [pkg]",
                ))
            }
            Some(other) => Err(invalid(format!(
                "unknown xbps target `{other}`; usage: show|show-files|show-options|show-deps|show-shlib-provides|show-shlib-requires|consistency-check|inspect|install-test"
            ))),
        }
    }

    /// Test-only constructor backed by an in-memory database. It never touches
    /// the user's XDG data directory.
    #[cfg(test)]
    pub fn test_new() -> Self {
        Self::with_database(Db::open_in_memory().expect("in-memory database")).expect("test app")
    }

    #[cfg(test)]
    pub fn switch_screen_for_test(&mut self, screen: Screen) {
        self.screen = screen;
    }
}

fn screen_from_name(name: &str) -> Option<Screen> {
    match name.to_ascii_lowercase().as_str() {
        "dashboard" | "dash" => Some(Screen::Dashboard),
        "workspaces" | "workspace" => Some(Screen::Workspaces),
        "packages" | "pkgs" => Some(Screen::Packages),
        "template" => Some(Screen::Template),
        "dependencies" | "deps" => Some(Screen::Dependencies),
        "patches" | "patch" => Some(Screen::Patches),
        "build" | "build-center" => Some(Screen::BuildCenter),
        "diagnostics" | "diag" => Some(Screen::Diagnostics),
        "git" => Some(Screen::Git),
        "settings" => Some(Screen::Settings),
        _ => None,
    }
}

fn parse_switch(value: Option<&String>, current: bool) -> Result<bool> {
    match value.map(String::as_str) {
        None => Ok(!current),
        Some(raw)
            if raw.eq_ignore_ascii_case("on") || raw.eq_ignore_ascii_case("true") || raw == "1" =>
        {
            Ok(true)
        }
        Some(raw)
            if raw.eq_ignore_ascii_case("off")
                || raw.eq_ignore_ascii_case("false")
                || raw == "0" =>
        {
            Ok(false)
        }
        Some(_) => Err(invalid("expected on or off")),
    }
}

fn current_branch_or(workspace: &Workspace, fallback: &str) -> String {
    git::current_branch(&workspace.path).unwrap_or_else(|_| fallback.to_string())
}

fn default_fetch_remote(workspace: &Workspace, branch: &str) -> String {
    if let Some(remote) = git::branch_remote(&workspace.path, branch) {
        return remote;
    }
    for preferred in ["origin", "upstream", "fork"] {
        if workspace.remotes.iter().any(|remote| remote == preferred) {
            return preferred.to_string();
        }
    }
    workspace
        .remotes
        .first()
        .cloned()
        .unwrap_or_else(|| "origin".into())
}

fn default_push_remote(workspace: &Workspace, branch: &str) -> String {
    // Pushing to the official mirror is almost never what a packager wants;
    // prefer the user's fork when one exists.
    if workspace.remotes.iter().any(|remote| remote == "fork") {
        return "fork".into();
    }
    if let Some(remote) = git::branch_remote(&workspace.path, branch) {
        return remote;
    }
    for preferred in ["origin", "upstream"] {
        if workspace.remotes.iter().any(|remote| remote == preferred) {
            return preferred.to_string();
        }
    }
    workspace
        .remotes
        .first()
        .cloned()
        .unwrap_or_else(|| "origin".into())
}

fn parse_index(tokens: &[String], default: usize) -> Result<usize> {
    match tokens.get(2) {
        Some(value) => value
            .parse()
            .map_err(|_| invalid("index must be a non-negative number")),
        None => Ok(default),
    }
}

/// Auto-detect common template mistakes beyond `xlint` and static validation
/// (revision zero, missing or empty checksum, `nocheck`/`make_check=no`
/// without an explanation, distfiles not using `${version}`, short_desc
/// punctuation, missing `vlicense` for license-bearing packages, ...).
fn template_auto_findings(ws: &Workspace, package: &str) -> Vec<Finding> {
    let path = ws.path.join("srcpkgs").join(package).join("template");
    let Ok(text) = fs::read_to_string(&path) else {
        return Vec::new();
    };
    let info = package::parse_template_text(&path, &text).ok();
    let mut findings = Vec::new();
    let raw_lines: Vec<&str> = text.lines().collect();
    let line_of = |needle: &str| -> Option<usize> {
        raw_lines
            .iter()
            .position(|line| line.trim_start().starts_with(needle))
            .map(|index| index + 1)
    };
    let Some(info) = info else {
        findings.push(Finding::error(
            "template could not be parsed",
            "Check shell syntax and required assignments",
        ));
        return findings;
    };

    // revision
    let revision = info.get("revision").unwrap_or("").trim();
    if revision.is_empty() {
        findings.push(
            Finding::warning(
                "missing revision",
                "Set revision=1 (the official templates always declare a revision)",
            )
            .at_line(line_of("revision").unwrap_or(0)),
        );
    } else if revision == "0" {
        findings.push(
            Finding::warning(
                "revision is 0",
                "Revision numbers start at 1; only increment it for packaging-only changes",
            )
            .at_line(line_of("revision=").unwrap_or(0)),
        );
    }

    // checksum
    let distfiles = info.list("distfiles");
    let checksums = info.list("checksum");
    if !distfiles.is_empty() {
        if info.get("checksum").is_none() || checksums.is_empty() {
            findings.push(
                Finding::warning(
                    "missing checksum",
                    "Distfiles are declared but checksum= is empty; run the update wizard or xbps-src generate",
                )
                .at_line(line_of("checksum").unwrap_or(0)),
            );
        } else {
            if checksums.len() != distfiles.len() {
                findings.push(
                    Finding::warning(
                        "checksum count mismatch",
                        format!(
                            "{} distfile(s) but {} checksum(s)",
                            distfiles.len(),
                            checksums.len()
                        ),
                    )
                    .at_line(line_of("checksum").unwrap_or(0)),
                );
            }
            for (index, checksum) in checksums.iter().enumerate() {
                let hex = checksum.trim_start_matches('@');
                if hex.len() != 64 || !hex.chars().all(|ch| ch.is_ascii_hexdigit()) {
                    findings.push(
                        Finding::warning(
                            "malformed checksum",
                            format!(
                                "checksum {} is not a 64-character SHA-256 value: {checksum}",
                                index + 1
                            ),
                        )
                        .at_line(line_of("checksum").unwrap_or(0)),
                    );
                }
            }
        }
        // Distfiles that hard-code a version instead of using ${version}.
        let version = info.version().unwrap_or("");
        if !version.is_empty() {
            let hard_coded = distfiles
                .iter()
                .filter(|url| url.contains(version) && !url.contains("${version}"))
                .count();
            if hard_coded > 0 {
                findings.push(
                    Finding::warning(
                        "distfiles hard-code the version",
                        "Prefer ${version} in distfiles URLs so future updates only touch version=",
                    )
                    .at_line(line_of("distfiles").unwrap_or(0)),
                );
            }
        }
    }

    // nocheck / make_check=no without an explanatory comment
    for (index, line) in raw_lines.iter().enumerate() {
        let trimmed = line.trim();
        let disabled = trimmed == "nocheck=yes"
            || trimmed == "nocheck=1"
            || trimmed == "make_check=no"
            || trimmed == "make_check=extended";
        if !disabled {
            continue;
        }
        let has_comment = trimmed.contains('#')
            || index
                .checked_sub(1)
                .and_then(|prev| raw_lines.get(prev))
                .is_some_and(|prev| prev.trim_start().starts_with('#'));
        if !has_comment {
            findings.push(
                Finding::warning(
                    "tests disabled without a reason",
                    "Add a comment explaining why nocheck/make_check=no is needed",
                )
                .at_line(index + 1),
            );
        }
    }

    // short_desc
    if let Some(desc) = info.get("short_desc") {
        let trimmed = desc.trim();
        if trimmed.len() > 72 {
            findings.push(
                Finding::warning(
                    "short_desc is too long",
                    format!(
                        "short_desc is {} characters; keep it under 72",
                        trimmed.len()
                    ),
                )
                .at_line(line_of("short_desc").unwrap_or(0)),
            );
        }
        if trimmed.ends_with('.') {
            findings.push(
                Finding::warning(
                    "short_desc ends with a period",
                    "Void's short_desc convention has no trailing period",
                )
                .at_line(line_of("short_desc").unwrap_or(0)),
            );
        }
        if trimmed
            .chars()
            .next()
            .is_some_and(|ch| ch.is_ascii_lowercase())
        {
            findings.push(
                Finding::warning(
                    "short_desc starts lowercase",
                    "Start short_desc with a capital letter",
                )
                .at_line(line_of("short_desc").unwrap_or(0)),
            );
        }
    }

    // license without vlicense in post_install (only informational when a
    // LICENSE/COPYING file exists in the patched source).
    if info
        .get("license")
        .is_some_and(|value| !value.trim().is_empty())
        && !text.contains("vlicense")
    {
        let has_license_file = fs::read_dir(ws.path.join("builddir").join(package))
            .ok()
            .map(|entries| {
                entries.filter_map(|entry| entry.ok()).any(|entry| {
                    let name = entry.file_name().to_string_lossy().to_uppercase();
                    name.starts_with("LICENSE") || name.starts_with("COPYING")
                })
            })
            .unwrap_or(false);
        if has_license_file {
            findings.push(
                Finding::warning(
                    "license file not installed",
                    "The build directory contains a LICENSE/COPYING file but the template has no vlicense call",
                )
                .at_line(line_of("license=").unwrap_or(0)),
            );
        }
    }

    // subpackages must define a matching short_desc.
    for line in &raw_lines {
        let trimmed = line.trim();
        let Some(name) = trimmed.strip_suffix("_package() {") else {
            continue;
        };
        let name = name.trim();
        let marker = "pkgdesc=";
        let block_start = raw_lines
            .iter()
            .position(|candidate| candidate.trim() == trimmed)
            .unwrap_or(0);
        let block_end = raw_lines[block_start..]
            .iter()
            .position(|candidate| candidate.trim() == "}")
            .map(|offset| block_start + offset)
            .unwrap_or(raw_lines.len());
        let has_desc = raw_lines[block_start..block_end]
            .iter()
            .any(|candidate| candidate.trim_start().starts_with(marker));
        if !has_desc {
            findings.push(
                Finding::warning(
                    "subpackage has no pkgdesc",
                    format!("{name} subpackage function does not set pkgdesc="),
                )
                .at_line(block_start + 1),
            );
        }
    }

    findings
}

fn tokenize(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for ch in input.chars() {
        match quote {
            Some(expected) => {
                if ch == expected {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None if ch == '\'' || ch == '"' => quote = Some(ch),
            None if ch.is_whitespace() => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            None => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

pub fn open_editor(editor: &str, path: &PathBuf) -> Result<()> {
    let tokens = tokenize(editor);
    let program = tokens
        .first()
        .ok_or_else(|| invalid("empty editor command"))?;
    let status = Command::new(program)
        .args(&tokens[1..])
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(invalid("editor exited with an error"));
    }
    Ok(())
}

/// Open a URL with the desktop's default handler. `spawn` is used so a slow
/// browser never blocks the TUI; a missing handler is reported to the caller.
fn open_url(url: &str) -> Result<()> {
    if url.is_empty() || url.contains(char::is_whitespace) {
        return Err(invalid("refusing to open an unsafe URL"));
    }
    Command::new("xdg-open")
        .arg(url)
        .spawn()
        .map_err(|error| invalid(format!("could not open a browser: {error}")))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Error;

    #[test]
    fn tokenizes_quoted_commands() {
        let tokens = tokenize("git commit \"fix broken build\"");
        assert_eq!(tokens, vec!["git", "commit", "fix broken build"]);
    }

    #[test]
    fn screens_have_labels() {
        assert_eq!(Screen::BuildCenter.label(), "Build Center");
        assert_eq!(Screen::ALL.len(), 10);
    }

    #[test]
    fn error_type_formats() {
        let error = Error::Invalid("bad".into());
        assert!(error.to_string().contains("bad"));
    }

    #[test]
    fn version_two_settings_commands_work() {
        let mut app = App::test_new();
        app.execute_command("theme dark").unwrap();
        assert_eq!(app.settings.theme, ThemeName::Dark);
        app.execute_command("theme").unwrap();
        assert_eq!(app.settings.theme, ThemeName::Light);
        app.execute_command("theme toggle").unwrap();
        assert_eq!(app.settings.theme, ThemeName::Dark);
        assert!(app.execute_command("theme blue").is_err());

        let before = app.settings.confirm_dangerous;
        app.execute_command("confirm").unwrap();
        assert_eq!(app.settings.confirm_dangerous, !before);
        app.execute_command("confirm off").unwrap();
        assert!(!app.settings.confirm_dangerous);
        app.execute_command("confirm on").unwrap();
        assert!(app.settings.confirm_dangerous);
        assert!(app.execute_command("confirm maybe").is_err());

        app.execute_command("check-installed on").unwrap();
        assert!(app.settings.check_installed);
        app.execute_command("check-installed").unwrap();
        assert!(!app.settings.check_installed);

        assert_eq!(
            crate::db::get_setting(app.database.conn(), "theme")
                .unwrap()
                .as_deref(),
            Some("dark")
        );
        assert_eq!(
            crate::db::get_setting(app.database.conn(), "confirm_dangerous")
                .unwrap()
                .as_deref(),
            Some("true")
        );
    }

    #[test]
    fn workspace_add_scans_packages_and_removal_honours_confirmations() {
        let mut app = App::test_new();
        let root = std::env::temp_dir().join(format!("vf-app-ws-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("srcpkgs/hello")).unwrap();
        fs::write(
            root.join("srcpkgs/hello/template"),
            "pkgname=hello\nversion=1.0\nrevision=1\nshort_desc=Hi\nmaintainer=A <a@b.co>\nlicense=MIT\nhomepage=https://example.com\nbuild_style=configure\ndistfiles=\nchecksum=\n",
        )
        .unwrap();

        app.execute_command(&format!("workspace add {}", root.display()))
            .unwrap();
        assert_eq!(app.active_ws, Some(0));
        assert_eq!(app.packages.len(), 1);
        assert_eq!(app.build_op_index, BuildOp::default_index());
        assert_eq!(app.selected_op(), BuildOp::Package);

        app.execute_command("pkg open hello").unwrap();
        assert_eq!(app.screen, Screen::Template);
        assert_eq!(
            app.template.as_ref().map(|info| info.name()),
            Some("hello".into())
        );

        let name = root.file_name().unwrap().to_string_lossy().into_owned();
        let remove = format!("workspace remove {name}");
        assert_eq!(
            app.execute_command(&remove).unwrap(),
            "confirmation required"
        );
        assert!(app.confirm.is_some());
        app.confirm = None;

        app.execute_command("confirm off").unwrap();
        let output = app.execute_command(&remove).unwrap();
        assert!(output.contains("removed"), "{output}");
        assert!(app.confirm.is_none());
        assert!(app.workspaces.is_empty());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn build_logs_command_loads_full_tail_and_bumps_epoch() {
        let mut app = App::test_new();
        let dir = std::env::temp_dir().join(format!("vf-app-logs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let log_path = dir.join("build.log");
        let content: String = (0..5100).map(|i| format!("line {i}\n")).collect();
        fs::write(&log_path, content).unwrap();
        app.builds = vec![BuildRecord {
            id: 1,
            workspace: "w".into(),
            package: "hello".into(),
            operation: "build".into(),
            status: "success".into(),
            started_at: "now".into(),
            finished_at: None,
            duration_seconds: Some(1),
            log_path: Some(log_path.to_string_lossy().into_owned()),
        }];
        let epoch = app.build_log_epoch;
        let output = app.execute_command("build logs 0").unwrap();
        assert!(output.contains("5000"), "{output}");
        assert_eq!(app.build_logs.len(), 5000);
        assert_eq!(app.build_logs.first().map(String::as_str), Some("line 100"));
        assert_eq!(app.build_logs.last().map(String::as_str), Some("line 5099"));
        assert_eq!(app.screen, Screen::BuildCenter);
        assert_eq!(app.build_log_epoch, epoch + 1);
        let _ = fs::remove_dir_all(&dir);
    }

    const GOOD_TEMPLATE: &str = "# Template file for 'foo'
pkgname=foo
version=1.0
revision=1
build_style=gnu-configure
short_desc=\"Foo test package\"
maintainer=\"Test <test@example.com>\"
license=\"MIT\"
homepage=\"https://example.com\"
distfiles=\"https://example.com/foo-${version}.tar.gz\"
checksum=\"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\"
";

    fn test_workspace(tag: &str, template: &str) -> PathBuf {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!("vf-app-{tag}-{}-{id}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("srcpkgs/foo")).unwrap();
        fs::write(root.join("srcpkgs/foo/template"), template).unwrap();
        root
    }

    #[test]
    fn flags_command_persists_values_and_validates() {
        let mut app = App::test_new();
        assert!(app
            .execute_command("flags")
            .unwrap()
            .starts_with("flags: none"));
        let output = app
            .execute_command("flags -K -f -g -t -o var=1 -m glibc -a x86_64 -r ./repo")
            .unwrap();
        assert_eq!(
            output,
            "build flags: -K -f -g -o var=1 -m glibc -a x86_64 -t -r ./repo"
        );
        assert_eq!(
            app.settings.build_flags.args(),
            vec![
                "-K", "-f", "-g", "-o", "var=1", "-m", "glibc", "-a", "x86_64", "-t", "-r",
                "./repo",
            ]
        );
        assert_eq!(app.settings.build_flags.check, CheckMode::Full);
        assert!(app.settings.build_flags.force);
        assert!(app.settings.build_flags.debug_pkgs);
        assert!(app.settings.build_flags.temp_masterdir);
        let reloaded = Settings::load(app.database.conn()).unwrap();
        assert_eq!(reloaded.build_flags, app.settings.build_flags);

        app.execute_command("flags -Q -ovar=2 -mglibc -ax86_64 -r/repo")
            .unwrap();
        assert_eq!(app.settings.build_flags.check, CheckMode::Target);
        assert_eq!(app.settings.build_flags.options, "var=2");
        assert_eq!(app.settings.build_flags.masterdir, "glibc");
        assert_eq!(app.settings.build_flags.cross, "x86_64");
        assert_eq!(app.settings.build_flags.alt_repo, "/repo");

        assert!(app.execute_command("flags -Z").is_err());
        assert!(app.execute_command("flags -o").is_err());
        assert!(app.execute_command("flags check=weird").is_err());

        app.execute_command("flags clear").unwrap();
        assert_eq!(app.settings.build_flags.describe(), "none");
        let reloaded = Settings::load(app.database.conn()).unwrap();
        assert_eq!(reloaded.build_flags.describe(), "none");
    }

    #[test]
    fn lint_command_reports_line_numbered_xlint_and_auto_findings() {
        if Command::new("sh")
            .args(["-c", "command -v xlint"])
            .output()
            .map(|output| !output.status.success())
            .unwrap_or(true)
        {
            return;
        }
        let bad = "pkgname=foo\nversion=1.0\nrevision=1\nshort_desc=\"Foo package\"\nmaintainer=\"Test <test@example.com>\"\nlicense=\"MIT\"\nhomepage=\"https://example.com\"\ndistfiles=foo-1.0.tar.gz\nchecksum=not-a-valid-checksum\nbuild_style=configure\ndepends=\"\"\n";
        let root = test_workspace("lint", bad);
        let mut app = App::test_new();
        app.execute_command(&format!("workspace add {}", root.display()))
            .unwrap();
        app.execute_command("pkg open foo").unwrap();
        let output = app.execute_command("lint").unwrap();
        assert!(
            output.starts_with("xlint srcpkgs/foo/template:"),
            "{output}"
        );
        assert!(output.contains("finding(s)"), "{output}");
        assert_eq!(app.screen, Screen::Diagnostics);
        let findings = &app.findings;
        assert!(!findings.is_empty());
        assert!(findings.iter().any(|item| item.line == Some(1)));
        assert!(findings
            .iter()
            .any(|item| item.title.to_ascii_lowercase().contains("header")));
        assert!(findings
            .iter()
            .any(|item| item.title.to_ascii_lowercase().contains("vlicense")));
        assert!(findings
            .iter()
            .any(|item| { item.title == "malformed checksum" && item.line == Some(9) }));
        assert!(findings.iter().any(|item| {
            item.title == "distfiles hard-code the version" && item.line == Some(8)
        }));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn template_studio_edits_form_saves_with_backup_and_guards_unsaved_close() {
        let root = test_workspace("studio", GOOD_TEMPLATE);
        let mut app = App::test_new();
        app.execute_command(&format!("workspace add {}", root.display()))
            .unwrap();
        app.execute_command("pkg open foo").unwrap();
        app.execute_command("template studio").unwrap();
        assert_eq!(app.screen, Screen::Template);
        let ws = app.active_workspace().cloned();

        let session = app.editor.as_mut().unwrap();
        assert_eq!(session.kind, editor::EditorKind::Template);
        assert!(!session.fields.is_empty());
        let version_index = session
            .fields
            .iter()
            .position(|field| field.key == "version")
            .unwrap();
        session.field_index = version_index;
        session.set_field_value("2.0", ws.as_ref());
        assert!(session.dirty);
        assert!(session.buffer.text().contains("version=2.0"));
        let on_disk = fs::read_to_string(root.join("srcpkgs/foo/template")).unwrap();
        assert!(on_disk.contains("version=1.0"));
        assert_eq!(
            session
                .validation
                .iter()
                .filter(|f| f.severity == Severity::Error)
                .count(),
            0
        );

        let message = app.editor_save().unwrap();
        assert!(message.contains("backup"), "{message}");
        let saved = fs::read_to_string(root.join("srcpkgs/foo/template")).unwrap();
        assert!(saved.contains("version=2.0"));
        assert!(saved.contains("# Template file for 'foo'"));
        assert!(!saved.contains("post_install"));
        let backups = fs::read_dir(root.join("hostdir/voidforge/backups"))
            .unwrap()
            .count();
        assert_eq!(backups, 1);
        assert_eq!(
            app.template.as_ref().and_then(|info| info.version()),
            Some("2.0")
        );
        assert!(!app.editor.as_ref().unwrap().dirty);

        let ws = app.active_workspace().cloned();
        app.editor.as_mut().unwrap().insert_char('x', ws.as_ref());
        let first = app.close_editor(false).unwrap();
        assert!(first.contains("unsaved"), "{first}");
        assert!(app.editor.is_some());
        let second = app.close_editor(false).unwrap();
        assert_eq!(second, "editor closed");
        assert!(app.editor.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn patch_studio_opens_edits_saves_and_revalidates() {
        let root = test_workspace("patch-studio", GOOD_TEMPLATE);
        let patches_dir = root.join("srcpkgs/foo/patches");
        fs::create_dir_all(&patches_dir).unwrap();
        let patch_path = patches_dir.join("fix.patch");
        fs::write(
            &patch_path,
            "--- a/foo\n+++ b/foo\n@@ -1 +1 @@\n-old\n+new\n",
        )
        .unwrap();
        let mut app = App::test_new();
        app.execute_command(&format!("workspace add {}", root.display()))
            .unwrap();
        app.execute_command("pkg open foo").unwrap();
        let output = app.execute_command("patch studio fix.patch").unwrap();
        assert!(output.contains("editing"), "{output}");
        {
            let session = app.editor.as_ref().unwrap();
            assert_eq!(session.kind, editor::EditorKind::Patch);
            assert!(session.validation.is_empty());
            assert!(!session.snippets().is_empty());
        }
        let ws = app.active_workspace().cloned();
        let session = app.editor.as_mut().unwrap();
        session.insert_pasted("# fix note\n", ws.as_ref());
        app.editor_save().unwrap();
        let saved = fs::read_to_string(&patch_path).unwrap();
        assert!(saved.starts_with("# fix note\n--- a/foo"), "{saved}");
        assert!(app.editor.as_ref().unwrap().validation.is_empty());
        app.close_editor(true).unwrap();
        app.execute_command("patch studio").unwrap();
        assert!(app.editor.as_ref().unwrap().path.ends_with("fix.patch"));
        app.close_editor(true).unwrap();
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_and_inspect_overlays_handle_keys() {
        use crate::tui::input::handle_key;
        use crate::tui::state::UiState;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let mut app = App::test_new();
        app.wizard
            .reset("foo", PathBuf::from("/tmp/foo/template"), "1.0", "2");
        app.wizard.candidates = vec![
            wizard::VersionCandidate {
                version: "1.1".into(),
                source: wizard::VersionSource::XbpsSrc,
                detail: Some("update-check".into()),
            },
            wizard::VersionCandidate {
                version: "1.2".into(),
                source: wizard::VersionSource::GitHub,
                detail: None,
            },
        ];
        let mut ui = UiState::new(Screen::Packages);
        for _ in 0..3 {
            let _ = handle_key(&mut app, &mut ui, key(KeyCode::Backspace));
        }
        assert_eq!(app.wizard.version_input, "");
        for ch in "2.0".chars() {
            let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char(ch)));
        }
        assert_eq!(app.wizard.version_input, "2.0");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Home));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Right));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('x')));
        assert_eq!(app.wizard.version_input, "2x.0");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Backspace));
        assert_eq!(app.wizard.version_input, "2.0");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::End));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('1')));
        assert_eq!(app.wizard.version_input, "2.01");

        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Tab));
        assert_eq!(app.wizard.focus, WizardFocus::Candidates);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Down));
        assert_eq!(app.wizard.selected_candidate, 1);
        assert_eq!(app.wizard.version_input, "1.2");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Down));
        assert_eq!(app.wizard.selected_candidate, 0);
        assert_eq!(app.wizard.version_input, "1.1");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Up));
        assert_eq!(app.wizard.selected_candidate, 1);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Tab));
        assert_eq!(app.wizard.focus, WizardFocus::Preview);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Tab));
        assert_eq!(app.wizard.focus, WizardFocus::Version);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Esc));
        assert!(!app.wizard.open);

        app.inspect = Some(InspectView {
            title: "xbps-src show foo".into(),
            text: "line\n".repeat(100),
        });
        ui.inspect.viewport = 10;
        ui.inspect.total = 100;
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Down));
        assert_eq!(ui.inspect.offset, 1);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::PageDown));
        assert_eq!(ui.inspect.offset, 11);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::End));
        assert_eq!(ui.inspect.offset, 90);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Home));
        assert_eq!(ui.inspect.offset, 0);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Esc));
        assert!(app.inspect.is_none());
    }

    #[test]
    fn editor_overlay_keys_edit_undo_redo_insert_snippets_save_and_discard() {
        use crate::tui::input::handle_key;
        use crate::tui::state::UiState;
        use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

        let key = |code| KeyEvent::new(code, KeyModifiers::NONE);
        let ctrl = |ch| KeyEvent::new(KeyCode::Char(ch), KeyModifiers::CONTROL);
        let root = test_workspace("editor-keys", GOOD_TEMPLATE);
        let mut app = App::test_new();
        app.execute_command(&format!("workspace add {}", root.display()))
            .unwrap();
        app.execute_command("pkg open foo").unwrap();
        let mut ui = UiState::new(Screen::Template);

        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('E')));
        assert!(app.editor.is_some());
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('#')));
        {
            let session = app.editor.as_ref().unwrap();
            assert!(session.dirty);
            assert!(session.buffer.lines[0].starts_with('#'));
        }
        let _ = handle_key(&mut app, &mut ui, ctrl('z'));
        {
            let session = app.editor.as_ref().unwrap();
            assert!(!session.dirty);
            assert_eq!(session.buffer.lines[0], "# Template file for 'foo'");
        }
        let _ = handle_key(&mut app, &mut ui, ctrl('y'));
        assert!(app.editor.as_ref().unwrap().dirty);
        let _ = handle_key(&mut app, &mut ui, ctrl('z'));
        assert!(!app.editor.as_ref().unwrap().dirty);

        let _ = handle_key(&mut app, &mut ui, key(KeyCode::F(2)));
        assert_eq!(app.editor.as_ref().unwrap().mode, editor::EditorMode::Form);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Down));
        let session = app.editor.as_ref().unwrap();
        assert_eq!(session.fields[session.field_index].key, "version");
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('9')));
        assert!(app
            .editor
            .as_ref()
            .unwrap()
            .buffer
            .text()
            .contains("version=1.09"));

        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Esc));
        assert_eq!(app.editor.as_ref().unwrap().mode, editor::EditorMode::Raw);
        for _ in 0..30 {
            let _ = handle_key(&mut app, &mut ui, key(KeyCode::Down));
        }
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::End));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Enter));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::F(2)));
        assert_eq!(app.editor.as_ref().unwrap().mode, editor::EditorMode::Form);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::F(2)));
        assert_eq!(
            app.editor.as_ref().unwrap().mode,
            editor::EditorMode::Snippets
        );
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Enter));
        {
            let session = app.editor.as_ref().unwrap();
            assert_eq!(session.mode, editor::EditorMode::Raw);
            assert!(session.buffer.text().contains("foo-tools_package()"));
            assert!(session.dirty);
        }

        let _ = handle_key(&mut app, &mut ui, ctrl('s'));
        assert!(!app.editor.as_ref().unwrap().dirty);
        let saved = fs::read_to_string(root.join("srcpkgs/foo/template")).unwrap();
        assert!(saved.contains("version=1.09"));
        assert!(saved.contains("foo-tools_package()"));
        assert!(saved.contains("# Template file for 'foo'"));

        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Char('x')));
        assert!(app.editor.as_ref().unwrap().dirty);
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Esc));
        assert!(app.editor.is_some());
        assert!(app
            .editor
            .as_ref()
            .unwrap()
            .message
            .as_deref()
            .unwrap_or("")
            .contains("unsaved"));
        let _ = handle_key(&mut app, &mut ui, key(KeyCode::Esc));
        assert!(app.editor.is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn xbps_query_passes_flags_and_shows_output_in_overlay() {
        use std::os::unix::fs::PermissionsExt;

        let root = test_workspace("query", GOOD_TEMPLATE);
        let script = root.join("xbps-src");
        fs::write(
            &script,
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > xbps-args.txt\nprintf 'stub query output for %s\\n' \"$*\"\n",
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let mut app = App::test_new();
        app.execute_command(&format!("workspace add {}", root.display()))
            .unwrap();
        app.execute_command("flags -f -o var=1").unwrap();

        let output = app.execute_command("xbps show foo").unwrap();
        assert_eq!(output, "xbps-src show foo");
        let view = app.inspect.as_ref().expect("inspect overlay");
        assert_eq!(view.title, "xbps-src show foo");
        assert!(view.text.contains("stub query output for"), "{}", view.text);
        assert!(
            view.text.contains("$ xbps-src -f -o var=1 show foo"),
            "{}",
            view.text
        );
        let args = fs::read_to_string(root.join("xbps-args.txt")).unwrap();
        assert_eq!(args, "-j\n1\n-f\n-o\nvar=1\nshow\nfoo\n");

        app.execute_command("xbps show files foo").unwrap();
        assert_eq!(
            app.inspect.as_ref().unwrap().title,
            "xbps-src show-files foo"
        );
        let args = fs::read_to_string(root.join("xbps-args.txt")).unwrap();
        assert!(args.ends_with("-f\n-o\nvar=1\nshow-files\nfoo\n"), "{args}");

        app.execute_command("xbps consistency-check foo").unwrap();
        assert_eq!(
            app.inspect.as_ref().unwrap().title,
            "xbps-src consistency-check foo"
        );
        assert!(app.execute_command("xbps bogus foo").is_err());
        assert!(app.execute_command("xbps inspect foo").is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn wizard_stage_failure_opens_diagnostics_with_stage_findings() {
        let mut app = App::test_new();
        app.wizard.open = true;
        app.wizard.package = "foo".into();
        app.wizard.stage_id = 1;
        app.wizard.staging = true;
        let log =
            std::env::temp_dir().join(format!("vf-app-wizard-fail-{}.log", std::process::id()));
        let _ = fs::remove_file(&log);
        app.handle_event(UiEvent::WizardStages {
            request: 1,
            package: "foo".into(),
            version: "2.0".into(),
            log_path: log.clone(),
            outcome: wizard::StageOutcome {
                ok: false,
                failed_stage: Some("validate".into()),
                detail: "invalid checksum".into(),
                findings: vec![Finding::error("invalid checksum", "not a SHA-256").at_line(9)],
            },
        });
        assert_eq!(app.screen, Screen::Diagnostics);
        assert!(!app.wizard.open);
        assert!(!app.wizard.staging);
        assert!(app
            .findings
            .iter()
            .any(|item| item.title == "invalid checksum" && item.line == Some(9)));
        assert_eq!(
            app.findings
                .iter()
                .filter(|item| item.severity == Severity::Error)
                .count(),
            1
        );
        assert!(app
            .wizard
            .error
            .as_deref()
            .unwrap_or("")
            .contains("validate failed"));
        let _ = fs::remove_file(&log);
    }
}
