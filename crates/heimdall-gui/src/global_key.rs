//! The global talk key: held to talk from any app, with Heimdall in the
//! background or in the notification area. Unset until chosen.
//!
//! It is registered with the system, which keeps it from every other app,
//! so a key that typing or the screen reader needs is refused: Insert and
//! Caps Lock always, and without Control, Alt or Windows anything but F13
//! to F24, Pause and Scroll Lock. Shift alone is no help, as Shift with a
//! letter is just a capital.

use wxdragon::keycode::*;

/// Said when there are no global keys here.
pub const UNAVAILABLE: &str = "Global keys are not available here.";

/// Modifier keys held with the key.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub win: bool,
}

/// A chosen global talk key: what is registered, and what it is called
/// out loud.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chosen {
    /// For `global_hotkey`'s parser, as in `control+alt+KeyT`.
    pub hotkey: String,
    /// As in `Ctrl+Alt+T`.
    pub name: String,
}

/// The key's name in `global_hotkey`'s terms and out loud, if it can be a
/// global key at all.
fn key(code: i32) -> Option<(String, String)> {
    let named = |id: &str, name: &str| Some((id.to_string(), name.to_string()));
    match code {
        0x41..=0x5A => {
            let c = char::from(code as u8);
            Some((format!("Key{c}"), c.to_string()))
        }
        0x30..=0x39 => {
            let c = char::from(code as u8);
            Some((format!("Digit{c}"), c.to_string()))
        }
        c if (WXK_F1..=WXK_F24).contains(&c) => {
            let n = c - WXK_F1 + 1;
            Some((format!("F{n}"), format!("F{n}")))
        }
        c if (WXK_NUMPAD0..=WXK_NUMPAD9).contains(&c) => {
            let n = c - WXK_NUMPAD0;
            Some((format!("Numpad{n}"), format!("Numpad {n}")))
        }
        WXK_NUMPAD_ADD => named("NumpadAdd", "Numpad plus"),
        WXK_NUMPAD_SUBTRACT => named("NumpadSubtract", "Numpad minus"),
        WXK_NUMPAD_MULTIPLY => named("NumpadMultiply", "Numpad star"),
        WXK_NUMPAD_DIVIDE => named("NumpadDivide", "Numpad slash"),
        WXK_NUMPAD_DECIMAL => named("NumpadDecimal", "Numpad dot"),
        WXK_PAUSE => named("Pause", "Pause"),
        WXK_SCROLL => named("ScrollLock", "Scroll Lock"),
        WXK_DELETE => named("Delete", "Delete"),
        WXK_HOME => named("Home", "Home"),
        WXK_END => named("End", "End"),
        WXK_PAGEUP => named("PageUp", "Page Up"),
        WXK_PAGEDOWN => named("PageDown", "Page Down"),
        WXK_UP => named("ArrowUp", "Up Arrow"),
        WXK_DOWN => named("ArrowDown", "Down Arrow"),
        WXK_LEFT => named("ArrowLeft", "Left Arrow"),
        WXK_RIGHT => named("ArrowRight", "Right Arrow"),
        WXK_SPACE => named("Space", "Space"),
        WXK_RETURN => named("Enter", "Enter"),
        WXK_BACK => named("Backspace", "Backspace"),
        c if c == '`' as i32 => named("Backquote", "Backtick"),
        c if c == '-' as i32 => named("Minus", "Minus"),
        c if c == '=' as i32 => named("Equal", "Equals"),
        c if c == '[' as i32 => named("BracketLeft", "Left Bracket"),
        c if c == ']' as i32 => named("BracketRight", "Right Bracket"),
        c if c == '\\' as i32 => named("Backslash", "Backslash"),
        c if c == ';' as i32 => named("Semicolon", "Semicolon"),
        c if c == '\'' as i32 => named("Quote", "Apostrophe"),
        c if c == ',' as i32 => named("Comma", "Comma"),
        c if c == '.' as i32 => named("Period", "Period"),
        c if c == '/' as i32 => named("Slash", "Slash"),
        _ => None,
    }
}

/// The global key for `code` pressed with `mods`, or why it cannot be.
pub fn choose(code: i32, mods: Mods) -> Result<Chosen, &'static str> {
    if matches!(code, WXK_INSERT | WXK_NUMPAD_INSERT | WXK_CAPITAL) {
        return Err("Insert and Caps Lock are reserved for the screen reader.");
    }
    if crate::talk_key::is_modifier(code) {
        return Err("Press a key with them, as in Control+Alt+T.");
    }
    let Some((id, name)) = key(code) else {
        return Err("That key cannot be a global key. Try another, with Control or Alt.");
    };
    let plain_ok = (WXK_F13..=WXK_F24).contains(&code) || matches!(code, WXK_PAUSE | WXK_SCROLL);
    if !(mods.ctrl || mods.alt || mods.win || plain_ok) {
        return Err(
            "On its own that key would stop working in every other app. Hold Control, Alt or Windows with it, or use F13 to F24, Pause or Scroll Lock.",
        );
    }
    let mut hotkey = String::new();
    let mut spoken = String::new();
    for (on, id, name) in [
        (mods.ctrl, "control+", "Ctrl+"),
        (mods.alt, "alt+", "Alt+"),
        (mods.shift, "shift+", "Shift+"),
        (mods.win, "super+", "Windows+"),
    ] {
        if on {
            hotkey.push_str(id);
            spoken.push_str(name);
        }
    }
    hotkey.push_str(&id);
    spoken.push_str(&name);
    Ok(Chosen {
        hotkey,
        name: spoken,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use global_hotkey::hotkey::HotKey;

    fn ctrl_alt() -> Mods {
        Mods {
            ctrl: true,
            alt: true,
            ..Mods::default()
        }
    }

    #[test]
    fn combinations_are_named_and_parse() {
        let chosen = choose('T' as i32, ctrl_alt()).unwrap();
        assert_eq!(chosen.name, "Ctrl+Alt+T");
        assert_eq!(chosen.hotkey, "control+alt+KeyT");
        chosen.hotkey.parse::<HotKey>().unwrap();
        for code in [
            WXK_F13,
            WXK_PAUSE,
            WXK_SCROLL,
            WXK_NUMPAD5,
            WXK_SPACE,
            '`' as i32,
            '/' as i32,
            WXK_F5,
            '7' as i32,
        ] {
            let mods = if matches!(code, WXK_F13 | WXK_PAUSE | WXK_SCROLL) {
                Mods::default()
            } else {
                ctrl_alt()
            };
            let chosen = choose(code, mods).unwrap();
            chosen
                .hotkey
                .parse::<HotKey>()
                .unwrap_or_else(|e| panic!("{}: {e}", chosen.hotkey));
        }
    }

    #[test]
    fn keys_others_need_are_refused() {
        assert!(choose(WXK_INSERT, ctrl_alt()).is_err());
        assert!(choose(WXK_CAPITAL, ctrl_alt()).is_err());
        assert!(choose('T' as i32, Mods::default()).is_err());
        let shift = Mods {
            shift: true,
            ..Mods::default()
        };
        assert!(choose('T' as i32, shift).is_err());
        assert!(choose(WXK_F5, Mods::default()).is_err());
        assert!(choose(WXK_NUMPAD5, Mods::default()).is_err());
        assert!(choose(WXK_CONTROL, ctrl_alt()).is_err());
        assert_eq!(choose(WXK_F13, Mods::default()).unwrap().name, "F13");
    }
}
