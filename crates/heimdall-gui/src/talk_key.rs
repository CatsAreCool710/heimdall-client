//! Which key is held to talk, and what it is called out loud.
//!
//! Backtick by default. Keys a screen reader user needs for other things
//! are refused: Insert and Caps Lock (the NVDA and JAWS keys), Tab, Enter,
//! Space, Escape, the arrows, Home, End, Page Up and Page Down (moving
//! around), letters and digits (jumping through the list by typing), F1
//! (the keys help) and F10 (the menu bar), lock keys, and modifier keys
//! alone.

use wxdragon::keycode::*;

/// The default talk key: backtick, left of 1 on US keyboards.
pub const DEFAULT: i32 = '`' as i32;

/// The key's name, or why it cannot be the talk key.
pub fn check(code: i32) -> Result<String, &'static str> {
    let refuse = match code {
        WXK_INSERT | WXK_NUMPAD_INSERT | WXK_CAPITAL => {
            Some("Insert and Caps Lock are reserved for the screen reader.")
        }
        WXK_TAB | WXK_RETURN | WXK_NUMPAD_ENTER | WXK_SPACE | WXK_ESCAPE | WXK_LEFT | WXK_RIGHT
        | WXK_UP | WXK_DOWN | WXK_NUMPAD_LEFT | WXK_NUMPAD_RIGHT | WXK_NUMPAD_UP
        | WXK_NUMPAD_DOWN | WXK_NUMPAD_TAB | WXK_NUMPAD_SPACE => {
            Some("That key moves around the app, so it cannot be the push-to-talk key.")
        }
        WXK_HOME | WXK_END | WXK_PAGEUP | WXK_PAGEDOWN | WXK_NUMPAD_HOME | WXK_NUMPAD_END
        | WXK_NUMPAD_PAGEUP | WXK_NUMPAD_PAGEDOWN => {
            Some("That key moves around the list, so it cannot be the push-to-talk key.")
        }
        0x30..=0x39 | 0x41..=0x5A => Some(
            "Letters and digits jump through the list as you type them, so they cannot be the push-to-talk key.",
        ),
        WXK_F1 => Some("F1 is reserved for the list of keys."),
        WXK_F10 => Some("F10 is reserved for the menu bar."),
        c if is_modifier(c) => {
            Some("Shift, Control, Alt and Windows cannot be the push-to-talk key on their own.")
        }
        WXK_NUMLOCK | WXK_SCROLL => Some("Lock keys cannot be the push-to-talk key."),
        _ => None,
    };
    if let Some(reason) = refuse {
        return Err(reason);
    }
    name(code)
        .ok_or("That key cannot be the push-to-talk key. Try another, such as a function key.")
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
        WXK_F2..=WXK_F24 => Some(format!("F{}", code - WXK_F1 + 1)),
        WXK_NUMPAD0..=WXK_NUMPAD9 => Some(format!("numpad {}", code - WXK_NUMPAD0)),
        _ => None,
    }
}

/// Shift, Control, Alt or Windows on its own.
pub fn is_modifier(code: i32) -> bool {
    // Raw Control is Control itself outside macOS.
    code == WXK_RAW_CONTROL
        || matches!(
            code,
            WXK_SHIFT | WXK_CONTROL | WXK_ALT | WXK_MENU | WXK_WINDOWS_LEFT | WXK_WINDOWS_RIGHT
        )
}

/// The saved talk key, or the default if it is not one that may be used.
pub fn from_saved(code: i64) -> i32 {
    i32::try_from(code)
        .ok()
        .filter(|c| check(*c).is_ok())
        .unwrap_or(DEFAULT)
}

pub use heimdall_core::talk_latch::{DOUBLE_TAP, Do, Latch, Mode};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modifiers() {
        for code in [WXK_SHIFT, WXK_CONTROL, WXK_ALT, WXK_WINDOWS_LEFT] {
            assert!(is_modifier(code), "{code}");
        }
        assert!(!is_modifier(DEFAULT));
        assert!(!is_modifier(WXK_F4));
    }

    #[test]
    fn names() {
        assert_eq!(check(DEFAULT).unwrap(), "backtick (`)");
        assert_eq!(check(WXK_DELETE).unwrap(), "Delete");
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
            WXK_HOME,
            WXK_END,
            WXK_PAGEUP,
            WXK_NUMPAD_PAGEDOWN,
            'A' as i32,
            'Z' as i32,
            '0' as i32,
            '7' as i32,
        ] {
            assert!(check(code).is_err(), "{code}");
        }
    }

    #[test]
    fn bad_saved_keys_fall_back() {
        assert_eq!(from_saved(WXK_F8 as i64), WXK_F8);
        assert_eq!(from_saved(WXK_TAB as i64), DEFAULT);
        assert_eq!(from_saved('A' as i64), DEFAULT);
        assert_eq!(from_saved(i64::MAX), DEFAULT);
    }
}
