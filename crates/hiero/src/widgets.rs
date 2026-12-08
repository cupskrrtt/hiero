//! Small pieces the workspace screen shares: a one-line text input, popups,
//! and painting a terminal screen.

use crate::theme::Theme;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::Frame;
use ratatui::buffer::CellDiffOption;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::Span;
use ratatui::widgets::Paragraph;
use std::num::NonZeroU16;

#[derive(Debug, Clone, Default)]
pub struct TextInput {
    pub text: String,
    /// Cursor position in chars.
    cursor: usize,
    /// Several lines: Enter adds one, up / down move between them.
    pub multiline: bool,
}

impl TextInput {
    pub fn new(text: impl Into<String>) -> Self {
        let text = text.into();
        let cursor = text.chars().count();
        TextInput { text, cursor, multiline: false }
    }

    /// An input of several lines.
    pub fn multiline(text: impl Into<String>) -> Self {
        TextInput { multiline: true, ..TextInput::new(text) }
    }

    /// Where the cursor's line starts and ends, in chars.
    fn line_bounds(&self) -> (usize, usize) {
        let b = self.byte_at(self.cursor);
        let start = self.text[..b]
            .rfind('\n')
            .map_or(0, |nl| self.text[..nl + 1].chars().count());
        let end = self.text[b..]
            .find('\n')
            .map_or_else(|| self.text.chars().count(), |nl| self.cursor + self.text[b..b + nl].chars().count());
        (start, end)
    }

    /// The cursor's line and column, counting from 0.
    pub fn line_col(&self) -> (usize, usize) {
        let (start, _) = self.line_bounds();
        (self.text.chars().take(start).filter(|&c| c == '\n').count(), self.cursor - start)
    }

    /// Move up (`-1`) or down (`1`) a line, keeping the column when it fits.
    fn move_line(&mut self, by: i32) {
        let (start, end) = self.line_bounds();
        let col = self.cursor - start;
        if by < 0 && start > 0 {
            let prev_end = start - 1;
            let prev_end_b = self.byte_at(prev_end);
            let prev_start = self.text[..prev_end_b]
                .rfind('\n')
                .map_or(0, |nl| self.text[..nl + 1].chars().count());
            self.cursor = prev_start + col.min(prev_end - prev_start);
        } else if by > 0 {
            let end_b = self.byte_at(end);
            if end_b < self.text.len() {
                let next_start = end + 1;
                let next_start_b = end_b + 1;
                let next_len = self.text[next_start_b..]
                    .find('\n')
                    .map_or_else(
                        || self.text[next_start_b..].chars().count(),
                        |nl| self.text[next_start_b..next_start_b + nl].chars().count(),
                    );
                self.cursor = next_start + col.min(next_len);
            }
        }
    }

    pub fn value(&self) -> &str {
        &self.text
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    fn byte_at(&self, char_idx: usize) -> usize {
        self.text.char_indices().nth(char_idx).map(|(i, _)| i).unwrap_or(self.text.len())
    }

    /// Insert pasted text at the cursor (newlines become spaces, unless the
    /// input has several lines).
    pub fn insert_str(&mut self, text: &str) {
        let clean: String = if self.multiline {
            text.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            text.chars().map(|c| if c == '\n' || c == '\r' { ' ' } else { c }).collect()
        };
        let b = self.byte_at(self.cursor);
        self.text.insert_str(b, &clean);
        self.cursor += clean.chars().count();
    }

    /// Edit on a key; false when the key isn't for the input.
    pub fn handle(&mut self, key: KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => {
                let (line_start, _) = self.line_bounds();
                let (a, b) = (self.byte_at(line_start), self.byte_at(self.cursor));
                self.text.replace_range(a..b, "");
                self.cursor = line_start;
            }
            KeyCode::Char('w') if ctrl => {
                let b = self.byte_at(self.cursor);
                let before = &self.text[..b];
                let trimmed = before.trim_end_matches(' ');
                let word_start_b = trimmed.rfind(' ').map_or(0, |i| i + 1);
                self.text.replace_range(word_start_b..b, "");
                self.cursor = self.text[..word_start_b].chars().count();
            }
            KeyCode::Char('a') if ctrl => self.cursor = self.line_bounds().0,
            KeyCode::Char('e') if ctrl => self.cursor = self.line_bounds().1,
            KeyCode::Enter if self.multiline => {
                let b = self.byte_at(self.cursor);
                self.text.insert(b, '\n');
                self.cursor += 1;
            }
            KeyCode::Up if self.multiline => self.move_line(-1),
            KeyCode::Down if self.multiline => self.move_line(1),
            KeyCode::Char(_) if ctrl => return false,
            KeyCode::Char(c) => {
                let b = self.byte_at(self.cursor);
                self.text.insert(b, c);
                self.cursor += 1;
            }
            KeyCode::Backspace if self.cursor > 0 => {
                let b = self.byte_at(self.cursor - 1);
                self.text.remove(b);
                self.cursor -= 1;
            }
            KeyCode::Delete if self.cursor < self.text.chars().count() => {
                let b = self.byte_at(self.cursor);
                self.text.remove(b);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.text.chars().count()),
            KeyCode::Home => self.cursor = self.line_bounds().0,
            KeyCode::End => self.cursor = self.line_bounds().1,
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }
}

/// A pane's program, drawn from its vt100 screen.
pub struct PaneView {
    pub addr: String,
    pub parser: vt100::Parser,
    /// Set when the stream ended; the pane stays until you leave it.
    pub ended: Option<String>,
}

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n.max(1)).unwrap()
}

impl PaneView {
    /// `scrollback`: lines of history kept above the screen.
    pub fn new(addr: String, cols: u16, rows: u16, scrollback: usize) -> Self {
        PaneView {
            addr,
            parser: vt100::Parser::new(nz(rows), nz(cols), scrollback),
            ended: None,
        }
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        self.parser.set_size(nz(rows), nz(cols));
    }
}


/// Dim the cells behind a modal so the floating dialog stands out cleanly.
pub fn dim_backdrop(f: &mut Frame, area: Rect) {
    let buf = f.buffer_mut();
    for y in area.y..area.y.saturating_add(area.height) {
        for x in area.x..area.x.saturating_add(area.width) {
            if let Some(cell) = buf.cell_mut((x, y)) {
                cell.modifier.remove(Modifier::BOLD);
                cell.modifier.insert(Modifier::DIM);
            }
        }
    }
}

fn draw_placeholder(f: &mut Frame, area: Rect, text: &str, placeholder: &str, focused: bool, theme: &Theme) -> bool {
    if !text.is_empty() || placeholder.is_empty() {
        return false;
    }
    let ph_style = if focused { theme.muted_style().bg(theme.input_bg) } else { theme.muted_style() };
    f.render_widget(Paragraph::new(placeholder).style(ph_style), area);
    if focused {
        f.set_cursor_position((area.x, area.y));
    }
    true
}

/// One text field; puts the cursor in it when focused.
pub fn draw_input(f: &mut Frame, area: Rect, input: &TextInput, placeholder: &str, focused: bool, theme: &Theme) {
    let style = theme.input_style(focused);
    let text = input.value();
    if draw_placeholder(f, area, text, placeholder, focused, theme) {
        return;
    }
    // Scroll horizontally so the cursor stays visible.
    let before: String = text.chars().take(input.cursor()).collect();
    let before_w = Span::raw(before.as_str()).width() as u16;
    let total_w = Span::raw(text).width() as u16;
    let skip = before_w.saturating_sub(area.width.saturating_sub(1));
    f.render_widget(Paragraph::new(text).style(style).scroll((0, skip)), area);
    if area.width >= 3 {
        let buf = f.buffer_mut();
        if skip > 0
            && let Some(cell) = buf.cell_mut((area.x, area.y))
        {
            cell.set_symbol("‹");
            cell.set_style(theme.muted_style().bg(if focused { theme.input_bg } else { Color::Reset }));
        }
        if total_w > skip.saturating_add(area.width)
            && let Some(cell) = buf.cell_mut((area.x + area.width - 1, area.y))
        {
            cell.set_symbol("›");
            cell.set_style(theme.muted_style().bg(if focused { theme.input_bg } else { Color::Reset }));
        }
    }
    if focused {
        f.set_cursor_position((area.x + before_w - skip, area.y));
    }
}

/// A text field of several lines; scrolls to keep the cursor in view.
pub fn draw_multiline(f: &mut Frame, area: Rect, input: &TextInput, placeholder: &str, focused: bool, theme: &Theme) {
    let style = theme.input_style(focused);
    if draw_placeholder(f, area, input.value(), placeholder, focused, theme) {
        return;
    }
    let (line, col) = input.line_col();
    let before: String = input.value().lines().nth(line).unwrap_or("").chars().take(col).collect();
    let before_w = Span::raw(before.as_str()).width() as u16;
    let skip_x = before_w.saturating_sub(area.width.saturating_sub(1));
    let skip_y = (line as u16).saturating_sub(area.height.saturating_sub(1));
    f.render_widget(Paragraph::new(input.value()).style(style).scroll((skip_y, skip_x)), area);
    if focused {
        f.set_cursor_position((area.x + before_w - skip_x, area.y + line as u16 - skip_y));
    }
}

/// Style of a `vt100` cell converted for `ratatui`.
fn cell_style(cell: &vt100::Cell) -> Style {
    let mut fg = vt_color(cell.fgcolor());
    let mut bg = vt_color(cell.bgcolor());
    if cell.inverse() {
        std::mem::swap(&mut fg, &mut bg);
        fg = fg.or(Some(Color::Black));
        bg = bg.or(Some(Color::White));
    }
    let mut style = Style::new();
    if let Some(c) = fg {
        style = style.fg(c);
    }
    if let Some(c) = bg {
        style = style.bg(c);
    }
    let mut m = Modifier::empty();
    if cell.bold() {
        m |= Modifier::BOLD;
    }
    if cell.dim() {
        m |= Modifier::DIM;
    }
    if cell.italic() {
        m |= Modifier::ITALIC;
    }
    if cell.underline() {
        m |= Modifier::UNDERLINED;
    }
    style.add_modifier(m)
}

/// A narrow character made two columns wide by an emoji selector (U+FE0F) or
/// keycap (U+20E3), like `⚠️` or `1️⃣`. vt100 gives it two cells, but terminals
/// disagree on its width, so it is painted as the narrow character and a blank,
/// the same on every terminal.
fn widened_narrow(cell: &vt100::Cell) -> bool {
    use unicode_width::UnicodeWidthChar as _;
    cell.is_wide() && cell.contents().chars().next().and_then(|ch| ch.width()) == Some(1)
}

/// Paint a terminal screen into `inner`, and put the cursor there if asked.
pub fn draw_vt(f: &mut Frame, parser: &vt100::Parser, inner: Rect, show_cursor: bool) {
    use unicode_width::UnicodeWidthStr as _;

    let screen = parser.screen();
    let buf = f.buffer_mut();
    let (rows, cols) = screen.size();
    let draw_rows = rows.get().min(inner.height);
    let draw_cols = cols.get().min(inner.width);
    for r in 0..draw_rows {
        for c in 0..draw_cols {
            let Some(cell) = screen.cell(r, c) else { continue };
            let pos = (inner.x + c, inner.y + r);
            if cell.is_wide_continuation() {
                // After a widened narrow char, paint this cell blank ourselves:
                // terminals disagree on that glyph's width.
                if c > 0
                    && let Some(prev) = screen.cell(r, c - 1)
                    && widened_narrow(prev)
                {
                    if let Some(out) = buf.cell_mut(pos) {
                        out.reset();
                        out.set_symbol(" ");
                        out.set_style(cell_style(prev));
                    }
                } else if c > 0
                    && let Some(out) = buf.cell_mut(pos)
                {
                    out.reset();
                    out.set_diff_option(CellDiffOption::Skip);
                }
                continue;
            }
            let style = cell_style(cell);
            if let Some(out) = buf.cell_mut(pos) {
                // Strip any dangling trailing ZWJ (vt100 splits ZWJ emoji
                // across cells, and a trailing ZWJ can make the outer terminal
                // merge or shift the following cell).
                let text = cell.contents().trim_end_matches('\u{200D}');
                // A wide character at the last visible column would spill past
                // the pane's right edge onto its border or the next pane.
                if cell.is_wide() && c + 1 >= draw_cols {
                    out.set_symbol(" ");
                } else if widened_narrow(cell) {
                    let narrow: String = text.chars().filter(|&ch| !matches!(ch, '\u{FE0F}' | '\u{20E3}')).collect();
                    out.set_symbol(if narrow.is_empty() { " " } else { &narrow });
                    out.set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::new(1).unwrap()));
                } else {
                    let sym = if text.is_empty() { " " } else { text };
                    out.set_symbol(sym);
                    // Keep ratatui's BufferDiff cell width in lockstep with
                    // vt100 so BufferDiff never skips the next cell on a width
                    // disagreement (e.g. halfwidth dakuten or combining marks).
                    if !cell.is_wide() && (sym.width() != 1 || sym.contains(['\u{FF9E}', '\u{FF9F}'])) {
                        out.set_diff_option(CellDiffOption::ForcedWidth(NonZeroU16::new(1).unwrap()));
                    }
                }
                out.set_style(style);
            }
        }
    }
    if show_cursor && !screen.hide_cursor() && inner.width > 0 {
        let (r, c) = screen.cursor_position();
        if r < inner.height {
            f.set_cursor_position((inner.x + c.min(inner.width - 1), inner.y + r));
        }
    }
}

fn vt_color(c: vt100::Color) -> Option<Color> {
    match c {
        vt100::Color::Default => None,
        vt100::Color::Idx(i) => Some(Color::Indexed(i)),
        vt100::Color::Rgb(r, g, b) => Some(Color::Rgb(r, g, b)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(c: KeyCode) -> KeyEvent {
        KeyEvent::from(c)
    }

    #[test]
    fn multiline_input_adds_lines_and_moves_between_them() {
        let mut t = TextInput::multiline("ab\ncdef");
        assert_eq!(t.line_col(), (1, 4));
        t.handle(key(KeyCode::Up));
        assert_eq!(t.line_col(), (0, 2), "the column is kept as far as the line goes");
        t.handle(key(KeyCode::Enter));
        t.handle(key(KeyCode::Char('x')));
        assert_eq!(t.value(), "ab\nx\ncdef");
        t.handle(key(KeyCode::Home));
        assert_eq!(t.line_col(), (1, 0));
        t.handle(key(KeyCode::End));
        assert_eq!(t.line_col(), (1, 1));
        // A single-line input ignores Enter and up / down.
        let mut one = TextInput::new("a");
        assert!(!one.handle(key(KeyCode::Enter)) && !one.handle(key(KeyCode::Up)));
    }

    #[test]
    fn text_input_edits() {
        let mut t = TextInput::new("hello world");
        t.handle(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
        assert_eq!(t.value(), "hello ");
        t.handle(key(KeyCode::Home));
        t.handle(key(KeyCode::Char('¡')));
        assert_eq!(t.value(), "¡hello ");
        t.handle(key(KeyCode::Backspace));
        t.handle(key(KeyCode::Delete));
        assert_eq!(t.value(), "ello ");
    }

    #[test]
    fn draw_vt_marks_wide_continuation_skip_and_clips_right_edge() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut parser = vt100::Parser::new(nz(1), nz(5), 0);
        // Wide char '漢' at cols 0..1, 'a' at col 2, wide char '字' at cols 3..4.
        parser.process("漢a字".as_bytes());
        let mut term = Terminal::new(TestBackend::new(6, 1)).unwrap();
        // Draw into a 4-col inner rect: '漢' fits at 0..1, 'a' at 2, '字' at col 3
        // would overflow past inner width 4 so it must be blanked.
        let inner = Rect::new(0, 0, 4, 1);
        term.draw(|f| {
            draw_vt(f, &parser, inner, false);
            let frame_buf = f.buffer_mut();
            assert_eq!(
                frame_buf[(1, 0)].diff_option,
                CellDiffOption::Skip,
                "wide continuation cell must be marked skip"
            );
        })
        .unwrap();
        let buf = term.backend().buffer();
        assert_eq!(buf[(0, 0)].symbol(), "漢");
        assert_eq!(buf[(2, 0)].symbol(), "a");
        assert_eq!(buf[(3, 0)].symbol(), " ", "wide char at right edge must not spill over");
    }

    #[test]
    fn draw_vt_paints_emoji_selector_char_narrow_and_clears_next_cell() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut term = Terminal::new(TestBackend::new(6, 1)).unwrap();
        let mut parser = vt100::Parser::new(nz(1), nz(6), 0);
        let area = Rect::new(0, 0, 6, 1);
        parser.process(b"abcdef");
        term.draw(|f| draw_vt(f, &parser, area, false)).unwrap();
        // U+26A0 U+FE0F takes two cells in vt100; the old 'b' under its
        // second cell must not survive the redraw.
        parser.process("\r\x1b[2K\u{26A0}\u{FE0F}xyz".as_bytes());
        term.draw(|f| draw_vt(f, &parser, area, false)).unwrap();
        let buf = term.backend().buffer();
        let row: Vec<&str> = (0..6).map(|x| buf[(x, 0)].symbol()).collect();
        assert_eq!(row, ["\u{26A0}", " ", "x", "y", "z", " "]);
    }

    #[test]
    fn draw_vt_strips_trailing_zwj_and_preserves_widened_bg() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut term = Terminal::new(TestBackend::new(8, 1)).unwrap();
        let mut parser = vt100::Parser::new(nz(1), nz(8), 0);
        let area = Rect::new(0, 0, 8, 1);
        // Colored widened narrow char + ZWJ emoji sequence.
        parser.process("\x1b[44m\u{26A0}\u{FE0F}\x1b[0m\u{1F468}\u{200D}\u{1F4BB}x".as_bytes());
        term.draw(|f| draw_vt(f, &parser, area, false)).unwrap();
        let buf = term.backend().buffer();
        assert_eq!(buf[(0, 0)].symbol(), "\u{26A0}");
        assert_eq!(buf[(1, 0)].symbol(), " ");
        assert_eq!(buf[(1, 0)].bg, Color::Indexed(4), "continuation blank keeps bg color");
        assert_eq!(buf[(2, 0)].symbol(), "\u{1F468}", "trailing ZWJ must be stripped");
        assert_eq!(buf[(4, 0)].symbol(), "\u{1F4BB}");
        assert_eq!(buf[(6, 0)].symbol(), "x");
    }

    #[test]
    fn draw_vt_paints_keycap_emoji_without_leaving_stale_next_cell() {
        use ratatui::Terminal;
        use ratatui::backend::TestBackend;

        let mut term = Terminal::new(TestBackend::new(4, 1)).unwrap();
        let mut parser = vt100::Parser::new(nz(1), nz(4), 0);
        let area = Rect::new(0, 0, 4, 1);
        parser.process(b"abcd");
        term.draw(|f| draw_vt(f, &parser, area, false)).unwrap();
        // Keycap emoji `1️⃣` (1 + U+FE0F + U+20E3) widens col 0 in vt100;
        // col 1 must be cleared instead of retaining stale 'b', and col 2
        // must receive 'X'.
        parser.process("\r1\u{FE0F}\u{20E3}XY".as_bytes());
        term.draw(|f| draw_vt(f, &parser, area, false)).unwrap();
        let buf = term.backend().buffer();
        assert_eq!(buf[(0, 0)].symbol(), "1", "keycap combining mark must be stripped");
        assert_eq!(buf[(1, 0)].symbol(), " ", "col 1 must not retain stale 'b'");
        assert_eq!(buf[(2, 0)].symbol(), "X");
        assert_eq!(buf[(3, 0)].symbol(), "Y");
    }
}
