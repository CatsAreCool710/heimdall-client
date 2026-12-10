//! Which key is held to talk, and what it is called out loud.
//!
//! Backtick by default. Keys a screen reader user needs for other things
//! are refused: Insert and Caps Lock (the NVDA and JAWS keys), Tab, Enter,
//! Space, Escape and the arrows (moving around), F1 (the keys help) and F10
//! (the menu bar), lock keys, and modifier keys alone.

use wxdragon::keycode::*;

/// The default talk key: backtick, left of 1 on US keyboards.
pub const DEFAULT: i32 = '`' as i32;

/// The key's name, or why it cannot be the talk key.
pub fn check(code: i32) -> Result<String, &'static str> {
    let refuse = match code {
        WXK_INSERT | WXK_NUMPAD_INSERT | WXK_CAPITAL => {
            Some("Insert and Caps Lock are kept for the screen reader.")
        }
        WXK_TAB | WXK_RETURN | WXK_NUMPAD_ENTER | WXK_SPACE | WXK_ESCAPE | WXK_LEFT | WXK_RIGHT
        | WXK_UP | WXK_DOWN | WXK_NUMPAD_LEFT | WXK_NUMPAD_RIGHT | WXK_NUMPAD_UP
        | WXK_NUMPAD_DOWN | WXK_NUMPAD_TAB | WXK_NUMPAD_SPACE => {
            Some("That key moves around the app, so it cannot be the talk key.")
        }
        WXK_F1 => Some("F1 is kept for the list of keys."),
        WXK_F10 => Some("F10 is kept for the menu bar."),
        // Raw Control is Control itself outside macOS.
        c if c == WXK_RAW_CONTROL => {
            Some("Shift, Control, Alt and Windows cannot be the talk key on their own.")
        }
        WXK_SHIFT | WXK_CONTROL | WXK_ALT | WXK_MENU | WXK_WINDOWS_LEFT | WXK_WINDOWS_RIGHT => {
            Some("Shift, Control, Alt and Windows cannot be the talk key on their own.")
        }
        WXK_NUMLOCK | WXK_SCROLL => Some("Lock keys cannot be the talk key."),
        _ => None,
    };
    if let Some(reason) = refuse {
        return Err(reason);
    }
    name(code).ok_or("That key cannot be the talk key. Try another, such as a function key.")
}

/// What a key is called, for keys that can be the talk key.
fn name(code: i32) -> Option<String> {
    let named = match code {
        0x60 => "backtick (`)",
        0x2D => "minus",
        0x3D => "equals",
        0x5B => "left bracket",
        0x5D => "right bracket",
        0x5C => "backslash",
        0x3B => "semicolon",
        0x27 => "apostrophe",
        0x2C => "comma",
        0x2E => "period",
        0x2F => "slash",
        WXK_BACK => "Backspace",
        WXK_DELETE | WXK_NUMPAD_DELETE => "Delete",
        WXK_HOME | WXK_NUMPAD_HOME => "Home",
        WXK_END | WXK_NUMPAD_END => "End",
        WXK_PAGEUP | WXK_NUMPAD_PAGEUP => "Page Up",
        WXK_PAGEDOWN | WXK_NUMPAD_PAGEDOWN => "Page Down",
        WXK_PAUSE => "Pause",
        WXK_WINDOWS_MENU => "the Applications key",
        WXK_MULTIPLY | WXK_NUMPAD_MULTIPLY => "numpad star",
        WXK_ADD | WXK_NUMPAD_ADD => "numpad plus",
        WXK_SUBTRACT | WXK_NUMPAD_SUBTRACT => "numpad minus",
        WXK_DIVIDE | WXK_NUMPAD_DIVIDE => "numpad slash",
        WXK_DECIMAL | WXK_NUMPAD_DECIMAL => "numpad period",
        // The same key as Begin on some platforms.
        c if c == WXK_NUMPAD_BEGIN || c == WXK_NUMPAD_CENTER => "numpad 5",
        _ => "",
    };
    if !named.is_empty() {
        return Some(named.to_string());
    }
    match code {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(code as u32).map(|c| c.to_string()),
        WXK_F2..=WXK_F24 => Some(format!("F{}", code - WXK_F1 + 1)),
        WXK_NUMPAD0..=WXK_NUMPAD9 => Some(format!("numpad {}", code - WXK_NUMPAD0)),
        _ => None,
    }
}

/// The saved talk key, or the default if it is not one that may be used.
pub fn from_saved(code: i64) -> i32 {
    i32::try_from(code)
        .ok()
        .filter(|c| check(*c).is_ok())
        .unwrap_or(DEFAULT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(check(DEFAULT).unwrap(), "backtick (`)");
        assert_eq!(check('A' as i32).unwrap(), "A");
        assert_eq!(check('7' as i32).unwrap(), "7");
        assert_eq!(check(WXK_F5).unwrap(), "F5");
        assert_eq!(check(WXK_F24).unwrap(), "F24");
        assert_eq!(check(WXK_NUMPAD3).unwrap(), "numpad 3");
        assert_eq!(check(WXK_PAUSE).unwrap(), "Pause");
    }

    #[test]
    fn keys_the_screen_reader_and_moving_around_need_are_refused() {
        for code in [
            WXK_INSERT,
            WXK_NUMPAD_INSERT,
            WXK_CAPITAL,
            WXK_TAB,
            WXK_RETURN,
            WXK_SPACE,
            WXK_ESCAPE,
            WXK_UP,
            WXK_F1,
            WXK_F10,
            WXK_SHIFT,
            WXK_CONTROL,
            WXK_ALT,
            WXK_NUMLOCK,
            WXK_VOLUME_UP,
        ] {
            assert!(check(code).is_err(), "{code}");
        }
    }

    #[test]
    fn bad_saved_keys_fall_back() {
        assert_eq!(from_saved(WXK_F8 as i64), WXK_F8);
        assert_eq!(from_saved(WXK_TAB as i64), DEFAULT);
        assert_eq!(from_saved(i64::MAX), DEFAULT);
    }
}
