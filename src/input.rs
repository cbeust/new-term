use vizia::prelude::{Code, Modifiers};

use crate::vt::{ScrollViewport, VtTerminal};

/// Encode a Vizia `KeyDown` event into terminal escape sequences when it is a
/// special/navigation key or has `Ctrl`/`Alt` modifiers held.
pub fn encode_key_down(code: Code, mods: Modifiers, terminal: &mut VtTerminal) -> Vec<u8> {
    if !mods.ctrl() && !mods.alt() && !is_special_code(code) {
        return Vec::new();
    }

    let app_cursor = terminal.app_cursor();
    let mod_param = xterm_mod_param(mods);
    let out = encode_code_bytes(code, mods, app_cursor, mod_param);
    if !out.is_empty() {
        terminal.scroll_viewport(ScrollViewport::Bottom);
    }
    out
}

/// Encode a Vizia `CharInput` character into UTF-8 bytes for the PTY,
/// ignoring control characters and modified chords already handled by `KeyDown`.
pub fn encode_char_input(ch: char, mods: Modifiers, terminal: &mut VtTerminal) -> Vec<u8> {
    if ch.is_control() || mods.ctrl() || mods.alt() || mods.logo() {
        return Vec::new();
    }

    let mut buf = [0u8; 4];
    let bytes = ch.encode_utf8(&mut buf).as_bytes().to_vec();
    if !bytes.is_empty() {
        terminal.scroll_viewport(ScrollViewport::Bottom);
    }
    bytes
}

/// Encode pasted text, normalizing line endings and honoring DEC mode 2004 (bracketed paste).
pub fn encode_paste(text: &str, terminal: &mut VtTerminal) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }

    let normalized = text.replace("\r\n", "\r").replace('\n', "\r");
    let out = if terminal.bracketed_paste() {
        let sanitized = normalized.replace("\x1b[201~", "");
        let mut bytes = Vec::with_capacity(sanitized.len() + 12);
        bytes.extend_from_slice(b"\x1b[200~");
        bytes.extend_from_slice(sanitized.as_bytes());
        bytes.extend_from_slice(b"\x1b[201~");
        bytes
    } else {
        normalized.into_bytes()
    };

    if !out.is_empty() {
        terminal.scroll_viewport(ScrollViewport::Bottom);
    }
    out
}

fn xterm_mod_param(mods: Modifiers) -> u8 {
    let mut param = 1u8;
    if mods.shift() {
        param += 1;
    }
    if mods.alt() {
        param += 2;
    }
    if mods.ctrl() {
        param += 4;
    }
    param
}

fn encode_code_bytes(code: Code, mods: Modifiers, app_cursor: bool, mod_param: u8) -> Vec<u8> {
    let has_mod = mod_param > 1;
    let csi_final = |final_byte: u8| -> Vec<u8> {
        if has_mod {
            format!("\x1b[1;{mod_param}{}", final_byte as char).into_bytes()
        } else if app_cursor {
            vec![0x1b, b'O', final_byte]
        } else {
            vec![0x1b, b'[', final_byte]
        }
    };
    let csi_tilde = |num: u8| -> Vec<u8> {
        if has_mod {
            format!("\x1b[{num};{mod_param}~").into_bytes()
        } else {
            format!("\x1b[{num}~").into_bytes()
        }
    };
    let ss3_or_mod = |final_byte: u8| -> Vec<u8> {
        if has_mod {
            format!("\x1b[1;{mod_param}{}", final_byte as char).into_bytes()
        } else {
            vec![0x1b, b'O', final_byte]
        }
    };

    match code {
        Code::Enter | Code::NumpadEnter => {
            if mods.alt() {
                b"\x1b\r".to_vec()
            } else {
                b"\r".to_vec()
            }
        }
        Code::Backspace => {
            let b = if mods.ctrl() { 0x08 } else { 0x7f };
            if mods.alt() { vec![0x1b, b] } else { vec![b] }
        }
        Code::Tab => {
            if mods.shift() {
                b"\x1b[Z".to_vec()
            } else if mods.alt() {
                b"\x1b\t".to_vec()
            } else {
                b"\t".to_vec()
            }
        }
        Code::Escape => b"\x1b".to_vec(),
        Code::ArrowUp => csi_final(b'A'),
        Code::ArrowDown => csi_final(b'B'),
        Code::ArrowRight => csi_final(b'C'),
        Code::ArrowLeft => csi_final(b'D'),
        Code::Home => csi_final(b'H'),
        Code::End => csi_final(b'F'),
        Code::Insert => csi_tilde(2),
        Code::Delete => csi_tilde(3),
        Code::PageUp => csi_tilde(5),
        Code::PageDown => csi_tilde(6),
        Code::F1 => ss3_or_mod(b'P'),
        Code::F2 => ss3_or_mod(b'Q'),
        Code::F3 => ss3_or_mod(b'R'),
        Code::F4 => ss3_or_mod(b'S'),
        Code::F5 => csi_tilde(15),
        Code::F6 => csi_tilde(17),
        Code::F7 => csi_tilde(18),
        Code::F8 => csi_tilde(19),
        Code::F9 => csi_tilde(20),
        Code::F10 => csi_tilde(21),
        Code::F11 => csi_tilde(23),
        Code::F12 => csi_tilde(24),
        _ => encode_modified_ascii(code, mods),
    }
}

fn encode_modified_ascii(code: Code, mods: Modifiers) -> Vec<u8> {
    if !mods.ctrl() && !mods.alt() {
        return Vec::new();
    }

    if mods.ctrl() {
        if let Some(ctrl_byte) = ctrl_code_byte(code) {
            return if mods.alt() {
                vec![0x1b, ctrl_byte]
            } else {
                vec![ctrl_byte]
            };
        }
    }

    if mods.alt()
        && let Some(ch) = plain_ascii_char(code, mods.shift())
    {
        return vec![0x1b, ch as u8];
    }

    Vec::new()
}

fn ctrl_code_byte(code: Code) -> Option<u8> {
    let b = match code {
        Code::KeyA => 0x01,
        Code::KeyB => 0x02,
        Code::KeyC => 0x03,
        Code::KeyD => 0x04,
        Code::KeyE => 0x05,
        Code::KeyF => 0x06,
        Code::KeyG => 0x07,
        Code::KeyH => 0x08,
        Code::KeyI => 0x09,
        Code::KeyJ => 0x0a,
        Code::KeyK => 0x0b,
        Code::KeyL => 0x0c,
        Code::KeyM => 0x0d,
        Code::KeyN => 0x0e,
        Code::KeyO => 0x0f,
        Code::KeyP => 0x10,
        Code::KeyQ => 0x11,
        Code::KeyR => 0x12,
        Code::KeyS => 0x13,
        Code::KeyT => 0x14,
        Code::KeyU => 0x15,
        Code::KeyV => 0x16,
        Code::KeyW => 0x17,
        Code::KeyX => 0x18,
        Code::KeyY => 0x19,
        Code::KeyZ => 0x1a,
        Code::Space | Code::Digit2 => 0x00,
        Code::BracketLeft => 0x1b,
        Code::Backslash => 0x1c,
        Code::BracketRight => 0x1d,
        Code::Digit6 => 0x1e,
        Code::Minus | Code::Slash => 0x1f,
        _ => return None,
    };
    Some(b)
}

fn plain_ascii_char(code: Code, shift: bool) -> Option<char> {
    let (lower, upper) = match code {
        Code::KeyA => ('a', 'A'),
        Code::KeyB => ('b', 'B'),
        Code::KeyC => ('c', 'C'),
        Code::KeyD => ('d', 'D'),
        Code::KeyE => ('e', 'E'),
        Code::KeyF => ('f', 'F'),
        Code::KeyG => ('g', 'G'),
        Code::KeyH => ('h', 'H'),
        Code::KeyI => ('i', 'I'),
        Code::KeyJ => ('j', 'J'),
        Code::KeyK => ('k', 'K'),
        Code::KeyL => ('l', 'L'),
        Code::KeyM => ('m', 'M'),
        Code::KeyN => ('n', 'N'),
        Code::KeyO => ('o', 'O'),
        Code::KeyP => ('p', 'P'),
        Code::KeyQ => ('q', 'Q'),
        Code::KeyR => ('r', 'R'),
        Code::KeyS => ('s', 'S'),
        Code::KeyT => ('t', 'T'),
        Code::KeyU => ('u', 'U'),
        Code::KeyV => ('v', 'V'),
        Code::KeyW => ('w', 'W'),
        Code::KeyX => ('x', 'X'),
        Code::KeyY => ('y', 'Y'),
        Code::KeyZ => ('z', 'Z'),
        Code::Digit0 => ('0', ')'),
        Code::Digit1 => ('1', '!'),
        Code::Digit2 => ('2', '@'),
        Code::Digit3 => ('3', '#'),
        Code::Digit4 => ('4', '$'),
        Code::Digit5 => ('5', '%'),
        Code::Digit6 => ('6', '^'),
        Code::Digit7 => ('7', '&'),
        Code::Digit8 => ('8', '*'),
        Code::Digit9 => ('9', '('),
        Code::Space => (' ', ' '),
        Code::Minus => ('-', '_'),
        Code::Equal => ('=', '+'),
        Code::BracketLeft => ('[', '{'),
        Code::BracketRight => (']', '}'),
        Code::Backslash => ('\\', '|'),
        Code::Semicolon => (';', ':'),
        Code::Quote => ('\'', '"'),
        Code::Comma => (',', '<'),
        Code::Period => ('.', '>'),
        Code::Slash => ('/', '?'),
        Code::Backquote => ('`', '~'),
        _ => return None,
    };
    Some(if shift { upper } else { lower })
}

fn is_special_code(code: Code) -> bool {
    matches!(
        code,
        Code::Enter
            | Code::NumpadEnter
            | Code::Backspace
            | Code::Tab
            | Code::Escape
            | Code::Insert
            | Code::Delete
            | Code::Home
            | Code::End
            | Code::PageUp
            | Code::PageDown
            | Code::ArrowUp
            | Code::ArrowDown
            | Code::ArrowLeft
            | Code::ArrowRight
            | Code::F1
            | Code::F2
            | Code::F3
            | Code::F4
            | Code::F5
            | Code::F6
            | Code::F7
            | Code::F8
            | Code::F9
            | Code::F10
            | Code::F11
            | Code::F12
    )
}
