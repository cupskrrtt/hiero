//! Drawing the workspace screen: sleek minimal sidebar, top tab bar, pane area,
//! segmented bottom bar, floating prefix cheat sheet, and dialogs.

mod dialogs;
mod inbox;
mod pane;
mod sidebar;
mod workflow;
#[cfg(test)]
mod tests;

pub use dialogs::help_lines;
pub use sidebar::{SidebarEntry, sidebar_cursor, sidebar_entries, sidebar_list_rect, sidebar_panes_rect, sidebar_top};

use crate::theme::Theme;
use crate::widgets::{dim_backdrop, draw_input};
use crate::workspace::WsStatus;
use crate::ws_app::{Dialog, Focus, WsApp};
use hc_client::AgentState;
use ratatui::Frame;
use ratatui::buffer::CellDiffOption;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap};

/// Default sidebar width, compact live rail width, and the range `<` `>` keep it in.
pub const SIDEBAR_W: u16 = 26;
pub const RAIL_W: u16 = 4;
pub const SIDEBAR_MIN: u16 = 16;
pub const SIDEBAR_MAX: u16 = 60;

/// Braille spinner frames for live working agents.
pub(super) const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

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

/// Whether a tab should display a status indicator dot.
fn tab_shows_dot(s: WsStatus) -> bool {
    matches!(s, WsStatus::Attention | WsStatus::Working | WsStatus::Done)
}

/// Compact formatted branch label (truncated to 18 cols) and dirty flag for the open workspace.
fn open_git_label(app: &WsApp) -> Option<(String, bool)> {
    let g = app.open.as_deref().and_then(|id| app.ws_git(id))?;
    Some((truncate_end(&g.branch, 18), g.dirty))
}

/// Width of the left breadcrumb in the tab bar (shown when sidebar is hidden or in compact rail mode).
fn breadcrumb_width(app: &WsApp) -> u16 {
    if app.sidebar_cols() > RAIL_W {
        return 0;
    }
    let Some((p, w)) = app.open_names() else { return 0 };
    let git_w = open_git_label(app)
        .map(|(b, dirty)| Span::raw(format!("  {b}{}", if dirty { "*" } else { "" })).width())
        .unwrap_or(0);
    (Span::raw(format!(" {p} › {w}")).width() + git_w + Span::raw("  │").width()) as u16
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
    if let Some(ws_id) = app.open.as_deref()
        && let Some(run) = app.workspace_run(ws_id)
        && run.status.is_active()
    {
        let (label, style) = match run.status {
            crate::workflow::RunStatus::WaitingApproval => (
                format!(" ◐ flow approve ({}/{}) ", run.stage + 1, run.stages.len().max(1)),
                Style::new().bg(theme.surface).fg(theme.warning).bold(),
            ),
            _ => (
                format!(" ▶ flow {}/{} ", run.stage + 1, run.stages.len().max(1)),
                Style::new().bg(theme.surface).fg(theme.accent).bold(),
            ),
        };
        right.push(Span::styled(label, style));
        right.push(Span::styled(" ", theme.bar_style()));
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

/// Display width of the right-side cockpit ticker (matching [`tab_right_spans`]).
fn tab_right_width(app: &WsApp, active: &crate::workspace::Tab) -> u16 {
    tab_right_spans(app, active, &Theme::default()).iter().map(|s| s.width() as u16).sum()
}

/// Column range `(start, width)` of the top-right `◐ project › ws` attention pill,
/// relative to the tabs bar's left edge, for mouse hit-testing.
pub fn attention_pill_span(app: &WsApp) -> Option<(u16, u16)> {
    let (_, active) = app.active()?;
    let (p, w, extra) = app.attention_summary()?;
    let bar_w = areas(app.screen_rect(), app.disconnected.is_some(), app.sidebar_cols()).tabs.width;
    let rw = tab_right_width(app, active);
    if rw > bar_w {
        return None;
    }
    let (working, _, _) = app.status_counts();
    let spin_w = if working > 0 { Span::raw(format!(" ⠋ {working} ")).width() as u16 } else { 0 };
    let flow_w = app
        .open
        .as_deref()
        .and_then(|id| app.workspace_run(id))
        .filter(|r| r.status.is_active())
        .map(|r| {
            let label = match r.status {
                crate::workflow::RunStatus::WaitingApproval => {
                    format!(" ◐ flow approve ({}/{}) ", r.stage + 1, r.stages.len().max(1))
                }
                _ => format!(" ▶ flow {}/{} ", r.stage + 1, r.stages.len().max(1)),
            };
            Span::raw(label).width() as u16 + 1
        })
        .unwrap_or(0);
    let more = if extra > 0 { format!(" +{extra}") } else { String::new() };
    let pill_w = Span::raw(format!(" ◐ {p} › {w}{more} ")).width() as u16;
    Some((bar_w - rw + spin_w + flow_w, pill_w))
}

/// Which slice `start..end` of tabs fits in the tab strip, keeping the active tab visible.
struct TabWindow {
    start: usize,
    end: usize,
    left_overflow: bool,
    right_overflow: bool,
    widths: Vec<u16>,
}

fn tab_window(app: &WsApp, bar_w: u16, right_w: u16) -> Option<TabWindow> {
    let (w, active) = app.active()?;
    let widths: Vec<u16> = w.tabs.iter().enumerate().map(|(i, t)| tab_cell_width(i, &t.name, app.tab_status(t))).collect();
    let active_idx = w.tabs.iter().position(|t| t.id == active.id).unwrap_or(0);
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
    let Some((_, active)) = app.active() else { return Vec::new() };
    let bar_w = areas(app.screen_rect(), app.disconnected.is_some(), app.sidebar_cols()).tabs.width;
    let right_w = tab_right_width(app, active);
    let Some(win) = tab_window(app, bar_w, right_w) else { return Vec::new() };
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

pub(super) fn dot(s: WsStatus, frame: usize, theme: &Theme) -> Span<'static> {
    match s {
        WsStatus::Attention => Span::styled("◐", Style::new().fg(theme.error).bold()),
        WsStatus::Working => Span::styled(SPINNER[frame % SPINNER.len()], Style::new().fg(theme.warning).bold()),
        WsStatus::Done => Span::styled("✓", Style::new().fg(theme.success)),
        WsStatus::Idle => Span::styled("○", theme.muted_style()),
        WsStatus::None => Span::styled("·", theme.muted_style()),
    }
}

pub(super) fn agent_dot(state: AgentState, frame: usize, theme: &Theme) -> Span<'static> {
    match state {
        AgentState::Blocked | AgentState::Error => dot(WsStatus::Attention, frame, theme),
        AgentState::Done => dot(WsStatus::Done, frame, theme),
        AgentState::Working => Span::styled(SPINNER[frame % SPINNER.len()], Style::new().fg(theme.warning)),
        AgentState::Idle => dot(WsStatus::Idle, frame, theme),
        AgentState::Unknown => Span::styled("·", Style::new().fg(theme.border)),
    }
}

/// Compact 4-cell progress bar for `0..=100` agent progress.
pub(super) fn progress_bar(pct: u8) -> &'static str {
    match pct {
        0..=12 => "▱▱▱▱",
        13..=37 => "▰▱▱▱",
        38..=62 => "▰▰▱▱",
        63..=87 => "▰▰▰▱",
        _ => "▰▰▰▰",
    }
}

/// Whether the contextual overlay bottom bar should be shown right now.
pub fn show_bottom(app: &WsApp) -> bool {
    app.armed || app.copy.is_some() || app.focus == Focus::Sidebar || app.current_flash().is_some()
}

/// Clear an overlay rectangle and blank any wide-char halves cut by its left or
/// right edges so closing a non-dimmed overlay never leaves stale border cells.
fn clear_overlay(f: &mut Frame, r: Rect) {
    let area = f.area();
    let buf = f.buffer_mut();
    for y in r.y..r.y.saturating_add(r.height).min(area.y + area.height) {
        if r.x > area.x
            && buf.cell((r.x, y)).is_some_and(|c| c.diff_option == CellDiffOption::Skip)
            && let Some(prev) = buf.cell_mut((r.x - 1, y))
        {
            let bg = prev.bg;
            prev.reset();
            prev.set_bg(bg);
        }
        let right = r.x.saturating_add(r.width);
        if right < area.x + area.width
            && let Some(next) = buf.cell_mut((right, y))
            && next.diff_option == CellDiffOption::Skip
        {
            next.reset();
        }
    }
    f.render_widget(Clear, r);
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
    pane::draw_panes(f, app, a.panes, theme);
    // Draw sidebar after panes so rail-mode overlay drawer floats cleanly over panes.
    let drawer_w = app.sidebar_drawer_cols();
    if drawer_w > 0 {
        let sb_rect = sidebar_rect(f.area(), banner, drawer_w);
        if app.sidebar_rail && app.focus != Focus::Sidebar {
            sidebar::draw_rail(f, app, sb_rect, theme);
        } else {
            if app.sidebar_rail {
                clear_overlay(f, sb_rect);
            }
            sidebar::draw_sidebar(f, app, sb_rect, theme);
        }
    }
    if show_bottom(app) && a.bottom.height > 0 {
        clear_overlay(f, a.bottom);
        draw_bottom(f, app, a.bottom, theme);
    }
    if app.armed && app.dialog.is_none() {
        draw_prefix_sheet(f, f.area(), &app.prefix.label(), theme);
    }
    match &app.dialog {
        Some(Dialog::Help(top)) => dialogs::draw_help(f, f.area(), &app.prefix.label(), *top, theme),
        Some(Dialog::Form(form)) => dialogs::draw_form(f, form, f.area(), theme),
        Some(Dialog::Confirm { kind, message }) => dialogs::draw_confirm(f, f.area(), kind, message, theme),
        Some(Dialog::Theme { index, .. }) => dialogs::draw_theme_picker(f, f.area(), *index, theme),
        Some(Dialog::Inbox(inbox)) => inbox::draw_inbox(f, app, inbox, f.area(), theme),
        Some(Dialog::Workflow(modal)) => workflow::draw_workflow(f, app, modal, f.area(), theme),
        None => {}
    }
}

/// Truncate `s` to fit within `max_w` display columns, appending `…` if cut.
pub(super) fn truncate_end(s: &str, max_w: usize) -> String {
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
pub(super) fn draw_centered(f: &mut Frame, area: Rect, lines: Vec<Line<'static>>) {
    if area.width == 0 || area.height == 0 {
        return;
    }
    let h = (lines.len() as u16).min(area.height);
    let y = area.y + area.height.saturating_sub(h) / 2;
    let r = Rect::new(area.x, y, area.width, h);
    f.render_widget(Paragraph::new(lines).alignment(Alignment::Center).wrap(Wrap { trim: false }), r);
}

/// Paint a proportional scrollbar thumb (`┃`) along column `x` for `total` items
/// over `track_h` visible rows, starting at `pos` items from the top.
pub(super) fn draw_scrollbar(f: &mut Frame, x: u16, track_y: u16, track_h: u16, total: usize, pos: usize, style: Style) {
    let track = track_h as usize;
    if total <= track || track == 0 {
        return;
    }
    let thumb_len = ((track * track) / total).clamp(1, track);
    let max_pos = total - track;
    let max_offset = track - thumb_len;
    let offset = (pos.min(max_pos) * max_offset + max_pos / 2) / max_pos;
    let buf = f.buffer_mut();
    for y in (track_y + offset as u16)..(track_y + (offset + thumb_len) as u16) {
        if let Some(cell) = buf.cell_mut((x, y)) {
            cell.set_symbol("┃");
            cell.set_style(style);
        }
    }
}

/// Render a centered modal frame with optional backdrop dimming and bottom hint,
/// clamping dimensions safely to `area` so small terminals never underflow.
#[allow(clippy::too_many_arguments)]
pub(super) fn popup_frame(
    f: &mut Frame,
    area: Rect,
    w: u16,
    h: u16,
    title: &str,
    border_color: Color,
    hint: Option<&str>,
    dim: bool,
    theme: &Theme,
) -> Rect {
    let w = w.min(area.width);
    let h = h.min(area.height);
    if dim {
        dim_backdrop(f, area);
    }
    let r = Rect::new(area.x + (area.width - w) / 2, area.y + (area.height - h) / 2, w, h);
    clear_overlay(f, r);
    let mut block = Block::new()
        .borders(Borders::ALL)
        .border_type(theme.border_popup)
        .border_style(Style::new().fg(border_color))
        .padding(Padding::horizontal(1))
        .title(Span::styled(title.to_string(), Style::new().fg(border_color).bold()));
    if let Some(hint) = hint {
        block = block.title_bottom(Line::from(Span::styled(hint.to_string(), theme.muted_style())).right_aligned());
    }
    let inner = block.inner(r);
    f.render_widget(block, r);
    inner
}

/// Top bar: elevated surface with optional breadcrumb (when sidebar is hidden),
/// scrollable tab strip with per-tab status dots, and right-aligned hidden/zoom chips.
fn draw_tabs(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    f.render_widget(Paragraph::new("").style(theme.bar_style()), area);
    let Some((w, active)) = app.active() else {
        f.render_widget(Paragraph::new(" no workspace open").style(theme.bar_muted()), area);
        return;
    };
    let right = tab_right_spans(app, active, theme);
    let rw: u16 = right.iter().map(|s| s.width() as u16).sum();
    let Some(win) = tab_window(app, area.width, rw) else { return };
    let mut spans: Vec<Span> = Vec::new();
    if app.sidebar_cols() <= RAIL_W
        && let Some((proj, ws)) = app.open_names()
    {
        spans.push(Span::styled(format!(" {proj} › "), theme.bar_muted()));
        spans.push(Span::styled(ws.to_string(), Style::new().fg(theme.text).bg(theme.bar_bg).bold()));
        if let Some((branch, dirty)) = open_git_label(app) {
            spans.push(Span::styled(format!("  {branch}"), theme.bar_muted()));
            if dirty {
                spans.push(Span::styled("*", Style::new().fg(theme.warning).bg(theme.bar_bg).bold()));
            }
        }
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

    let [left_area, right_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(rw.min(area.width))]).areas(area);
    f.render_widget(Paragraph::new(Line::from(spans)).style(theme.bar_style()), left_area);
    if !right.is_empty() {
        f.render_widget(Paragraph::new(Line::from(right)).alignment(Alignment::Right).style(theme.bar_style()), right_area);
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

pub(super) fn push_hint(spans: &mut Vec<Span<'static>>, key: &'static str, desc: &'static str, theme: &Theme) {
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
    clear_overlay(f, r);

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
        ("App", &[("e", "project env"), ("f", "workflow"), ("C", "theme"), ("?", "all keys"), ("^l", "redraw"), ("q", "quit")]),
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
