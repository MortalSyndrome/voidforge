//! Reusable user-interface state.
//!
//! This module deliberately contains no terminal I/O. It owns the small,
//! testable pieces that make a Ratatui application feel coherent:
//!
//! * [`FocusState`] – which panel inside a screen currently owns the keyboard.
//! * [`ScrollState`] – a persistent, wrapping-aware text viewport.
//! * [`ListSlot`] – a `ListState` plus the viewport height needed for paging.
//! * [`BuildLogState`] – an append-only, incrementally wrapped build log with
//!   follow-tail semantics.
//! * [`MouseState`] – the hit regions produced by the last rendered frame.
//! * [`PaletteState`] – the command palette overlay.
//!
//! Keeping this state out of [`crate::app::App`] means rendering and input can
//! be tested without a database, a terminal or a real `void-packages` tree.

use ratatui::layout::Rect;
use ratatui::widgets::ListState;

use crate::app::Screen;

impl Screen {
    /// Ordered panels inside this screen, excluding the shared sidebar.
    pub fn panels(self) -> &'static [PanelId] {
        match self {
            Screen::Dashboard => &[
                PanelId::DashboardHost,
                PanelId::DashboardMetrics,
                PanelId::DashboardTools,
                PanelId::DashboardActivity,
            ],
            Screen::Workspaces => &[PanelId::WorkspaceList, PanelId::WorkspaceDetail],
            Screen::Packages => &[PanelId::PackageList, PanelId::PackageDetail],
            Screen::Template => &[
                PanelId::TemplateVars,
                PanelId::TemplateRaw,
                PanelId::TemplateValidation,
            ],
            Screen::Dependencies => &[PanelId::DependencyList],
            Screen::Patches => &[PanelId::PatchList, PanelId::PatchPreview],
            Screen::BuildCenter => &[
                PanelId::BuildPhases,
                PanelId::BuildLog,
                PanelId::BuildHistory,
                PanelId::BuildOutputs,
            ],
            Screen::Diagnostics => &[PanelId::DiagnosticList, PanelId::DiagnosticDetail],
            Screen::Git => &[PanelId::GitChanges, PanelId::GitSummary, PanelId::GitDiff],
            Screen::Settings => &[PanelId::Settings],
        }
    }
}

/// Every focusable region in the interface. A screen owns an ordered subset;
/// the sidebar is shared by all screens.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PanelId {
    Sidebar,
    DashboardHost,
    DashboardMetrics,
    DashboardTools,
    DashboardActivity,
    WorkspaceList,
    WorkspaceDetail,
    PackageList,
    PackageDetail,
    TemplateVars,
    TemplateRaw,
    TemplateValidation,
    DependencyList,
    PatchList,
    PatchPreview,
    BuildPhases,
    BuildLog,
    BuildHistory,
    BuildOutputs,
    DiagnosticList,
    DiagnosticDetail,
    GitChanges,
    GitSummary,
    GitDiff,
    Settings,
    Help,
    Confirm,
    Palette,
    Inspect,
}

impl PanelId {
    pub fn label(self) -> &'static str {
        match self {
            PanelId::Sidebar => "Screens",
            PanelId::DashboardHost => "Host",
            PanelId::DashboardMetrics => "Resources",
            PanelId::DashboardTools => "Toolchain",
            PanelId::DashboardActivity => "Activity",
            PanelId::WorkspaceList => "Workspaces",
            PanelId::WorkspaceDetail => "Details",
            PanelId::PackageList => "Packages",
            PanelId::PackageDetail => "Package",
            PanelId::TemplateVars => "Variables",
            PanelId::TemplateRaw => "Template",
            PanelId::TemplateValidation => "Validation",
            PanelId::DependencyList => "Dependencies",
            PanelId::PatchList => "Patches",
            PanelId::PatchPreview => "Preview",
            PanelId::BuildPhases => "Phases",
            PanelId::BuildLog => "Log",
            PanelId::BuildHistory => "History",
            PanelId::BuildOutputs => "Outputs",
            PanelId::DiagnosticList => "Diagnostics",
            PanelId::DiagnosticDetail => "Finding",
            PanelId::GitChanges => "Changes",
            PanelId::GitSummary => "Repository",
            PanelId::GitDiff => "Diff",
            PanelId::Settings => "Settings",
            PanelId::Help => "Help",
            PanelId::Confirm => "Confirm",
            PanelId::Palette => "Palette",
            PanelId::Inspect => "Output",
        }
    }

    pub fn is_text(self) -> bool {
        matches!(
            self,
            PanelId::WorkspaceDetail
                | PanelId::PackageDetail
                | PanelId::TemplateRaw
                | PanelId::TemplateValidation
                | PanelId::PatchPreview
                | PanelId::DiagnosticDetail
                | PanelId::GitSummary
                | PanelId::GitDiff
                | PanelId::Settings
                | PanelId::Help
                | PanelId::BuildLog
                | PanelId::Inspect
        )
    }
}

/// Actions that can be triggered by a mouse click on a button.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ButtonId {
    Build,
    CancelBuild,
    Refresh,
    ClearLog,
    EditTemplate,
    ValidateTemplate,
    ApplyPatch,
    RevertPatch,
    GitStatus,
    GitDiff,
    StageSelected,
    ToggleTheme,
    CheckUpdates,
    OpenGithub,
}

/// A screen's focus ring. `Sidebar` is always first so the mouse and keyboard
/// agree on what "next panel" means.
#[derive(Clone, Debug)]
pub struct FocusState {
    order: Vec<PanelId>,
    index: usize,
}

impl FocusState {
    pub fn new(screen: Screen) -> Self {
        let mut order = vec![PanelId::Sidebar];
        order.extend_from_slice(screen.panels());
        let index = if order.len() > 1 { 1 } else { 0 };
        Self { order, index }
    }

    pub fn focused(&self) -> PanelId {
        self.order
            .get(self.index)
            .copied()
            .unwrap_or(PanelId::Sidebar)
    }

    pub fn is_focused(&self, id: PanelId) -> bool {
        self.focused() == id
    }

    pub fn focus(&mut self, id: PanelId) {
        if let Some(index) = self.order.iter().position(|item| *item == id) {
            self.index = index;
        }
    }

    pub fn next(&mut self, delta: isize) {
        if self.order.is_empty() {
            return;
        }
        let len = self.order.len() as isize;
        let next = (self.index as isize + delta).rem_euclid(len);
        self.index = next as usize;
    }

    pub fn first_content(&mut self) {
        self.index = if self.order.len() > 1 { 1 } else { 0 };
    }
}

impl Default for FocusState {
    fn default() -> Self {
        Self::new(Screen::Dashboard)
    }
}

/// A persistent text viewport. Offsets are measured in *rendered rows*, not
/// logical lines, so wrapped content scrolls exactly as it is drawn.
#[derive(Default)]
pub struct ScrollState {
    pub offset: usize,
    pub viewport: usize,
    /// Number of wrapped rows in the current text, updated by the renderer so
    /// keyboard scrolling can clamp against the real viewport.
    pub total: usize,
    cache: Option<WrapCache>,
}

struct WrapCache {
    source: String,
    width: usize,
    rows: Vec<String>,
}

impl ScrollState {
    /// Populate the cache when the text or width actually changed. Comparing
    /// the source (rather than its address) matters because panel text is
    /// rebuilt every frame and allocators routinely reuse the same address.
    fn cache_rows(&mut self, text: &str, width: usize) {
        let needs_rewrap = match &self.cache {
            Some(cache) => cache.width != width || cache.source != text,
            None => true,
        };
        if needs_rewrap {
            let rows = wrap_text(text, width);
            self.total = rows.len();
            self.cache = Some(WrapCache {
                source: text.to_string(),
                width,
                rows,
            });
        }
    }

    /// Return the wrapped rows for `text`, reusing the previous result when the
    /// text and width are unchanged. This keeps per-frame work proportional to
    /// the amount of *new* content rather than the whole panel.
    pub fn rows<'a>(&'a mut self, text: &str, width: usize) -> &'a [String] {
        self.cache_rows(text, width);
        &self.cache.as_ref().expect("cache just populated").rows
    }

    pub fn clamp(&mut self, len: usize) {
        let viewport = self.viewport.max(1);
        let max = len.saturating_sub(viewport);
        if self.offset > max {
            self.offset = max;
        }
    }

    pub fn scroll(&mut self, delta: isize) {
        let max = self.total.saturating_sub(self.viewport.max(1)) as isize;
        let next = (self.offset as isize + delta).clamp(0, max);
        self.offset = next as usize;
    }

    pub fn scroll_to(&mut self, offset: usize, len: usize) {
        self.offset = offset;
        self.clamp(len);
    }

    pub fn page(&mut self, delta: isize, len: usize) {
        let step = self.viewport.max(1) as isize;
        self.scroll(delta.saturating_mul(step));
        self.clamp(len);
    }

    pub fn home(&mut self) {
        self.offset = 0;
    }

    pub fn end(&mut self, len: usize) {
        self.offset = len.saturating_sub(self.viewport.max(1));
    }

    pub fn max_offset(&self, len: usize) -> usize {
        len.saturating_sub(self.viewport.max(1))
    }

    /// Return the first visible row index and a copy of the visible rows.
    /// Copying only the viewport (not the whole panel) keeps the borrow checker
    /// happy and avoids per-frame allocation of the full wrapped text.
    pub fn visible(&mut self, text: &str, width: usize) -> (usize, Vec<String>) {
        self.cache_rows(text, width);
        let rows = &self.cache.as_ref().expect("cache just populated").rows;
        let total = rows.len();
        let max = total.saturating_sub(self.viewport.max(1));
        if self.offset > max {
            self.offset = max;
        }
        let start = self.offset;
        let end = start.saturating_add(self.viewport.max(1)).min(total);
        (start, rows[start..end].to_vec())
    }
}

/// A list plus the viewport height, used for wheel paging when the list has no
/// selection of its own.
#[derive(Default)]
pub struct ListSlot {
    pub state: ListState,
    pub viewport: usize,
}

impl ListSlot {
    pub fn select(&mut self, index: usize, len: usize) {
        if len == 0 {
            self.state.select(None);
        } else {
            self.state.select(Some(index.min(len - 1)));
        }
    }

    pub fn scroll(&mut self, delta: isize, len: usize, selectable: bool) {
        if len == 0 {
            self.state.select(None);
            return;
        }
        if selectable {
            let current = self.state.selected().unwrap_or(0) as isize;
            let next = (current + delta).clamp(0, len as isize - 1);
            self.state.select(Some(next as usize));
        } else {
            let max = len.saturating_sub(self.viewport.max(1));
            let next = (self.state.offset() as isize + delta).clamp(0, max as isize);
            *self.state.offset_mut() = next as usize;
        }
    }

    pub fn home(&mut self, selectable: bool) {
        if selectable {
            self.state.select(Some(0));
        } else {
            *self.state.offset_mut() = 0;
        }
    }

    pub fn end(&mut self, len: usize, selectable: bool) {
        if selectable {
            self.state.select(Some(len.saturating_sub(1)));
        } else {
            *self.state.offset_mut() = len.saturating_sub(self.viewport.max(1));
        }
    }
}

#[derive(Default)]
pub struct Lists {
    pub sidebar: ListSlot,
    pub workspaces: ListSlot,
    pub packages: ListSlot,
    pub template_vars: ListSlot,
    pub dependencies: ListSlot,
    pub patches: ListSlot,
    pub build_ops: ListSlot,
    pub build_history: ListSlot,
    pub outputs: ListSlot,
    pub diagnostics: ListSlot,
    pub git_changes: ListSlot,
    pub tools: ListSlot,
    pub activity: ListSlot,
    pub palette: ListSlot,
}

#[derive(Default)]
pub struct TextStates {
    pub dashboard_host: ScrollState,
    pub workspace_detail: ScrollState,
    pub package_detail: ScrollState,
    pub template_raw: ScrollState,
    pub template_validation: ScrollState,
    pub patch_preview: ScrollState,
    pub diagnostic_detail: ScrollState,
    pub git_summary: ScrollState,
    pub git_diff: ScrollState,
    pub settings: ScrollState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LogKind {
    Normal,
    Info,
    Warning,
    Error,
    Success,
}

#[derive(Clone, Debug)]
pub struct LogRow {
    pub kind: LogKind,
    pub text: String,
}

/// Build output with an append-only row cache. New lines are wrapped once and
/// appended; a width change re-wraps the bounded buffer. Follow-tail is a
/// first-class state so manual scrolling never fights the stream.
#[derive(Default)]
pub struct BuildLogState {
    pub rows: Vec<LogRow>,
    pub offset: usize,
    pub viewport: usize,
    pub follow: bool,
    width: usize,
    synced: usize,
    revision: u64,
    epoch: u64,
}

impl BuildLogState {
    pub fn new() -> Self {
        Self {
            follow: true,
            ..Self::default()
        }
    }

    pub fn sync(&mut self, lines: &[String], width: usize, revision: u64, epoch: u64) {
        let width = width.max(1);
        let rewrap = width != self.width
            || epoch != self.epoch
            || lines.len() < self.synced
            || (revision != self.revision && lines.len() <= self.synced);
        if rewrap {
            self.rewrap(lines, width);
        } else if lines.len() > self.synced {
            for line in &lines[self.synced..] {
                self.push_line(line, width);
            }
            self.synced = lines.len();
        }
        self.width = width;
        self.revision = revision;
        self.epoch = epoch;
        if self.follow {
            self.offset = self.rows.len().saturating_sub(self.viewport.max(1));
        }
        self.clamp();
    }

    fn rewrap(&mut self, lines: &[String], width: usize) {
        self.rows.clear();
        self.synced = 0;
        for line in lines {
            self.push_line(line, width);
        }
        self.synced = lines.len();
    }

    fn push_line(&mut self, line: &str, width: usize) {
        let kind = classify(line);
        for part in wrap_text(line, width) {
            self.rows.push(LogRow { kind, text: part });
        }
    }

    pub fn clamp(&mut self) {
        let max = self.rows.len().saturating_sub(self.viewport.max(1));
        if self.offset > max {
            self.offset = max;
        }
    }

    /// Manual scroll: always leaves follow-tail mode. The user can resume with
    /// `End` or by scrolling back to the bottom.
    pub fn scroll(&mut self, delta: isize) {
        self.follow = false;
        let next = self.offset as isize + delta;
        self.offset = next.max(0) as usize;
        self.clamp();
        if self.offset >= self.max_offset() {
            self.follow = true;
        }
    }

    pub fn page(&mut self, delta: isize) {
        let step = self.viewport.max(1) as isize;
        self.scroll(delta.saturating_mul(step));
    }

    pub fn resume_follow(&mut self) {
        self.follow = true;
        self.offset = self.max_offset();
    }

    pub fn home(&mut self) {
        self.follow = false;
        self.offset = 0;
    }

    pub fn end(&mut self) {
        self.resume_follow();
    }

    pub fn max_offset(&self) -> usize {
        self.rows.len().saturating_sub(self.viewport.max(1))
    }

    pub fn visible(&self) -> &[LogRow] {
        let start = self.offset.min(self.rows.len());
        let end = start
            .saturating_add(self.viewport.max(1))
            .min(self.rows.len());
        &self.rows[start..end]
    }

    pub fn counts(&self) -> (usize, usize) {
        let mut errors = 0;
        let mut warnings = 0;
        for row in &self.rows {
            match row.kind {
                LogKind::Error => errors += 1,
                LogKind::Warning => warnings += 1,
                _ => {}
            }
        }
        (errors, warnings)
    }

    pub fn clear(&mut self) {
        self.rows.clear();
        self.synced = 0;
        self.epoch = self.epoch.wrapping_add(1);
        self.offset = 0;
        self.follow = true;
    }
}

/// A rectangle produced by the renderer that the mouse can interact with.
#[derive(Clone, Copy, Debug)]
pub struct HitRegion {
    pub rect: Rect,
    pub id: HitId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HitId {
    Panel(PanelId),
    Screen(Screen),
    ListItem { panel: PanelId, index: usize },
    Button(ButtonId),
    PaletteItem(usize),
}

#[derive(Default)]
pub struct MouseState {
    pub regions: Vec<HitRegion>,
    pub hover: Option<HitId>,
}

impl MouseState {
    pub fn clear(&mut self) {
        self.regions.clear();
    }

    pub fn push(&mut self, rect: Rect, id: HitId) {
        if rect.width > 0 && rect.height > 0 {
            self.regions.push(HitRegion { rect, id });
        }
    }

    /// Topmost region wins: later regions are drawn on top of earlier ones.
    pub fn hit(&self, x: u16, y: u16) -> Option<HitId> {
        self.regions
            .iter()
            .rev()
            .find(|region| {
                x >= region.rect.x
                    && x < region.rect.x.saturating_add(region.rect.width)
                    && y >= region.rect.y
                    && y < region.rect.y.saturating_add(region.rect.height)
            })
            .map(|region| region.id)
    }
}

/// The command palette overlay.
#[derive(Default)]
pub struct PaletteState {
    pub open: bool,
    pub query: String,
    pub cursor: usize,
    pub selected: usize,
}

impl PaletteState {
    pub fn open(&mut self) {
        self.open = true;
        self.query.clear();
        self.cursor = 0;
        self.selected = 0;
    }

    pub fn close(&mut self) {
        self.open = false;
    }

    pub fn insert(&mut self, ch: char) {
        let byte = self.cursor.min(self.query.len());
        self.query.insert(byte, ch);
        self.cursor = byte + ch.len_utf8();
        self.selected = 0;
    }

    pub fn backspace(&mut self) {
        if self.cursor == 0 {
            return;
        }
        let prev = self.query[..self.cursor]
            .char_indices()
            .next_back()
            .map(|(index, _)| index)
            .unwrap_or(0);
        self.query.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        self.selected = 0;
    }

    pub fn left(&mut self) {
        if self.cursor > 0 {
            self.cursor = self.query[..self.cursor]
                .char_indices()
                .next_back()
                .map(|(index, _)| index)
                .unwrap_or(0);
        }
    }

    pub fn right(&mut self) {
        if self.cursor < self.query.len() {
            self.cursor = self.query[self.cursor..]
                .char_indices()
                .nth(1)
                .map(|(index, _)| self.cursor + index)
                .unwrap_or(self.query.len());
        }
    }
}

/// All UI state owned by the event loop, separate from application data.
pub struct UiState {
    pub focus: FocusState,
    pub lists: Lists,
    pub text: TextStates,
    pub build_log: BuildLogState,
    pub mouse: MouseState,
    pub palette: PaletteState,
    pub help: ScrollState,
    pub inspect: ScrollState,
    pub wizard: ScrollState,
    pub command_cursor: usize,
    pub last_screen: Screen,
    pub width: u16,
    pub height: u16,
}

impl UiState {
    pub fn new(screen: Screen) -> Self {
        Self {
            focus: FocusState::new(screen),
            lists: Lists::default(),
            text: TextStates::default(),
            build_log: BuildLogState::new(),
            mouse: MouseState::default(),
            palette: PaletteState::default(),
            help: ScrollState::default(),
            inspect: ScrollState::default(),
            wizard: ScrollState::default(),
            command_cursor: 0,
            last_screen: screen,
            width: 0,
            height: 0,
        }
    }

    pub fn on_screen_change(&mut self, screen: Screen) {
        if screen != self.last_screen {
            self.focus = FocusState::new(screen);
            self.last_screen = screen;
            self.palette.close();
        }
    }

    pub fn begin_command(&mut self, initial: &str) {
        self.command_cursor = initial.chars().count();
    }

    pub fn command_cursor_byte(&self, command: &str) -> usize {
        command
            .char_indices()
            .nth(self.command_cursor)
            .map(|(index, _)| index)
            .unwrap_or(command.len())
    }
}

/// Wrap text into rows that fit `width` terminal columns. The algorithm is
/// intentionally simple and lossless: every word appears in the output, long
/// words are hard-broken, and explicit empty lines are preserved.
pub fn wrap_text(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut rows = Vec::new();
    for raw in text.split('\n') {
        let raw = raw.replace('\t', "    ");
        if raw.is_empty() {
            rows.push(String::new());
            continue;
        }
        let mut current = String::new();
        let mut current_len = 0usize;
        for word in raw.split(' ') {
            let word_len = word.chars().count();
            if word_len > width {
                if !current.is_empty() {
                    rows.push(std::mem::take(&mut current));
                }
                let mut chunk = String::new();
                let mut chunk_len = 0usize;
                for ch in word.chars() {
                    if chunk_len == width {
                        rows.push(std::mem::take(&mut chunk));
                        chunk_len = 0;
                    }
                    chunk.push(ch);
                    chunk_len += 1;
                }
                current = chunk;
                current_len = chunk_len;
            } else if current.is_empty() {
                current.push_str(word);
                current_len = word_len;
            } else if current_len + 1 + word_len <= width {
                current.push(' ');
                current.push_str(word);
                current_len += 1 + word_len;
            } else {
                rows.push(std::mem::take(&mut current));
                current.push_str(word);
                current_len = word_len;
            }
        }
        rows.push(current);
    }
    if rows.is_empty() {
        rows.push(String::new());
    }
    rows
}

pub fn classify(line: &str) -> LogKind {
    let lower = line.to_ascii_lowercase();
    if lower.contains("error")
        || lower.contains("fatal")
        || lower.contains("failed")
        || lower.contains("no such file")
        || lower.contains("not found")
    {
        LogKind::Error
    } else if lower.contains("warning") || lower.contains("warn:") {
        LogKind::Warning
    } else if lower.contains("=> ok")
        || lower.contains("success")
        || lower.contains("built")
        || lower.contains("installed")
    {
        LogKind::Success
    } else if lower.contains("=>") || lower.contains("checking") {
        LogKind::Info
    } else {
        LogKind::Normal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrap_preserves_every_word() {
        let rows = wrap_text("the quick brown fox jumps over the lazy dog", 10);
        let joined = rows.join(" ");
        for word in [
            "the", "quick", "brown", "fox", "jumps", "over", "lazy", "dog",
        ] {
            assert!(joined.contains(word), "missing {word} in {joined:?}");
        }
        assert!(rows.iter().all(|row| row.chars().count() <= 10));
    }

    #[test]
    fn wrap_breaks_long_words_and_keeps_empty_lines() {
        let rows = wrap_text("abcdefghij\n\nxy", 4);
        assert_eq!(rows[0], "abcd");
        assert_eq!(rows[1], "efgh");
        assert_eq!(rows[2], "ij");
        assert_eq!(rows[3], "");
        assert_eq!(rows[4], "xy");
    }

    #[test]
    fn scroll_state_clamps_to_wrapped_rows() {
        let mut state = ScrollState {
            viewport: 3,
            ..ScrollState::default()
        };
        let text = "a b c d e f g h i j";
        let rows = state.rows(text, 5).len();
        assert!(rows > 3, "expected wrapped rows, got {rows}");
        state.end(rows);
        assert_eq!(state.offset, rows - 3);
        state.scroll(-100);
        assert_eq!(state.offset, 0);
    }

    #[test]
    fn scroll_state_refreshes_when_reused_text_changes() {
        let mut state = ScrollState::default();
        let first = "aaaa bbbb".to_string();
        let rows: Vec<&str> = state.rows(&first, 5).iter().map(String::as_str).collect();
        assert_eq!(rows, vec!["aaaa", "bbbb"]);
        drop(first);

        // The allocator may hand out the same address for an equally sized
        // string; the cache must still notice that the content changed.
        let second = "cccc dddd".to_string();
        let rows: Vec<&str> = state.rows(&second, 5).iter().map(String::as_str).collect();
        assert_eq!(rows, vec!["cccc", "dddd"]);
    }

    #[test]
    fn build_log_follows_tail_and_resumes() {
        let mut log = BuildLogState::new();
        log.viewport = 2;
        let lines: Vec<String> = (0..10).map(|i| format!("line {i}")).collect();
        log.sync(&lines, 20, 1, 1);
        assert!(log.follow);
        assert_eq!(log.offset, 8);
        log.scroll(-3);
        assert!(!log.follow);
        assert_eq!(log.offset, 5);
        log.end();
        assert!(log.follow);
        assert_eq!(log.offset, 8);
    }

    #[test]
    fn build_log_appends_incrementally_and_rewraps_on_width_change() {
        let mut log = BuildLogState::new();
        log.viewport = 5;
        let mut lines = vec!["one two three".to_string()];
        log.sync(&lines, 5, 1, 1);
        let first = log.rows.len();
        assert_eq!(first, wrap_text(&lines[0], 5).len());
        lines.push("four five six".to_string());
        log.sync(&lines, 5, 2, 1);
        assert_eq!(log.rows.len(), first + wrap_text(&lines[1], 5).len());
        log.sync(&lines, 20, 2, 1);
        assert_eq!(log.rows.len(), 2);
    }

    #[test]
    fn build_log_rewraps_when_epoch_changes_even_if_new_log_is_longer() {
        let mut log = BuildLogState::new();
        log.viewport = 3;
        let old = vec![
            "old a".to_string(),
            "old b".to_string(),
            "old c".to_string(),
        ];
        log.sync(&old, 20, 1, 1);
        let new = vec![
            "new a".to_string(),
            "new b".to_string(),
            "new c".to_string(),
            "new d".to_string(),
            "new e".to_string(),
        ];
        log.sync(&new, 20, 2, 2);
        assert_eq!(log.rows.len(), 5);
        assert_eq!(log.rows[0].text, "new a");
        assert!(log.follow);
    }

    #[test]
    fn focus_ring_cycles_and_targets_panels() {
        let mut focus = FocusState::new(Screen::Packages);
        assert_eq!(focus.focused(), PanelId::PackageList);
        focus.next(1);
        assert_eq!(focus.focused(), PanelId::PackageDetail);
        focus.next(-1);
        assert_eq!(focus.focused(), PanelId::PackageList);
        focus.focus(PanelId::Sidebar);
        assert_eq!(focus.focused(), PanelId::Sidebar);
    }

    #[test]
    fn list_slot_scrolls_without_selection() {
        let mut slot = ListSlot {
            viewport: 3,
            ..ListSlot::default()
        };
        slot.scroll(2, 10, false);
        assert_eq!(slot.state.offset(), 2);
        slot.scroll(100, 10, false);
        assert_eq!(slot.state.offset(), 7);
    }

    #[test]
    fn mouse_hit_prefers_topmost_region() {
        let mut mouse = MouseState::default();
        mouse.push(Rect::new(0, 0, 10, 5), HitId::Panel(PanelId::BuildLog));
        mouse.push(Rect::new(2, 1, 4, 2), HitId::Button(ButtonId::Build));
        assert_eq!(mouse.hit(3, 2), Some(HitId::Button(ButtonId::Build)));
        assert_eq!(mouse.hit(8, 4), Some(HitId::Panel(PanelId::BuildLog)));
        assert_eq!(mouse.hit(20, 20), None);
    }

    #[test]
    fn palette_edits_multibyte_query() {
        let mut palette = PaletteState::default();
        palette.insert('é');
        palette.insert('x');
        assert_eq!(palette.query, "éx");
        palette.left();
        palette.backspace();
        assert_eq!(palette.query, "x");
    }
}
