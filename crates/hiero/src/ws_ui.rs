//! Drawing the workspace screen: sleek minimal sidebar, top tab bar, pane area,
//! segmented bottom bar, floating prefix cheat sheet, and dialogs.

use crate::theme::Theme;
use crate::widgets::{dim_backdrop, draw_input, draw_multiline, draw_vt, popup};
use crate::workspace::WsStatus;
use crate::ws_app::{Dialog, Focus, Form, Row, WsApp};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Padding, Paragraph, Wrap};

/// Default sidebar width, and the range `<` `>` keep it in.
pub const SIDEBAR_W: u16 = 26;
pub const SIDEBAR_MIN: u16 = 16;
pub const SIDEBAR_MAX: u16 = 60;

pub struct Areas {
    pub banner: Rect,
    pub sidebar: Rect,
    /// The tabs bar, one line.
    pub tabs: Rect,
    /// Where the panes of the active tab go.
    pub panes: Rect,
    pub bottom: Rect,
}

/// `sidebar` is the wanted width in columns; 0 hides it. On a narrow screen
/// it gives way so the workspace keeps at least half.
pub fn areas(area: Rect, banner: bool, sidebar: u16) -> Areas {
    let [banner_row, body, bottom] =
        Layout::vertical([Constraint::Length(banner as u16), Constraint::Min(3), Constraint::Length(1)]).areas(area);
    let sb = if sidebar == 0 { 0 } else { sidebar.min(area.width / 2) };
    let [sidebar, work] = Layout::horizontal([Constraint::Length(sb), Constraint::Min(1)]).areas(body);
    let [tabs, panes] = Layout::vertical([Constraint::Length(1), Constraint::Min(1)]).areas(work);
    Areas { banner: banner_row, sidebar, tabs, panes, bottom }
}

/// The rows of the sidebar list (below the 1-line header, left of the right divider).
pub fn sidebar_inner(area: Rect) -> Rect {
    Rect::new(area.x, area.y.saturating_add(1), area.width.saturating_sub(1), area.height.saturating_sub(1))
}

/// The first row shown: the list scrolls just enough to keep the cursor in view.
pub fn sidebar_top(cursor: usize, height: usize) -> usize {
    (cursor + 1).saturating_sub(height)
}

/// Whether a tab should display a status indicator dot.
fn tab_shows_dot(s: WsStatus) -> bool {
    matches!(s, WsStatus::Attention | WsStatus::Working | WsStatus::Done)
}

/// Width of the left breadcrumb in the tab bar when the sidebar is hidden.
fn breadcrumb_width(app: &WsApp) -> u16 {
    if app.sidebar_cols() > 0 {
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

/// Where each tab sits in the tabs bar: `(first column, width)`, relative to
/// the bar's left edge. Matches [`draw_tabs`] exactly for mouse hit-testing.
pub fn tab_cells(app: &WsApp) -> Vec<(u16, u16)> {
    let Some((w, _)) = app.active() else { return Vec::new() };
    let mut x = breadcrumb_width(app).saturating_add(1);
    w.tabs
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let width = tab_cell_width(i, &t.name, app.tab_status(t));
            let cell = (x, width);
            x = x.saturating_add(width + 1);
            cell
        })
        .collect()
}

fn dot(s: WsStatus, theme: &Theme) -> Span<'static> {
    match s {
        WsStatus::Attention => Span::styled("◐", Style::new().fg(theme.error).bold()),
        WsStatus::Working => Span::styled("●", Style::new().fg(theme.warning)),
        WsStatus::Done => Span::styled("✓", Style::new().fg(theme.success)),
        WsStatus::Idle => Span::styled("○", theme.muted_style()),
        WsStatus::None => Span::styled("·", theme.muted_style()),
    }
}

pub fn draw(f: &mut Frame, app: &WsApp, theme: &Theme) {
    let a = areas(f.area(), app.disconnected.is_some(), app.sidebar_cols());
    if let Some(err) = &app.disconnected {
        let msg = if app.connected_once {
            format!(" ✗ lost herdr-core: {err} — reconnecting… ")
        } else {
            format!(" ✗ can't reach herdr-core: {err} — is it running? (hc server status) ")
        };
        f.render_widget(Paragraph::new(msg).style(theme.banner_error()), a.banner);
    }
    if a.sidebar.width > 0 {
        draw_sidebar(f, app, a.sidebar, theme);
    }
    draw_tabs(f, app, a.tabs, theme);
    draw_panes(f, app, a.panes, theme);
    draw_bottom(f, app, a.bottom, theme);
    if app.armed && app.dialog.is_none() {
        draw_prefix_sheet(f, f.area(), &app.prefix.label(), theme);
    }
    match &app.dialog {
        Some(Dialog::Help(top)) => draw_help(f, f.area(), &app.prefix.label(), *top, theme),
        Some(Dialog::Form(form)) => draw_form(f, form, f.area(), theme),
        Some(Dialog::Confirm { message, .. }) => draw_confirm(f, f.area(), message, theme),
        None => {}
    }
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

fn draw_sidebar(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    let focused = app.focus == Focus::Sidebar && app.dialog.is_none();
    let divider = Block::new().borders(Borders::RIGHT).border_style(theme.divider_style(focused));
    f.render_widget(divider, area);

    let content_w = area.width.saturating_sub(1);
    if content_w == 0 || area.height == 0 {
        return;
    }

    // 1-line header aligned with the tab bar.
    let header_area = Rect::new(area.x, area.y, content_w, 1);
    let [title_area, status_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(2)]).areas(header_area);
    let title_style = if focused { Style::new().fg(theme.accent).bold() } else { theme.muted_style().bold() };
    f.render_widget(Paragraph::new(Span::styled(" HIERO", title_style)), title_area);
    let conn = if app.disconnected.is_some() {
        Span::styled("○ ", Style::new().fg(theme.error))
    } else {
        Span::styled("● ", Style::new().fg(theme.success))
    };
    f.render_widget(Paragraph::new(conn), status_area);

    let inner = sidebar_inner(area);
    let rows = app.rows();
    if rows.is_empty() {
        draw_centered(
            f,
            inner,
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
    let cursor = rows.iter().position(|r| r.id() == app.sel).unwrap_or(0);
    let h = inner.height as usize;
    let top = sidebar_top(cursor, h);
    for (i, row) in rows.iter().enumerate().skip(top).take(h) {
        let line = match row {
            Row::Project(id) => {
                let Some(p) = app.doc.project(id) else { continue };
                let mut spans = vec![
                    Span::styled(if p.collapsed { " ▸ " } else { " ▾ " }, theme.muted_style()),
                    Span::styled(p.name.clone(), Style::new().bold()),
                ];
                if p.collapsed {
                    let st = app.project_status(id);
                    if st != WsStatus::None {
                        spans.push(Span::raw(" "));
                        spans.push(dot(st, theme));
                    }
                }
                Line::from(spans)
            }
            Row::Workspace(id) => {
                let Some((_, w)) = app.doc.workspace(id) else { continue };
                let open = app.open.as_deref() == Some(id.as_str());
                let mark = if open { Span::styled(" ▎ ", Style::new().fg(theme.accent)) } else { Span::raw("   ") };
                let name = if open { Span::styled(w.name.clone(), Style::new().bold()) } else { Span::raw(w.name.clone()) };
                Line::from(vec![mark, dot(app.ws_status(id), theme), Span::raw(" "), name])
            }
        };
        let y = inner.y + (i - top) as u16;
        let r = Rect::new(inner.x, y, inner.width, 1);
        let style = if i == cursor && focused { theme.sidebar_cursor_style() } else { Style::new() };
        if i == cursor && focused {
            f.render_widget(Clear, r);
        }
        f.render_widget(Paragraph::new(line).style(style), r);
    }
}

/// Top bar: optional breadcrumb (when sidebar is hidden), tab strip with per-tab
/// status dots, and right-aligned zoom indicator.
fn draw_tabs(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    let Some((w, active)) = app.active() else {
        f.render_widget(Paragraph::new(" no workspace open").style(theme.muted_style()), area);
        return;
    };
    let mut spans: Vec<Span> = Vec::new();
    if app.sidebar_cols() == 0
        && let Some((proj, ws)) = app.open_names()
    {
        spans.push(Span::styled(format!(" {proj} › "), theme.muted_style()));
        spans.push(Span::styled(ws.to_string(), Style::new().bold()));
        spans.push(Span::styled("  │", theme.muted_style()));
    }
    spans.push(Span::raw(" "));
    for (i, t) in w.tabs.iter().enumerate() {
        let st = app.tab_status(t);
        let is_active = t.id == active.id;
        let shows_dot = tab_shows_dot(st);
        if is_active {
            let style = theme.badge_accent();
            if shows_dot {
                spans.push(Span::styled(format!(" {} {} ", i + 1, t.name), style));
                spans.push(Span::styled(format!("{} ", dot_char(st)), style));
            } else {
                spans.push(Span::styled(format!(" {} {} ", i + 1, t.name), style));
            }
        } else {
            spans.push(Span::styled(format!(" {} ", i + 1), theme.muted_style()));
            spans.push(Span::styled(format!("{} ", t.name), theme.muted_style()));
            if shows_dot {
                spans.push(dot(st, theme));
                spans.push(Span::raw(" "));
            }
        }
        spans.push(Span::raw(" "));
    }

    let right = app.zoomed().then(|| {
        let panes = active.layout.panes();
        let idx = panes.iter().position(|p| p.id == active.focus).map(|i| i + 1).unwrap_or(1);
        Span::styled(format!(" zoom {idx}/{} ", panes.len()), Style::new().fg(theme.warning).bold())
    });
    let rw = right.as_ref().map(|s| s.width() as u16).unwrap_or(0);
    let [left_area, right_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(rw.min(area.width))]).areas(area);
    f.render_widget(Paragraph::new(Line::from(spans)), left_area);
    if let Some(r) = right {
        f.render_widget(Paragraph::new(Line::from(r)), right_area);
    }
}

fn dot_char(s: WsStatus) -> &'static str {
    match s {
        WsStatus::Attention => "◐",
        WsStatus::Working => "●",
        WsStatus::Done => "✓",
        WsStatus::Idle => "○",
        WsStatus::None => "·",
    }
}

/// Every pane of the active tab in its own rounded box.
fn draw_panes(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    let rects = app.pane_rects();
    if rects.is_empty() {
        let label = app.prefix.label();
        let lines = if app.doc.projects.is_empty() {
            vec![
                Line::from(Span::styled("No projects yet", Style::new().bold())),
                Line::from(""),
                Line::from(vec![
                    Span::styled("Press ", theme.muted_style()),
                    Span::styled(format!("{label} N"), theme.keycap()),
                    Span::styled(" to add a project", theme.muted_style()),
                ]),
            ]
        } else {
            vec![
                Line::from(Span::styled("No workspace open", Style::new().bold())),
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
    let in_workspace = app.focus == Focus::Workspace && app.dialog.is_none();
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

    // Top-left: optional per-pane status dot + title (+ short folder for shell panes).
    let mut title_left = vec![Span::raw(" ")];
    let st = app.pane_status(id);
    if st != WsStatus::None {
        title_left.push(dot(st, theme));
        title_left.push(Span::raw(" "));
    }
    let is_shell = pane.name.is_none() && pane.command.is_none();
    let name = pane.name.as_deref().or(pane.command.as_deref()).unwrap_or("shell");
    let dir_suffix = is_shell
        .then(|| short_dir(pane.cwd.as_deref().unwrap_or(&ws.folder), &ws.folder))
        .flatten();
    title_left.push(Span::styled(
        if dir_suffix.is_some() { name.to_string() } else { format!("{name} ") },
        if is_focused { Style::new().bold() } else { theme.muted_style() },
    ));
    if let Some(dir) = dir_suffix {
        title_left.push(Span::styled(format!(" · {dir} "), theme.muted_style()));
    }

    // Top-right: copy badge, ended label, and terminal address.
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
    if let Some(why) = ended {
        title_right.push(Span::styled(format!(" ended: {why} "), Style::new().fg(theme.error)));
        color = Style::new().fg(theme.error);
    }
    if let Some(v) = view {
        title_right.push(Span::styled(format!(" {} ", v.addr), theme.muted_style()));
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
            Line::from(Span::styled(format!("Can't open pane: {err}"), Style::new().fg(theme.error))),
            Line::from(vec![
                Span::styled("Press ", theme.muted_style()),
                Span::styled("Enter", theme.keycap()),
                Span::styled(" to try again", theme.muted_style()),
            ]),
        ],
        None if idle => vec![
            Line::from(Span::styled("Not running", theme.muted_style())),
            Line::from(vec![
                Span::styled("Press ", theme.muted_style()),
                Span::styled("Enter", theme.keycap()),
                Span::styled(" to start", theme.muted_style()),
            ]),
        ],
        None => vec![Line::from(Span::styled("opening…", theme.muted_style()))],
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
        f.render_widget(Paragraph::new(if p.forward { " /" } else { " ?" }).style(theme.keycap()), prefix_area);
        draw_input(f, input, &p.input, true, theme);
        return;
    }

    let mut left_spans: Vec<Span> = Vec::new();
    if app.armed {
        left_spans.push(Span::styled(" PREFIX ", theme.badge_warning()));
        left_spans.push(Span::styled(" waiting for command… (esc cancels)", theme.muted_style()));
    } else if let Some((msg, error)) = app.current_flash() {
        let style = if error { Style::new().fg(theme.error) } else { Style::new().fg(theme.success) };
        left_spans.push(Span::styled(format!(" {msg}"), style));
    } else if app.copy.is_some() {
        left_spans.push(Span::styled(" COPY ", theme.badge_warning()));
        left_spans.push(Span::raw(" "));
        push_hint(&mut left_spans, "hjkl", "move", theme);
        push_hint(&mut left_spans, "v/V", "select", theme);
        push_hint(&mut left_spans, "y", "copy", theme);
        push_hint(&mut left_spans, "/?", "search", theme);
        push_hint(&mut left_spans, "q", "exit", theme);
    } else if app.focus == Focus::Sidebar {
        left_spans.push(Span::styled(" SIDEBAR ", theme.badge_accent()));
        left_spans.push(Span::raw(" "));
        push_hint(&mut left_spans, "j/k", "move", theme);
        push_hint(&mut left_spans, "enter", "open", theme);
        push_hint(&mut left_spans, "a/A", "add", theme);
        push_hint(&mut left_spans, "r", "rename", theme);
        push_hint(&mut left_spans, "D", "del", theme);
        push_hint(&mut left_spans, "esc", "back", theme);
    } else {
        left_spans.push(Span::styled(" NORMAL ", theme.mode_muted()));
        if let Some((proj, ws)) = app.open_names() {
            left_spans.push(Span::styled(format!(" {proj} › "), theme.muted_style()));
            left_spans.push(Span::styled(ws.to_string(), Style::new().bold()));
        }
    }

    let mut right_spans: Vec<Span> = Vec::new();
    if let Some((p, w)) = app.attention() {
        right_spans.push(Span::styled(format!("◐ {p} › {w}  "), Style::new().fg(theme.error).bold()));
    }
    right_spans.push(Span::styled(format!("{label} ? "), theme.muted_style()));
    let right_line = Line::from(right_spans);
    let rw = right_line.width() as u16;
    let [left_area, right_area] = Layout::horizontal([Constraint::Min(1), Constraint::Length(rw.min(area.width / 2))]).areas(area);
    f.render_widget(Paragraph::new(Line::from(left_spans)), left_area);
    f.render_widget(Paragraph::new(right_line).alignment(Alignment::Right), right_area);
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
    let w = 78u16.min(area.width.saturating_sub(2));
    let h = 5u16;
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
}

fn draw_confirm(f: &mut Frame, area: Rect, message: &str, theme: &Theme) {
    let longest = message.lines().map(|l| l.chars().count()).max().unwrap_or(0) as u16;
    let w = (longest + 6).min(area.width.saturating_sub(4)).max(34);
    let inner_w = w.saturating_sub(4).max(1) as usize;
    let rows: usize = message.lines().map(|l| 1 + l.chars().count() / inner_w).sum();
    let h = (rows as u16 + 2).min(area.height.saturating_sub(4));
    let inner = popup(f, area, w, h, "confirm", theme);
    f.render_widget(
        Paragraph::new(message.to_string()).wrap(Wrap { trim: false }).style(Style::new().fg(theme.warning)),
        inner,
    );
}

fn draw_form(f: &mut Frame, form: &Form, area: Rect, theme: &Theme) {
    // A field of several lines gets a block of rows.
    let height = |f: &crate::ws_app::Field| if f.input.multiline { 10u16.min(area.height.saturating_sub(9)).max(3) } else { 1 };
    let h: u16 = form.fields.iter().map(|f| height(f) + 1).sum::<u16>() + 3;
    let inner = popup(f, area, 66, h + 2, &form.title, theme);
    let mut constraints: Vec<Constraint> =
        form.fields.iter().flat_map(|fl| [Constraint::Length(height(fl)), Constraint::Length(1)]).collect();
    constraints.extend([Constraint::Length(1), Constraint::Min(1)]);
    let rows = Layout::vertical(constraints).split(inner);
    for (i, field) in form.fields.iter().enumerate() {
        let [mark, label, input] = Layout::horizontal([Constraint::Length(2), Constraint::Length(8), Constraint::Min(1)]).areas(rows[i * 2]);
        let focused = i == form.focus;
        if focused {
            f.render_widget(Paragraph::new(Span::styled("▎ ", Style::new().fg(theme.accent))), mark);
        }
        let style = if focused { Style::new().bold() } else { theme.muted_style() };
        f.render_widget(Paragraph::new(field.label).style(style), label);
        if field.input.multiline {
            draw_multiline(f, input, &field.input, focused, theme);
        } else {
            draw_input(f, input, &field.input, focused, theme);
        }
    }
    let n = form.fields.len() * 2;
    if let Some(e) = &form.error {
        f.render_widget(Paragraph::new(e.clone()).style(Style::new().fg(theme.error)).wrap(Wrap { trim: false }), rows[n]);
    }
    let hint = if form.fields.iter().any(|f| f.input.multiline) {
        "KEY=VALUE per line · # comment · enter newline · ctrl+s save · esc cancel"
    } else {
        "tab next · enter ok · esc cancel"
    };
    f.render_widget(Paragraph::new(hint).style(theme.muted_style()), rows[n + 1]);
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
        row("< / >", "narrower / wider sidebar"),
        row("n / N", "new workspace in this project / new project"),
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

        // Sidebar focused: HIERO header + rounded pane border + SIDEBAR badge.
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains("HIERO"));
        assert!(lines[0].contains("1 editor"));
        assert!(lines[1].contains('╭'), "rounded pane border by default");
        assert!(lines[29].contains("SIDEBAR"));

        // Workspace focused: NORMAL badge.
        app.focus = Focus::Workspace;
        let lines = render_lines(&app, &theme);
        assert!(lines[29].contains("NORMAL"));

        // Sidebar hidden: breadcrumb appears in the top bar.
        app.set_sidebar(None, true);
        let lines = render_lines(&app, &theme);
        assert!(lines[0].contains("shosha › frontend"));

        // Prefix armed: floating cheat sheet appears above the bottom bar.
        app.armed = true;
        let lines = render_lines(&app, &theme);
        assert!(lines[29].contains("PREFIX"));
        assert!(lines[25].contains("v/s") && lines[26].contains("copy"));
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
}
