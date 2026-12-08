//! Modal dialogs: confirm, form, theme picker, and scrollable help.

use super::popup_frame;
use crate::theme::Theme;
use crate::widgets::{draw_input, draw_multiline};
use crate::ws_app::{ConfirmKind, Form};
use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Paragraph, Wrap};

pub(super) fn draw_confirm(f: &mut Frame, area: Rect, kind: &ConfirmKind, message: &str, theme: &Theme) {
    let (title, border_color, actions): (&str, ratatui::style::Color, &[(&str, &str, bool)]) = match kind {
        ConfirmKind::Delete { worktree: Some(_), .. } => (
            "delete",
            theme.error,
            &[
                ("y", "kill & delete", true),
                ("w", "delete + remove worktree", true),
                ("k", "keep running", false),
                ("n", "cancel", false),
            ],
        ),
        ConfirmKind::Delete { worktree: None, .. } => {
            ("delete", theme.error, &[("y", "kill & delete", true), ("k", "keep running", false), ("n", "cancel", false)])
        }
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
    let w = longest.max(action_w).saturating_add(6).max(36).min(area.width.saturating_sub(4).max(area.width.min(36)));
    let inner_w = w.saturating_sub(4).max(1) as usize;
    let rows: usize = message.lines().map(|l| 1 + l.chars().count() / inner_w).sum();
    // body rows + 1 spacer + 1 action row + 2 borders
    let h = (rows as u16 + 4).min(area.height.saturating_sub(4).max(area.height.min(4)));

    let inner = popup_frame(f, area, w, h, &format!(" {title} "), border_color, None, true, theme);
    if inner.height == 0 || inner.width == 0 {
        return;
    }
    let [body_area, _, footer_area] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(1), Constraint::Length(1)]).areas(inner);
    f.render_widget(Paragraph::new(message.to_string()).wrap(Wrap { trim: false }), body_area);
    f.render_widget(Paragraph::new(action_line), footer_area);
}

pub(super) fn draw_form(f: &mut Frame, form: &Form, area: Rect, theme: &Theme) {
    let multiline = form.fields.iter().any(|f| f.input.multiline);
    let multi_rows: u16 = if form.fields.len() > 1 { 5 } else { 10 };
    let height = |fl: &crate::ws_app::Field| {
        if fl.input.multiline { multi_rows.min(area.height.saturating_sub(9)).max(3) } else { 1 }
    };
    let has_err = form.error.is_some();
    // Each field + spacer + optional error row + 2 borders.
    let body_h: u16 = form.fields.iter().map(|fl| height(fl) + 1).sum::<u16>() + u16::from(has_err);
    let w = 68u16.min(area.width.saturating_sub(2)).max(36);
    let h = (body_h + 2).min(area.height.saturating_sub(2).max(area.height.min(3)));
    let focus_is_dir = form.fields.get(form.focus).is_some_and(|fl| fl.is_dir);
    let focus_is_toggle = form.fields.get(form.focus).is_some_and(|fl| fl.toggle.is_some());
    let is_env = matches!(form.kind, crate::ws_app::FormKind::Env { .. });
    let hint = if is_env {
        " KEY=VALUE · ^s save · esc cancel "
    } else if multiline && focus_is_toggle {
        " space toggle · tab next · ^s save · esc cancel "
    } else if multiline {
        " tab next · ^s save · esc cancel "
    } else if focus_is_toggle {
        " space toggle · tab next · enter ok · esc cancel "
    } else if focus_is_dir {
        " ^n complete · tab next · enter ok · esc cancel "
    } else if form.fields.len() > 1 {
        " tab next · enter ok · esc cancel "
    } else {
        " enter ok · esc cancel "
    };

    let inner = popup_frame(f, area, w, h, &format!(" {} ", form.title), theme.popup_border, Some(hint), true, theme);
    if inner.height == 0 || inner.width == 0 {
        return;
    }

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
        if let Some(checked) = field.toggle {
            let box_str = if checked { "[x] " } else { "[ ] " };
            let box_style = if checked { Style::new().fg(theme.accent).bold() } else { theme.muted_style() };
            let desc_style = if focused { Style::new().fg(theme.text) } else { theme.muted_style() };
            f.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(box_str, box_style),
                    Span::styled(field.placeholder, desc_style),
                ])),
                input,
            );
        } else if field.input.multiline {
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

pub(super) fn draw_theme_picker(f: &mut Frame, area: Rect, selected: usize, theme: &Theme) {
    let presets = crate::theme::PRESETS;
    let w = 38u16.min(area.width.saturating_sub(4)).max(24);
    let h = (presets.len() as u16 + 2).min(area.height.saturating_sub(2).max(area.height.min(3)));
    let inner = popup_frame(
        f,
        area,
        w,
        h,
        " theme ",
        theme.popup_border,
        Some(" j/k preview · enter apply · esc cancel "),
        false,
        theme,
    );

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
        let row_style = if is_sel { theme.sidebar_cursor_style() } else { Style::new() };
        if is_sel {
            f.render_widget(Paragraph::new("").style(row_style), row_r);
        }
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
        row("f", "open/customize this workspace's agent workflow"),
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
        row("f", "open/customize workspace workflow"),
        row("r / D", "rename / delete (asks about its terminals)"),
        row("e", "edit the project's env vars (ctrl+s saves)"),
        row("J / K", "move down / up       z  fold project"),
        row("esc, l, tab", "back to workspace    q  quit"),
        Line::from(""),
        Line::from(Span::styled("status: ● working  ◐ needs you  ✓ done  ○ idle  · no terminal", theme.muted_style())),
    ]
}

pub(super) fn draw_help(f: &mut Frame, area: Rect, prefix: &str, top: usize, theme: &Theme) {
    let text = help_lines_themed(prefix, theme);
    let total = text.len();
    let w = 80.min(area.width.saturating_sub(4));
    let h = (total as u16 + 2).min(area.height.saturating_sub(2));
    let visible = h.saturating_sub(2) as usize;
    let scrolls = total > visible;
    let top = top.min(total.saturating_sub(visible));
    let title = if scrolls { " keys · ↑↓ scroll · any other key closes " } else { " keys · any key closes " };
    let hint = scrolls.then(|| format!(" {}–{} / {total} ", top + 1, (top + visible).min(total)));
    let inner = popup_frame(f, area, w, h, title, theme.popup_border, hint.as_deref(), true, theme);
    f.render_widget(Paragraph::new(text).scroll((top as u16, 0)), inner);
}
