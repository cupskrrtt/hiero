//! Drawing the workspace screen: sleek minimal sidebar, top tab bar, pane area,
//! segmented bottom bar, floating prefix cheat sheet, and dialogs.

use crate::theme::Theme;
use crate::widgets::{dim_backdrop, draw_input, draw_multiline, draw_vt};
use crate::workspace::WsStatus;
use crate::ws_app::{ConfirmKind, Dialog, Focus, Form, InboxState, Row, WsApp, format_elapsed, now_ms};
use hc_client::AgentState;
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap};

/// Default sidebar width, compact live rail width, and the range `<` `>` keep it in.
pub const SIDEBAR_W: u16 = 26;
pub const RAIL_W: u16 = 4;
pub const SIDEBAR_MIN: u16 = 16;
pub const SIDEBAR_MAX: u16 = 60;

/// Braille spinner frames for live working agents.
const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

pub struct Areas {
    pub banner: Rect,
    /// The tabs bar, one line.
    pub tabs: Rect,
    /// Where the panes of the active tab go.
    pub panes: Rect,
    /// Overlay bottom row (drawn only in prefix, copy, sidebar, or flash states).
    pub bottom: Rect,
}

/// `sidebar` is the reserved width beside panes (0 hidden, `RAIL_W` in rail mode,
/// or `sidebar_w` when pinned). The bottom bar overlays row `height - 1` only when
/// needed so normal coding mode reclaims the full bottom row with zero resize churn.
pub fn areas(area: Rect, banner: bool, sidebar: u16) -> Areas {
    let [banner_row, body] =
        Layout::vertical([Constraint::Length(banner as u16), Constraint::Min(2)]).areas(area);
    let sb = if sidebar == 0 { 0 } else { sidebar.min(area.width / 2) };
    let [_sidebar, work] = Layout::horizontal([Constraint::Length(sb), Constraint::Min(1)]).areas(body);
    let [tabs, panes] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(work);
    let bottom = Rect::new(area.x, area.y + area.height.saturating_sub(1), area.width, u16::from(area.height > 0));
    Areas { banner: banner_row, tabs, panes, bottom }
}

/// Rectangle for the sidebar or its expanded overlay drawer.
pub fn sidebar_rect(area: Rect, banner: bool, width: u16) -> Rect {
    if width == 0 {
        return Rect::default();
    }
    let y = area.y.saturating_add(u16::from(banner));
    let h = area.height.saturating_sub(u16::from(banner));
    let w = width.min(area.width / 2);
    Rect::new(area.x, y, w, h)
}

/// One display row in the sidebar or compact rail.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarEntry {
    Row(Row),
    /// Visual separator between project groups.
    Separator,
}

/// Visual entries of the sidebar: projects, their visible workspaces, and a
/// separator between consecutive projects. Shared by drawing and mouse hit-testing.
pub fn sidebar_entries(app: &WsApp) -> Vec<SidebarEntry> {
    let mut out = Vec::new();
    for (pi, p) in app.doc.projects.iter().enumerate() {
        if pi > 0 {
            out.push(SidebarEntry::Separator);
        }
        out.push(SidebarEntry::Row(Row::Project(p.id.clone())));
        if !p.collapsed {
            out.extend(p.workspaces.iter().map(|w| SidebarEntry::Row(Row::Workspace(w.id.clone()))));
        }
    }
    out
}

/// The rows of the sidebar list: inside the 4-sided card when inflated,
/// or below the 1-line header & left of the right divider when deflated to the rail.
pub fn sidebar_inner(area: Rect) -> Rect {
    if area.width <= RAIL_W {
        Rect::new(area.x, area.y.saturating_add(1), area.width.saturating_sub(1), area.height.saturating_sub(1))
    } else {
        Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        )
    }
}

/// The first row shown: the list scrolls just enough to keep the cursor in view.
pub fn sidebar_top(cursor: usize, height: usize) -> usize {
    (cursor + 1).saturating_sub(height)
}

/// Whether a tab should display a status indicator dot.
fn tab_shows_dot(s: WsStatus) -> bool {
    matches!(s, WsStatus::Attention | WsStatus::Working | WsStatus::Done)
}

/// Width of the left breadcrumb in the tab bar (shown when sidebar is hidden or in compact rail mode).
fn breadcrumb_width(app: &WsApp) -> u16 {
    if app.sidebar_cols() > RAIL_W {
        return 0;
    }
    let Some((p, w)) = app.open_names() else { return 0 };
    Span::raw(format!(" {p} › {w}  │")).width() as u16
}

/// The label width of one tab cell (matching [`draw_tabs`]).
fn tab_cell_width(i: usize, name: &str, status: WsStatus) -> u16 {
    let base = format!(" {} {} ", i + 1, name);
    let extra = if tab_shows_dot(status) { 2 } else { 0 };
    Span::raw(base).width() as u16 + extra
}

/// Right-side cockpit ticker (live working spinner, attention alert, hidden panes, zoom).
fn tab_right_spans(app: &WsApp, active: &crate::workspace::Tab, theme: &Theme) -> Vec<Span<'static>> {
    let mut right: Vec<Span<'static>> = Vec::new();
    let (working, _, _) = app.status_counts();
    if working > 0 {
        let spin = SPINNER[app.anim_frame % SPINNER.len()];
        right.push(Span::styled(
            format!(" {spin} {working} "),
            Style::new().fg(theme.warning).bg(theme.bar_bg).bold(),
        ));
    }
    if let Some((p, w, extra)) = app.attention_summary() {
        let more = if extra > 0 { format!(" +{extra}") } else { String::new() };
        right.push(Span::styled(
            format!(" ◐ {p} › {w}{more} "),
            Style::new().bg(theme.surface).fg(theme.error).bold(),
        ));
        right.push(Span::styled(" ", theme.bar_style()));
    }
    if !active.hidden.is_empty() {
        right.push(Span::styled(format!(" {} hidden ", active.hidden.len()), theme.chip_style()));
        right.push(Span::styled(" ", theme.bar_style()));
    }
    if app.zoomed() {
        let panes = active.layout.panes();
        let idx = panes.iter().position(|p| p.id == active.focus).map(|i| i + 1).unwrap_or(1);
        right.push(Span::styled(
            format!(" zoom {idx}/{} ", panes.len()),
            Style::new().bg(theme.surface).fg(theme.warning).bold(),
        ));
        right.push(Span::styled(" ", theme.bar_style()));
    }
    right
}

/// Which slice `start..end` of tabs fits in the tab strip, keeping the active tab visible.
struct TabWindow {
    start: usize,
    end: usize,
    left_overflow: bool,
    right_overflow: bool,
    widths: Vec<u16>,
}

fn tab_window(app: &WsApp, bar_w: u16) -> Option<TabWindow> {
    let (w, active) = app.active()?;
    let widths: Vec<u16> = w.tabs.iter().enumerate().map(|(i, t)| tab_cell_width(i, &t.name, app.tab_status(t))).collect();
    let active_idx = w.tabs.iter().position(|t| t.id == active.id).unwrap_or(0);
    let right_w: u16 = tab_right_spans(app, active, &Theme::default()).iter().map(|s| s.width() as u16).sum();
    let bc_w = breadcrumb_width(app);
    // Available columns for the tab strip itself (excluding leading space + right metadata).
    let avail = bar_w.saturating_sub(bc_w + right_w + 1);
    let total_w: u16 = widths.iter().map(|&cw| cw + 1).sum();
    if total_w <= avail || widths.is_empty() {
        return Some(TabWindow { start: 0, end: widths.len(), left_overflow: false, right_overflow: false, widths });
    }
    // Expand around active_idx while reserving space for `‹ ` (2) / `› ` (2) when overflowing.
    let mut start = active_idx;
    let mut end = active_idx + 1;
    let mut used = widths[active_idx] + 1;
    loop {
        let mut grew = false;
        if end < widths.len() {
            let need_left = if start > 0 { 2 } else { 0 };
            let need_right = if end + 1 < widths.len() { 2 } else { 0 };
            if used + widths[end] + 1 + need_left + need_right <= avail {
                used += widths[end] + 1;
                end += 1;
                grew = true;
            }
        }
        if start > 0 {
            let need_left = if start - 1 > 0 { 2 } else { 0 };
            let need_right = if end < widths.len() { 2 } else { 0 };
            if used + widths[start - 1] + 1 + need_left + need_right <= avail {
                start -= 1;
                used += widths[start] + 1;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    Some(TabWindow { start, end, left_overflow: start > 0, right_overflow: end < widths.len(), widths })
}

/// Where each tab sits in the tabs bar: `(first column, width)`, relative to
/// the bar's left edge. Off-screen tabs have `(0, 0)`. Matches [`draw_tabs`]
/// exactly for mouse hit-testing.
pub fn tab_cells(app: &WsApp) -> Vec<(u16, u16)> {
    let bar_w = areas(app.screen_rect(), app.disconnected.is_some(), app.sidebar_cols()).tabs.width;
    let Some(win) = tab_window(app, bar_w) else { return Vec::new() };
    let mut cells = vec![(0, 0); win.widths.len()];
    let mut x = breadcrumb_width(app).saturating_add(1);
    if win.left_overflow {
        x = x.saturating_add(2);
    }
    for (cell, &width) in cells[win.start..win.end].iter_mut().zip(&win.widths[win.start..win.end]) {
        *cell = (x, width);
        x = x.saturating_add(width + 1);
    }
    cells
}

fn dot(s: WsStatus, frame: usize, theme: &Theme) -> Span<'static> {
    match s {
        WsStatus::Attention => Span::styled("◐", Style::new().fg(theme.error).bold()),
        WsStatus::Working => Span::styled(SPINNER[frame % SPINNER.len()], Style::new().fg(theme.warning).bold()),
        WsStatus::Done => Span::styled("✓", Style::new().fg(theme.success)),
        WsStatus::Idle => Span::styled("○", theme.muted_style()),
        WsStatus::None => Span::styled("·", theme.muted_style()),
    }
}

/// Whether the contextual overlay bottom bar should be shown right now.
fn show_bottom(app: &WsApp) -> bool {
    app.armed || app.copy.is_some() || app.focus == Focus::Sidebar || app.current_flash().is_some()
}

pub fn draw(f: &mut Frame, app: &WsApp, theme: &Theme) {
    let banner = app.disconnected.is_some();
    let a = areas(f.area(), banner, app.sidebar_cols());
    if let Some(err) = &app.disconnected {
        let msg = if app.connected_once {
            format!(" ✗ lost herdr-core: {err} — reconnecting… ")
        } else {
            format!(" ✗ can't reach herdr-core: {err} — is it running? (hc server status) ")
        };
        f.render_widget(Paragraph::new(msg).style(theme.banner_error()), a.banner);
    }
    draw_tabs(f, app, a.tabs, theme);
    draw_panes(f, app, a.panes, theme);
    // Draw sidebar after panes so rail-mode overlay drawer floats cleanly over panes.
    let drawer_w = app.sidebar_drawer_cols();
    if drawer_w > 0 {
        let sb_rect = sidebar_rect(f.area(), banner, drawer_w);
        if app.sidebar_rail && app.focus != Focus::Sidebar {
            draw_rail(f, app, sb_rect, theme);
        } else {
            if app.sidebar_rail {
                f.render_widget(Clear, sb_rect);
            }
            draw_sidebar(f, app, sb_rect, theme);
        }
    }
    if show_bottom(app) && a.bottom.height > 0 {
        f.render_widget(Clear, a.bottom);
        draw_bottom(f, app, a.bottom, theme);
    }
    if app.armed && app.dialog.is_none() {
        draw_prefix_sheet(f, f.area(), &app.prefix.label(), theme);
    }
    match &app.dialog {
        Some(Dialog::Help(top)) => draw_help(f, f.area(), &app.prefix.label(), *top, theme),
        Some(Dialog::Form(form)) => draw_form(f, form, f.area(), theme),
        Some(Dialog::Confirm { kind, message }) => draw_confirm(f, f.area(), kind, message, theme),
        Some(Dialog::Theme { index, .. }) => draw_theme_picker(f, f.area(), *index, theme),
        Some(Dialog::Inbox(inbox)) => draw_inbox(f, app, inbox, f.area(), theme),
        None => {}
    }
}

/// Truncate `s` to fit within `max_w` display columns, appending `…` if cut.
fn truncate_end(s: &str, max_w: usize) -> String {
    use unicode_width::{UnicodeWidthChar as _, UnicodeWidthStr as _};
    if max_w == 0 {
        return String::new();
    }
    if s.width() <= max_w {
        return s.to_string();
    }
    if max_w == 1 {
        return "…".into();
    }
    let mut out = String::new();
    let mut w = 0;
    for ch in s.chars() {
        let cw = ch.width().unwrap_or(0);
        if w + cw + 1 > max_w {
            break;
        }
        out.push(ch);
        w += cw;
    }
    out.push('…');
    out
}

/// Center `lines` vertically inside `area`.
fn draw_centered(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let h = (lines.len() as u16).min(area.height);
    let y = area.y + area.height.saturating_sub(h) / 2;
    let r = Rect::new(area.x, y, area.width, h);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).wrap(Wrap { trim: false }), r);
}

/// Compact 4-column segmented live rail: recessed surface, project initials,
/// `───┤` project separators, and animated workspace status spinners.
fn draw_rail(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    f.render_widget(Paragraph::new("").style(theme.bar_style()), area);
    let divider = Block::new()
        .borders(Borders::RIGHT)
        .border_style(theme.divider_style(false).bg(theme.bar_bg));
    f.render_widget(divider, area);

    let content_w = area.width.saturating_sub(1);
    if content_w == 0 {
        return;
    }

    // Row 0: compact connection dot aligned with the cockpit top bar.
    let header_area = Rect::new(area.x, area.y, content_w, 1);
    let conn_color = if app.disconnected.is_some() { theme.error } else { theme.success };
    let header = Line::from(vec![
        Span::styled(" ", theme.bar_style()),
        Span::styled("●", Style::new().fg(conn_color).bg(theme.bar_bg)),
        Span::styled(" ", theme.bar_style()),
    ]);
    f.render_widget(Paragraph::new(header).style(theme.bar_style()), header_area);

    let inner = sidebar_inner(area);
    let entries = sidebar_entries(app);
    if entries.is_empty() {
        return;
    }
    let open_proj = app.open.as_deref().and_then(|id| app.doc.workspace(id)).map(|(p, _)| p.id.as_str());
    let cursor = entries
        .iter()
        .position(|e| matches!(e, SidebarEntry::Row(r) if r.id() == app.sel))
        .unwrap_or(0);
    let h = inner.height as usize;
    let top = sidebar_top(cursor, h);
    let divider_x = area.x + area.width - 1;
    let sep_style = Style::new().fg(theme.border).bg(theme.bar_bg);

    for (i, entry) in entries.iter().enumerate().skip(top).take(h) {
        let y = inner.y + (i - top) as u16;
        let r = Rect::new(inner.x, y, inner.width, 1);
        match entry {
            SidebarEntry::Separator => {
                let rule = "─".repeat(inner.width as usize);
                f.render_widget(Paragraph::new(Span::styled(rule, sep_style)), r);
                if let Some(cell) = f.buffer_mut().cell_mut((divider_x, y)) {
                    cell.set_symbol("┤");
                    cell.set_style(sep_style);
                }
            }
            SidebarEntry::Row(Row::Project(id)) => {
                let Some(p) = app.doc.project(id) else { continue };
                let active_proj = open_proj == Some(id.as_str());
                let initial = p
                    .name
                    .chars()
                    .next()
                    .map(|c| c.to_ascii_uppercase().to_string())
                    .unwrap_or_else(|| "?".into());
                let style = if active_proj {
                    Style::new().fg(theme.accent).bg(theme.bar_bg).bold()
                } else {
                    theme.bar_muted().bold()
                };
                let line = if p.collapsed {
                    let st = app.project_status(id);
                    if st != WsStatus::None {
                        let d = dot(st, app.anim_frame, theme);
                        Line::from(vec![Span::styled(" ", theme.bar_style()), Span::styled(d.content, d.style.bg(theme.bar_bg))])
                    } else {
                        Line::from(vec![Span::styled(" ", theme.bar_style()), Span::styled(initial, style)])
                    }
                } else {
                    Line::from(vec![Span::styled(" ", theme.bar_style()), Span::styled(initial, style)])
                };
                f.render_widget(Paragraph::new(line).style(theme.bar_style()), r);
            }
            SidebarEntry::Row(Row::Workspace(id)) => {
                let open = app.open.as_deref() == Some(id.as_str());
                let st = app.ws_status(id);
                let bg = if open { theme.surface } else { theme.bar_bg };
                let mark = if open {
                    Span::styled("▎", Style::new().fg(theme.accent).bg(bg))
                } else {
                    Span::styled(" ", Style::new().bg(bg))
                };
                let d = dot(st, app.anim_frame, theme);
                let line = Line::from(vec![mark, Span::styled(d.content, d.style.bg(bg)), Span::styled(" ", Style::new().bg(bg))]);
                f.render_widget(Paragraph::new(line).style(Style::new().bg(bg)), r);
            }
        }
    }
    draw_sidebar_scrollbar(f, entries.len(), top, area, inner, false, theme);
}

/// Inflated project & workspace switcher: full 4-sided rounded card with tree rails
/// and a joined bottom `├─ panes ─┤` drawer.
fn draw_sidebar(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    if area.width < 4 || area.height < 3 {
        return;
    }
    let focused = app.focus == Focus::Sidebar && app.dialog.is_none();
    let border_style = theme.divider_style(focused);
    let title_style = if focused {
        Style::new().fg(theme.accent).bold()
    } else {
        Style::new().fg(theme.text).bold()
    };
    let mode_tag = if app.sidebar_rail { " RAIL " } else { " PIN " };
    let conn = if app.disconnected.is_some() {
        Span::styled("○ ", Style::new().fg(theme.error))
    } else {
        Span::styled("● ", Style::new().fg(theme.success))
    };

    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(border_style)
        .title_top(Line::from(Span::styled(" HIERO ", title_style)))
        .title_top(Line::from(vec![Span::styled(mode_tag, theme.muted_style()), conn]).right_aligned());
    let inner = block.inner(area);
    f.render_widget(block, area);

    // Reserve bottom drawer for active tab's live panes when space permits.
    let active_panes: Vec<(String, WsStatus, bool)> = app
        .active()
        .map(|(_, tab)| {
            tab.layout
                .panes()
                .into_iter()
                .map(|p| {
                    let label = p.name.as_deref().or(p.command.as_deref()).unwrap_or("shell").to_string();
                    (label, app.pane_status(&p.id), p.id == tab.focus)
                })
                .collect()
        })
        .unwrap_or_default();
    let pane_section_h = if !active_panes.is_empty() && inner.height >= 9 {
        (active_panes.len() as u16 + 1).min(inner.height / 3).max(2)
    } else {
        0
    };
    let list_area = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(pane_section_h));
    let panes_section = Rect::new(inner.x, inner.y + list_area.height, inner.width, pane_section_h);

    let entries = sidebar_entries(app);
    if entries.is_empty() {
        draw_centered(
            f,
            list_area,
            vec![
                Line::from(Span::styled("no projects yet", theme.muted_style())),
                Line::from(vec![
                    Span::styled("press ", theme.muted_style()),
                    Span::styled("A", theme.keycap()),
                    Span::styled(" to add one", theme.muted_style()),
                ]),
            ],
        );
        return;
    }
    let open_proj = app.open.as_deref().and_then(|id| app.doc.workspace(id)).map(|(p, _)| p.id.as_str());
    let cursor = entries
        .iter()
        .position(|e| matches!(e, SidebarEntry::Row(r) if r.id() == app.sel))
        .unwrap_or(0);
    let h = list_area.height as usize;
    let top = sidebar_top(cursor, h);
    let max_w = list_area.width as usize;

    for (i, entry) in entries.iter().enumerate().skip(top).take(h) {
        let y = list_area.y + (i - top) as u16;
        let r = Rect::new(list_area.x, y, list_area.width, 1);
        match entry {
            SidebarEntry::Separator => {
                // Clean breathing row between project groups.
            }
            SidebarEntry::Row(row) => {
                let is_cursor = i == cursor && focused;
                let (line, row_bg) = match row {
                    Row::Project(id) => {
                        let Some(p) = app.doc.project(id) else { continue };
                        let active_proj = open_proj == Some(id.as_str());
                        let suffix = if p.collapsed {
                            let count = p.workspaces.len();
                            let st = app.project_status(id);
                            let mut s = Vec::new();
                            if count > 0 {
                                s.push(Span::styled(format!(" {count}"), theme.muted_style()));
                            }
                            if st != WsStatus::None {
                                s.push(Span::raw(" "));
                                s.push(dot(st, app.anim_frame, theme));
                            }
                            s
                        } else {
                            Vec::new()
                        };
                        let suffix_w: usize = suffix.iter().map(|s| s.width()).sum();
                        let name_budget = max_w.saturating_sub(3 + suffix_w);
                        let arrow_style = if active_proj { Style::new().fg(theme.accent) } else { theme.muted_style() };
                        let mut spans = vec![
                            Span::styled(if p.collapsed { " ▸ " } else { " ▾ " }, arrow_style),
                            Span::styled(truncate_end(&p.name, name_budget), Style::new().fg(theme.text).bold()),
                        ];
                        spans.extend(suffix);
                        (Line::from(spans), None)
                    }
                    Row::Workspace(id) => {
                        let Some((proj, w)) = app.doc.workspace(id) else { continue };
                        let is_last = proj.workspaces.last().is_some_and(|last| last.id == w.id);
                        let open = app.open.as_deref() == Some(id.as_str());
                        let branch = if is_last { " └ " } else { " ├ " };
                        let mark = if open { Span::styled("▎", Style::new().fg(theme.accent)) } else { Span::raw(" ") };
                        // 3 (branch) + 1 (mark) + 1 (dot) + 1 (space) = 6 cols prefix
                        let name_text = truncate_end(&w.name, max_w.saturating_sub(6));
                        let name = if open {
                            Span::styled(name_text, Style::new().fg(theme.text).bold())
                        } else if is_cursor {
                            Span::styled(name_text, Style::new().fg(theme.text))
                        } else {
                            Span::styled(name_text, theme.muted_style())
                        };
                        let bg = open.then_some(theme.bar_bg);
                        (
                            Line::from(vec![
                                Span::styled(branch, Style::new().fg(theme.border)),
                                mark,
                                dot(app.ws_status(id), app.anim_frame, theme),
                                Span::raw(" "),
                                name,
                            ]),
                            bg,
                        )
                    }
                };
                let style = if is_cursor {
                    theme.sidebar_cursor_style()
                } else if let Some(bg) = row_bg {
                    Style::new().bg(bg)
                } else {
                    Style::new()
                };
                if is_cursor || row_bg.is_some() {
                    f.render_widget(Clear, r);
                }
                f.render_widget(Paragraph::new(line).style(style), r);
            }
        }
    }
    draw_sidebar_scrollbar(f, entries.len(), top, area, list_area, focused, theme);

    // Joined `├─ panes ───┤` drawer at the bottom of the card.
    if pane_section_h >= 2 {
        let sep_y = panes_section.y;
        let hdr_w = panes_section.width as usize;
        let rule = "─".repeat(hdr_w.saturating_sub(8));
        let hdr = Line::from(vec![
            Span::styled("─ panes ", theme.muted_style()),
            Span::styled(rule, border_style),
        ]);
        f.render_widget(Paragraph::new(hdr), Rect::new(panes_section.x, sep_y, panes_section.width, 1));
        let buf = f.buffer_mut();
        if let Some(cell) = buf.cell_mut((area.x, sep_y)) {
            cell.set_symbol("├");
            cell.set_style(border_style);
        }
        if let Some(cell) = buf.cell_mut((area.x + area.width - 1, sep_y)) {
            cell.set_symbol("┤");
            cell.set_style(border_style);
        }
        for (idx, (label, st, is_focus)) in active_panes.iter().take((pane_section_h - 1) as usize).enumerate() {
            let y = panes_section.y + 1 + idx as u16;
            let r = Rect::new(panes_section.x, y, panes_section.width, 1);
            let lead = if *is_focus { Span::styled(" ▸ ", Style::new().fg(theme.accent)) } else { Span::raw("   ") };
            let text = truncate_end(label, max_w.saturating_sub(5));
            let tstyle = if *is_focus { Style::new().fg(theme.text) } else { theme.muted_style() };
            let line = Line::from(vec![lead, dot(*st, app.anim_frame, theme), Span::raw(" "), Span::styled(text, tstyle)]);
            f.render_widget(Paragraph::new(line), r);
        }
    }
}

/// Subtle scrollbar thumb painted onto the sidebar's right divider when the list overflows.
fn draw_sidebar_scrollbar(f: &mut Frame, total: usize, top: usize, area: Rect, inner: Rect, focused: bool, theme: &Theme) {
    let track = inner.height as usize;
    if total <= track || track == 0 || area.width == 0 {
        return;
    }
    let thumb_len = ((track * track) / total).clamp(1, track);
    let max_top = total - track;
    let max_offset = track - thumb_len;
    let offset = (top.min(max_top) * max_offset + max_top / 2) / max_top;
    let x = area.x + area.width - 1;
    let buf = f.buffer_mut();
    let style = theme.divider_style(focused);
    for y in (inner.y + offset as u16)..(inner.y + (offset + thumb_len) as u16) {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol("┃");
            cell.set_style(style);
        }
    }
}

/// Top bar: elevated surface with optional breadcrumb (when sidebar is hidden),
/// scrollable tab strip with per-tab status dots, and right-aligned hidden/zoom chips.
fn draw_tabs(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    f.render_widget(Paragraph::new("").style(theme.bar_style()), area);
    let Some((w, active)) = app.active() else {
        f.render_widget(Paragraph::new(" no workspace open").style(theme.bar_muted()), area);
        return;
    };
    let Some(win) = tab_window(app, area.width) else { return };
    let mut spans: Vec<Span> = Vec::new();
    if app.sidebar_cols() <= RAIL_W
        && let Some((proj, ws)) = app.open_names()
    {
        spans.push(Span::styled(format!(" {proj} › "), theme.bar_muted()));
        spans.push(Span::styled(ws.to_string(), Style::new().fg(theme.text).bg(theme.bar_bg).bold()));
        spans.push(Span::styled("  │", Style::new().fg(theme.border).bg(theme.bar_bg)));
    }
    spans.push(Span::styled(" ", theme.bar_style()));
    if win.left_overflow {
        spans.push(Span::styled("‹ ", Style::new().fg(theme.accent).bg(theme.bar_bg)));
    }
    for i in win.start..win.end {
        let t = &w.tabs[i];
        let st = app.tab_status(t);
        let is_active = t.id == active.id;
        let shows_dot = tab_shows_dot(st);
        if is_active {
            let active_style = theme.tab_active();
            let num_style = Style::new().bg(theme.surface).fg(theme.accent).bold();
            // Same total width as ` {i+1} {name} `, using `▎` as a crisp left accent edge.
            spans.push(Span::styled("▎", num_style));
            spans.push(Span::styled(format!("{} ", i + 1), num_style));
            spans.push(Span::styled(format!("{} ", t.name), active_style));
            if shows_dot {
                let d = dot(st, app.anim_frame, theme);
                spans.push(Span::styled(d.content, d.style.bg(theme.surface)));
                spans.push(Span::styled(" ", active_style));
            }
        } else {
            spans.push(Span::styled(format!(" {} ", i + 1), Style::new().fg(theme.border).bg(theme.bar_bg)));
            spans.push(Span::styled(format!("{} ", t.name), theme.bar_muted()));
            if shows_dot {
                let d = dot(st, app.anim_frame, theme);
                spans.push(Span::styled(d.content, d.style.bg(theme.bar_bg)));
                spans.push(Span::styled(" ", theme.bar_style()));
            }
        }
        spans.push(Span::styled(" ", theme.bar_style()));
    }
    if win.right_overflow {
        spans.push(Span::styled("› ", Style::new().fg(theme.accent).bg(theme.bar_bg)));
    }

    let right = tab_right_spans(app, active, theme);
    let rw: u16 = right.iter().map(|s| s.width() as u16).sum();
    let [left_area, right_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(rw.min(area.width))]).areas(area);
    f.render_widget(Paragraph::new(Line::from(spans)).style(theme.bar_style()), left_area);
    if !right.is_empty() {
        f.render_widget(Paragraph::new(Line::from(right)).alignment(Alignment::Right).style(theme.bar_style()), right_area);
    }
}

/// Every pane of the active tab in its own rounded box (or quiet top hairline when single).
fn draw_panes(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    let rects = app.pane_rects();
    if rects.is_empty() {
        let label = app.prefix.label();
        let lines = if app.doc.projects.is_empty() {
            vec![
                Line::from(Span::styled("No projects yet", Style::new().fg(theme.text).bold())),
                Line::from(""),
                Line::from(vec![
                    Span::styled("Press ", theme.muted_style()),
                    Span::styled(format!("{label} N"), theme.keycap()),
                    Span::styled(" to add a project", theme.muted_style()),
                ]),
            ]
        } else {
            vec![
                Line::from(Span::styled("No workspace open", Style::new().fg(theme.text).bold())),
                Line::from(""),
                Line::from(vec![
                    Span::styled("Press ", theme.muted_style()),
                    Span::styled(format!("{label} w"), theme.keycap()),
                    Span::styled(" to pick a workspace", theme.muted_style()),
                ]),
            ]
        };
        draw_centered(f, area, lines);
        return;
    }
    let focused_id = app.focused_pane();
    let in_workspace = app.focus == Focus::Workspace && app.dialog.is_none() && !app.armed;
    for (id, r) in rects {
        let is_focused = focused_id.as_deref() == Some(id.as_str());
        draw_pane(f, app, &id, r, is_focused, in_workspace, theme);
    }
}

/// Short folder label for a shell pane: relative path inside the workspace when
/// concise, otherwise the folder's basename.
fn short_dir(cwd: &str, ws_folder: &str) -> Option<String> {
    let cwd = cwd.trim();
    if cwd.is_empty() {
        return None;
    }
    let path = std::path::Path::new(cwd);
    if !ws_folder.is_empty()
        && let Ok(rel) = path.strip_prefix(ws_folder)
        && !rel.as_os_str().is_empty()
    {
        let s = rel.to_string_lossy();
        if s.chars().count() <= 24 {
            return Some(s.into_owned());
        }
    }
    path.file_name().map(|n| n.to_string_lossy().into_owned()).or_else(|| Some(cwd.to_string()))
}

fn draw_pane(f: &mut Frame, app: &WsApp, id: &str, r: Rect, is_focused: bool, in_workspace: bool, theme: &Theme) {
    let Some((ws, _, pane)) = app.doc.pane(id) else { return };
    let slot = app.slots.get(id);
    let view = slot.and_then(|s| s.view.as_ref());
    let ended = view.and_then(|v| v.ended.as_ref());

    // Top-right: copy badge, ended label, and optional terminal address (budgeted so left & right never collide).
    let avail = r.width.saturating_sub(2) as usize;
    let mut title_right: Vec<Span> = Vec::new();
    let copy = app.copy_of(id);
    if let (Some(c), Some(v)) = (copy, view) {
        let s = v.parser.screen();
        let up = c.lines_up(s);
        let what = if c.anchor.is_some() { "copy · sel" } else { "copy" };
        title_right.push(Span::styled(format!(" {what} · {up}/{} ", s.scrollback_len()), theme.badge_warning()));
        title_right.push(Span::raw(" "));
    }
    let mut color = theme.border_style(is_focused, in_workspace);
    let telemetry = ended.is_none().then(|| app.pane_telemetry(id)).flatten();
    if let Some(why) = ended {
        title_right.push(Span::styled(
            format!(" ✗ ended: {why} "),
            Style::new().bg(theme.surface).fg(theme.error).bold(),
        ));
        color = Style::new().fg(theme.error);
    } else if copy.is_none()
        && let Some((status, status_ms)) = telemetry
    {
        if let Some(pct) = status.progress {
            let pct = pct.min(100);
            let bar_color = if pct >= 100 { theme.success } else { theme.warning };
            title_right.push(Span::styled(
                format!(" {} {pct}% ", progress_bar(pct)),
                Style::new().fg(bar_color).bold(),
            ));
        }
        let state = AgentState::from_word(&status.state);
        if matches!(state, AgentState::Working | AgentState::Blocked | AgentState::Error)
            && let Some(elapsed) = format_elapsed(status_ms, now_ms())
        {
            title_right.push(Span::styled(format!(" {elapsed} "), theme.muted_style()));
        }
    }
    let addr_span = view.map(|v| Span::styled(format!(" {} ", v.addr), theme.muted_style()));

    // Top-left: accent focus glyph or status dot + title (+ short folder for shell panes).
    let st = app.pane_status(id);
    let has_lead = st != WsStatus::None || (is_focused && in_workspace);
    let lead_w = if has_lead { 2 } else { 0 };
    let is_shell = pane.name.is_none() && pane.command.is_none();
    let raw_name = pane.name.as_deref().or(pane.command.as_deref()).unwrap_or("shell");
    let raw_dir = is_shell
        .then(|| short_dir(pane.cwd.as_deref().unwrap_or(&ws.folder), &ws.folder))
        .flatten();

    let right_core_w: usize = title_right.iter().map(|s| s.width()).sum();
    let addr_w = addr_span.as_ref().map_or(0, |s| s.width());
    // Include terminal addr only if there's room for at least 8 cols of left title + 1 gap.
    let show_addr = addr_span.is_some() && right_core_w + addr_w + 1 + 1 + lead_w + 8 <= avail;
    if show_addr && let Some(s) = addr_span {
        title_right.push(s);
    }
    let right_w: usize = title_right.iter().map(|s| s.width()).sum();
    let left_budget = avail.saturating_sub(right_w + usize::from(right_w > 0));
    let name_and_dir_budget = left_budget.saturating_sub(1 + lead_w + 1); // leading + trailing space

    let mut title_left = vec![Span::raw(" ")];
    if st != WsStatus::None {
        title_left.push(dot(st, app.anim_frame, theme));
        title_left.push(Span::raw(" "));
    } else if is_focused && in_workspace {
        title_left.push(Span::styled("▸", Style::new().fg(theme.accent)));
        title_left.push(Span::raw(" "));
    }
    let name_style = if is_focused { Style::new().fg(theme.text).bold() } else { theme.muted_style() };
    let name_text = truncate_end(raw_name, name_and_dir_budget);
    let name_w = Span::raw(name_text.as_str()).width();
    let dir_budget = name_and_dir_budget.saturating_sub(name_w + 3); // " · "
    if let Some(dir) = raw_dir.filter(|_| dir_budget >= 3) {
        title_left.push(Span::styled(name_text, name_style));
        title_left.push(Span::styled(format!(" · {} ", truncate_end(&dir, dir_budget)), theme.muted_style()));
    } else {
        title_left.push(Span::styled(format!("{name_text} "), name_style));
    }

    let mut block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_type(is_focused && in_workspace))
        .border_style(color)
        .title_top(Line::from(title_left));
    if !title_right.is_empty() {
        block = block.title_top(Line::from(title_right).right_aligned());
    }
    let idle = slot.is_some_and(|s| s.idle);
    if is_focused && (ended.is_some() || idle || slot.is_some_and(|s| s.error.is_some())) {
        let hint = if ended.is_some() {
            " Enter: start a new shell "
        } else if idle {
            " Enter: start "
        } else {
            " Enter: retry "
        };
        block = block.title_bottom(Line::from(Span::styled(hint, theme.muted_style())).right_aligned());
    } else if let Some((status, _)) = telemetry {
        let state = AgentState::from_word(&status.state);
        let msg = status.msg.trim();
        let kind = status.kind.as_deref().filter(|k| !k.is_empty());
        let label = match (kind, msg.is_empty()) {
            (Some(k), false) => Some(format!("{k}: {msg}")),
            (Some(k), true) => Some(k.to_string()),
            (None, false) => Some(msg.to_string()),
            (None, true) => None,
        };
        if let Some(text) = label {
            let max_w = r.width.saturating_sub(6) as usize;
            if max_w >= 6 {
                let style = match state {
                    AgentState::Blocked | AgentState::Error => Style::new().bg(theme.surface).fg(theme.error).bold(),
                    AgentState::Done => Style::new().fg(theme.success),
                    _ => theme.muted_style(),
                };
                block = block.title_bottom(Line::from(Span::styled(
                    format!(" {} ", truncate_end(&text, max_w)),
                    style,
                )));
            }
        }
    }
    let inner = block.inner(r);
    f.render_widget(block, r);

    if let Some(view) = view {
        draw_vt(f, &view.parser, inner, copy.is_none() && is_focused && in_workspace && ended.is_none());
        if let Some(c) = copy {
            let screen = view.parser.screen();
            draw_copy(f, c, screen, inner, in_workspace, theme);
            draw_copy_scrollbar(f, c, screen, r, inner, theme);
        }
        return;
    }
    let lines = match slot.and_then(|s| s.error.as_ref()) {
        Some(err) => vec![
            Line::from(Span::styled(format!("✗ Can't open pane: {err}"), Style::new().fg(theme.error).bold())),
            Line::from(""),
            Line::from(vec![
                Span::styled("Press ", theme.muted_style()),
                Span::styled("Enter", theme.keycap()),
                Span::styled(" to try again", theme.muted_style()),
            ]),
        ],
        None if idle => vec![
            Line::from(Span::styled("○ Not running", theme.muted_style())),
            Line::from(""),
            Line::from(vec![
                Span::styled("Press ", theme.muted_style()),
                Span::styled("Enter", theme.keycap()),
                Span::styled(" to start", theme.muted_style()),
            ]),
        ],
        None => vec![Line::from(Span::styled("◌ opening…", theme.muted_style()))],
    };
    draw_centered(f, inner, lines);
}

/// Copy mode over a pane: search matches, selection, and cursor on its cell.
fn draw_copy(f: &mut Frame, c: &crate::copy::Copy, s: &vt100::Screen, inner: Rect, show_cursor: bool, theme: &Theme) {
    let buf = f.buffer_mut();
    let max_col = inner.width.saturating_sub(1);
    for r in 0..inner.height {
        for (from, to) in c.matches(s, r) {
            for col in from..=to.min(max_col) {
                if let Some(cell) = buf.cell_mut((inner.x + col, inner.y + r)) {
                    cell.set_style(theme.copy_match());
                }
            }
        }
        let Some((from, to)) = c.selected(s, r) else { continue };
        for col in from..=to.min(max_col) {
            if let Some(cell) = buf.cell_mut((inner.x + col, inner.y + r)) {
                cell.set_style(theme.copy_selection());
            }
        }
    }
    if let Some((col, r)) = c.cursor_cell(s)
        && col < inner.width
        && r < inner.height
    {
        let pos = (inner.x + col, inner.y + r);
        if let Some(cell) = buf.cell_mut(pos) {
            cell.set_style(theme.copy_cursor());
        }
        if show_cursor && c.prompt.is_none() {
            f.set_cursor_position(pos);
        }
    }
}

/// Subtle scrollbar thumb painted onto the pane's right border during copy mode.
fn draw_copy_scrollbar(f: &mut Frame, c: &crate::copy::Copy, s: &vt100::Screen, pane_rect: Rect, inner: Rect, theme: &Theme) {
    let total = s.scrollback_len();
    let track = inner.height;
    if total == 0 || track == 0 || pane_rect.width == 0 {
        return;
    }
    let up = c.lines_up(s).min(total);
    let total_lines = total + usize::from(track);
    let thumb_len = ((usize::from(track) * usize::from(track)) / total_lines).clamp(1, usize::from(track)) as u16;
    let pos_from_top = total - up;
    let max_offset = usize::from(track.saturating_sub(thumb_len));
    let offset = ((pos_from_top * max_offset + total / 2) / total) as u16;
    let x = pane_rect.x + pane_rect.width - 1;
    let buf = f.buffer_mut();
    let style = Style::new().fg(theme.warning);
    for y in (inner.y + offset)..(inner.y + offset + thumb_len) {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol("┃");
            cell.set_style(style);
        }
    }
}

fn draw_bottom(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    let label = app.prefix.label();
    if let Some(p) = app.copy.as_ref().and_then(|c| c.prompt.as_ref()) {
        let [prefix_area, input] = Layout::horizontal([Constraint::Length(2), Constraint::Min(1)]).areas(area);
        f.render_widget(Paragraph::new(if p.forward { " /" } else { " ?" }).style(theme.keycap().bg(theme.bar_bg)), prefix_area);
        draw_input(f, input, &p.input, "", true, theme);
        return;
    }

    f.render_widget(Paragraph::new("").style(theme.bar_style()), area);
    let mut left_spans: Vec<Span> = Vec::new();
    if app.armed {
        left_spans.push(Span::styled(" PREFIX ", theme.badge_warning()));
        left_spans.push(Span::styled(" waiting for command… (esc cancels)", theme.bar_muted()));
    } else if let Some((msg, error)) = app.current_flash() {
        let (icon, color) = if error { ("✗", theme.error) } else { ("●", theme.success) };
        left_spans.push(Span::styled(format!(" {icon} {msg}"), Style::new().fg(color).bg(theme.bar_bg)));
    } else if app.copy.is_some() {
        left_spans.push(Span::styled(" COPY ", theme.badge_warning()));
        left_spans.push(Span::styled(" ", theme.bar_style()));
        push_bar_hint(&mut left_spans, "hjkl", "move", theme);
        push_bar_hint(&mut left_spans, "v/V", "select", theme);
        push_bar_hint(&mut left_spans, "y", "copy", theme);
        push_bar_hint(&mut left_spans, "/?", "search", theme);
        push_bar_hint(&mut left_spans, "q", "exit", theme);
    } else if app.focus == Focus::Sidebar {
        left_spans.push(Span::styled(" SIDEBAR ", theme.badge_accent()));
        left_spans.push(Span::styled(" ", theme.bar_style()));
        push_bar_hint(&mut left_spans, "j/k", "move", theme);
        push_bar_hint(&mut left_spans, "enter", "open", theme);
        push_bar_hint(&mut left_spans, "a/A", "add", theme);
        push_bar_hint(&mut left_spans, "r", "rename", theme);
        push_bar_hint(&mut left_spans, "D", "del", theme);
        push_bar_hint(&mut left_spans, "esc", "back", theme);
    } else {
        left_spans.push(Span::styled(" NORMAL ", theme.mode_normal()));
        if let Some((proj, ws)) = app.open_names() {
            left_spans.push(Span::styled(format!("  {proj} "), theme.bar_muted()));
            left_spans.push(Span::styled("› ", Style::new().fg(theme.border).bg(theme.bar_bg)));
            left_spans.push(Span::styled(ws.to_string(), Style::new().fg(theme.text).bg(theme.bar_bg).bold()));
        }
        let (working, attention, done) = app.status_counts();
        if working + attention + done > 0 {
            left_spans.push(Span::styled("  │  ", Style::new().fg(theme.border).bg(theme.bar_bg)));
            if working > 0 {
                left_spans.push(Span::styled(format!("● {working}  "), Style::new().fg(theme.warning).bg(theme.bar_bg)));
            }
            if attention > 0 {
                left_spans.push(Span::styled(format!("◐ {attention}  "), Style::new().fg(theme.error).bg(theme.bar_bg).bold()));
            }
            if done > 0 {
                left_spans.push(Span::styled(format!("✓ {done}  "), Style::new().fg(theme.success).bg(theme.bar_bg)));
            }
        }
    }

    let mut right_spans: Vec<Span> = Vec::new();
    if let Some((p, w, detail, extra)) = app.attention_detail() {
        let more = if extra > 0 { format!(" +{extra}") } else { String::new() };
        let why = detail
            .as_deref()
            .map(|d| format!(" · {}", truncate_end(d, 22)))
            .unwrap_or_default();
        right_spans.push(Span::styled(
            format!(" ◐ {p} › {w}{why}{more} "),
            Style::new().bg(theme.surface).fg(theme.error).bold(),
        ));
        right_spans.push(Span::styled("  ", theme.bar_style()));
    }
    right_spans.push(Span::styled(format!("{label} "), Style::new().fg(theme.accent).bg(theme.bar_bg).bold()));
    right_spans.push(Span::styled("? ", theme.bar_muted()));
    let right_line = Line::from(right_spans);
    let rw = right_line.width() as u16;
    let [left_area, right_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(rw.min(area.width / 2))]).areas(area);
    f.render_widget(Paragraph::new(Line::from(left_spans)).style(theme.bar_style()), left_area);
    f.render_widget(Paragraph::new(right_line).alignment(Alignment::Right).style(theme.bar_style()), right_area);
}

fn push_bar_hint(spans: &mut Vec<Span<'static>>, key: &'static str, desc: &'static str, theme: &Theme) {
    spans.push(Span::styled(key, theme.keycap().bg(theme.bar_bg)));
    spans.push(Span::styled(format!(" {desc}  "), theme.bar_muted()));
}

fn push_hint(spans: &mut Vec<Span<'static>>, key: &'static str, desc: &'static str, theme: &Theme) {
    spans.push(Span::styled(key, theme.keycap()));
    spans.push(Span::styled(format!(" {desc}  "), theme.muted_style()));
}

/// Floating compact cheat sheet anchored above the bottom bar while `prefix` is armed.
fn draw_prefix_sheet(f: &mut Frame, area: Rect, prefix: &str, theme: &Theme) {
    if area.width < 24 || area.height < 7 {
        return;
    }
    let columnar = area.width >= 68 && area.height >= 11;
    let (w, h) = if columnar {
        (80u16.min(area.width.saturating_sub(2)), 9u16)
    } else {
        (78u16.min(area.width.saturating_sub(2)), 5u16)
    };
    let x = area.x + (area.width - w) / 2;
    let y = area.y + area.height.saturating_sub(h + 1);
    let r = Rect::new(x, y, w, h);
    f.render_widget(Clear, r);

    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(theme.warning))
        .padding(Padding::horizontal(1))
        .title(Span::styled(format!(" {prefix} "), Style::new().fg(theme.warning).bold()))
        .title_bottom(Line::from(Span::styled(" esc cancel ", theme.muted_style())).right_aligned());
    let inner = block.inner(r);
    f.render_widget(block, r);

    if !columnar {
        let row = |pairs: &[(&'static str, &'static str)]| -> Line<'static> {
            let mut s = Vec::new();
            for &(k, d) in pairs {
                push_hint(&mut s, k, d, theme);
            }
            Line::from(s)
        };
        let lines = vec![
            row(&[("t/T", "tab"), ("v/s", "split (V/S cmd)"), ("hjkl", "move"), ("HJKL", "size"), ("z", "zoom")]),
            row(&[("1-9 []", "switch tab"), ("r/R", "rename"), ("c", "copy"), ("x/X", "close"), ("e", "env")]),
            row(&[("w", "sidebar"), ("b", "toggle"), ("</>", "width"), ("n/N", "new"), ("?", "help"), ("q", "quit")]),
        ];
        f.render_widget(Paragraph::new(lines), inner);
        return;
    }

    let cols = Layout::horizontal([
        Constraint::Percentage(27),
        Constraint::Percentage(24),
        Constraint::Percentage(26),
        Constraint::Percentage(23),
    ])
    .split(inner);

    let groups: [(&str, &[(&str, &str)]); 4] = [
        ("Panes", &[("v/s", "split (V/S)"), ("hjkl", "move"), ("HJKL", "resize"), ("z", "zoom"), ("c", "copy"), ("R/x", "rename/close")]),
        ("Tabs", &[("t/T", "new tab"), ("1-9", "go to tab"), ("[ ]", "prev/next"), ("r", "rename"), ("X", "close tab")]),
        ("Workspace", &[("w", "sidebar"), ("m", "rail/pin"), ("b", "hide/show"), ("</>", "width"), ("n/N", "new ws/proj"), ("a/i", "alert/inbox")]),
        ("App", &[("e", "project env"), ("C", "theme"), ("?", "all keys"), ("^l", "redraw"), ("q", "quit")]),
    ];

    for (col_rect, (hdr, items)) in cols.iter().zip(groups) {
        let mut lines = Vec::with_capacity(items.len() + 1);
        lines.push(Line::from(Span::styled(hdr, Style::new().fg(theme.accent).bold())));
        for &(k, d) in items {
            lines.push(Line::from(vec![
                Span::styled(format!("{k:<5}"), theme.keycap()),
                Span::styled(d, theme.muted_style()),
            ]));
        }
        f.render_widget(Paragraph::new(lines), *col_rect);
    }
}

fn draw_confirm(f: &mut Frame, area: Rect, kind: &ConfirmKind, message: &str, theme: &Theme) {
    let (title, border_color, actions): (&str, ratatui::style::Color, &[(&str, &str, bool)]) = match kind {
        ConfirmKind::Delete(_) => ("delete", theme.error, &[("y", "kill & delete", true), ("k", "keep running", false), ("n", "cancel", false)]),
        ConfirmKind::ClosePane(_) => ("close pane", theme.error, &[("y", "close", true), ("n", "cancel", false)]),
        ConfirmKind::CloseTab(_) => ("close tab", theme.error, &[("y", "close tab", true), ("n", "cancel", false)]),
        ConfirmKind::RestartEnv(_) => ("restart terminals", theme.warning, &[("y", "restart", false), ("n", "cancel", false)]),
    };

    let mut action_spans: Vec<Span<'static>> = Vec::new();
    for (i, &(k, desc, danger)) in actions.iter().enumerate() {
        if i > 0 {
            action_spans.push(Span::raw("   "));
        }
        let kstyle = if danger { Style::new().fg(theme.error).bold() } else { theme.keycap() };
        action_spans.push(Span::styled(format!("[{k}]"), kstyle));
        action_spans.push(Span::styled(format!(" {desc}"), theme.muted_style()));
    }
    let action_line = Line::from(action_spans);
    let action_w = action_line.width() as u16;

    let longest = message.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
    let w = longest.max(action_w).saturating_add(6).min(area.width.saturating_sub(4)).max(36);
    let inner_w = w.saturating_sub(4).max(1) as usize;
    let rows: usize = message.lines().map(|l| 1 + l.chars().count() / inner_w).sum();
    // body rows + 1 spacer + 1 action row + 2 borders
    let h = (rows as u16 + 4).min(area.height.saturating_sub(4));

    dim_backdrop(f, area);
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(border_color))
        .padding(Padding::horizontal(1))
        .title(Span::styled(format!(" {title} "), Style::new().fg(border_color).bold()));
    let inner = block.inner(r);
    f.render_widget(block, r);

    let [body_area, _, footer_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
    f.render_widget(Paragraph::new(message.to_string()).wrap(Wrap { trim: false }), body_area);
    f.render_widget(Paragraph::new(action_line), footer_area);
}

fn draw_form(f: &mut Frame, form: &Form, area: Rect, theme: &Theme) {
    let multiline = form.fields.iter().any(|f| f.input.multiline);
    let height = |fl: &crate::ws_app::Field| if fl.input.multiline { 10u16.min(area.height.saturating_sub(9)).max(3) } else { 1 };
    let has_err = form.error.is_some();
    // Each field + spacer + optional error row + 2 borders.
    let body_h: u16 = form.fields.iter().map(|fl| height(fl) + 1).sum::<u16>() + u16::from(has_err);
    let w = 68u16.min(area.width.saturating_sub(2)).max(36);
    let h = (body_h + 2).min(area.height.saturating_sub(2));
    let focus_is_dir = form.fields.get(form.focus).is_some_and(|fl| fl.is_dir);
    let hint = if multiline {
        " KEY=VALUE · ^s save · esc cancel "
    } else if focus_is_dir {
        " ^n complete · tab next · enter ok · esc cancel "
    } else if form.fields.len() > 1 {
        " tab next · enter ok · esc cancel "
    } else {
        " enter ok · esc cancel "
    };

    dim_backdrop(f, area);
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(theme.popup_border))
        .padding(Padding::horizontal(1))
        .title(Span::styled(format!(" {} ", form.title), Style::new().fg(theme.popup_border).bold()))
        .title_bottom(Line::from(Span::styled(hint, theme.muted_style())).right_aligned());
    let inner = block.inner(r);
    f.render_widget(block, r);

    let mut constraints: Vec<Constraint> =
        form.fields.iter().flat_map(|fl| [Constraint::Length(height(fl)), Constraint::Length(1)]).collect();
    if has_err {
        constraints.push(Constraint::Min(1));
    }
    let rows = Layout::vertical(constraints).split(inner);
    let label_w = form.fields.iter().map(|fl| fl.label.len() as u16 + 2).max().unwrap_or(8).max(7);
    for (i, field) in form.fields.iter().enumerate() {
        let [mark, label, input] = Layout::horizontal([Constraint::Length(2), Constraint::Length(label_w), Constraint::Min(1)]).areas(rows[i * 2]);
        let focused = i == form.focus;
        if focused {
            f.render_widget(Paragraph::new(Span::styled("▎ ", Style::new().fg(theme.accent))), mark);
        }
        let style = if focused { Style::new().bold() } else { theme.muted_style() };
        f.render_widget(Paragraph::new(field.label).style(style), label);
        if field.input.multiline {
            draw_multiline(f, input, &field.input, field.placeholder, focused, theme);
        } else if field.is_dir && !field.input.value().trim().is_empty() && input.width >= 4 {
            let [field_area, status_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(2)]).areas(input);
            draw_input(f, field_area, &field.input, field.placeholder, focused, theme);
            let ok = crate::ws_app::is_existing_dir(field.input.value());
            let badge = if ok {
                Span::styled(" ✓", Style::new().fg(theme.success))
            } else {
                Span::styled(" ✗", Style::new().fg(theme.error))
            };
            f.render_widget(Paragraph::new(badge), status_area);
        } else {
            draw_input(f, input, &field.input, field.placeholder, focused, theme);
        }
    }
    if let Some(e) = &form.error {
        let n = form.fields.len() * 2;
        f.render_widget(Paragraph::new(e.clone()).style(Style::new().fg(theme.error)).wrap(Wrap { trim: false }), rows[n]);
    }
}

fn draw_theme_picker(f: &mut Frame, area: Rect, selected: usize, theme: &Theme) {
    let presets = crate::theme::PRESETS;
    let w = 38u16.min(area.width.saturating_sub(4)).max(24);
    let h = (presets.len() as u16 + 2).min(area.height.saturating_sub(2));
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    f.render_widget(Clear, r);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(theme.popup_border))
        .padding(Padding::horizontal(1))
        .title(Span::styled(" theme ", Style::new().fg(theme.popup_border).bold()))
        .title_bottom(Line::from(Span::styled(" j/k preview · enter apply · esc cancel ", theme.muted_style())).right_aligned());
    let inner = block.inner(r);
    f.render_widget(block, r);

    for (i, &name) in presets.iter().enumerate() {
        if i as u16 >= inner.height {
            break;
        }
        let Ok(t) = Theme::preset(name) else { continue };
        let is_sel = i == selected;
        let mark = if is_sel { Span::styled("▎ ", Style::new().fg(theme.accent)) } else { Span::raw("  ") };
        let label_style = if is_sel { Style::new().bold() } else { theme.muted_style() };
        let row_r = Rect::new(inner.x, inner.y + i as u16, inner.width, 1);
        let [name_area, swatch_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(8)]).areas(row_r);
        if is_sel {
            f.render_widget(Paragraph::new("").style(theme.sidebar_cursor_style()), row_r);
        }
        let row_style = if is_sel { theme.sidebar_cursor_style() } else { Style::new() };
        f.render_widget(Paragraph::new(Line::from(vec![mark, Span::styled(name, label_style)])).style(row_style), name_area);
        let swatches = Line::from(vec![
            Span::styled("● ", Style::new().fg(t.accent)),
            Span::styled("● ", Style::new().fg(t.warning)),
            Span::styled("● ", Style::new().fg(t.error)),
            Span::styled("● ", Style::new().fg(t.success)),
        ]);
        f.render_widget(Paragraph::new(swatches).alignment(Alignment::Right).style(row_style), swatch_area);
    }
}

/// Compact 4-cell progress bar for `0..=100` agent progress.
fn progress_bar(pct: u8) -> &'static str {
    match pct {
        0..=12 => "▱▱▱▱",
        13..=37 => "▰▱▱▱",
        38..=62 => "▰▰▱▱",
        63..=87 => "▰▰▰▱",
        _ => "▰▰▰▰",
    }
}

fn agent_dot(state: AgentState, frame: usize, theme: &Theme) -> Span<'static> {
    match state {
        AgentState::Blocked | AgentState::Error => Span::styled("◐", Style::new().fg(theme.error).bold()),
        AgentState::Done => Span::styled("✓", Style::new().fg(theme.success)),
        AgentState::Working => Span::styled(SPINNER[frame % SPINNER.len()], Style::new().fg(theme.warning)),
        AgentState::Idle => Span::styled("○", theme.muted_style()),
        AgentState::Unknown => Span::styled("·", Style::new().fg(theme.border)),
    }
}

fn draw_inbox(f: &mut Frame, app: &WsApp, inbox: &InboxState, area: Rect, theme: &Theme) {
    if area.width < 24 || area.height < 8 {
        return;
    }
    let entries = app.inbox_entries(inbox.show_all);
    let cursor = if entries.is_empty() { 0 } else { inbox.cursor.min(entries.len() - 1) };
    let selected = entries.get(cursor);
    let now = now_ms();

    let w = (area.width * 88 / 100).clamp(44, 118).min(area.width.saturating_sub(2));
    let h = (area.height * 78 / 100).clamp(12, 34).min(area.height.saturating_sub(2));
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);

    dim_backdrop(f, area);
    f.render_widget(Clear, r);

    let mode_tag = if inbox.show_all { "all live" } else { "agents" };
    let title = format!(" Agent Inbox · {} {} ", entries.len(), mode_tag);
    let block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(theme.popup_border))
        .padding(Padding::horizontal(1))
        .title(Span::styled(title, Style::new().fg(theme.popup_border).bold()));
    let inner = block.inner(r);
    f.render_widget(block, r);

    let [body, _, footer] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    // Split body into Agent List + Live Preview (side-by-side when wide, stacked when narrow).
    let (list_area, preview_area) = if body.width >= 66 {
        let [l, _, p] = Layout::horizontal([
            Constraint::Percentage(42),
            Constraint::Length(1),
            Constraint::Min(1),
        ])
        .areas(body);
        // Subtle vertical divider between list and preview.
        let div_x = l.x + l.width;
        let buf = f.buffer_mut();
        for y in body.y..body.y + body.height {
            if let Some(cell) = buf.cell_mut((div_x, y)) {
                cell.set_symbol("│").set_style(Style::new().fg(theme.border));
            }
        }
        (l, p)
    } else {
        let [l, p] = Layout::vertical([Constraint::Percentage(45), Constraint::Min(1)]).areas(body);
        (l, p)
    };

    // ---- Left: Agent List ----
    if entries.is_empty() {
        let msg = if inbox.show_all {
            vec![
                Line::from(Span::styled("No live terminals in herdr-core.", theme.muted_style())),
                Line::from(""),
                Line::from(Span::styled("Open a workspace or start a pane first.", theme.muted_style())),
            ]
        } else {
            vec![
                Line::from(Span::styled("No agents reporting status yet.", theme.muted_style())),
                Line::from(""),
                Line::from(vec![
                    Span::styled("Press ", theme.muted_style()),
                    Span::styled("u", theme.keycap()),
                    Span::styled(" to show all live terminals", theme.muted_style()),
                ]),
            ]
        };
        draw_centered(f, list_area, msg);
    } else {
        let row_h = 2usize;
        let visible = (list_area.height as usize / row_h).max(1);
        let top = cursor.saturating_sub(visible / 2).min(entries.len().saturating_sub(visible));
        for (entry_idx, entry) in entries.iter().enumerate().skip(top).take(visible) {
            let y = list_area.y + ((entry_idx - top) * row_h) as u16;
            if y >= list_area.y + list_area.height {
                break;
            }
            let is_sel = entry_idx == cursor;
            let row_bg = if is_sel { theme.sidebar_cursor_style() } else { Style::new() };
            let r1 = Rect::new(list_area.x, y, list_area.width, 1);
            if is_sel {
                f.render_widget(Paragraph::new("").style(row_bg), r1);
            }

            let elapsed = format_elapsed(entry.status_ms, now);
            let right_meta = match elapsed {
                Some(el) => format!("{el} {}", entry.addr),
                None => entry.addr.clone(),
            };
            let right_w = right_meta.len() as u16 + 1;
            let [l1, m1] = Layout::horizontal([Constraint::Min(1), Constraint::Length(right_w.min(r1.width / 2))]).areas(r1);

            let mark = if is_sel { Span::styled("▎", Style::new().fg(theme.accent)) } else { Span::raw(" ") };
            let title_budget = l1.width.saturating_sub(4) as usize;
            let loc_str = format!("{} › {}", entry.project_name, entry.workspace_name);
            let title_style = if is_sel { Style::new().fg(theme.text).bold() } else { Style::new().fg(theme.text) };
            let line1 = Line::from(vec![
                mark,
                Span::raw(" "),
                agent_dot(entry.state, app.anim_frame, theme),
                Span::raw(" "),
                Span::styled(truncate_end(&loc_str, title_budget), title_style),
            ]);
            f.render_widget(Paragraph::new(line1).style(row_bg), l1);
            f.render_widget(
                Paragraph::new(Span::styled(right_meta, theme.muted_style()))
                    .alignment(Alignment::Right)
                    .style(row_bg),
                m1,
            );

            // Second line: pane label, kind/progress badge, and status message.
            if y + 1 < list_area.y + list_area.height {
                let r2 = Rect::new(list_area.x, y + 1, list_area.width, 1);
                if is_sel {
                    f.render_widget(Paragraph::new("").style(row_bg), r2);
                }
                let mut spans = vec![Span::raw("    ")];
                let mut used = 4usize;
                let max_w = r2.width as usize;

                if let Some(st) = &entry.status {
                    if let Some(kind) = st.kind.as_deref().filter(|k| !k.is_empty()) {
                        let tag = format!("[{kind}] ");
                        used += tag.len();
                        spans.push(Span::styled(tag, Style::new().fg(theme.error).bold()));
                    }
                    if let Some(pct) = st.progress {
                        let tag = format!("{}% ", pct.min(100));
                        used += tag.len();
                        spans.push(Span::styled(tag, Style::new().fg(theme.warning).bold()));
                    }
                    let msg = st.msg.trim();
                    let detail = if !msg.is_empty() { msg } else { entry.pane_label.as_str() };
                    let budget = max_w.saturating_sub(used);
                    if budget > 0 {
                        spans.push(Span::styled(truncate_end(detail, budget), theme.muted_style()));
                    }
                } else {
                    let budget = max_w.saturating_sub(used);
                    if budget > 0 {
                        spans.push(Span::styled(truncate_end(&entry.pane_label, budget), theme.muted_style()));
                    }
                }
                f.render_widget(Paragraph::new(Line::from(spans)).style(row_bg), r2);
            }
        }
    }

    // ---- Right: Live Preview ----
    if let Some(entry) = selected {
        let [hdr_area, body_area] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(preview_area);
        let mut hdr_spans = vec![
            Span::raw(" "),
            agent_dot(entry.state, app.anim_frame, theme),
            Span::raw(" "),
            Span::styled(entry.pane_label.clone(), Style::new().fg(theme.text).bold()),
            Span::styled(format!("  {}", entry.addr), theme.muted_style()),
        ];
        if let Some(st) = &entry.status {
            if !st.app.is_empty() {
                hdr_spans.push(Span::styled(format!(" · {}", st.app), Style::new().fg(theme.accent)));
            }
            if let Some(pct) = st.progress {
                hdr_spans.push(Span::styled(format!("  {} {}%", progress_bar(pct), pct.min(100)), Style::new().fg(theme.warning)));
            }
        }
        if entry.turn > 0 {
            hdr_spans.push(Span::styled(format!(" · turn {}", entry.turn), theme.muted_style()));
        }
        let rule = "─".repeat(hdr_area.width.saturating_sub(1) as usize);
        f.render_widget(
            Paragraph::new(vec![
                Line::from(hdr_spans),
                Line::from(Span::styled(format!(" {rule}"), Style::new().fg(theme.border))),
            ]),
            hdr_area,
        );

        let content_area = Rect::new(
            body_area.x.saturating_add(1),
            body_area.y,
            body_area.width.saturating_sub(1),
            body_area.height,
        );
        match &inbox.preview {
            None => {
                f.render_widget(Paragraph::new(Span::styled("Loading preview…", theme.muted_style())), content_area);
            }
            Some(Err(e)) => {
                f.render_widget(
                    Paragraph::new(Span::styled(format!("✗ preview failed: {e}"), Style::new().fg(theme.error)))
                        .wrap(Wrap { trim: false }),
                    content_area,
                );
            }
            Some(Ok(text)) => {
                let raw_lines: Vec<&str> = text.lines().collect();
                // Trim trailing empty lines so the real prompt/output sits at the bottom.
                let end = raw_lines.iter().rposition(|l| !l.trim().is_empty()).map_or(0, |i| i + 1);
                let trimmed = &raw_lines[..end];
                let h_lines = content_area.height as usize;
                let start = trimmed.len().saturating_sub(h_lines);
                let lines: Vec<Line<'static>> = if trimmed.is_empty() {
                    vec![Line::from(Span::styled("(empty screen)", theme.muted_style()))]
                } else {
                    trimmed[start..]
                        .iter()
                        .map(|l| Line::from(truncate_end(l, content_area.width as usize)))
                        .collect()
                };
                f.render_widget(Paragraph::new(lines), content_area);
            }
        }
    } else {
        draw_centered(f, preview_area, vec![Line::from(Span::styled("Select a terminal to preview", theme.muted_style()))]);
    }

    // ---- Footer: Quick-Reply / Note / Action Hints ----
    if let Some(reply) = &inbox.reply {
        let [lbl, inp, hint] = Layout::horizontal([
            Constraint::Length(9),
            Constraint::Min(1),
            Constraint::Length(24),
        ])
        .areas(footer);
        f.render_widget(Paragraph::new(Span::styled(" reply › ", Style::new().fg(theme.accent).bold())), lbl);
        draw_input(f, inp, reply, "type reply to agent…", true, theme);
        f.render_widget(
            Paragraph::new(Span::styled(" enter send · esc cancel", theme.muted_style())).alignment(Alignment::Right),
            hint,
        );
    } else if let Some((msg, is_err)) = &inbox.note {
        let (icon, color) = if *is_err { ("✗", theme.error) } else { ("●", theme.success) };
        f.render_widget(Paragraph::new(Span::styled(format!(" {icon} {msg}"), Style::new().fg(color))), footer);
    } else {
        let mut hints = Vec::new();
        push_hint(&mut hints, "enter", "jump", theme);
        push_hint(&mut hints, "y/n", "approve/deny", theme);
        push_hint(&mut hints, "s", "reply", theme);
        push_hint(&mut hints, "^c", "interrupt", theme);
        push_hint(&mut hints, "r", "refresh", theme);
        push_hint(&mut hints, "u", if inbox.show_all { "agents" } else { "all" }, theme);
        push_hint(&mut hints, "esc", "close", theme);
        f.render_widget(Paragraph::new(Line::from(hints)), footer);
    }
}

/// The help text. It is taller than a small screen, so it scrolls.
pub fn help_lines(prefix: &str) -> Vec<Line<'static>> {
    help_lines_themed(prefix, &Theme::default())
}

fn help_lines_themed(prefix: &str, theme: &Theme) -> Vec<Line<'static>> {
    let hdr = |t: String| Line::from(Span::styled(t, Style::new().fg(theme.accent).bold()));
    let row = |k: &str, d: &str| {
        Line::from(vec![
            Span::raw("  "),
            Span::styled(format!("{k:<12}"), theme.keycap()),
            Span::raw(d.to_string()),
        ])
    };
    vec![
        hdr(format!("Prefix ({prefix}, then)")),
        row("t / T", "new tab (T asks for a command first)"),
        row("v / s", "split side by side / stacked (V / S ask for a command)"),
        row("h j k l", "move to the pane left / below / above / right (arrows too)"),
        row("H J K L", "narrower / taller / shorter / wider"),
        row("1 .. 9", "go to tab N          [ ]  previous / next tab"),
        row("r / R", "rename tab / rename pane (empty restores auto title)"),
        row("e", "edit this project's env vars (offers to restart terminals)"),
        row("x / X", "close the pane / the tab (ends its programs)"),
        row("z", "zoom the pane to the whole area, again to undo"),
        row("c, PgUp", "copy mode: scroll back through the pane, select and copy"),
        row("w", "sidebar / back to the workspace (shows a hidden sidebar)"),
        row("b", "hide or show the sidebar"),
        row("m", "toggle compact live agent rail vs pinned sidebar"),
        row("< / >", "narrower / wider sidebar"),
        row("n / N", "new workspace in this project / new project"),
        row("a", "jump to the next workspace needing attention"),
        row("i", "open the global Agent Inbox (preview, approve, quick-reply)"),
        row("C", "preview and switch theme preset live"),
        row("?", "this help            q  quit Hiero (terminals keep running)"),
        row("ctrl+l", "clear and redraw the screen (resyncs live panes)"),
        row(prefix, "send the prefix key itself to the program"),
        row("esc", "cancel"),
        Line::from(""),
        hdr("Copy mode (wheel over a shell starts it too)".into()),
        row("h j k l", "move the cursor      w b  next / previous word"),
        row("0 ^ $", "line start / first text / end     H M L  top / mid / bottom"),
        row("^u ^d", "half page            ^b ^f, PgUp PgDn  page   ^y ^e  line"),
        row("g / G", "oldest line / back to the bottom"),
        row("v / V", "select characters / whole lines (again: stop)"),
        row("y, enter", "copy the selection (or the line) and leave"),
        row("/ ?", "search down / up (smart case)     n N  next / previous"),
        row("esc / q", "drop selection, then leave"),
        row("mouse", "click places the cursor, drag selects"),
        Line::from(""),
        hdr("Sidebar".into()),
        row("j k, ↑ ↓", "move                 enter  open workspace / fold project"),
        row("a / A", "add workspace / add project"),
        row("i", "open the global Agent Inbox"),
        row("r / D", "rename / delete (asks about its terminals)"),
        row("e", "edit the project's env vars (ctrl+s saves)"),
        row("J / K", "move down / up       z  fold project"),
        row("esc, l, tab", "back to workspace    q  quit"),
        Line::from(""),
        Line::from(Span::styled("status: ● working  ◐ needs you  ✓ done  ○ idle  · no terminal", theme.muted_style())),
    ]
}

fn draw_help(f: &mut Frame, area: Rect, prefix: &str, top: usize, theme: &Theme) {
    dim_backdrop(f, area);
    let text = help_lines_themed(prefix, theme);
    let total = text.len();
    let w = 80.min(area.width.saturating_sub(4));
    let h = (total as u16 + 2).min(area.height.saturating_sub(2));
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    let visible = h.saturating_sub(2) as usize;
    let scrolls = total > visible;
    let top = top.min(total.saturating_sub(visible));
    let title = if scrolls { " keys · ↑↓ scroll · any other key closes " } else { " keys · any key closes " };
    let mut block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(theme.popup_border))
        .padding(Padding::horizontal(1))
        .title(Span::styled(title, Style::new().fg(theme.popup_border).bold()));
    if scrolls {
        let end = (top + visible).min(total);
        block = block.title_bottom(Line::from(Span::styled(format!(" {}–{end} / {total} ", top + 1), theme.muted_style())).right_aligned());
    }
    f.render_widget(Clear, r);
    f.render_widget(Paragraph::new(text).scroll((top as u16, 0)).block(block), r);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Prefix;
    use crate::workspace::{Layout, Pane, Project, Tab, Workspace, WsDoc};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::style::Modifier;

    fn sample_app() -> WsApp {
        let mut app = WsApp::new(Prefix::Ctrl('b'), None);
        let doc = WsDoc {
            projects: vec![Project {
                id: "p1".into(),
                name: "shosha".into(),
                root: "/tmp".into(),
                collapsed: false,
                env: Default::default(),
                workspaces: vec![Workspace {
                    id: "w1".into(),
                    name: "frontend".into(),
                    folder: "/tmp".into(),
                    active_tab: 0,
                    tabs: vec![
                        Tab {
                            id: "t1".into(),
                            name: "editor".into(),
                            layout: Layout::Pane(Pane {
                                id: "pn1".into(),
                                name: Some("nvim".into()),
                                command: None,
                                terminal: None,
                                cwd: None,
                            }),
                            focus: "pn1".into(),
                            hidden: Vec::new(),
                            hidden_by: None,
                        },
                        Tab {
                            id: "t2".into(),
                            name: "shell".into(),
                            layout: Layout::Pane(Pane {
                                id: "pn2".into(),
                                name: None,
                                command: None,
                                terminal: None,
                                cwd: None,
                            }),
                            focus: "pn2".into(),
                            hidden: Vec::new(),
                            hidden_by: None,
                        },
                    ],
                }],
            }],
            extra: Default::default(),
        };
        app.on_doc(doc);
        app.open = Some("w1".into());
        app.set_screen(Rect::new(0, 0, 100, 30));
        app
    }

    fn render_lines(app: &WsApp, theme: &Theme) -> Vec<String> {
        let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
        term.draw(|f| draw(f, app, theme)).unwrap();
        let buf = term.backend().buffer();
        (0..30)
            .map(|y| (0..100).map(|x| buf[(x, y)].symbol()).collect::<String>())
            .collect()
    }

    #[test]
    fn renders_minimal_sidebar_breadcrumb_and_prefix_sheet() {
        let mut app = sample_app();
        let theme = Theme::default();

        // Sidebar focused: HIERO header + full rounded pane border + SIDEBAR badge.
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains("HIERO"));
        assert!(lines[0].contains("1 editor"));
        assert!(lines[1].contains('╭'), "workspace pane always has a clear rounded border");
        assert!(lines[29].contains("SIDEBAR"));

        // Workspace focused: zero-chrome bottom bar (no NORMAL bar on row 29).
        app.focus = Focus::Workspace;
        let lines = render_lines(&app, &theme);
        assert!(!lines[29].contains("NORMAL") && !lines[29].contains("SIDEBAR"));

        // Rail mode: compact 4-col rail shows project initial + breadcrumb in top bar.
        app.sidebar_rail = true;
        app.set_screen(Rect::new(0, 0, 100, 30));
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains("shosha › frontend"), "rail mode shows breadcrumb: {}", lines[0]);
        assert!(lines[1].starts_with(" S "), "rail shows project initial: {}", lines[1]);

        // Focusing sidebar in rail mode opens full overlay drawer with active panes section.
        app.focus = Focus::Sidebar;
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains("HIERO") && lines[0].contains("RAIL"));
        assert!(lines.iter().any(|l| l.contains("─ panes ")), "drawer shows inline active panes");

        // Sidebar hidden: breadcrumb appears in the top bar.
        app.focus = Focus::Workspace;
        app.set_sidebar(None, true);
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains("shosha › frontend"));

        // Prefix armed: floating bottom bar + columnar cheat sheet appear.
        app.armed = true;
        let lines = render_lines(&app, &theme);
        assert!(lines[29].contains("PREFIX"));
        let sheet = lines[20..29].join("\n");
        assert!(sheet.contains("Panes") && sheet.contains("Tabs") && sheet.contains("v/s") && sheet.contains("copy"));
    }

    #[test]
    fn confirm_dialog_and_theme_picker_and_tab_overflow_render() {
        let mut app = sample_app();
        let theme = Theme::default();

        // Structured confirm dialog shows keycap actions.
        app.dialog = Some(Dialog::Confirm {
            kind: ConfirmKind::Delete("w1".into()),
            message: "Delete workspace \"frontend\"?".into(),
        });
        let lines = render_lines(&app, &theme);
        let screen = lines.join("\n");
        assert!(screen.contains("[y]") && screen.contains("[k]") && screen.contains("[n]"));

        // Theme picker renders all presets without dimming backdrop.
        app.dialog = Some(Dialog::Theme { index: 1, previous: None });
        let lines = render_lines(&app, &theme);
        let screen = lines.join("\n");
        assert!(screen.contains("tokyo-night") && screen.contains("catppuccin-mocha"));

        // Tab overflow with many tabs shows ‹/› and hidden pane count.
        app.dialog = None;
        let ws = &mut app.doc.projects[0].workspaces[0];
        for i in 3..=12 {
            ws.tabs.push(Tab {
                id: format!("t{i}"),
                name: format!("workspace-tab-{i}"),
                layout: Layout::Pane(Pane {
                    id: format!("pn{i}"),
                    name: None,
                    command: None,
                    terminal: None,
                    cwd: None,
                }),
                focus: format!("pn{i}"),
                hidden: if i == 12 {
                    vec![Pane { id: "h1".into(), name: None, command: None, terminal: None, cwd: None }]
                } else {
                    Vec::new()
                },
                hidden_by: None,
            });
        }
        ws.active_tab = 11;
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains('‹'), "expected left overflow indicator: {}", lines[0]);
        assert!(lines[0].contains("1 hidden"), "expected hidden pane indicator: {}", lines[0]);
        assert!(lines[0].contains("12 workspace-tab-12"), "active tab must stay visible: {}", lines[0]);
    }

    #[test]
    fn dialog_dims_backdrop() {
        let mut app = sample_app();
        app.dialog = Some(Dialog::Help(0));
        let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
        term.draw(|f| draw(f, &app, &Theme::default())).unwrap();
        // Top-left cell (behind the centered help dialog) must be dimmed.
        assert!(term.backend().buffer()[(1, 0)].modifier.contains(Modifier::DIM));
    }

    #[test]
    fn short_dir_formats_relative_and_basename() {
        assert_eq!(short_dir("/home/cup/project/hiero", "/home/cup/project/hiero").as_deref(), Some("hiero"));
        assert_eq!(
            short_dir("/home/cup/project/hiero/crates/hiero", "/home/cup/project/hiero").as_deref(),
            Some("crates/hiero")
        );
        assert_eq!(short_dir("/etc/nginx/conf.d", "/home/cup/project/hiero").as_deref(), Some("conf.d"));
        assert_eq!(short_dir("", "/tmp"), None);
    }

    #[test]
    fn shell_pane_shows_folder_and_copy_draws_matches_and_scrollbar() {
        use crate::copy::Copy;
        use crate::widgets::PaneView;
        use crossterm::event::{KeyCode, KeyEvent};

        let mut app = sample_app();
        // Switch to tab 2 (the unnamed shell pane `pn2`) and give it a subdirectory cwd.
        app.doc.projects[0].workspaces[0].folder = "/home/cup/project/hiero".into();
        app.doc.projects[0].workspaces[0].active_tab = 1;
        if let Layout::Pane(p) = &mut app.doc.projects[0].workspaces[0].tabs[1].layout {
            p.cwd = Some("/home/cup/project/hiero/crates/hiero".into());
        }
        app.focus = Focus::Workspace;

        // Attach a synthetic PaneView with enough output to produce scrollback.
        let mut view = PaneView::new("t2".into(), 72, 26, 200);
        let mut feed = String::new();
        for i in 0..60 {
            feed.push_str(&format!("line {i:02} alpha beta\r\n"));
        }
        view.parser.process(feed.as_bytes());
        let mut c = Copy::new("pn2".into(), (72, 26), 1, view.parser.screen());
        // Search for "alpha" so matches are highlighted.
        for ch in "/alpha".chars() {
            c.key(view.parser.screen_mut(), KeyEvent::from(KeyCode::Char(ch)));
        }
        c.key(view.parser.screen_mut(), KeyEvent::from(KeyCode::Enter));
        let mut slot = crate::ws_app::Slot::default();
        slot.view = Some(view);
        app.slots.insert("pn2".into(), slot);
        app.copy = Some(c);

        let theme = Theme::default();
        let mut term = Terminal::new(TestBackend::new(100, 30)).unwrap();
        term.draw(|f| draw(f, &app, &theme)).unwrap();
        let buf = term.backend().buffer();

        // Pane top title row (y = 1) shows `shell · crates/hiero`.
        let top_row: String = (26..100).map(|x| buf[(x, 1)].symbol()).collect();
        assert!(top_row.contains("shell · crates/hiero"), "got: {top_row}");

        // Right border (x = 99) has at least one scrollbar thumb cell `┃`.
        let has_thumb = (2..28).any(|y| buf[(99, y)].symbol() == "┃");
        assert!(has_thumb, "expected copy-mode scrollbar thumb on right border");

        // At least one cell on screen has the search match background color.
        let match_bg = theme.copy_match().bg;
        let has_match = (2..28).any(|y| (27..99).any(|x| Some(buf[(x, y)].bg) == match_bg));
        assert!(has_match, "expected search match highlight");
    }

    #[test]
    fn inbox_modal_and_pane_telemetry_render() {
        let mut app = sample_app();
        app.focus = Focus::Workspace;
        // Attach a live terminal with progress & blocked message to pane `pn1`.
        if let Layout::Pane(p) = &mut app.doc.projects[0].workspaces[0].tabs[0].layout {
            p.terminal = Some("t1".into());
        }
        let t = hc_client::Terminal {
            address: "t1".into(),
            name: None,
            labels: Default::default(),
            argv: vec!["claude".into()],
            cwd: "/tmp".into(),
            state: hc_client::TerminalState::Live,
            created_ms: 0,
            finished_ms: None,
            cols: 80,
            rows: 24,
            title: String::new(),
            turn: 4,
            status: Some(hc_client::Status {
                state: "blocked".into(),
                app: "claude".into(),
                kind: Some("permission".into()),
                msg: "Allow Bash?".into(),
                progress: Some(50),
                title: String::new(),
            }),
            status_ms: Some(1_000),
            records: Default::default(),
            reported: true,
            foreground: None,
            pid: None,
            parent: None,
            template: None,
            keep: false,
            reason: None,
            exit_code: None,
            signal: None,
        };
        app.set.reset(1, vec![t]);

        let theme = Theme::default();
        let lines = render_lines(&app, &theme);
        let screen = lines.join("\n");
        assert!(screen.contains("▰▰▱▱ 50%"), "expected progress bar in pane header: {screen}");
        assert!(screen.contains("permission: Allow Bash?"), "expected status pill on pane border: {screen}");

        // Open the Agent Inbox modal and populate preview text.
        app.open_inbox();
        app.on_preview("t1", Ok("Do you want to run `cargo test`? (y/n)".into()));
        let lines = render_lines(&app, &theme);
        let screen = lines.join("\n");
        assert!(screen.contains("Agent Inbox"), "expected inbox title: {screen}");
        assert!(screen.contains("Do you want to run `cargo test`?"), "expected preview content: {screen}");
        assert!(screen.contains("approve/deny"), "expected inbox footer hints: {screen}");
    }
}
