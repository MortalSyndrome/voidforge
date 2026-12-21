//! Ratatui rendering.
//!
//! Every screen is composed from a small set of reusable pieces:
//!
//! * [`panel`] draws a consistent bordered surface and highlights focus.
//! * [`render_list_panel`] renders a stateful, scrollable list and records
//!   mouse hit regions for the panel and each visible row.
//! * [`render_text_panel`] renders a wrapping-aware, persistently scrolled
//!   text surface.
//! * [`render_build_log`] renders the live log with follow-tail state.
//! * [`render_button`] renders a clickable one-row action.
//!
//! The renderer never mutates application data; it only reads `App` and updates
//! the transient [`UiState`] (scroll offsets, list offsets and hit regions).

use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Borders, Clear, Gauge, List, ListItem, Paragraph, Wrap};
use ratatui::Frame;

use crate::app::{App, Screen};
use crate::events::NoticeLevel;
use crate::models::{BuildOp, PackageEntry, Severity, UpdateStatus};
use crate::tui::input::{palette_matches, PALETTE_COMMANDS};
use crate::tui::state::{
    ButtonId, HitId, ListSlot, Lists, LogKind, PanelId, ScrollState, TextStates, UiState,
};
use crate::tui::theme::Theme;

pub fn render(frame: &mut Frame, app: &App, ui: &mut UiState) {
    let area = frame.area();
    ui.width = area.width;
    ui.height = area.height;
    ui.on_screen_change(app.screen);
    ui.mouse.clear();

    let theme = Theme::new(app.settings.theme);
    frame.render_widget(
        Block::default().style(Style::default().bg(theme.bg).fg(theme.text)),
        area,
    );

    let compact = area.width < 100 || area.height < 24;
    let header_height = if area.height >= 6 { 1 } else { 0 };
    let footer_height = if area.height >= 14 {
        3
    } else if area.height >= 8 {
        2
    } else {
        1
    };
    let chunks = Layout::vertical([
        Constraint::Length(header_height),
        Constraint::Min(1),
        Constraint::Length(footer_height),
    ])
    .split(area);

    if header_height > 0 {
        render_header(frame, chunks[0], app, ui, theme);
    }
    let sidebar_width = if area.width < 60 {
        14
    } else if compact {
        18
    } else {
        23
    };
    let body = Layout::horizontal([Constraint::Length(sidebar_width), Constraint::Min(1)])
        .split(chunks[1]);
    render_sidebar(frame, body[0], app, ui, theme);
    render_screen(frame, body[1], app, ui, theme);
    render_footer(frame, chunks[2], app, ui, theme);

    // Overlays own the mouse while they are visible. Clearing the base
    // screen's hit regions prevents clicks from falling through to controls
    // hidden behind the popup.
    if app.help {
        ui.mouse.clear();
        render_help(frame, area, app, ui, theme);
    }
    if let Some(confirm) = &app.confirm {
        ui.mouse.clear();
        render_confirm(frame, area, confirm, theme);
    }
    if ui.palette.open {
        ui.mouse.clear();
        render_palette(frame, area, app, ui, theme);
    }
}

fn render_header(frame: &mut Frame, area: Rect, app: &App, ui: &UiState, theme: Theme) {
    let workspace = app
        .active_workspace()
        .map(|item| truncate(&item.name, 20))
        .unwrap_or_else(|| "no workspace".into());
    let build = match (app.active_build_id, app.build_started) {
        (Some(id), Some(start)) => format!("build #{id} {}s", start.elapsed().as_secs()),
        (Some(id), None) => format!("build #{id}"),
        _ => "idle".into(),
    };
    let focus = ui.focus.focused();
    let title = format!(
        " VoidForge {}  ·  {}  ·  {}  ·  {}  ·  focus: {} ",
        crate::VERSION,
        app.screen.label(),
        workspace,
        build,
        focus.label()
    );
    let widget = Paragraph::new(Line::from(Span::styled(
        truncate(&title, area.width.saturating_sub(1) as usize),
        Style::default()
            .fg(theme.primary)
            .add_modifier(Modifier::BOLD),
    )))
    .style(Style::default().bg(theme.surface));
    frame.render_widget(widget, area);
}

fn render_sidebar(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let focused = ui.focus.is_focused(PanelId::Sidebar);
    let block = panel(" Screens ", theme, focused);
    let inner = block.inner(area);
    let items: Vec<ListItem> = Screen::ALL
        .iter()
        .enumerate()
        .map(|(index, screen)| {
            let key = if index == 9 {
                "0"
            } else {
                &(index + 1).to_string()
            };
            let selected = *screen == app.screen;
            let style = if selected {
                Style::default()
                    .bg(theme.selection)
                    .fg(theme.primary)
                    .add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(theme.muted)
            };
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {key} "), Style::default().fg(theme.accent)),
                Span::styled(screen.label(), style),
            ]))
        })
        .collect();
    let offset = {
        let slot = &mut ui.lists.sidebar;
        slot.viewport = inner.height as usize;
        slot.select(app.screen as usize, Screen::ALL.len());
        slot.state.offset()
    };
    let widget = List::new(items)
        .block(block)
        .highlight_style(Style::default().bg(theme.selection).fg(theme.primary));
    frame.render_stateful_widget(widget, area, &mut ui.lists.sidebar.state);
    ui.mouse.push(inner, HitId::Panel(PanelId::Sidebar));
    for index in offset..(offset + inner.height as usize).min(Screen::ALL.len()) {
        let y = inner.y + (index - offset) as u16;
        ui.mouse.push(
            Rect::new(inner.x, y, inner.width, 1),
            HitId::Screen(Screen::ALL[index]),
        );
    }
}

fn render_footer(frame: &mut Frame, area: Rect, app: &App, ui: &UiState, theme: Theme) {
    let (color, message) = match &app.message {
        Some((NoticeLevel::Error, text)) => (theme.error, text.clone()),
        Some((NoticeLevel::Warning, text)) => (theme.warning, text.clone()),
        Some((NoticeLevel::Success, text)) => (theme.success, text.clone()),
        Some((NoticeLevel::Info, text)) => (theme.primary, text.clone()),
        None => (theme.muted, "Ready".into()),
    };
    let input = if app.command_mode {
        let byte = ui.command_cursor_byte(&app.command);
        let (before, after) = app.command.split_at(byte);
        format!(":{before}█{after}")
    } else if ui.palette.open {
        "command palette open — type to filter, Enter to run, Esc to close".into()
    } else {
        "Tab focus · Ctrl+K commands · F1/? help · : commands · q quit · mouse: wheel/click".into()
    };
    let lines = if area.height >= 2 {
        vec![
            Line::from(Span::styled(
                truncate(&message, area.width.saturating_sub(1) as usize),
                Style::default().fg(color),
            )),
            Line::from(Span::styled(
                truncate(&input, area.width.saturating_sub(1) as usize),
                Style::default().fg(theme.muted),
            )),
        ]
    } else {
        vec![Line::from(Span::styled(
            truncate(&message, area.width.saturating_sub(1) as usize),
            Style::default().fg(color),
        ))]
    };
    let widget = Paragraph::new(Text::from(lines)).block(
        Block::default()
            .borders(Borders::TOP)
            .style(Style::default().bg(theme.surface))
            .border_style(Style::default().fg(theme.border)),
    );
    frame.render_widget(widget, area);
}

fn render_screen(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    match app.screen {
        Screen::Dashboard => render_dashboard(frame, area, app, ui, theme),
        Screen::Workspaces => render_workspaces(frame, area, app, ui, theme),
        Screen::Packages => render_packages(frame, area, app, ui, theme),
        Screen::Template => render_template(frame, area, app, ui, theme),
        Screen::Dependencies => render_dependencies(frame, area, app, ui, theme),
        Screen::Patches => render_patches(frame, area, app, ui, theme),
        Screen::BuildCenter => render_build_center(frame, area, app, ui, theme),
        Screen::Diagnostics => render_diagnostics(frame, area, app, ui, theme),
        Screen::Git => render_git(frame, area, app, ui, theme),
        Screen::Settings => render_settings(frame, area, app, ui, theme),
    }
}

// ---- Dashboard -----------------------------------------------------------

fn render_dashboard(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let narrow = area.width < 70;
    let chunks = if narrow {
        Layout::vertical([Constraint::Percentage(45), Constraint::Min(1)]).split(area)
    } else {
        Layout::vertical([Constraint::Length(11), Constraint::Min(1)]).split(area)
    };

    if narrow {
        render_text_panel(
            frame,
            chunks[0],
            ui,
            PanelId::DashboardHost,
            " Host ",
            &host_text(app),
            theme,
        );
        let lower = Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[1]);
        render_metrics(frame, lower[0], app, ui, theme);
        render_dashboard_lists(frame, lower[1], app, ui, theme, true);
    } else {
        let cards = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(chunks[0]);
        render_text_panel(
            frame,
            cards[0],
            ui,
            PanelId::DashboardHost,
            " Host ",
            &host_text(app),
            theme,
        );
        render_metrics(frame, cards[1], app, ui, theme);
        render_dashboard_lists(frame, chunks[1], app, ui, theme, false);
    }
}

fn host_text(app: &App) -> String {
    let support = if app.host.supported {
        "Void Linux native".to_string()
    } else {
        app.host.reason.clone().unwrap_or_else(|| "unknown".into())
    };
    let workspace = app
        .active_workspace()
        .map(|item| item.path.display().to_string())
        .unwrap_or_else(|| "none".into());
    format!(
        "OS              {}\nKernel          {}\nArch / libc     {} / {}\nSupport         {}\nWorkspace       {}\nVoidForge       {}",
        app.host.os_pretty,
        app.host.kernel,
        app.host.arch,
        app.host.libc,
        support,
        workspace,
        crate::VERSION
    )
}

fn render_metrics(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let memory = ratio_u64(app.metrics.memory_used, app.metrics.memory_total);
    let swap = ratio_u64(app.metrics.swap_used, app.metrics.swap_total);
    let focused = ui.focus.is_focused(PanelId::DashboardMetrics);
    let gauges = [
        Gauge::default()
            .block(panel(" CPU ", theme, focused))
            .gauge_style(Style::default().fg(theme.primary).bg(theme.surface_alt))
            .ratio(app.metrics.cpu_percent.clamp(0.0, 100.0) as f64 / 100.0)
            .label(format!("{:.1}%", app.metrics.cpu_percent)),
        Gauge::default()
            .block(panel(" Memory ", theme, focused))
            .gauge_style(Style::default().fg(theme.accent).bg(theme.surface_alt))
            .ratio(memory)
            .label(format!(
                "{} / {}",
                human_bytes(app.metrics.memory_used),
                human_bytes(app.metrics.memory_total)
            )),
        Gauge::default()
            .block(panel(" Swap ", theme, focused))
            .gauge_style(Style::default().fg(theme.warning).bg(theme.surface_alt))
            .ratio(swap)
            .label(format!(
                "{} / {}",
                human_bytes(app.metrics.swap_used),
                human_bytes(app.metrics.swap_total)
            )),
    ];
    let rows = Layout::vertical([
        Constraint::Length(3),
        Constraint::Length(3),
        Constraint::Length(3),
    ])
    .split(area);
    for (gauge, row) in gauges.into_iter().zip(rows.iter()) {
        frame.render_widget(gauge, *row);
    }
    // The gauges share one focus target; the mouse only needs the panel
    // rectangle so clicking anywhere in the resource card focuses it.
    ui.mouse.push(area, HitId::Panel(PanelId::DashboardMetrics));
}

fn render_dashboard_lists(
    frame: &mut Frame,
    area: Rect,
    app: &App,
    ui: &mut UiState,
    theme: Theme,
    vertical: bool,
) {
    let tools: Vec<ListItem> = app
        .tools
        .iter()
        .map(|tool| {
            let mark = if tool.found { "ok" } else { "--" };
            let version = tool.version.clone().unwrap_or_default();
            ListItem::new(Line::from(Span::styled(
                format!(" {mark} {:<16} {}", tool.name, truncate(&version, 30)),
                Style::default().fg(if tool.found {
                    theme.success
                } else {
                    theme.muted
                }),
            )))
        })
        .collect();
    let mut activity: Vec<ListItem> = app
        .builds
        .iter()
        .take(20)
        .map(|build| {
            ListItem::new(Line::from(Span::styled(
                format!(
                    "#{} {:<16} {:<10} {:<10} {}",
                    build.id,
                    truncate(&build.package, 16),
                    build.operation,
                    build.status,
                    build.started_at
                ),
                Style::default().fg(status_color(&build.status, theme)),
            )))
        })
        .collect();
    if activity.is_empty() {
        let msg = if app.git_loading {
            " Loading git status in background..."
        } else {
            " No builds recorded yet. Press 7 then Enter to build the selected package."
        };
        activity.push(ListItem::new(Line::from(Span::styled(
            msg,
            Style::default().fg(theme.muted),
        ))));
    }

    if vertical {
        let rows =
            Layout::vertical([Constraint::Percentage(50), Constraint::Percentage(50)]).split(area);
        render_list_panel(
            frame,
            rows[0],
            ui,
            PanelId::DashboardTools,
            " Toolchain ",
            ListContent {
                items: tools,
                selected: None,
            },
            theme,
        );
        render_list_panel(
            frame,
            rows[1],
            ui,
            PanelId::DashboardActivity,
            " Recent Activity ",
            ListContent {
                items: activity,
                selected: None,
            },
            theme,
        );
    } else {
        let cols = Layout::horizontal([Constraint::Percentage(50), Constraint::Percentage(50)])
            .split(area);
        render_list_panel(
            frame,
            cols[0],
            ui,
            PanelId::DashboardTools,
            " Toolchain ",
            ListContent {
                items: tools,
                selected: None,
            },
            theme,
        );
        render_list_panel(
            frame,
            cols[1],
            ui,
            PanelId::DashboardActivity,
            " Recent Activity ",
            ListContent {
                items: activity,
                selected: None,
            },
            theme,
        );
    }
}

// ---- Workspaces ----------------------------------------------------------

fn render_workspaces(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let narrow = area.width < 55;
    let chunks = if narrow {
        Layout::vertical([Constraint::Percentage(45), Constraint::Min(1)]).split(area)
    } else {
        Layout::horizontal([Constraint::Percentage(45), Constraint::Min(1)]).split(area)
    };
    let items: Vec<ListItem> = app
        .workspaces
        .iter()
        .map(|item| {
            ListItem::new(Line::from(Span::styled(
                format!(
                    " {} {} [{}] {}",
                    if item.valid { "ok" } else { "!!" },
                    item.name,
                    item.branch,
                    item.path.display()
                ),
                Style::default().fg(theme.text),
            )))
        })
        .collect();
    render_list_panel(
        frame,
        chunks[0],
        ui,
        PanelId::WorkspaceList,
        " Registered void-packages ",
        ListContent {
            items,
            selected: app.active_ws,
        },
        theme,
    );

    let detail = match app.active_workspace() {
        Some(ws) => format!(
            "Name            {}\nPath            {}\nBranch          {}\nRemotes         {}\nValid           {}\nCreated         {}\n\nCommands\n  :workspace add <path> · clone <url> [name] · use <name>\n  :workspace validate · refresh · remove <name>",
            ws.name,
            ws.path.display(),
            ws.branch,
            ws.remotes.join(", "),
            ws.valid,
            ws.created_at
        ),
        None => "Next\n  Register a local void-packages tree with :workspace add <path>\n  or clone one with :workspace clone <url> [name]".into(),
    };
    render_text_panel(
        frame,
        chunks[1],
        ui,
        PanelId::WorkspaceDetail,
        " Details ",
        &detail,
        theme,
    );
}

// ---- Packages ------------------------------------------------------------

fn render_packages(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let narrow = area.width < 55;
    // Reserve a bottom row for the update action buttons.
    let outer = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(area);
    let chunks = if narrow {
        Layout::vertical([Constraint::Percentage(45), Constraint::Min(1)]).split(outer[0])
    } else {
        Layout::horizontal([Constraint::Percentage(45), Constraint::Min(1)]).split(outer[0])
    };
    let packages = app.filtered_packages();
    let items: Vec<ListItem> = packages
        .iter()
        .map(|item| {
            let version = item.version.clone().unwrap_or_else(|| "unknown".into());
            let (marker, marker_color) = update_marker(app, &item.name);
            ListItem::new(Line::from(vec![
                Span::styled(marker, Style::default().fg(marker_color)),
                Span::styled(
                    format!(
                        "{:<28} {:<14} {}",
                        truncate(&item.name, 28),
                        truncate(&version, 14),
                        item.description.as_deref().unwrap_or("")
                    ),
                    Style::default().fg(theme.text),
                ),
            ]))
        })
        .collect();
    let pending = if app.update_loading {
        " · checking…"
    } else {
        ""
    };
    let title = format!(
        " srcpkgs ({}) — filter: {}{} ",
        packages.len(),
        app.filter,
        pending
    );
    render_list_panel(
        frame,
        chunks[0],
        ui,
        PanelId::PackageList,
        &title,
        ListContent {
            items,
            selected: Some(app.package_index),
        },
        theme,
    );

    let detail = match app.selected_package() {
        Some(pkg) => package_detail_text(app, &pkg),
        None => "Next\n  Add a workspace or create a package with :pkg new <name>".into(),
    };
    render_text_panel(
        frame,
        chunks[1],
        ui,
        PanelId::PackageDetail,
        " Selected package ",
        &detail,
        theme,
    );

    render_button_row(
        frame,
        outer[1],
        ui,
        &[
            ("Check updates", ButtonId::CheckUpdates, !app.update_loading),
            ("Open GitHub", ButtonId::OpenGithub, true),
        ],
        theme,
    );
}

/// A short status glyph and colour for the package list, based on the cached
/// update-check result. Packages that have not been checked get a blank marker.
fn update_marker(app: &App, name: &str) -> (&'static str, ratatui::style::Color) {
    use ratatui::style::Color;
    match app.update_for(name) {
        Some(info) if info.status == UpdateStatus::NeedsUpdate => ("↑ ", Color::Rgb(227, 179, 65)),
        Some(info) if info.status == UpdateStatus::UpToDate => ("= ", Color::Rgb(126, 231, 135)),
        Some(_) => ("? ", Color::Rgb(139, 152, 165)),
        None => ("  ", Color::Rgb(139, 152, 165)),
    }
}

fn package_detail_text(app: &App, pkg: &PackageEntry) -> String {
    let mut text = format!(
        "Name            {}\nVersion         {}\nBuild style     {}\nPath            {}\n",
        pkg.name,
        pkg.version.clone().unwrap_or_else(|| "unknown".into()),
        pkg.build_style.clone().unwrap_or_else(|| "unknown".into()),
        pkg.path.display()
    );

    text.push_str("\nUpstream\n");
    match app.update_for(&pkg.name) {
        Some(info) => {
            text.push_str(&format!("  Status        {}\n", info.status.label()));
            if let Some(latest) = &info.latest_version {
                text.push_str(&format!("  Latest        {latest}\n"));
            }
            if let Some(home) = &info.homepage {
                text.push_str(&format!("  Homepage      {home}\n"));
            }
            if let Some(github) = &info.github_url {
                text.push_str(&format!("  GitHub        {github}\n"));
            }
            if info.checksums.is_empty() {
                text.push_str("  Checksums     none declared\n");
            } else {
                for (index, checksum) in info.checksums.iter().enumerate() {
                    let label = if index == 0 {
                        "  Checksums"
                    } else {
                        "             "
                    };
                    let hash = match &checksum.hash {
                        Some(hash) if checksum.valid => {
                            format!("sha256 {}…", hash.chars().take(16).collect::<String>())
                        }
                        Some(hash) => format!("invalid ({})", truncate(hash, 20)),
                        None => "missing".to_string(),
                    };
                    text.push_str(&format!("{label}     {}  {hash}\n", checksum.filename));
                }
            }
            if let Some(detail) = &info.detail {
                text.push_str(&format!("  Note          {detail}\n"));
            }
        }
        None => text.push_str("  Status        not checked (press u or Check updates)\n"),
    }

    text.push_str(
        "\nKeys\n  Enter template · e edit · v validate · b build · u check updates\n\nCommands\n  :update check [name] · :update open · :pkg new|duplicate|rename|open",
    );
    text
}

// ---- Package Studio (Template / Dependencies / Patches) ------------------

fn render_tabs(
    frame: &mut Frame,
    area: Rect,
    ui: &mut UiState,
    active: Screen,
    theme: Theme,
) -> Rect {
    let chunks = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).split(area);
    let tabs = [
        (" Template ", Screen::Template),
        (" Dependencies ", Screen::Dependencies),
        (" Patches ", Screen::Patches),
    ];
    let widths: Vec<Constraint> = tabs
        .iter()
        .map(|(label, _)| Constraint::Length(label.len() as u16 + 2))
        .collect();
    let columns = Layout::horizontal(widths).split(chunks[0]);
    for ((label, screen), column) in tabs.iter().zip(columns.iter()) {
        let selected = *screen == active;
        let style = if selected {
            Style::default()
                .fg(theme.primary)
                .bg(theme.selection)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted)
        };
        frame.render_widget(Paragraph::new(*label).style(style), *column);
        ui.mouse.push(*column, HitId::Screen(*screen));
    }
    chunks[1]
}

fn render_template(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let body = render_tabs(frame, area, ui, Screen::Template, theme);
    let outer = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(body);
    let narrow = outer[0].width < 60;
    let chunks = if narrow {
        Layout::vertical([
            Constraint::Percentage(35),
            Constraint::Percentage(40),
            Constraint::Min(1),
        ])
        .split(outer[0])
    } else {
        Layout::horizontal([Constraint::Percentage(42), Constraint::Min(1)]).split(outer[0])
    };

    let mut vars: Vec<(String, String)> = app
        .template
        .as_ref()
        .map(|info| {
            info.vars
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect()
        })
        .unwrap_or_default();
    vars.sort_by(|left, right| left.0.cmp(&right.0));
    let items: Vec<ListItem> = vars
        .into_iter()
        .map(|(key, value)| {
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {key:<20}"), Style::default().fg(theme.accent)),
                Span::styled(truncate(&value, 50), Style::default().fg(theme.text)),
            ]))
        })
        .collect();
    render_list_panel(
        frame,
        chunks[0],
        ui,
        PanelId::TemplateVars,
        " Parsed variables ",
        ListContent {
            items,
            selected: None,
        },
        theme,
    );

    let (raw_area, validation_area) = if narrow {
        let rows =
            Layout::vertical([Constraint::Percentage(60), Constraint::Min(1)]).split(chunks[1]);
        (rows[0], rows[1])
    } else {
        let right = Layout::vertical([Constraint::Min(1), Constraint::Length(8)]).split(chunks[1]);
        (right[0], right[1])
    };
    let raw = app
        .template
        .as_ref()
        .map(|info| info.raw.clone())
        .unwrap_or_else(|| "No template selected.".into());
    render_text_panel(
        frame,
        raw_area,
        ui,
        PanelId::TemplateRaw,
        " template (read-only) ",
        &raw,
        theme,
    );

    let validation = if app.findings.is_empty() {
        "No static findings. Run :template validate (v).".to_string()
    } else {
        app.findings
            .iter()
            .map(|item| {
                format!(
                    " {} {} — {}",
                    severity_mark(item.severity),
                    item.title,
                    item.detail
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    render_text_panel(
        frame,
        validation_area,
        ui,
        PanelId::TemplateValidation,
        " Validation ",
        &validation,
        theme,
    );
    render_button_row(
        frame,
        outer[1],
        ui,
        &[
            (
                "Edit template",
                ButtonId::EditTemplate,
                app.template.is_some(),
            ),
            (
                "Validate template",
                ButtonId::ValidateTemplate,
                app.template.is_some(),
            ),
        ],
        theme,
    );
}

fn render_dependencies(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let body = render_tabs(frame, area, ui, Screen::Dependencies, theme);
    let items: Vec<ListItem> = app
        .dependencies
        .iter()
        .map(|dep| {
            let repo = if dep.in_repository { "repo" } else { "----" };
            let installed = if dep.installed { "host" } else { "----" };
            ListItem::new(Line::from(Span::styled(
                format!(
                    " {:<14} {:<4} {:<4} {}",
                    dep.kind.as_str(),
                    repo,
                    installed,
                    dep.name
                ),
                Style::default().fg(if dep.in_repository {
                    theme.text
                } else {
                    theme.warning
                }),
            )))
        })
        .collect();
    let title = format!(" Dependencies ({}) ", app.dependencies.len());
    render_list_panel(
        frame,
        body,
        ui,
        PanelId::DependencyList,
        &title,
        ListContent {
            items,
            selected: None,
        },
        theme,
    );
}

fn render_patches(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let body = render_tabs(frame, area, ui, Screen::Patches, theme);
    let outer = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(body);
    let narrow = outer[0].width < 55;
    let chunks = if narrow {
        Layout::vertical([Constraint::Percentage(35), Constraint::Min(1)]).split(outer[0])
    } else {
        Layout::horizontal([Constraint::Percentage(42), Constraint::Min(1)]).split(outer[0])
    };
    let items: Vec<ListItem> = app
        .patches
        .iter()
        .map(|path| {
            ListItem::new(Line::from(Span::styled(
                path.display().to_string(),
                Style::default().fg(theme.text),
            )))
        })
        .collect();
    render_list_panel(
        frame,
        chunks[0],
        ui,
        PanelId::PatchList,
        " Patches ",
        ListContent {
            items,
            selected: Some(app.patch_index),
        },
        theme,
    );

    let preview = app
        .patches
        .get(app.patch_index)
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_else(|| "No patch selected.".into());
    render_text_panel(
        frame,
        chunks[1],
        ui,
        PanelId::PatchPreview,
        " Patch preview ",
        &preview,
        theme,
    );
    let has_patch = !app.patches.is_empty();
    render_button_row(
        frame,
        outer[1],
        ui,
        &[
            ("Apply patch", ButtonId::ApplyPatch, has_patch),
            ("Revert patch", ButtonId::RevertPatch, has_patch),
        ],
        theme,
    );
}

// ---- Build Center --------------------------------------------------------

fn render_build_center(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let narrow = area.width < 62;
    if narrow {
        let chunks = Layout::vertical([
            Constraint::Length(12),
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(7),
            Constraint::Length(5),
        ])
        .split(area);
        render_build_phases(frame, chunks[0], app, ui, theme);
        render_build_buttons(frame, chunks[1], app, ui, theme);
        render_build_log(frame, chunks[2], app, ui, theme);
        render_build_history(frame, chunks[3], app, ui, theme);
        if area.height >= 26 {
            render_build_outputs(frame, chunks[4], app, ui, theme);
        }
        return;
    }

    let columns = Layout::horizontal([Constraint::Length(22), Constraint::Min(1)]).split(area);
    let left = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(columns[0]);
    render_build_phases(frame, left[0], app, ui, theme);
    render_build_buttons(frame, left[1], app, ui, theme);

    let right = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(8),
        Constraint::Length(6),
    ])
    .split(columns[1]);
    render_build_log(frame, right[1], app, ui, theme);
    render_build_history(frame, right[2], app, ui, theme);
    if area.height >= 24 {
        render_build_outputs(frame, right[3], app, ui, theme);
    } else {
        ui.mouse.push(right[3], HitId::Panel(PanelId::BuildOutputs));
    }
    // The top row of the right column holds Refresh / Clear.
    render_build_top_buttons(frame, right[0], ui, theme);
}

fn render_build_phases(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let items: Vec<ListItem> = BuildOp::all()
        .iter()
        .map(|op| {
            ListItem::new(Line::from(Span::styled(
                format!(" {}", op.as_str()),
                Style::default().fg(theme.text),
            )))
        })
        .collect();
    render_list_panel(
        frame,
        area,
        ui,
        PanelId::BuildPhases,
        " xbps-src phases ",
        ListContent {
            items,
            selected: Some(app.build_op_index),
        },
        theme,
    );
}

fn render_build_buttons(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let buttons = [
        ("Build", ButtonId::Build, app.active_build_id.is_none()),
        (
            "Cancel",
            ButtonId::CancelBuild,
            app.active_build_id.is_some(),
        ),
    ];
    render_button_row(frame, area, ui, &buttons, theme);
}

fn render_build_top_buttons(frame: &mut Frame, area: Rect, ui: &mut UiState, theme: Theme) {
    let buttons = [
        ("Refresh", ButtonId::Refresh, true),
        ("Clear log", ButtonId::ClearLog, true),
    ];
    render_button_row(frame, area, ui, &buttons, theme);
}

fn render_build_log(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let focused = ui.focus.is_focused(PanelId::BuildLog);
    let block = panel(" Logs ", theme, focused);
    let inner = block.inner(area);
    ui.build_log.viewport = inner.height as usize;
    ui.build_log.sync(
        &app.build_logs,
        inner.width as usize,
        app.build_log_revision,
        app.build_log_epoch,
    );
    let (errors, warnings) = ui.build_log.counts();
    let mode = if ui.build_log.follow {
        "FOLLOW"
    } else {
        "PAUSED"
    };
    let title = format!(
        " Logs — {} lines · E:{} W:{} · {} ",
        app.build_logs.len(),
        errors,
        warnings,
        mode
    );
    let block = panel(&title, theme, focused);
    let lines: Vec<Line> = ui
        .build_log
        .visible()
        .iter()
        .map(|row| Line::from(Span::styled(row.text.clone(), log_style(row.kind, theme))))
        .collect();
    let text = if lines.is_empty() {
        Text::from(Line::from(Span::styled(
            format!(
                "No live log. Selected phase: {} — {}. Press Enter or b to build.",
                app.selected_op().as_str(),
                app.selected_op().description()
            ),
            Style::default().fg(theme.muted),
        )))
    } else {
        Text::from(lines)
    };
    frame.render_widget(Paragraph::new(text).block(block), area);
    ui.mouse.push(inner, HitId::Panel(PanelId::BuildLog));
}

fn render_build_history(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let items: Vec<ListItem> = app
        .builds
        .iter()
        .map(|build| {
            ListItem::new(Line::from(Span::styled(
                format!(
                    "#{} {:<16} {:<10} {:<10} {:>5}s",
                    build.id,
                    truncate(&build.package, 16),
                    build.operation,
                    build.status,
                    build.duration_seconds.unwrap_or(0)
                ),
                Style::default().fg(status_color(&build.status, theme)),
            )))
        })
        .collect();
    render_list_panel(
        frame,
        area,
        ui,
        PanelId::BuildHistory,
        " History ",
        ListContent {
            items,
            selected: Some(app.build_index),
        },
        theme,
    );
}

fn render_build_outputs(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let mut items: Vec<ListItem> = app
        .outputs
        .iter()
        .map(|item| {
            ListItem::new(Line::from(Span::styled(
                format!(
                    " {:<24} {:<14} {}",
                    truncate(&item.name, 24),
                    truncate(&item.version, 14),
                    human_bytes(item.size)
                ),
                Style::default().fg(theme.success),
            )))
        })
        .collect();
    if items.is_empty() {
        items.push(ListItem::new(Line::from(Span::styled(
            " No .xbps files in hostdir/binpkgs yet — run the pkg phase first.",
            Style::default().fg(theme.muted),
        ))));
    }
    render_list_panel(
        frame,
        area,
        ui,
        PanelId::BuildOutputs,
        " Built packages (hostdir/binpkgs) ",
        ListContent {
            items,
            selected: None,
        },
        theme,
    );
}

// ---- Diagnostics ---------------------------------------------------------

fn render_diagnostics(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let narrow = area.width < 55;
    let chunks = if narrow {
        Layout::vertical([Constraint::Percentage(40), Constraint::Min(1)]).split(area)
    } else {
        Layout::horizontal([Constraint::Percentage(44), Constraint::Min(1)]).split(area)
    };
    let items: Vec<ListItem> = app
        .findings
        .iter()
        .map(|finding| {
            ListItem::new(Line::from(Span::styled(
                format!(" {} {}", severity_mark(finding.severity), finding.title),
                Style::default().fg(severity_color(finding.severity, theme)),
            )))
        })
        .collect();
    render_list_panel(
        frame,
        chunks[0],
        ui,
        PanelId::DiagnosticList,
        " Evidence-based diagnostics ",
        ListContent {
            items,
            selected: Some(app.diagnostic_index),
        },
        theme,
    );

    let detail = match app.findings.get(app.diagnostic_index) {
        Some(finding) => format!(
            "Severity        {:?}\nDetail          {}\nEvidence        {}\nLine            {}\nVerified        {}\n\nEnter copies the evidence to the status line.",
            finding.severity,
            finding.detail,
            finding.evidence.clone().unwrap_or_else(|| "none".into()),
            finding
                .line
                .map(|value| value.to_string())
                .unwrap_or_else(|| "n/a".into()),
            finding.verified
        ),
        None => "Next\n  :template validate, :workspace validate or :diagnose last".into(),
    };
    render_text_panel(
        frame,
        chunks[1],
        ui,
        PanelId::DiagnosticDetail,
        " Finding ",
        &detail,
        theme,
    );
}

// ---- Git -----------------------------------------------------------------

fn render_git(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let narrow = area.width < 60;
    let chunks = if narrow {
        Layout::vertical([
            Constraint::Percentage(35),
            Constraint::Length(8),
            Constraint::Min(1),
        ])
        .split(area)
    } else {
        Layout::horizontal([Constraint::Percentage(42), Constraint::Min(1)]).split(area)
    };
    let items: Vec<ListItem> = app
        .git
        .changes
        .iter()
        .map(|change| {
            ListItem::new(Line::from(Span::styled(
                format!(" {:<4} {}", change.status, change.path),
                Style::default().fg(theme.text),
            )))
        })
        .collect();
    let title = if app.git_loading {
        " Working tree (loading...) "
    } else {
        " Working tree "
    };
    render_list_panel(
        frame,
        chunks[0],
        ui,
        PanelId::GitChanges,
        title,
        ListContent {
            items,
            selected: Some(app.git_index),
        },
        theme,
    );

    let (summary_area, diff_area) = if narrow {
        (chunks[1], chunks[2])
    } else {
        let right = Layout::vertical([Constraint::Length(8), Constraint::Min(1)]).split(chunks[1]);
        (right[0], right[1])
    };
    let summary = format!(
        "Branch          {}\nRemotes         {}\nChanges         {}\nRecent          {}\n\nCommands\n  :git status|diff|stage|unstage|commit|branch|checkout|branch-new|fetch|pull|push|tag\n  :git push prefers a fork remote; :git pull merges into the current branch",
        app.git.branch,
        app.git.remotes.join(", "),
        app.git.changes.len(),
        app.git.log.first().cloned().unwrap_or_else(|| "none".into())
    );
    render_text_panel(
        frame,
        summary_area,
        ui,
        PanelId::GitSummary,
        " Repository ",
        &summary,
        theme,
    );

    let diff = if app.git.diff.is_empty() {
        "No diff loaded. Run :git diff (or click Diff).".to_string()
    } else {
        app.git.diff.clone()
    };
    render_text_panel(
        frame,
        diff_area,
        ui,
        PanelId::GitDiff,
        " Diff ",
        &diff,
        theme,
    );

    if !narrow {
        // Action buttons live in the summary panel's bottom row.
        let buttons = [
            ("Status", ButtonId::GitStatus, true),
            ("Diff", ButtonId::GitDiff, true),
            ("Stage", ButtonId::StageSelected, true),
        ];
        let row = Rect::new(
            summary_area.x,
            summary_area.y + summary_area.height.saturating_sub(1),
            summary_area.width,
            1,
        );
        render_button_row(frame, row, ui, &buttons, theme);
    }
}

// ---- Settings ------------------------------------------------------------

fn render_settings(frame: &mut Frame, area: Rect, app: &App, ui: &mut UiState, theme: Theme) {
    let chunks = Layout::vertical([Constraint::Min(1), Constraint::Length(2)]).split(area);
    let text = format!(
        "VoidForge       {}\nTheme           {}\nJobs            {}\nEditor          {}\nConfirm danger  {}\nCheck installed {}\nData directory  {}\n\nCommands\n  :theme [dark|light|toggle]   (no argument toggles)\n  :jobs <1-64>\n  :editor <command>\n  :confirm [on|off]            (no argument toggles)\n  :check-installed [on|off]    (no argument toggles)\n\nTheme key\n  t toggles dark/light while on Settings\n\nEditor priority\n  saved setting -> $EDITOR -> micro",
        crate::VERSION,
        app.settings.theme.as_str(),
        app.settings.jobs,
        app.settings.editor,
        app.settings.confirm_dangerous,
        app.settings.check_installed,
        crate::utils::path::data_dir()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|_| "unknown".into())
    );
    render_text_panel(
        frame,
        chunks[0],
        ui,
        PanelId::Settings,
        " Settings ",
        &text,
        theme,
    );
    render_button_row(
        frame,
        chunks[1],
        ui,
        &[("Toggle theme", ButtonId::ToggleTheme, true)],
        theme,
    );
}

// ---- Overlays ------------------------------------------------------------

fn render_help(frame: &mut Frame, area: Rect, _app: &App, ui: &mut UiState, theme: Theme) {
    let popup = centered(area, 88, 88);
    frame.render_widget(Clear, popup);
    let title = format!(
        " Help — VoidForge {} · F1 / ? / Esc closes · j/k or PgUp/PgDn scroll ",
        crate::VERSION
    );
    let block = panel(&title, theme, false);
    let inner = block.inner(popup);
    let text = help_text();
    ui.help.viewport = inner.height as usize;
    let (_, rows) = ui.help.visible(&text, inner.width as usize);
    let lines: Vec<Line> = rows
        .iter()
        .map(|row| styled_text_line(row, theme))
        .collect();
    frame.render_widget(Paragraph::new(Text::from(lines)).block(block), popup);
    ui.mouse.push(inner, HitId::Panel(PanelId::Help));
}

fn help_text() -> String {
    format!(
        r#"VoidForge {version} — complete in-app guide
Visual package workshop for Void Linux

GETTING STARTED
  1. Register a void-packages tree:
       :workspace add ~/void-packages
     or clone one into ~/void-packages:
       :workspace clone https://github.com/void-linux/void-packages.git
  2. Select a package on screen 3 (Packages); filter with / or :filter.
  3. Press 4 (Template) to inspect it; e edits, v validates.
  4. Press 7 (Build Center), choose a phase (default pkg) and press Enter or b.
  5. On failure VoidForge opens Diagnostics (8) with log evidence;
     :diagnose last re-runs the analysis on the latest build.

SCREENS (keys 1..9 and 0)
  1 Dashboard    Host, resources, toolchain and recent build activity.
  2 Workspaces   Registered repositories and details.
  3 Packages     Browse srcpkgs; u checks upstream, b builds, e edits.
  4 Template     Parsed variables, raw template, validation.
                 Buttons: Edit template · Validate template.
  5 Dependencies depends / makedepends / hostmakedepends / checkdepends;
                 :deps cycles opens cycle findings in Diagnostics.
  6 Patches      List and preview patches; buttons Apply patch · Revert patch.
  7 Build Center Phases, live log, history and built .xbps outputs.
  8 Diagnostics  Evidence-based findings from validation, cycles or logs.
  9 Git & Repos  Working tree changes, diff, branch/remotes, Status/Diff/Stage.
  0 Settings     Theme, jobs, editor, confirmations, installed checks.

GLOBAL KEYS
  Tab / Shift+Tab   focus next / previous panel
  Arrows or j / k   move selection or scroll text
  PgUp / PgDn       scroll by a page; Home / End jump
  Enter             activate selection / run highlighted phase / load build log
  Esc               close overlay or dismiss message
  :                 open command line (see Commands below)
  /                 filter packages
  Ctrl+K            command palette (type to filter, Enter to run)
  ? or F1           open or close this guide (scrollable)
  1..9, 0           jump straight to a screen
  e                 edit selected template (also works from Patches screen)
  v                 validate selected template
  b                 build selected package with highlighted phase
  x                 cancel active build
  u                 check upstream updates for selected package
  r                 rescan workspace data (templates, builds, .xbps outputs)
  t                 toggle dark/light theme while on Settings
  q / Ctrl+C        quit (asks before quitting during an active build)

MOUSE
  Wheel scrolls the panel under the pointer. Click screens, tabs, list
  rows, palette entries and buttons to activate them.

COMMANDS
  :help | :?                         open this guide
  :view <screen>                     dashboard|workspaces|packages|template|
                                     dependencies|patches|build|diagnostics|git|settings
  :settings                          open Settings
  :theme [dark|light|toggle]         change theme (no argument toggles)
  :jobs <1-64>                       parallel jobs passed to xbps-src
  :editor <command>                  external editor command (saved in database)
  :confirm [on|off]                  confirm destructive actions (no arg toggles)
  :check-installed [on|off]          check installed packages via xbps-query
  :filter <text>                     filter package list (empty text clears)
  :clear                             clear the status message
  :workspace add <path>              register local void-packages tree
  :workspace clone <url> [name]      clone into ~/<name> and register it
  :workspace use <name|path>         switch active workspace
  :workspace validate                validate tree (opens Diagnostics)
  :workspace refresh                 update branch/remotes/validity and rescan
  :workspace remove <name>           remove database entry (files stay on disk)
  :pkg list                          open Packages
  :pkg new <name>                    create template skeleton
  :pkg duplicate <src> <dst>         copy package directory, rewrite pkgname
  :pkg rename <old> <new>            move directory, rewrite pkgname
  :pkg open <name>                   select package and open Template
  :template edit | validate          edit or statically validate template
  :deps | :deps cycles               dependency view or cycle analysis
  :patch list                        open Patches
  :patch new <name>.patch            create draft patch for selected package
  :patch from-git <name>.patch [file]
                                     save git diff (workspace or extracted source)
                                     as patch; optional file limits the diff
  :patch apply|revert <name.patch>   apply/reverse patch with backups
  :patch remove <name.patch>         delete patch from srcpkgs/<pkg>/patches
  :build                             open Build Center
  :build <phase> [pkg]               bootstrap|binary-bootstrap|fetch|extract|
                                     patch|configure|build|check|install|pkg|clean
  :build logs [index]                load up to 5000 lines of a stored build log
                                     (index 0 is the newest build)
  :build cancel                      terminate the active build process group
  :source verify                     verify local distfile checksums
  :source download [index]           download a distfile with curl
  :source extract [filename]         extract archive into builddir
  :source github <url>               show latest GitHub release/tag
  :diagnose last|<id>                analyze a stored build log
  :git status | diff                 load a background snapshot, open Git screen
  :git stage|unstage <path>          stage / unstage a path
  :git commit <message...>           commit staged changes
  :git branch | tag                  list branches or tags
  :git checkout <branch>             switch branch (rescans workspace)
  :git branch-new <name>             create and switch to a new branch
  :git fetch [remote]                fetch remote (default: tracked, origin,
                                     upstream, then fork)
  :git pull [remote] [branch]        fetch and merge into the current branch
  :git push [remote] [branch]        push changes (default prefers fork remote)
  :release list                      list .xbps archives under hostdir/binpkgs
                                     (recursively, including subdirectories)
  :release index                     run xbps-rindex -a -f per output directory
  :release info <name>               query package metadata with xbps-query
  :update check [name]               compare template with upstream GitHub
  :update open                       open package GitHub page in browser
  :quit | :q                         exit VoidForge

WORKFLOWS
  New package
    :pkg new foo -> screen 4 -> e -> fill template -> v -> :pkg open foo
  Build and inspect
    screen 3 select package -> screen 7 -> choose phase (default pkg) -> Enter/b
    Failed builds jump to Diagnostics (8); press Enter on a finding for evidence.
  Logs
    screen 7 focus History and press Enter to load a stored log (up to 5000 lines).
    Scrolling up pauses FOLLOW; End resumes tailing. The title shows E/W counts.
  Patches
    Edit extracted source (or workspace files), run :patch from-git fix.patch,
    then :patch apply fix.patch. Existing files are backed up before changes.
  Dependencies
    screen 5 lists every declared dependency with repo/installed markers;
    :deps cycles scans the whole workspace for possible runtime cycles.
  Updates
    screen 3 select package -> u; detail pane shows upstream status, latest
    version, homepage, GitHub link and checksum validity. :update open opens browser.
  Git and releases
    screen 9 or :git status loads changes/diff in the background; use buttons or
    :git stage <path>, :git commit <message>, :git push. Build pkg then use
    :release list, :release index and :release info <name>.

BUILD CENTER AND DIAGNOSTICS
  xbps-src runs as your user (never with sudo) with -j <jobs>. Logs stream live
  and keep the latest 5000 lines in memory; the full log is saved under the logs
  directory. Failed builds automatically open Diagnostics with cited evidence
  and line numbers. :template validate and :workspace validate place their
  findings on the same Diagnostics screen.

SETTINGS AND FILES
  Settings live in ~/.local/share/voidforge/voidforge.sqlite3
  ($XDG_DATA_HOME/voidforge when set). Editor priority: saved setting -> $EDITOR
  -> micro. Build logs are stored under the data directory's logs folder.
  VoidForge needs a real terminal (TTY) and is designed for Void Linux with
  xbps-src, xbps-query, xbps-rindex, git, curl, tar and patch installed.
  More documentation, including Persian guides, lives in README.md, READMEFA.md
  and the docs/ directory of the repository.
"#,
        version = crate::VERSION
    )
}

fn render_confirm(frame: &mut Frame, area: Rect, confirm: &crate::app::Confirm, theme: Theme) {
    let popup = centered(area, 60, 34);
    frame.render_widget(Clear, popup);
    let lines = vec![
        heading(&confirm.title, theme),
        Line::from(""),
        row("Detail", confirm.detail.clone(), theme),
        Line::from(""),
        row("Confirm", "Enter", theme),
        row("Cancel", "Esc", theme),
    ];
    frame.render_widget(
        Paragraph::new(Text::from(lines))
            .wrap(Wrap { trim: false })
            .block(
                Block::default()
                    .borders(Borders::ALL)
                    .title(" Confirmation ")
                    .style(Style::default().bg(theme.surface).fg(theme.text))
                    .border_style(Style::default().fg(theme.warning)),
            ),
        popup,
    );
}

fn render_palette(frame: &mut Frame, area: Rect, _app: &App, ui: &mut UiState, theme: Theme) {
    let popup = centered(area, 70, 60);
    frame.render_widget(Clear, popup);
    let chunks = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).split(popup);
    let input = {
        let (before, after) = ui.palette.query.split_at(ui.palette.cursor);
        format!(":{before}█{after}")
    };
    frame.render_widget(
        Paragraph::new(input).block(panel(" Command palette ", theme, true)),
        chunks[0],
    );

    let matches = palette_matches(&ui.palette.query);
    let items: Vec<ListItem> = matches
        .iter()
        .map(|index| {
            let (label, command) = PALETTE_COMMANDS[*index];
            ListItem::new(Line::from(vec![
                Span::styled(format!(" {label:<28}"), Style::default().fg(theme.text)),
                Span::styled(command, Style::default().fg(theme.muted)),
            ]))
        })
        .collect();
    let selected = ui.palette.selected.min(matches.len().saturating_sub(1));
    let offset = {
        let slot = &mut ui.lists.palette;
        slot.viewport = chunks[1].height.saturating_sub(2) as usize;
        slot.select(selected, matches.len());
        slot.state.offset()
    };
    let list = List::new(items)
        .block(panel(" Matching commands ", theme, false))
        .highlight_style(Style::default().bg(theme.selection).fg(theme.primary));
    frame.render_stateful_widget(list, chunks[1], &mut ui.lists.palette.state);
    let inner = Block::default().borders(Borders::ALL).inner(chunks[1]);
    ui.mouse.push(chunks[1], HitId::Panel(PanelId::Palette));
    for index in offset..(offset + inner.height as usize).min(matches.len()) {
        let y = inner.y + (index - offset) as u16;
        ui.mouse.push(
            Rect::new(inner.x, y, inner.width, 1),
            HitId::PaletteItem(index),
        );
    }
}

// ---- Reusable pieces -----------------------------------------------------

/// The data a list panel needs in addition to its position and identity.
/// Bundling it keeps `render_list_panel` within a readable argument count.
struct ListContent<'a> {
    items: Vec<ListItem<'a>>,
    selected: Option<usize>,
}

fn render_list_panel(
    frame: &mut Frame,
    area: Rect,
    ui: &mut UiState,
    id: PanelId,
    title: &str,
    content: ListContent<'_>,
    theme: Theme,
) {
    let selectable = content.selected.is_some();
    let focused = ui.focus.is_focused(id);
    let block = panel(title, theme, focused);
    let inner = block.inner(area);
    let count = content.items.len();
    let offset = {
        let slot = slot_mut(&mut ui.lists, id);
        slot.viewport = inner.height as usize;
        if selectable {
            slot.select(content.selected.unwrap_or(0), count);
        }
        slot.state.offset()
    };
    let widget = List::new(content.items)
        .block(block)
        .highlight_style(
            Style::default()
                .bg(theme.selection)
                .fg(theme.primary)
                .add_modifier(Modifier::BOLD),
        )
        .highlight_symbol(if selectable { "▸ " } else { "  " });
    frame.render_stateful_widget(widget, area, &mut slot_mut(&mut ui.lists, id).state);
    ui.mouse.push(inner, HitId::Panel(id));
    if selectable {
        let end = (offset + inner.height as usize).min(count);
        for index in offset..end {
            let y = inner.y + (index - offset) as u16;
            ui.mouse.push(
                Rect::new(inner.x, y, inner.width, 1),
                HitId::ListItem { panel: id, index },
            );
        }
    }
}

fn render_text_panel(
    frame: &mut Frame,
    area: Rect,
    ui: &mut UiState,
    id: PanelId,
    title: &str,
    text: &str,
    theme: Theme,
) {
    let focused = ui.focus.is_focused(id);
    let block = panel(title, theme, focused);
    let inner = block.inner(area);
    let state = text_state_mut(&mut ui.text, id);
    state.viewport = inner.height as usize;
    let (_, rows) = state.visible(text, inner.width as usize);
    let lines: Vec<Line> = rows
        .iter()
        .map(|row| styled_text_line(row, theme))
        .collect();
    frame.render_widget(Paragraph::new(Text::from(lines)).block(block), area);
    ui.mouse.push(inner, HitId::Panel(id));
}

fn render_button_row(
    frame: &mut Frame,
    area: Rect,
    ui: &mut UiState,
    buttons: &[(&str, ButtonId, bool)],
    theme: Theme,
) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let widths: Vec<Constraint> = buttons
        .iter()
        .map(|(label, _, _)| Constraint::Length(label.len() as u16 + 4))
        .collect();
    let columns = Layout::horizontal(widths).split(area);
    for ((label, id, enabled), column) in buttons.iter().zip(columns.iter()) {
        let style = if *enabled {
            Style::default()
                .fg(theme.primary)
                .bg(theme.surface_alt)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::default().fg(theme.muted).bg(theme.surface)
        };
        frame.render_widget(Paragraph::new(format!("[ {label} ]")).style(style), *column);
        ui.mouse.push(*column, HitId::Button(*id));
    }
}

fn slot_mut(lists: &mut Lists, id: PanelId) -> &mut ListSlot {
    match id {
        PanelId::Sidebar => &mut lists.sidebar,
        PanelId::WorkspaceList => &mut lists.workspaces,
        PanelId::PackageList => &mut lists.packages,
        PanelId::TemplateVars => &mut lists.template_vars,
        PanelId::DependencyList => &mut lists.dependencies,
        PanelId::PatchList => &mut lists.patches,
        PanelId::BuildPhases => &mut lists.build_ops,
        PanelId::BuildHistory => &mut lists.build_history,
        PanelId::BuildOutputs => &mut lists.outputs,
        PanelId::DiagnosticList => &mut lists.diagnostics,
        PanelId::GitChanges => &mut lists.git_changes,
        PanelId::DashboardTools => &mut lists.tools,
        PanelId::DashboardActivity => &mut lists.activity,
        PanelId::Palette => &mut lists.palette,
        _ => unreachable!("not a list panel"),
    }
}

fn text_state_mut(states: &mut TextStates, id: PanelId) -> &mut ScrollState {
    match id {
        PanelId::DashboardHost => &mut states.dashboard_host,
        PanelId::WorkspaceDetail => &mut states.workspace_detail,
        PanelId::PackageDetail => &mut states.package_detail,
        PanelId::TemplateRaw => &mut states.template_raw,
        PanelId::TemplateValidation => &mut states.template_validation,
        PanelId::PatchPreview => &mut states.patch_preview,
        PanelId::DiagnosticDetail => &mut states.diagnostic_detail,
        PanelId::GitSummary => &mut states.git_summary,
        PanelId::GitDiff => &mut states.git_diff,
        PanelId::Settings => &mut states.settings,
        _ => unreachable!("not a text panel"),
    }
}

fn panel(title: &str, theme: Theme, focused: bool) -> Block<'static> {
    Block::default()
        .borders(Borders::ALL)
        .title(title.to_string())
        .style(Style::default().bg(theme.surface).fg(theme.text))
        .border_style(Style::default().fg(if focused {
            theme.border_focus
        } else {
            theme.border
        }))
}

fn row(key: &str, value: impl Into<String>, theme: Theme) -> Line<'static> {
    Line::from(vec![
        Span::styled(format!("{key:<16}"), Style::default().fg(theme.muted)),
        Span::styled(value.into(), Style::default().fg(theme.text)),
    ])
}

fn heading(title: &str, theme: Theme) -> Line<'static> {
    Line::from(Span::styled(
        title.to_string(),
        Style::default()
            .fg(theme.primary)
            .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
    ))
}

fn styled_text_line(row: &str, theme: Theme) -> Line<'static> {
    let lower = row.to_ascii_lowercase();
    let color = if lower.contains("error") || lower.contains("fatal") {
        theme.error
    } else if lower.contains("warning") || lower.contains("warn:") {
        theme.warning
    } else if lower.contains("=> ok") || lower.contains("success") {
        theme.success
    } else {
        theme.text
    };
    Line::from(Span::styled(row.to_string(), Style::default().fg(color)))
}

fn log_style(kind: LogKind, theme: Theme) -> Style {
    let color = match kind {
        LogKind::Error => theme.error,
        LogKind::Warning => theme.warning,
        LogKind::Success => theme.success,
        LogKind::Info => theme.accent,
        LogKind::Normal => theme.text,
    };
    Style::default().fg(color)
}

fn centered(area: Rect, width_pct: u16, height_pct: u16) -> Rect {
    let vertical = Layout::vertical([
        Constraint::Percentage((100 - height_pct) / 2),
        Constraint::Percentage(height_pct),
        Constraint::Percentage((100 - height_pct) / 2),
    ])
    .split(area);
    Layout::horizontal([
        Constraint::Percentage((100 - width_pct) / 2),
        Constraint::Percentage(width_pct),
        Constraint::Percentage((100 - width_pct) / 2),
    ])
    .split(vertical[1])[1]
}

fn status_color(status: &str, theme: Theme) -> ratatui::style::Color {
    match status {
        "success" | "ok" => theme.success,
        "failed" | "error" => theme.error,
        "running" | "queued" => theme.warning,
        _ => theme.muted,
    }
}

fn severity_color(severity: Severity, theme: Theme) -> ratatui::style::Color {
    match severity {
        Severity::Error => theme.error,
        Severity::Warning => theme.warning,
        Severity::Info => theme.primary,
    }
}

fn severity_mark(severity: Severity) -> &'static str {
    match severity {
        Severity::Error => "[E]",
        Severity::Warning => "[W]",
        Severity::Info => "[I]",
    }
}

fn ratio_u64(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        (used as f64 / total as f64).clamp(0.0, 1.0)
    }
}

fn human_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KiB", "MiB", "GiB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{} {}", bytes, UNITS[unit])
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

fn truncate(value: &str, max: usize) -> String {
    if max == 0 {
        return String::new();
    }
    if value.chars().count() <= max {
        value.to_string()
    } else {
        let text: String = value.chars().take(max.saturating_sub(1)).collect();
        format!("{}…", text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::backend::TestBackend;
    use ratatui::Terminal;

    fn render_at(app: &App, ui: &mut UiState, width: u16, height: u16) {
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).unwrap();
        terminal.draw(|frame| render(frame, app, ui)).unwrap();
    }

    #[test]
    fn renders_every_screen_at_small_standard_and_large_sizes() {
        let mut app = App::test_new();
        for screen in Screen::ALL {
            for (width, height) in [(40, 15), (80, 24), (120, 40), (200, 60)] {
                let mut ui = UiState::new(screen);
                app.switch_screen_for_test(screen);
                render_at(&app, &mut ui, width, height);
            }
        }
    }

    #[test]
    fn build_log_follow_indicator_reflects_state() {
        let mut app = App::test_new();
        app.build_logs = (0..50).map(|i| format!("line {i}")).collect();
        app.build_log_revision = 1;
        app.switch_screen_for_test(Screen::BuildCenter);
        let mut ui = UiState::new(Screen::BuildCenter);
        render_at(&app, &mut ui, 100, 30);
        assert!(ui.build_log.follow);
        ui.build_log.scroll(-1);
        render_at(&app, &mut ui, 100, 30);
        assert!(!ui.build_log.follow);
        ui.build_log.end();
        render_at(&app, &mut ui, 100, 30);
        assert!(ui.build_log.follow);
    }

    #[test]
    fn help_overlay_captures_mouse_regions() {
        let mut app = App::test_new();
        app.help = true;
        let mut ui = UiState::new(app.screen);
        render_at(&app, &mut ui, 100, 30);
        assert!(!ui.mouse.regions.is_empty());
        assert!(ui
            .mouse
            .regions
            .iter()
            .all(|region| matches!(region.id, HitId::Panel(PanelId::Help))));
    }

    #[test]
    fn template_and_patch_screens_expose_action_buttons() {
        let mut app = App::test_new();
        app.switch_screen_for_test(Screen::Template);
        let mut ui = UiState::new(Screen::Template);
        render_at(&app, &mut ui, 120, 40);
        assert!(ui
            .mouse
            .regions
            .iter()
            .any(|region| region.id == HitId::Button(ButtonId::EditTemplate)));
        assert!(ui
            .mouse
            .regions
            .iter()
            .any(|region| region.id == HitId::Button(ButtonId::ValidateTemplate)));

        app.switch_screen_for_test(Screen::Patches);
        let mut ui = UiState::new(Screen::Patches);
        render_at(&app, &mut ui, 120, 40);
        assert!(ui
            .mouse
            .regions
            .iter()
            .any(|region| region.id == HitId::Button(ButtonId::ApplyPatch)));
        assert!(ui
            .mouse
            .regions
            .iter()
            .any(|region| region.id == HitId::Button(ButtonId::RevertPatch)));
    }

    #[test]
    fn help_text_covers_version_two_features() {
        let help = help_text();
        assert!(help.contains(&format!("VoidForge {}", crate::VERSION)));
        for needle in [
            "F1",
            "Edit template",
            "Apply patch",
            ":confirm",
            ":check-installed",
            ":patch from-git",
            ":workspace clone",
            ":theme [dark|light|toggle]",
            ":build logs",
            "branch-new",
            "hostdir/binpkgs",
            "5000",
        ] {
            assert!(help.contains(needle), "help missing {needle}");
        }
    }
}
