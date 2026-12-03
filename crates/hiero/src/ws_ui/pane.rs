//! Pane grid rendering: pane chrome, telemetry badges, vt100 screen, and copy mode.

use super::{dot, draw_centered, draw_scrollbar, progress_bar, truncate_end};
use crate::theme::Theme;
use crate::widgets::draw_vt;
use crate::workspace::WsStatus;
use crate::ws_app::{Focus, WsApp, format_elapsed, now_ms};
use hc_client::AgentState;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders};

/// Every pane of the active tab in its own rounded box.
pub(super) fn draw_panes(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
    let rects = app.pane_rects();
    if rects.is_empty() {
        let label = app.prefix.label();
        let (heading, key, action) = if app.doc.projects.is_empty() {
            ("No projects yet", format!("{label} N"), " to add a project")
        } else {
            ("No workspace open", format!("{label} w"), " to pick a workspace")
        };
        draw_centered(
            f,
            area,
            vec![
                Line::from(Span::styled(heading, Style::new().fg(theme.text).bold())),
                Line::from(""),
                Line::from(vec![
                    Span::styled("Press ", theme.muted_style()),
                    Span::styled(key, theme.keycap()),
                    Span::styled(action, theme.muted_style()),
                ]),
            ],
        );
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
pub(super) fn short_dir(cwd: &str, ws_folder: &str) -> Option<String> {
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
    let copy = app.copy_of(id);
    let telemetry = ended.is_none().then(|| app.pane_telemetry(id)).flatten();

    // Top-right: copy badge, ended label, telemetry, and optional terminal address.
    let avail = r.width.saturating_sub(2) as usize;
    let mut title_right: Vec<Span> = Vec::new();
    if let (Some(c), Some(v)) = (copy, view) {
        let s = v.parser.screen();
        let up = c.lines_up(s);
        let what = if c.anchor.is_some() { "copy · sel" } else { "copy" };
        title_right.push(Span::styled(format!(" {what} · {up}/{} ", s.scrollback_len()), theme.badge_warning()));
        title_right.push(Span::raw(" "));
    }
    let mut color = theme.border_style(is_focused, in_workspace);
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
    if addr_span.is_some()
        && right_core_w + addr_w + 1 + 1 + lead_w + 8 <= avail
        && let Some(s) = addr_span
    {
        title_right.push(s);
    }
    let right_w: usize = title_right.iter().map(|s| s.width()).sum();
    let left_budget = avail.saturating_sub(right_w + usize::from(right_w > 0));
    let name_and_dir_budget = left_budget.saturating_sub(1 + lead_w + 1);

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
    block = add_bottom_title(block, r.width, is_focused, ended.is_some(), idle, slot.is_some_and(|s| s.error.is_some()), telemetry, theme);
    let inner = block.inner(r);
    f.render_widget(block, r);

    if let Some(view) = view {
        draw_vt(f, &view.parser, inner, copy.is_none() && is_focused && in_workspace && ended.is_none());
        if let Some(c) = copy {
            let screen = view.parser.screen();
            draw_copy(f, c, screen, inner, in_workspace, theme);
            let total_sb = screen.scrollback_len();
            if total_sb > 0 && r.width > 0 {
                let pos = total_sb.saturating_sub(c.lines_up(screen).min(total_sb));
                draw_scrollbar(
                    f,
                    r.x + r.width - 1,
                    inner.y,
                    inner.height,
                    total_sb + usize::from(inner.height),
                    pos,
                    Style::new().fg(theme.warning),
                );
            }
        }
        return;
    }
    draw_empty_pane(f, inner, slot.and_then(|s| s.error.as_deref()), idle, theme);
}

#[allow(clippy::too_many_arguments)]
fn add_bottom_title<'a>(
    block: Block<'a>,
    width: u16,
    is_focused: bool,
    ended: bool,
    idle: bool,
    has_err: bool,
    telemetry: Option<(&hc_client::Status, Option<u64>)>,
    theme: &Theme,
) -> Block<'a> {
    if is_focused && (ended || idle || has_err) {
        let hint = if ended {
            " Enter: start a new shell "
        } else if idle {
            " Enter: start "
        } else {
            " Enter: retry "
        };
        return block.title_bottom(Line::from(Span::styled(hint, theme.muted_style())).right_aligned());
    }
    let Some((status, _)) = telemetry else { return block };
    let msg = status.msg.trim();
    let kind = status.kind.as_deref().filter(|k| !k.is_empty());
    let label = match (kind, msg.is_empty()) {
        (Some(k), false) => Some(format!("{k}: {msg}")),
        (Some(k), true) => Some(k.to_string()),
        (None, false) => Some(msg.to_string()),
        (None, true) => None,
    };
    let max_w = width.saturating_sub(6) as usize;
    let Some(text) = label.filter(|_| max_w >= 6) else { return block };
    let style = match AgentState::from_word(&status.state) {
        AgentState::Blocked | AgentState::Error => Style::new().bg(theme.surface).fg(theme.error).bold(),
        AgentState::Done => Style::new().fg(theme.success),
        _ => theme.muted_style(),
    };
    block.title_bottom(Line::from(Span::styled(format!(" {} ", truncate_end(&text, max_w)), style)))
}

fn draw_empty_pane(f: &mut Frame, inner: Rect, error: Option<&str>, idle: bool, theme: &Theme) {
    let lines = match error {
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
