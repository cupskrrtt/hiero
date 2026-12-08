//! Per-workspace workflow modal (`ctrl+b f` / sidebar `f`).

use super::{popup_frame, push_hint, truncate_end};
use crate::theme::Theme;
use crate::workflow::RunStatus;
use crate::ws_app::{WorkflowModal, WsApp};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::Paragraph;

pub(super) fn draw_workflow(f: &mut Frame, app: &WsApp, modal: &WorkflowModal, area: Rect, theme: &Theme) {
    let spec = app.workspace_workflow(&modal.workspace);
    let run = app.workspace_run(&modal.workspace);
    let custom = app.doc.workspace(&modal.workspace).is_some_and(|(_, w)| w.workflow.is_some());
    let ws_name = app.doc.workspace(&modal.workspace).map(|(_, w)| w.name.as_str()).unwrap_or("workspace");
    let kind = if custom { "custom" } else { "default" };
    let title = format!(" workflow · {ws_name} ({kind}) ");

    let w = 74u16.min(area.width.saturating_sub(2)).max(44);
    let has_run = run.is_some();
    let stages_h = (spec.stages.len() as u16).clamp(3, 10);
    // Run banner (optional 2 rows) + stages + detail (3 rows) + footer (1 row) + spacers + borders.
    let h = (stages_h + if has_run { 10 } else { 7 })
        .min(area.height.saturating_sub(2))
        .max(area.height.min(10));

    let inner = popup_frame(f, area, w, h, &title, theme.popup_border, None, true, theme);
    if inner.height < 4 || inner.width < 10 {
        return;
    }

    let mut constraints = Vec::new();
    if has_run {
        constraints.push(Constraint::Length(2));
        constraints.push(Constraint::Length(1));
    }
    constraints.push(Constraint::Min(1));
    constraints.push(Constraint::Length(1));
    constraints.push(Constraint::Length(2));
    constraints.push(Constraint::Length(1));
    let parts = Layout::vertical(constraints).split(inner);

    let mut idx = 0;
    if let Some(run) = run {
        let badge = match run.status {
            RunStatus::Running => Span::styled(" RUNNING ", theme.badge_accent()),
            RunStatus::WaitingApproval => Span::styled(" APPROVE ", theme.badge_warning()),
            RunStatus::Done => Span::styled(" DONE ", Style::new().bg(theme.success).fg(theme.bar_bg).bold()),
            RunStatus::Failed => Span::styled(" FAILED ", Style::new().bg(theme.error).fg(theme.text).bold()),
            RunStatus::Stopped => Span::styled(" STOPPED ", theme.chip_style()),
        };
        let mut run_keys = Vec::new();
        if run.status == RunStatus::WaitingApproval {
            push_hint(&mut run_keys, "y", "approve", theme);
        }
        if run.status.is_active() {
            push_hint(&mut run_keys, "n", "next", theme);
            push_hint(&mut run_keys, "S", "stop", theme);
        }
        push_hint(&mut run_keys, "enter", "open tab", theme);
        let max_summary = inner.width.saturating_sub(12) as usize;
        let line1 = Line::from(vec![
            badge,
            Span::raw(" "),
            Span::styled(truncate_end(&run.summary(), max_summary), Style::new().fg(theme.text).bold()),
        ]);
        let mut line2 = vec![Span::styled(
            format!("task: {}  ", truncate_end(&run.task, inner.width.saturating_sub(36).max(12) as usize)),
            theme.muted_style(),
        )];
        line2.extend(run_keys);
        f.render_widget(Paragraph::new(vec![line1, Line::from(line2)]), parts[idx]);
        idx += 2;
    }

    let list_area = parts[idx];
    let detail_area = parts[idx + 2];
    let footer_area = parts[idx + 3];

    let cursor = modal.cursor.min(spec.stages.len().saturating_sub(1));
    let mut rows = Vec::with_capacity(spec.stages.len());
    for (i, s) in spec.stages.iter().enumerate() {
        let is_sel = i == cursor;
        let is_cur = run.is_some_and(|r| r.status.is_active() && r.stage == i);
        let mark = if is_sel {
            Span::styled("▎ ", Style::new().fg(theme.accent))
        } else if is_cur {
            Span::styled("▶ ", Style::new().fg(theme.warning))
        } else {
            Span::raw("  ")
        };
        let row_style = if is_sel { theme.sidebar_cursor_style() } else { Style::new() };
        let name_style = if is_sel { Style::new().fg(theme.text).bold() } else { Style::new().fg(theme.text) };
        let kind_tag = if s.is_agent() { "agent" } else { "shell" };
        let kind_color = if s.is_agent() { theme.accent } else { theme.success };
        let mut spans = vec![
            mark,
            Span::styled(format!("{}. ", i + 1), theme.muted_style()),
            Span::styled(format!("{:<12} ", truncate_end(&s.name, 12)), name_style),
            Span::styled(format!("[{kind_tag}]"), Style::new().fg(kind_color)),
        ];
        if s.approve {
            spans.push(Span::styled(" [gate]", Style::new().fg(theme.warning)));
        }
        if let Some(target) = s.on_fail.as_deref().filter(|t| !t.is_empty()) {
            let tag = if s.max_retries > 0 {
                format!(" [fail→{target} ×{}]", s.max_retries)
            } else {
                format!(" [fail→{target}]")
            };
            spans.push(Span::styled(tag, theme.muted_style()));
        }
        rows.push(Line::from(spans).style(row_style));
    }
    f.render_widget(Paragraph::new(rows), list_area);

    if let Some(s) = spec.stages.get(cursor) {
        let max_w = inner.width.saturating_sub(10) as usize;
        let cmd_text = if s.command.trim().is_empty() {
            "(reuse open agent pane)"
        } else {
            s.command.as_str()
        };
        let cmd_line = Line::from(vec![
            Span::styled("cmd:    ", theme.muted_style()),
            Span::styled(truncate_end(cmd_text, max_w), Style::new().fg(theme.text)),
        ]);
        let prompt_preview = if s.is_agent() {
            s.prompt.lines().next().unwrap_or("")
        } else {
            "(shell command — passes on exit code 0)"
        };
        let prompt_line = Line::from(vec![
            Span::styled("prompt: ", theme.muted_style()),
            Span::styled(truncate_end(prompt_preview, max_w), theme.muted_style()),
        ]);
        f.render_widget(Paragraph::new(vec![cmd_line, prompt_line]), detail_area);
    }

    let mut footer = Vec::new();
    push_hint(&mut footer, "r", "run", theme);
    push_hint(&mut footer, "e", "edit", theme);
    push_hint(&mut footer, "a", "add", theme);
    push_hint(&mut footer, "d", "del", theme);
    push_hint(&mut footer, "J/K", "move", theme);
    push_hint(&mut footer, "R", "reset", theme);
    push_hint(&mut footer, "esc", "close", theme);
    f.render_widget(Paragraph::new(Line::from(footer)), footer_area);
}
