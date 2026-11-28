use libghostty_vt::key;
use libghostty_vt::paste;
use libghostty_vt::terminal::{Mode, ScrollViewport, Terminal};
use vizia::prelude::{Code, Modifiers};

/// Encode a Vizia `KeyDown` event into terminal escape sequences when it is a
/// special/navigation key or has `Ctrl`/`Alt` modifiers held.
pub fn encode_key_down(
    code: Code,
    mods: Modifiers,
    terminal: &mut Terminal<'_, '_>,
    encoder: &mut key::Encoder<'_>,
    key_event: &mut key::Event<'_>,
) -> Vec<u8> {
    if !mods.ctrl() && !mods.alt() && !is_special_code(code) {
        return Vec::new();
    }

    let (mapped_key, unshifted) = map_code(code);
    if mapped_key == key::Key::Unidentified {
        return Vec::new();
    }

    encoder.set_options_from_terminal(terminal);
    key_event
        .set_action(key::Action::Press)
        .set_key(mapped_key)
        .set_mods(map_mods(mods))
        .set_utf8::<&str>(None);
    if let Some(ch) = unshifted {
        key_event.set_unshifted_codepoint(ch);
    } else {
        key_event.set_unshifted_codepoint('\0');
    }

    let mut out = Vec::new();
    let _ = encoder.encode_to_vec(key_event, &mut out);
    if !out.is_empty() {
        terminal.scroll_viewport(ScrollViewport::Bottom);
    }
    out
}

/// Encode a Vizia `CharInput` character into UTF-8 bytes for the PTY,
/// ignoring control characters and modified chords already handled by `KeyDown`.
pub fn encode_char_input(
    ch: char,
    mods: Modifiers,
    terminal: &mut Terminal<'_, '_>,
) -> Vec<u8> {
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

/// Encode pasted text using `libghostty_vt::paste::encode`, honoring DEC mode 2004.
pub fn encode_paste(text: &str, terminal: &mut Terminal<'_, '_>) -> Vec<u8> {
    if text.is_empty() {
        return Vec::new();
    }

    let bracketed = terminal.mode(Mode::BRACKETED_PASTE).unwrap_or(false);
    let mut input = text.as_bytes().to_vec();
    let mut buf = vec![0u8; input.len() + 32];

    let out = match paste::encode(&mut input, bracketed, &mut buf) {
        Ok(len) => buf[..len].to_vec(),
        Err(libghostty_vt::Error::OutOfSpace { required }) => {
            buf.resize(required, 0);
            let mut retry_input = text.as_bytes().to_vec();
            match paste::encode(&mut retry_input, bracketed, &mut buf) {
                Ok(len) => buf[..len].to_vec(),
                Err(_) => Vec::new(),
            }
        }
        Err(_) => Vec::new(),
    };

    if !out.is_empty() {
        terminal.scroll_viewport(ScrollViewport::Bottom);
    }
    out
}

fn map_mods(mods: Modifiers) -> key::Mods {
    let mut out = key::Mods::empty();
    if mods.shift() {
        out |= key::Mods::SHIFT;
    }
    if mods.ctrl() {
        out |= key::Mods::CTRL;
    }
    if mods.alt() {
        out |= key::Mods::ALT;
    }
    if mods.logo() {
        out |= key::Mods::SUPER;
    }
    out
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
            | Code::F13
            | Code::F14
            | Code::F15
            | Code::F16
            | Code::F17
            | Code::F18
            | Code::F19
            | Code::F20
    )
}

fn map_code(code: Code) -> (key::Key, Option<char>) {
    match code {
        Code::KeyA => (key::Key::A, Some('a')),
        Code::KeyB => (key::Key::B, Some('b')),
        Code::KeyC => (key::Key::C, Some('c')),
        Code::KeyD => (key::Key::D, Some('d')),
        Code::KeyE => (key::Key::E, Some('e')),
        Code::KeyF => (key::Key::F, Some('f')),
        Code::KeyG => (key::Key::G, Some('g')),
        Code::KeyH => (key::Key::H, Some('h')),
        Code::KeyI => (key::Key::I, Some('i')),
        Code::KeyJ => (key::Key::J, Some('j')),
        Code::KeyK => (key::Key::K, Some('k')),
        Code::KeyL => (key::Key::L, Some('l')),
        Code::KeyM => (key::Key::M, Some('m')),
        Code::KeyN => (key::Key::N, Some('n')),
        Code::KeyO => (key::Key::O, Some('o')),
        Code::KeyP => (key::Key::P, Some('p')),
        Code::KeyQ => (key::Key::Q, Some('q')),
        Code::KeyR => (key::Key::R, Some('r')),
        Code::KeyS => (key::Key::S, Some('s')),
        Code::KeyT => (key::Key::T, Some('t')),
        Code::KeyU => (key::Key::U, Some('u')),
        Code::KeyV => (key::Key::V, Some('v')),
        Code::KeyW => (key::Key::W, Some('w')),
        Code::KeyX => (key::Key::X, Some('x')),
        Code::KeyY => (key::Key::Y, Some('y')),
        Code::KeyZ => (key::Key::Z, Some('z')),
        Code::Digit0 => (key::Key::Digit0, Some('0')),
        Code::Digit1 => (key::Key::Digit1, Some('1')),
        Code::Digit2 => (key::Key::Digit2, Some('2')),
        Code::Digit3 => (key::Key::Digit3, Some('3')),
        Code::Digit4 => (key::Key::Digit4, Some('4')),
        Code::Digit5 => (key::Key::Digit5, Some('5')),
        Code::Digit6 => (key::Key::Digit6, Some('6')),
        Code::Digit7 => (key::Key::Digit7, Some('7')),
        Code::Digit8 => (key::Key::Digit8, Some('8')),
        Code::Digit9 => (key::Key::Digit9, Some('9')),
        Code::Space => (key::Key::Space, Some(' ')),
        Code::Minus => (key::Key::Minus, Some('-')),
        Code::Equal => (key::Key::Equal, Some('=')),
        Code::BracketLeft => (key::Key::BracketLeft, Some('[')),
        Code::BracketRight => (key::Key::BracketRight, Some(']')),
        Code::Backslash => (key::Key::Backslash, Some('\\')),
        Code::Semicolon => (key::Key::Semicolon, Some(';')),
        Code::Quote => (key::Key::Quote, Some('\'')),
        Code::Comma => (key::Key::Comma, Some(',')),
        Code::Period => (key::Key::Period, Some('.')),
        Code::Slash => (key::Key::Slash, Some('/')),
        Code::Backquote => (key::Key::Backquote, Some('`')),
        Code::Enter | Code::NumpadEnter => (key::Key::Enter, None),
        Code::Backspace => (key::Key::Backspace, None),
        Code::Tab => (key::Key::Tab, None),
        Code::Escape => (key::Key::Escape, None),
        Code::Insert => (key::Key::Insert, None),
        Code::Delete => (key::Key::Delete, None),
        Code::Home => (key::Key::Home, None),
        Code::End => (key::Key::End, None),
        Code::PageUp => (key::Key::PageUp, None),
        Code::PageDown => (key::Key::PageDown, None),
        Code::ArrowUp => (key::Key::ArrowUp, None),
        Code::ArrowDown => (key::Key::ArrowDown, None),
        Code::ArrowLeft => (key::Key::ArrowLeft, None),
        Code::ArrowRight => (key::Key::ArrowRight, None),
        Code::F1 => (key::Key::F1, None),
        Code::F2 => (key::Key::F2, None),
        Code::F3 => (key::Key::F3, None),
        Code::F4 => (key::Key::F4, None),
        Code::F5 => (key::Key::F5, None),
        Code::F6 => (key::Key::F6, None),
        Code::F7 => (key::Key::F7, None),
        Code::F8 => (key::Key::F8, None),
        Code::F9 => (key::Key::F9, None),
        Code::F10 => (key::Key::F10, None),
        Code::F11 => (key::Key::F11, None),
        Code::F12 => (key::Key::F12, None),
        Code::F13 => (key::Key::F13, None),
        Code::F14 => (key::Key::F14, None),
        Code::F15 => (key::Key::F15, None),
        Code::F16 => (key::Key::F16, None),
        Code::F17 => (key::Key::F17, None),
        Code::F18 => (key::Key::F18, None),
        Code::F19 => (key::Key::F19, None),
        Code::F20 => (key::Key::F20, None),
        _ => (key::Key::Unidentified, None),
    }
}
