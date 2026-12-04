//! Global Agent Cockpit Inbox modal rendering: agent list, live preview, and footer.

use super::{agent_dot, draw_centered, popup_frame, progress_bar, push_hint, truncate_end};
use crate::theme::Theme;
use crate::widgets::draw_input;
use crate::ws_app::{InboxEntry, InboxState, WsApp, format_elapsed, now_ms};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

pub(super) fn draw_inbox(f: &mut Frame, app: &WsApp, inbox: &InboxState, area: Rect, theme: &Theme) {
    if area.width < 24 || area.height < 8 {
        return;
    }
    let entries = app.inbox_entries(inbox.show_all);
    let cursor = if entries.is_empty() { 0 } else { inbox.cursor.min(entries.len() - 1) };
    let selected = entries.get(cursor);

    let w = (area.width * 88 / 100).clamp(44, 118).min(area.width.saturating_sub(2));
    let h = (area.height * 78 / 100).clamp(12, 34).min(area.height.saturating_sub(2));
    let mode_tag = if inbox.show_all { "all live" } else { "agents" };
    let title = format!(" Agent Inbox · {} {} ", entries.len(), mode_tag);
    let inner = popup_frame(f, area, w, h, &title, theme.popup_border, None, true, theme);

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

    draw_inbox_list(f, &entries, cursor, inbox.show_all, app.anim_frame, now_ms(), list_area, theme);
    draw_inbox_preview(f, selected, inbox, app.anim_frame, preview_area, theme);
    draw_inbox_footer(f, inbox, selected.is_some_and(|e| e.location.is_none()), footer, theme);
}

#[allow(clippy::too_many_arguments)]
fn draw_inbox_list(
    f: &mut Frame,
    entries: &[InboxEntry],
    cursor: usize,
    show_all: bool,
    anim_frame: usize,
    now: u64,
    area: Rect,
    theme: &Theme,
) {
    if entries.is_empty() {
        let msg = if show_all {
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
        draw_centered(f, area, msg);
        return;
    }

    let row_h = 2usize;
    let visible = (area.height as usize / row_h).max(1);
    let top = cursor.saturating_sub(visible / 2).min(entries.len().saturating_sub(visible));
    for (entry_idx, entry) in entries.iter().enumerate().skip(top).take(visible) {
        let y = area.y + ((entry_idx - top) * row_h) as u16;
        if y >= area.y + area.height {
            break;
        }
        let is_sel = entry_idx == cursor;
        let row_bg = if is_sel { theme.sidebar_cursor_style() } else { Style::new() };
        let r1 = Rect::new(area.x, y, area.width, 1);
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
            agent_dot(entry.state, anim_frame, theme),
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
        if y + 1 < area.y + area.height {
            let r2 = Rect::new(area.x, y + 1, area.width, 1);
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

fn draw_inbox_preview(
    f: &mut Frame,
    selected: Option<&InboxEntry>,
    inbox: &InboxState,
    anim_frame: usize,
    area: Rect,
    theme: &Theme,
) {
    let Some(entry) = selected else {
        draw_centered(f, area, vec![Line::from(Span::styled("Select a terminal to preview", theme.muted_style()))]);
        return;
    };
    let [hdr_area, body_area] = Layout::vertical([Constraint::Length(2), Constraint::Min(1)]).areas(area);
    let mut hdr_spans = vec![
        Span::raw(" "),
        agent_dot(entry.state, anim_frame, theme),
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
}

fn draw_inbox_footer(f: &mut Frame, inbox: &InboxState, is_unmanaged: bool, area: Rect, theme: &Theme) {
    if let Some(reply) = &inbox.reply {
        let [lbl, inp, hint] = Layout::horizontal([
            Constraint::Length(9),
            Constraint::Min(1),
            Constraint::Length(24),
        ])
        .areas(area);
        f.render_widget(Paragraph::new(Span::styled(" reply › ", Style::new().fg(theme.accent).bold())), lbl);
        draw_input(f, inp, reply, "type reply to agent…", true, theme);
        f.render_widget(
            Paragraph::new(Span::styled(" enter send · esc cancel", theme.muted_style())).alignment(Alignment::Right),
            hint,
        );
    } else if let Some((msg, is_err)) = &inbox.note {
        let (icon, color) = if *is_err { ("✗", theme.error) } else { ("●", theme.success) };
        f.render_widget(Paragraph::new(Span::styled(format!(" {icon} {msg}"), Style::new().fg(color))), area);
    } else {
        let mut hints = Vec::new();
        if is_unmanaged {
            push_hint(&mut hints, "p/t", "adopt", theme);
        } else {
            push_hint(&mut hints, "enter", "jump", theme);
        }
        push_hint(&mut hints, "y/n", "approve/deny", theme);
        push_hint(&mut hints, "s", "reply", theme);
        push_hint(&mut hints, "^c", "interrupt", theme);
        push_hint(&mut hints, "r", "refresh", theme);
        push_hint(&mut hints, "u", if inbox.show_all { "agents" } else { "all" }, theme);
        push_hint(&mut hints, "esc", "close", theme);
        f.render_widget(Paragraph::new(Line::from(hints)), area);
    }
}
