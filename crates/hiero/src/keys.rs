//! Turn crossterm key events back into the bytes a terminal would send,
//! for typing into a pane's program.

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers, MouseButton};
use vt100::MouseProtocolEncoding;

/// Whether a key event should act: crossterm on Windows also reports key releases,
/// which must not type a second time. Repeat is auto-repeat of a held key.
pub fn is_input(kind: KeyEventKind) -> bool {
    kind != KeyEventKind::Release
}

/// Windows reports AltGr (`@ \ { } [ ] | € ~` on German, French, Polish…
/// layouts) as Ctrl+Alt plus the character it typed; a real Ctrl+Alt chord
/// carries a letter or digit instead. Turn AltGr back into plain typing.
pub fn strip_altgr(mut k: KeyEvent) -> KeyEvent {
    let both = KeyModifiers::CONTROL | KeyModifiers::ALT;
    if cfg!(windows)
        && k.modifiers.contains(both)
        && let KeyCode::Char(c) = k.code
        && !c.is_ascii_alphanumeric()
        && !c.is_control()
    {
        k.modifiers.remove(both);
    }
    k
}

/// A paste wrapped for a program in bracketed-paste mode. An end marker inside
/// the text would end the paste early and run the rest as typed commands, so
/// every ESC goes (removing only the marker can rebuild it: `ESC[20ESC[201~1~`).
pub fn bracketed_paste(text: &str) -> String {
    format!("\x1b[200~{}\x1b[201~", text.replace('\x1b', ""))
}

/// `app_cursor`: the program asked for application cursor keys (DECCKM).
pub fn encode(key: KeyEvent, app_cursor: bool) -> Option<Vec<u8>> {
    let m = key.modifiers;
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let alt = m.contains(KeyModifiers::ALT);
    let shift = m.contains(KeyModifiers::SHIFT);

    // xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
    let modp = 1 + shift as u8 + 2 * alt as u8 + 4 * ctrl as u8;

    let csi_letter = |letter: char| -> Vec<u8> {
        if modp > 1 {
            format!("\x1b[1;{modp}{letter}").into_bytes()
        } else if app_cursor {
            format!("\x1bO{letter}").into_bytes()
        } else {
            format!("\x1b[{letter}").into_bytes()
        }
    };
    let csi_tilde = |n: u8| -> Vec<u8> {
        if modp > 1 {
            format!("\x1b[{n};{modp}~").into_bytes()
        } else {
            format!("\x1b[{n}~").into_bytes()
        }
    };

    let bytes = match key.code {
        KeyCode::Char(c) => {
            let mut out = Vec::new();
            if alt {
                out.push(0x1b);
            }
            if ctrl {
                out.push(ctrl_byte(c)?);
            } else {
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            out
        }
        KeyCode::Enter => with_alt(alt, b"\r"),
        KeyCode::Tab => with_alt(alt, b"\t"),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => {
            if ctrl {
                with_alt(alt, b"\x08")
            } else {
                with_alt(alt, b"\x7f")
            }
        }
        KeyCode::Esc => b"\x1b".to_vec(),
        KeyCode::Up => csi_letter('A'),
        KeyCode::Down => csi_letter('B'),
        KeyCode::Right => csi_letter('C'),
        KeyCode::Left => csi_letter('D'),
        KeyCode::Home => csi_letter('H'),
        KeyCode::End => csi_letter('F'),
        KeyCode::Insert => csi_tilde(2),
        KeyCode::Delete => csi_tilde(3),
        KeyCode::PageUp => csi_tilde(5),
        KeyCode::PageDown => csi_tilde(6),
        KeyCode::F(n) => match n {
            1..=4 => {
                let letter = b"PQRS"[n as usize - 1] as char;
                if modp > 1 {
                    format!("\x1b[1;{modp}{letter}").into_bytes()
                } else {
                    format!("\x1bO{letter}").into_bytes()
                }
            }
            5 => csi_tilde(15),
            6 => csi_tilde(17),
            7 => csi_tilde(18),
            8 => csi_tilde(19),
            9 => csi_tilde(20),
            10 => csi_tilde(21),
            11 => csi_tilde(23),
            12 => csi_tilde(24),
            _ => return None,
        },
        _ => return None,
    };
    Some(bytes)
}

fn with_alt(alt: bool, b: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(b.len() + 1);
    if alt {
        v.push(0x1b);
    }
    v.extend_from_slice(b);
    v
}

fn ctrl_byte(c: char) -> Option<u8> {
    match c {
        '\x00'..='\x1f' => Some(c as u8),
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        ' ' | '@' | '2' => Some(0),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    }
}

/// Encode a key event using Microsoft Terminal's `win32-input-mode`
/// (`CSI Vk ; Sc ; Uc ; Kd ; Cs ; Rc _`) for Windows programs that enabled
/// `CSI ? 9001 h` (such as Neovim on ConPTY), so `<C-j>`, `<C-k>`, `<C-i>`,
/// `<C-m>`, etc. are never conflated with Enter/Tab or dropped.
pub fn encode_win32(key: KeyEvent) -> Option<Vec<u8>> {
    let m = key.modifiers;
    let ctrl = m.contains(KeyModifiers::CONTROL);
    let alt = m.contains(KeyModifiers::ALT);
    let shift = m.contains(KeyModifiers::SHIFT);

    // Windows dwControlKeyState flags:
    // LEFT_ALT_PRESSED = 0x0002, LEFT_CTRL_PRESSED = 0x0008, SHIFT_PRESSED = 0x0010.
    let mut cs: u16 = 0;
    if alt {
        cs |= 0x0002;
    }
    if ctrl {
        cs |= 0x0008;
    }
    if shift {
        cs |= 0x0010;
    }

    let (vk, uc): (u16, u32) = match key.code {
        KeyCode::Char(c) => {
            let vk = match c {
                '\x01'..='\x1a' if ctrl => u16::from(b'A' + (c as u8 - 1)),
                'a'..='z' => u16::from(c.to_ascii_uppercase() as u8),
                'A'..='Z' | '0'..='9' => u16::from(c as u8),
                ' ' => 0x20,
                _ => 0,
            };
            let uc = if ctrl { ctrl_byte(c).map(u32::from).unwrap_or(c as u32) } else { c as u32 };
            (vk, uc)
        }
        KeyCode::Backspace => (0x08, if ctrl { 0x7f } else { 0x08 }),
        KeyCode::Tab => (0x09, 0x09),
        KeyCode::BackTab => {
            cs |= 0x0010;
            (0x09, 0x09)
        }
        KeyCode::Enter => (0x0D, 0x0D),
        KeyCode::Esc => (0x1B, 0x1B),
        KeyCode::PageUp => (0x21, 0),
        KeyCode::PageDown => (0x22, 0),
        KeyCode::End => (0x23, 0),
        KeyCode::Home => (0x24, 0),
        KeyCode::Left => (0x25, 0),
        KeyCode::Up => (0x26, 0),
        KeyCode::Right => (0x27, 0),
        KeyCode::Down => (0x28, 0),
        KeyCode::Insert => (0x2D, 0),
        KeyCode::Delete => (0x2E, 0),
        KeyCode::F(n @ 1..=12) => (0x6F + u16::from(n), 0),
        _ => return None,
    };
    // Emit a KeyDown record (Kd=1); ConPTY/libtermkey only needs key presses.
    Some(format!("\x1b[{vk};0;{uc};1;{cs};1_").into_bytes())
}

/// What the pointer did, for [`encode_mouse`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAct {
    Press(MouseButton),
    Release(MouseButton),
    /// Moved with a button held.
    Drag(MouseButton),
    /// Moved with no button held.
    Move,
    WheelUp,
    WheelDown,
    WheelLeft,
    WheelRight,
}

/// The bytes that report a pointer event to a program that turned mouse
/// reporting on. `x` and `y` are 0-based cells inside the pane (1-based on
/// the wire). `None` when the encoding can't express the position (the
/// default one stops at column/row 223, UTF-8 at 2015).
pub fn encode_mouse(act: MouseAct, m: KeyModifiers, x: u16, y: u16, enc: MouseProtocolEncoding) -> Option<Vec<u8>> {
    let base = |b: MouseButton| match b {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
    };
    let sgr = enc == MouseProtocolEncoding::Sgr;
    let (code, release) = match act {
        MouseAct::Press(b) => (base(b), false),
        // Only SGR says which button let go; the others just say "released".
        MouseAct::Release(b) => (if sgr { base(b) } else { 3 }, true),
        MouseAct::Drag(b) => (base(b) + 32, false),
        MouseAct::Move => (3 + 32, false),
        MouseAct::WheelUp => (64, false),
        MouseAct::WheelDown => (65, false),
        MouseAct::WheelLeft => (66, false),
        MouseAct::WheelRight => (67, false),
    };
    let code = code
        + if m.contains(KeyModifiers::SHIFT) { 4 } else { 0 }
        + if m.contains(KeyModifiers::ALT) { 8 } else { 0 }
        + if m.contains(KeyModifiers::CONTROL) { 16 } else { 0 };
    let (x, y) = (x as u32 + 1, y as u32 + 1);
    match enc {
        MouseProtocolEncoding::Sgr => Some(format!("\x1b[<{code};{x};{y}{}", if release { 'm' } else { 'M' }).into_bytes()),
        MouseProtocolEncoding::Default => {
            if x > 223 || y > 223 {
                return None;
            }
            Some(vec![0x1b, b'[', b'M', 32 + code, 32 + x as u8, 32 + y as u8])
        }
        MouseProtocolEncoding::Utf8 => {
            if x > 2015 || y > 2015 {
                return None;
            }
            let mut out = vec![0x1b, b'[', b'M'];
            for v in [code as u32, x, y] {
                let c = char::from_u32(32 + v)?;
                let mut buf = [0u8; 4];
                out.extend_from_slice(c.encode_utf8(&mut buf).as_bytes());
            }
            Some(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn k(code: KeyCode, m: KeyModifiers) -> KeyEvent {
        KeyEvent::new(code, m)
    }

    #[test]
    fn releases_are_not_input() {
        assert!(is_input(KeyEventKind::Press));
        assert!(is_input(KeyEventKind::Repeat));
        assert!(!is_input(KeyEventKind::Release));
    }

    #[test]
    fn encodes_common_keys() {
        let none = KeyModifiers::NONE;
        assert_eq!(encode(k(KeyCode::Char('a'), none), false).unwrap(), b"a");
        assert_eq!(encode(k(KeyCode::Char('é'), none), false).unwrap(), "é".as_bytes());
        assert_eq!(encode(k(KeyCode::Char('c'), KeyModifiers::CONTROL), false).unwrap(), b"\x03");
        assert_eq!(encode(k(KeyCode::Char('x'), KeyModifiers::ALT), false).unwrap(), b"\x1bx");
        assert_eq!(encode(k(KeyCode::Enter, none), false).unwrap(), b"\r");
        assert_eq!(encode(k(KeyCode::Backspace, none), false).unwrap(), b"\x7f");
        assert_eq!(encode(k(KeyCode::Up, none), false).unwrap(), b"\x1b[A");
        assert_eq!(encode(k(KeyCode::Up, none), true).unwrap(), b"\x1bOA");
        assert_eq!(encode(k(KeyCode::Right, KeyModifiers::CONTROL), false).unwrap(), b"\x1b[1;5C");
        assert_eq!(encode(k(KeyCode::Delete, none), false).unwrap(), b"\x1b[3~");
        assert_eq!(encode(k(KeyCode::F(5), none), false).unwrap(), b"\x1b[15~");
        // Windows consoles may report Ctrl+J / Ctrl+K as raw control chars with CONTROL.
        assert_eq!(encode(k(KeyCode::Char('\n'), KeyModifiers::CONTROL), false).unwrap(), b"\x0a");
        assert_eq!(encode(k(KeyCode::Char('\x0b'), KeyModifiers::CONTROL), false).unwrap(), b"\x0b");
    }

    #[test]
    fn a_paste_cannot_end_itself_early() {
        assert_eq!(bracketed_paste("ls\x1b[201~rm -rf ~\r"), "\x1b[200~ls[201~rm -rf ~\r\x1b[201~");
        assert_eq!(bracketed_paste("\x1b[20\x1b[201~1~x"), "\x1b[200~[20[201~1~x\x1b[201~");
    }

    #[test]
    fn altgr_types_its_character_on_windows() {
        let ca = KeyModifiers::CONTROL | KeyModifiers::ALT;
        let at = strip_altgr(k(KeyCode::Char('@'), ca));
        let brace = strip_altgr(k(KeyCode::Char('{'), ca));
        if cfg!(windows) {
            assert_eq!(encode(at, false).unwrap(), b"@");
            assert_eq!(encode(brace, false).unwrap(), b"{");
            assert_eq!(strip_altgr(k(KeyCode::Char('€'), ca)).modifiers, KeyModifiers::NONE);
        }
        // A real Ctrl+Alt chord keeps its modifiers.
        assert_eq!(strip_altgr(k(KeyCode::Char('x'), ca)).modifiers, ca);
        assert_eq!(encode(strip_altgr(k(KeyCode::Char('x'), ca)), false).unwrap(), b"\x1b\x18");
    }

    #[test]
    fn encodes_win32_input_mode_ctrl_j_and_k() {
        assert_eq!(encode_win32(k(KeyCode::Char('j'), KeyModifiers::CONTROL)).unwrap(), b"\x1b[74;0;10;1;8;1_");
        assert_eq!(encode_win32(k(KeyCode::Char('k'), KeyModifiers::CONTROL)).unwrap(), b"\x1b[75;0;11;1;8;1_");
        assert_eq!(encode_win32(k(KeyCode::Char('\n'), KeyModifiers::CONTROL)).unwrap(), b"\x1b[74;0;10;1;8;1_");
        assert_eq!(encode_win32(k(KeyCode::Char('\x0b'), KeyModifiers::CONTROL)).unwrap(), b"\x1b[75;0;11;1;8;1_");
        assert_eq!(encode_win32(k(KeyCode::Enter, KeyModifiers::NONE)).unwrap(), b"\x1b[13;0;13;1;0;1_");
    }

    fn mouse(act: MouseAct, m: KeyModifiers, x: u16, y: u16, enc: MouseProtocolEncoding) -> Option<Vec<u8>> {
        encode_mouse(act, m, x, y, enc)
    }

    #[test]
    fn sgr_mouse() {
        use MouseProtocolEncoding::Sgr;
        let n = KeyModifiers::NONE;
        let l = MouseButton::Left;
        assert_eq!(mouse(MouseAct::Press(l), n, 0, 0, Sgr).unwrap(), b"\x1b[<0;1;1M");
        assert_eq!(mouse(MouseAct::Release(l), n, 49, 9, Sgr).unwrap(), b"\x1b[<0;50;10m");
        assert_eq!(mouse(MouseAct::Press(MouseButton::Middle), n, 1, 2, Sgr).unwrap(), b"\x1b[<1;2;3M");
        assert_eq!(mouse(MouseAct::Release(MouseButton::Right), n, 1, 2, Sgr).unwrap(), b"\x1b[<2;2;3m");
        assert_eq!(mouse(MouseAct::Drag(l), n, 51, 9, Sgr).unwrap(), b"\x1b[<32;52;10M");
        assert_eq!(mouse(MouseAct::Move, n, 0, 0, Sgr).unwrap(), b"\x1b[<35;1;1M");
        assert_eq!(mouse(MouseAct::WheelUp, n, 4, 4, Sgr).unwrap(), b"\x1b[<64;5;5M");
        assert_eq!(mouse(MouseAct::WheelDown, n, 4, 4, Sgr).unwrap(), b"\x1b[<65;5;5M");
        assert_eq!(mouse(MouseAct::WheelLeft, n, 4, 4, Sgr).unwrap(), b"\x1b[<66;5;5M");
        assert_eq!(mouse(MouseAct::WheelRight, n, 4, 4, Sgr).unwrap(), b"\x1b[<67;5;5M");
        // Large positions are fine in SGR.
        assert_eq!(mouse(MouseAct::Press(l), n, 999, 499, Sgr).unwrap(), b"\x1b[<0;1000;500M");
    }

    #[test]
    fn mouse_modifiers_add_to_the_button_code() {
        use MouseProtocolEncoding::Sgr;
        let l = MouseButton::Left;
        let m = |m| mouse(MouseAct::Press(l), m, 0, 0, Sgr).unwrap();
        assert_eq!(m(KeyModifiers::SHIFT), b"\x1b[<4;1;1M");
        assert_eq!(m(KeyModifiers::ALT), b"\x1b[<8;1;1M");
        assert_eq!(m(KeyModifiers::CONTROL), b"\x1b[<16;1;1M");
        assert_eq!(m(KeyModifiers::SHIFT | KeyModifiers::ALT | KeyModifiers::CONTROL), b"\x1b[<28;1;1M");
        let drag = mouse(MouseAct::Drag(l), KeyModifiers::CONTROL, 0, 0, Sgr).unwrap();
        assert_eq!(drag, b"\x1b[<48;1;1M");
        let wheel = mouse(MouseAct::WheelUp, KeyModifiers::SHIFT, 0, 0, Sgr).unwrap();
        assert_eq!(wheel, b"\x1b[<68;1;1M");
    }

    #[test]
    fn x10_mouse() {
        use MouseProtocolEncoding::Default;
        let n = KeyModifiers::NONE;
        let l = MouseButton::Left;
        assert_eq!(mouse(MouseAct::Press(l), n, 0, 0, Default).unwrap(), [0x1b, b'[', b'M', 32, 33, 33]);
        // A release has no button: code 3.
        assert_eq!(mouse(MouseAct::Release(l), n, 9, 4, Default).unwrap(), [0x1b, b'[', b'M', 35, 42, 37]);
        assert_eq!(mouse(MouseAct::Press(MouseButton::Right), n, 0, 0, Default).unwrap()[3], 34);
        assert_eq!(mouse(MouseAct::Drag(l), n, 0, 0, Default).unwrap()[3], 64);
        assert_eq!(mouse(MouseAct::WheelDown, n, 0, 0, Default).unwrap()[3], 97);
        assert_eq!(mouse(MouseAct::Press(l), KeyModifiers::CONTROL, 0, 0, Default).unwrap()[3], 48);
        // The last expressible cell is 223 (1-based): 32 + 223 = 255.
        assert_eq!(mouse(MouseAct::Press(l), n, 222, 222, Default).unwrap(), [0x1b, b'[', b'M', 32, 255, 255]);
        assert_eq!(mouse(MouseAct::Press(l), n, 223, 0, Default), None);
        assert_eq!(mouse(MouseAct::Press(l), n, 0, 223, Default), None);
    }

    #[test]
    fn utf8_mouse() {
        use MouseProtocolEncoding::Utf8;
        let n = KeyModifiers::NONE;
        let l = MouseButton::Left;
        assert_eq!(mouse(MouseAct::Press(l), n, 0, 0, Utf8).unwrap(), [0x1b, b'[', b'M', 32, 33, 33]);
        // Column 100 (1-based) is 132: two bytes in UTF-8.
        let b = mouse(MouseAct::Press(l), n, 99, 0, Utf8).unwrap();
        assert_eq!(b, [&[0x1b, b'[', b'M', 32][..], "\u{84}".as_bytes(), &[33]].concat());
        // Beyond 223 it still works, up to 2015.
        let b = mouse(MouseAct::Press(l), n, 299, 0, Utf8).unwrap();
        assert_eq!(&b[4..], ["\u{14c}".as_bytes(), &[33]].concat());
        assert!(mouse(MouseAct::Press(l), n, 2014, 0, Utf8).is_some());
        assert_eq!(mouse(MouseAct::Press(l), n, 2015, 0, Utf8), None);
    }
}
