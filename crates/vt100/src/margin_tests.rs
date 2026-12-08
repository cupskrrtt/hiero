//! Tests for DECLRMM / DECSLRM (left and right margins).

use crate::Parser;
use core::num::NonZeroU16;

fn nz(n: u16) -> NonZeroU16 {
    NonZeroU16::new(n).unwrap()
}

fn term(rows: u16, cols: u16) -> Parser {
    Parser::new(nz(rows), nz(cols), 0)
}

/// Fills row `r` with the letter 'A' + r across all columns.
fn fill(p: &mut Parser, rows: u16, cols: u16) {
    for r in 0..rows {
        let letter = char::from(b'A' + u8::try_from(r).unwrap());
        let line: String = core::iter::repeat_n(letter, cols.into()).collect();
        p.process(format!("\x1b[{};1H{line}", r + 1).as_bytes());
    }
}

fn rows(p: &Parser) -> Vec<String> {
    p.screen().rows(0, p.screen().size().1.get()).collect()
}

/// 5x10 screen filled with A..E, DECLRMM on and margins at columns 3..6
/// (1-based), cursor homed.
fn margined() -> Parser {
    let mut p = term(5, 10);
    fill(&mut p, 5, 10);
    p.process(b"\x1b[?69h\x1b[3;6s");
    p
}

#[test]
fn su_scrolls_only_margin_columns() {
    let mut p = margined();
    p.process(b"\x1b[S");
    assert_eq!(
        rows(&p),
        ["AABBBBAAAA", "BBCCCCBBBB", "CCDDDDCCCC", "DDEEEEDDDD", "EE    EEEE"]
    );
}

#[test]
fn sd_scrolls_only_margin_columns() {
    let mut p = margined();
    p.process(b"\x1b[T");
    assert_eq!(
        rows(&p),
        ["AA    AAAA", "BBAAAABBBB", "CCBBBBCCCC", "DDCCCCDDDD", "EEDDDDEEEE"]
    );
}

#[test]
fn su_respects_top_and_bottom_margins_too() {
    let mut p = margined();
    p.process(b"\x1b[2;4r\x1b[S");
    assert_eq!(
        rows(&p),
        ["AAAAAAAAAA", "BBCCCCBBBB", "CCDDDDCCCC", "DD    DDDD", "EEEEEEEEEE"]
    );
}

#[test]
fn lf_at_bottom_scrolls_margin_columns() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[3;3H\n");
    assert_eq!(rows(&p), ["AABBBBAAAA", "BBCCCCBBBB", "CC    CCCC"]);
    assert_eq!(p.screen().cursor_position(), (2, 2));
}

#[test]
fn lf_outside_margins_does_not_scroll() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[3;1H\n");
    assert_eq!(rows(&p), ["AAAAAAAAAA", "BBBBBBBBBB", "CCCCCCCCCC"]);
}

#[test]
fn ri_at_top_scrolls_margin_columns() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[1;3H\x1bM");
    assert_eq!(rows(&p), ["AA    AAAA", "BBAAAABBBB", "CCBBBBCCCC"]);
}

#[test]
fn ri_outside_margins_does_not_scroll() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[1;1H\x1bM");
    assert_eq!(rows(&p), ["AAAAAAAAAA", "BBBBBBBBBB", "CCCCCCCCCC"]);
}

#[test]
fn nel_goes_to_left_margin_and_index_scrolls() {
    // NEL is not parsed separately by vt100 (ESC E is unhandled); CR + LF
    // is the equivalent.
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[3;5H\r\n");
    assert_eq!(rows(&p), ["AABBBBAAAA", "BBCCCCBBBB", "CC    CCCC"]);
    assert_eq!(p.screen().cursor_position(), (2, 2));
}

#[test]
fn il_shifts_margin_columns_down() {
    let mut p = margined();
    p.process(b"\x1b[2;3H\x1b[L");
    assert_eq!(
        rows(&p),
        ["AAAAAAAAAA", "BB    BBBB", "CCBBBBCCCC", "DDCCCCDDDD", "EEDDDDEEEE"]
    );
    assert_eq!(p.screen().cursor_position(), (1, 2));
}

#[test]
fn dl_shifts_margin_columns_up() {
    let mut p = margined();
    p.process(b"\x1b[2;3H\x1b[M");
    assert_eq!(
        rows(&p),
        ["AAAAAAAAAA", "BBCCCCBBBB", "CCDDDDCCCC", "DDEEEEDDDD", "EE    EEEE"]
    );
}

#[test]
fn il_dl_outside_margins_do_nothing() {
    let mut p = margined();
    p.process(b"\x1b[2;1H\x1b[L\x1b[M\x1b[2;9H\x1b[L\x1b[M");
    assert_eq!(
        rows(&p),
        ["AAAAAAAAAA", "BBBBBBBBBB", "CCCCCCCCCC", "DDDDDDDDDD", "EEEEEEEEEE"]
    );
}

fn digits() -> Parser {
    let mut p = term(2, 10);
    p.process(b"\x1b[H0123456789\x1b[?69h\x1b[3;6s");
    p
}

#[test]
fn ich_stops_at_right_margin() {
    let mut p = digits();
    p.process(b"\x1b[1;3H\x1b[@");
    assert_eq!(rows(&p)[0], "01 2346789");
    p.process(b"\x1b[1;4H\x1b[2@");
    assert_eq!(rows(&p)[0], "01   26789");
}

#[test]
fn dch_stops_at_right_margin() {
    let mut p = digits();
    p.process(b"\x1b[1;3H\x1b[P");
    assert_eq!(rows(&p)[0], "01345 6789");
}

#[test]
fn ich_dch_outside_margins_do_nothing() {
    let mut p = digits();
    p.process(b"\x1b[1;8H\x1b[@\x1b[P\x1b[1;2H\x1b[@\x1b[P");
    assert_eq!(rows(&p)[0], "0123456789");
}

#[test]
fn ech_ignores_margins() {
    let mut p = digits();
    p.process(b"\x1b[1;5H\x1b[10X");
    assert_eq!(rows(&p)[0], "0123");
}

#[test]
fn text_wraps_at_right_margin_to_left_margin() {
    let mut p = term(4, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[1;3Habcdef");
    assert_eq!(rows(&p), ["  abcd", "  ef", "", ""]);
    assert_eq!(p.screen().cursor_position(), (1, 4));
    assert!(!p.screen().row_wrapped(0));
}

#[test]
fn text_wrap_at_bottom_margin_scrolls_margin_columns() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[3;3Hwxyzv");
    assert_eq!(rows(&p), ["AABBBBAAAA", "BBwxyzBBBB", "CCv   CCCC"]);
}

#[test]
fn text_right_of_right_margin_runs_to_the_screen_edge() {
    let mut p = term(2, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[1;8Habcd");
    assert_eq!(rows(&p), ["       abc", "d"]);
}

#[test]
fn wide_char_that_does_not_fit_wraps() {
    let mut p = term(3, 10);
    p.process("\x1b[?69h\x1b[3;6s\x1b[1;6H\u{3042}".as_bytes());
    assert_eq!(rows(&p), ["", "  \u{3042}", ""]);
}

#[test]
fn wide_char_cut_by_scroll_is_cleared() {
    let mut p = term(3, 10);
    // cols 6-7 (1-based): a wide char straddling the margin set below
    p.process("\x1b[2;6H\u{3042}".as_bytes());
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[S");
    let screen = p.screen();
    assert!(!screen.cell(0, 5).unwrap().is_wide());
    assert!(!screen.cell(1, 6).unwrap().is_wide_continuation());
    assert_eq!(screen.contents(), "");
}

#[test]
fn cr_goes_to_left_margin() {
    let mut p = margined();
    p.process(b"\x1b[1;5H\r");
    assert_eq!(p.screen().cursor_position(), (0, 2));
    p.process(b"\x1b[1;2H\r");
    assert_eq!(p.screen().cursor_position(), (0, 0));
    p.process(b"\x1b[1;8H\r");
    assert_eq!(p.screen().cursor_position(), (0, 2));
}

#[test]
fn cursor_forward_and_back_clamp_at_margins() {
    let mut p = margined();
    p.process(b"\x1b[1;3H\x1b[20C");
    assert_eq!(p.screen().cursor_position(), (0, 5));
    p.process(b"\x1b[20D");
    assert_eq!(p.screen().cursor_position(), (0, 2));
    // outside the margins, the screen edge applies
    p.process(b"\x1b[1;8H\x1b[20C");
    assert_eq!(p.screen().cursor_position(), (0, 9));
    p.process(b"\x1b[1;2H\x1b[20C");
    assert_eq!(p.screen().cursor_position(), (0, 5));
    p.process(b"\x1b[1;1H\x1b[20D");
    assert_eq!(p.screen().cursor_position(), (0, 0));
}

#[test]
fn decslrm_homes_the_cursor() {
    let mut p = term(5, 10);
    p.process(b"\x1b[?69h\x1b[4;5H\x1b[3;6s");
    assert_eq!(p.screen().cursor_position(), (0, 0));
}

#[test]
fn decslrm_in_origin_mode_homes_to_the_left_margin() {
    let mut p = term(5, 10);
    p.process(b"\x1b[?69h\x1b[?6h\x1b[3;6s\x1b[1;1Hx\x1b[1;9Hy");
    assert_eq!(rows(&p)[0], "  x  y");
    assert_eq!(p.screen().cursor_position(), (0, 6));
}

#[test]
fn invalid_margins_are_ignored() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[6;3s\x1b[S");
    assert_eq!(rows(&p), ["BBBBBBBBBB", "CCCCCCCCCC", ""]);
}

#[test]
fn margins_default_to_the_full_width() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[s\x1b[S");
    assert_eq!(rows(&p), ["BBBBBBBBBB", "CCCCCCCCCC", ""]);
}

#[test]
fn declrmm_off_resets_margins() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[?69l\x1b[S");
    assert_eq!(rows(&p), ["BBBBBBBBBB", "CCCCCCCCCC", ""]);
    // and DECSLRM is not honoured while the mode is off
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[3;6s\x1b[S");
    assert_eq!(rows(&p), ["BBBBBBBBBB", "CCCCCCCCCC", ""]);
}

#[test]
fn csi_s_saves_the_cursor_when_declrmm_is_off() {
    let mut p = term(5, 10);
    p.process(b"\x1b[3;4H\x1b[s\x1b[1;1H\x1b8");
    assert_eq!(p.screen().cursor_position(), (2, 3));
}

#[test]
fn resize_resets_margins() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s");
    p.set_size(nz(3), nz(12));
    p.process(b"\x1b[S");
    let r = rows(&p);
    assert_eq!(r[0], "BBBBBBBBBB");
    assert_eq!(r[1], "CCCCCCCCCC");
    // DECLRMM is off again, so DECSLRM is SCOSC
    p.process(b"\x1b[3;6s\x1b[S");
    assert_eq!(rows(&p)[0], "CCCCCCCCCC");
}

#[test]
fn partial_margin_scroll_does_not_touch_scrollback() {
    let mut p = Parser::new(nz(3), nz(10), 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?69h\x1b[3;6s\x1b[S");
    assert_eq!(p.screen().scrollback_len(), 0);
}

#[derive(Default)]
struct Unhandled(Vec<String>);

impl crate::Callbacks for Unhandled {
    fn unhandled_csi(
        &mut self,
        _: &mut crate::Screen,
        i1: Option<u8>,
        _: Option<u8>,
        _: &[&[u16]],
        c: char,
    ) {
        self.0.push(format!("{i1:?}{c}"));
    }
}

#[test]
fn margin_sequences_are_handled() {
    let mut p = Parser::new_with_callbacks(
        nz(3),
        nz(10),
        0,
        Unhandled::default(),
    );
    p.process(b"\x1b[?69h\x1b[1;5s\x1b[?69l\x1b[s");
    assert_eq!(p.callbacks().0, Vec::<String>::new());
}

#[test]
fn in_band_resize_mode_follows_decset_2048() {
    let mut p = term(5, 10);
    assert!(!p.screen().in_band_resize());
    p.process(b"\x1b[?2004;2048h");
    assert!(p.screen().in_band_resize());
    p.process(b"\x1b[?2048l");
    assert!(!p.screen().in_band_resize());
}

#[test]
fn csi_u_restores_cursor_and_erases_cleanly() {
    let mut p = term(3, 10);
    p.process(b"hello\x1b[s world\x1b[u\x1b[K");
    assert_eq!(rows(&p)[0], "hello");
    assert_eq!(p.screen().cursor_position(), (0, 5));
}

#[test]
fn decstr_resets_modes_and_margins_without_clearing_text() {
    let mut p = term(3, 10);
    fill(&mut p, 3, 10);
    p.process(b"\x1b[?25l\x1b[?69h\x1b[3;6s\x1b[!p\x1b[S");
    assert!(!p.screen().hide_cursor());
    assert_eq!(rows(&p), ["BBBBBBBBBB", "CCCCCCCCCC", ""]);
}

#[test]
fn erase_row_forward_and_ech_at_pending_wrap_clear_last_col() {
    let mut p = term(2, 5);
    p.process(b"abcde\x1b[K");
    assert_eq!(rows(&p)[0], "abcd");
    let mut p2 = term(2, 5);
    p2.process(b"abcde\x1b[1X");
    assert_eq!(rows(&p2)[0], "abcd");
}

#[test]
fn decset_1047_and_1048_switch_alt_screen_and_save_cursor() {
    let mut p = term(3, 10);
    p.process(b"main\x1b[?1048h\x1b[?1047h\x1b[2;1Halt\x1b[?1047l\x1b[?1048l");
    assert_eq!(rows(&p)[0], "main");
    assert_eq!(p.screen().cursor_position(), (0, 4));
}

#[test]
fn pending_wrap_cleared_by_vertical_move_and_edit() {
    // Printing to the last col sets pending wrap; CUU must cancel it so the
    // next char overwrites (0, 4) instead of wrapping onto row 1 col 0.
    let mut p = term(3, 5);
    p.process(b"11111\r\n22222\x1b[1AX");
    assert_eq!(rows(&p), ["1111X", "22222", ""]);

    // LF at pending wrap cancels pending wrap so the next char writes at (1, 4).
    let mut p2 = term(3, 5);
    p2.process(b"abcde\nZ");
    assert_eq!(rows(&p2), ["abcde", "    Z", ""]);

    // ICH / DCH at pending wrap operate on the last column.
    let mut p3 = term(2, 5);
    p3.process(b"abcde\x1b[1P");
    assert_eq!(rows(&p3)[0], "abcd");
}

#[test]
fn il_and_dl_reset_cursor_to_col_zero() {
    let mut p = term(3, 6);
    p.process(b"aaaaaa\r\nbbbbbb\x1b[2;4H\x1b[LX");
    assert_eq!(rows(&p), ["aaaaaa", "X", "bbbbbb"]);
    assert_eq!(p.screen().cursor_position(), (1, 1));

    let mut p2 = term(3, 6);
    p2.process(b"aaaaaa\r\nbbbbbb\r\ncccccc\x1b[2;4H\x1b[MY");
    assert_eq!(rows(&p2), ["aaaaaa", "Yccccc", ""]);
    assert_eq!(p2.screen().cursor_position(), (1, 1));
}

#[test]
fn decawm_disables_wrapping_at_right_edge() {
    let mut p = term(2, 5);
    p.process(b"\x1b[?7labcdefgh");
    assert_eq!(rows(&p), ["abcdh", ""]);
    p.process(b"\x1b[?7hX");
    assert_eq!(rows(&p), ["abcdh", "X"]);
}

#[test]
fn synchronized_output_mode_2026_toggles_and_resets() {
    let mut p = term(2, 5);
    assert!(!p.screen().synchronized_output());
    p.process(b"\x1b[?2026h");
    assert!(p.screen().synchronized_output());
    p.process(b"\x1b[?2026l");
    assert!(!p.screen().synchronized_output());
    p.process(b"\x1b[?2026h\x1b[!p");
    assert!(!p.screen().synchronized_output());
}

#[test]
fn sgr_underline_color_and_colon_truecolor_do_not_corrupt_attrs() {
    let mut p = term(2, 10);
    // Semicolon-separated underline color (58;2;0;7;0) must NOT trigger dim (2),
    // reset (0), or inverse (7) on subsequent text.
    p.process(b"\x1b[31;58;2;0;7;0mX");
    let cell = p.screen().cell(0, 0).unwrap();
    assert_eq!(cell.fgcolor(), crate::Color::Idx(1));
    assert!(!cell.dim());
    assert!(!cell.inverse());

    // 6-subparam colon truecolor (38:2::R:G:B) and styled underline (4:3 / 4:0).
    p.process(b"\x1b[0;38:2::10:20:30;4:3mY\x1b[4:0mZ");
    let y = p.screen().cell(0, 1).unwrap();
    assert_eq!(y.fgcolor(), crate::Color::Rgb(10, 20, 30));
    assert!(y.underline());
    let z = p.screen().cell(0, 2).unwrap();
    assert!(!z.underline());
}

#[test]
fn cht_and_cbt_move_by_tab_stops() {
    let mut p = term(1, 20);
    // 2 forward tabs: 0 -> 8 -> 16, print 'X' (cursor at 17),
    // 2 backward tabs: 17 -> 16 -> 8, print 'Y'.
    p.process(b"\x1b[2IX\x1b[2ZY");
    assert_eq!(p.screen().cell(0, 16).unwrap().contents(), "X");
    assert_eq!(p.screen().cell(0, 8).unwrap().contents(), "Y");
}

#[test]
fn decstbm_homes_cursor_honoring_origin_mode_and_clears_pending_wrap() {
    // With origin mode off, DECSTBM homes to (0, 0), not (scroll_top, 0).
    let mut p = term(5, 5);
    p.process(b"12345\x1b[2;4rX");
    assert_eq!(p.screen().cursor_position(), (0, 1));
    assert_eq!(rows(&p)[0], "X2345");

    // With origin mode on, DECSTBM homes to (scroll_top, left).
    let mut p2 = term(5, 10);
    p2.process(b"\x1b[?69h\x1b[3;6s\x1b[?6h\x1b[2;4rY");
    assert_eq!(p2.screen().cursor_position(), (1, 3));
    assert_eq!(rows(&p2)[1], "  Y");
}
