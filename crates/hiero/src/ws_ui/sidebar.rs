//! Sidebar rendering: compact 4-column live rail and inflated project/workspace card.

use super::{RAIL_W, dot, draw_centered, draw_scrollbar, truncate_end};
use crate::theme::Theme;
use crate::workspace::WsStatus;
use crate::ws_app::{Focus, Row, WsApp};
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};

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

/// Index of `sel` in `entries`, defaulting to 0.
pub fn sidebar_cursor(entries: &[SidebarEntry], sel: &str) -> usize {
    entries
        .iter()
        .position(|e| matches!(e, SidebarEntry::Row(r) if r.id() == sel))
        .unwrap_or(0)
}

/// Height reserved for the bottom `─ panes ─` drawer inside an inflated sidebar.
fn pane_section_h(app: &WsApp, inner_h: u16) -> u16 {
    let count = app.active().map(|(_, tab)| tab.layout.panes().len()).unwrap_or(0);
    if count > 0 && inner_h >= 9 {
        (count as u16 + 1).min(inner_h / 3).max(2)
    } else {
        0
    }
}

/// The rows of the sidebar list (excluding borders, header, and the bottom panes drawer).
/// Shared by drawing and mouse hit-testing.
pub fn sidebar_list_rect(app: &WsApp, area: Rect) -> Rect {
    if area.width <= RAIL_W {
        Rect::new(area.x, area.y.saturating_add(1), area.width.saturating_sub(1), area.height.saturating_sub(1))
    } else {
        let inner = Rect::new(
            area.x.saturating_add(1),
            area.y.saturating_add(1),
            area.width.saturating_sub(2),
            area.height.saturating_sub(2),
        );
        let ph = pane_section_h(app, inner.height);
        Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(ph))
    }
}

/// Clickable pane rows inside the bottom `─ panes ─` drawer of an inflated sidebar.
pub fn sidebar_panes_rect(app: &WsApp, area: Rect) -> Rect {
    if area.width <= RAIL_W || area.width < 4 || area.height < 3 {
        return Rect::default();
    }
    let inner = Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(1),
        area.width.saturating_sub(2),
        area.height.saturating_sub(2),
    );
    let ph = pane_section_h(app, inner.height);
    if ph < 2 {
        return Rect::default();
    }
    Rect::new(inner.x, inner.y + inner.height.saturating_sub(ph) + 1, inner.width, ph - 1)
}

/// The first row shown: the list scrolls just enough to keep the cursor in view.
pub fn sidebar_top(cursor: usize, height: usize) -> usize {
    (cursor + 1).saturating_sub(height)
}

/// Compact 4-column segmented live rail: recessed surface, project initials,
/// `───┤` project separators, and animated workspace status spinners.
pub(super) fn draw_rail(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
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

    let inner = sidebar_list_rect(app, area);
    let entries = sidebar_entries(app);
    if entries.is_empty() {
        return;
    }
    let open_proj = app.open.as_deref().and_then(|id| app.doc.workspace(id)).map(|(p, _)| p.id.as_str());
    let cursor = sidebar_cursor(&entries, &app.sel);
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
                let st = app.project_status(id);
                let glyph = if p.collapsed && st != WsStatus::None {
                    let d = dot(st, app.anim_frame, theme);
                    Span::styled(d.content, d.style.bg(theme.bar_bg))
                } else {
                    Span::styled(initial, style)
                };
                let line = Line::from(vec![Span::styled(" ", theme.bar_style()), glyph]);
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
    draw_scrollbar(f, divider_x, inner.y, inner.height, entries.len(), top, theme.divider_style(false));
}

/// Inflated project & workspace switcher: full 4-sided rounded card with tree rails
/// and a joined bottom `├─ panes ─┤` drawer.
pub(super) fn draw_sidebar(f: &mut Frame, app: &WsApp, area: Rect, theme: &Theme) {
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

    let ph = pane_section_h(app, inner.height);
    let list_area = Rect::new(inner.x, inner.y, inner.width, inner.height.saturating_sub(ph));
    let panes_section = Rect::new(inner.x, inner.y + list_area.height, inner.width, ph);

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
    let cursor = sidebar_cursor(&entries, &app.sel);
    let h = list_area.height as usize;
    let top = sidebar_top(cursor, h);
    let max_w = list_area.width as usize;

    for (i, entry) in entries.iter().enumerate().skip(top).take(h) {
        let y = list_area.y + (i - top) as u16;
        let r = Rect::new(list_area.x, y, list_area.width, 1);
        let SidebarEntry::Row(row) = entry else { continue };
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
                let content_w = max_w.saturating_sub(6);
                let git_badge = app.ws_git(id).and_then(|g| {
                    let name_w = Span::raw(w.name.as_str()).width();
                    let min_name = name_w.min(10);
                    let avail = content_w.saturating_sub(min_name + 1); // 1 space gap
                    if avail < 3 {
                        return None;
                    }
                    let b = truncate_end(&g.branch, avail.saturating_sub(usize::from(g.dirty)).min(14));
                    let total = 1 + Span::raw(b.as_str()).width() + usize::from(g.dirty);
                    Some((b, g.dirty, total))
                });
                let name_budget = content_w.saturating_sub(git_badge.as_ref().map_or(0, |(_, _, tw)| *tw));
                let name_text = truncate_end(&w.name, name_budget);
                let name = if open {
                    Span::styled(name_text, Style::new().fg(theme.text).bold())
                } else if is_cursor {
                    Span::styled(name_text, Style::new().fg(theme.text))
                } else {
                    Span::styled(name_text, theme.muted_style())
                };
                let bg = open.then_some(theme.bar_bg);
                let mut spans = vec![
                    Span::styled(branch, Style::new().fg(theme.border)),
                    mark,
                    dot(app.ws_status(id), app.anim_frame, theme),
                    Span::raw(" "),
                    name,
                ];
                if let Some((b, dirty, _)) = git_badge {
                    spans.push(Span::styled(format!(" {b}"), theme.muted_style()));
                    if dirty {
                        spans.push(Span::styled("*", Style::new().fg(theme.warning).bold()));
                    }
                }
                (Line::from(spans), bg)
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
    draw_scrollbar(f, area.x + area.width - 1, list_area.y, list_area.height, entries.len(), top, border_style);

    if ph >= 2 {
        draw_sidebar_panes(f, app, area, panes_section, border_style, max_w, theme);
    }
}

/// Joined `├─ panes ───┤` drawer at the bottom of the inflated sidebar card.
fn draw_sidebar_panes(
    f: &mut Frame,
    app: &WsApp,
    card: Rect,
    section: Rect,
    border_style: Style,
    max_w: usize,
    theme: &Theme,
) {
    let Some((_, tab)) = app.active() else { return };
    let sep_y = section.y;
    let rule = "─".repeat((section.width as usize).saturating_sub(8));
    let hdr = Line::from(vec![
        Span::styled("─ panes ", theme.muted_style()),
        Span::styled(rule, border_style),
    ]);
    f.render_widget(Paragraph::new(hdr), Rect::new(section.x, sep_y, section.width, 1));
    let buf = f.buffer_mut();
    if let Some(cell) = buf.cell_mut((card.x, sep_y)) {
        cell.set_symbol("├");
        cell.set_style(border_style);
    }
    if let Some(cell) = buf.cell_mut((card.x + card.width - 1, sep_y)) {
        cell.set_symbol("┤");
        cell.set_style(border_style);
    }
    for (idx, p) in tab.layout.panes().into_iter().take((section.height - 1) as usize).enumerate() {
        let y = section.y + 1 + idx as u16;
        let r = Rect::new(section.x, y, section.width, 1);
        let is_focus = p.id == tab.focus;
        let label = p.name.as_deref().or(p.command.as_deref()).unwrap_or("shell");
        let lead = if is_focus { Span::styled(" ▸ ", Style::new().fg(theme.accent)) } else { Span::raw("   ") };
        let text = truncate_end(label, max_w.saturating_sub(5));
        let tstyle = if is_focus { Style::new().fg(theme.text) } else { theme.muted_style() };
        let line = Line::from(vec![lead, dot(app.pane_status(&p.id), app.anim_frame, theme), Span::raw(" "), Span::styled(text, tstyle)]);
        f.render_widget(Paragraph::new(line), r);
    }
}
