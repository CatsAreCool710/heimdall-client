//! Which key is held to talk, and what it is called out loud.
//!
//! Backtick by default. Keys a screen reader user needs for other things
//! are refused: Insert and Caps Lock (the NVDA and JAWS keys), Tab, Enter,
//! Space, Escape, the arrows, Home, End, Page Up and Page Down (moving
//! around), letters and digits (jumping through the list by typing), F1
//! (the keys help) and F10 (the menu bar), lock keys, and modifier keys
//! alone.

use std::time::{Duration, Instant};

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
        WXK_HOME | WXK_END | WXK_PAGEUP | WXK_PAGEDOWN | WXK_NUMPAD_HOME | WXK_NUMPAD_END
        | WXK_NUMPAD_PAGEUP | WXK_NUMPAD_PAGEDOWN => {
            Some("That key moves around the list, so it cannot be the talk key.")
        }
        0x30..=0x39 | 0x41..=0x5A => Some(
            "Letters and digits jump through the list as you type them, so they cannot be the talk key.",
        ),
        WXK_F1 => Some("F1 is kept for the list of keys."),
        WXK_F10 => Some("F10 is kept for the menu bar."),
        c if is_modifier(c) => {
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

/// What pressing the talk key does.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Mode {
    /// Talk while it is held; a double tap keeps the turn on until the
    /// next press.
    #[default]
    Hold,
    /// Press to start, press again to stop.
    Toggle,
}

impl Mode {
    pub fn from_saved(saved: &str) -> Mode {
        if saved == "toggle" {
            Mode::Toggle
        } else {
            Mode::Hold
        }
    }

    pub fn saved(self) -> &'static str {
        match self {
            Mode::Hold => "hold",
            Mode::Toggle => "toggle",
        }
    }
}

/// How quick a double tap is: the first press let go within this, and
/// the second pressed within this of letting go.
pub const DOUBLE_TAP: Duration = Duration::from_millis(200);

/// What the app does about a talk key press or release.
#[derive(Debug, PartialEq, Eq)]
pub enum Do {
    Start,
    Stop,
    /// A double tap: the turn stays on after the key is let go.
    Lock,
    /// A quick tap let go: keep talking for [`DOUBLE_TAP`], then call
    /// [`Latch::wait_over`], in case a second tap locks the turn.
    Wait,
    Nothing,
}

/// The talk key's presses and releases, turned into starting, stopping
/// and locking. Kept apart from the window so it can be tested.
#[derive(Debug, Default)]
pub struct Latch {
    down_at: Option<Instant>,
    waiting: bool,
    locked: bool,
}

impl Latch {
    /// Forgets any tap or lock: the turn ended some other way.
    pub fn reset(&mut self) {
        *self = Latch::default();
    }

    #[cfg(test)]
    pub fn locked(&self) -> bool {
        self.locked
    }

    pub fn down(&mut self, mode: Mode, talking: bool, now: Instant) -> Do {
        if mode == Mode::Toggle {
            self.reset();
            return if talking { Do::Stop } else { Do::Start };
        }
        if self.waiting && talking {
            self.waiting = false;
            self.locked = true;
            return Do::Lock;
        }
        self.reset();
        if talking {
            // Locked, or on from Ctrl+T: this press ends it.
            return Do::Stop;
        }
        self.down_at = Some(now);
        Do::Start
    }

    pub fn up(&mut self, mode: Mode, now: Instant) -> Do {
        if mode == Mode::Toggle || self.locked {
            return Do::Nothing;
        }
        match self.down_at.take() {
            Some(at) if now.saturating_duration_since(at) < DOUBLE_TAP => {
                self.waiting = true;
                Do::Wait
            }
            Some(_) => Do::Stop,
            None => Do::Nothing,
        }
    }

    /// The wait after a quick tap is over with no second tap.
    pub fn wait_over(&mut self) -> Do {
        if std::mem::take(&mut self.waiting) {
            Do::Stop
        } else {
            Do::Nothing
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    #[test]
    fn holding_talks_until_let_go() {
        let t = Instant::now();
        let mut l = Latch::default();
        assert_eq!(l.down(Mode::Hold, false, t), Do::Start);
        assert_eq!(l.up(Mode::Hold, t + ms(900)), Do::Stop);
    }

    #[test]
    fn a_double_tap_locks_and_the_next_press_stops() {
        let t = Instant::now();
        let mut l = Latch::default();
        assert_eq!(l.down(Mode::Hold, false, t), Do::Start);
        assert_eq!(l.up(Mode::Hold, t + ms(80)), Do::Wait);
        assert_eq!(l.down(Mode::Hold, true, t + ms(150)), Do::Lock);
        assert_eq!(l.up(Mode::Hold, t + ms(220)), Do::Nothing);
        assert_eq!(l.wait_over(), Do::Nothing);
        assert!(l.locked());
        assert_eq!(l.down(Mode::Hold, true, t + ms(5000)), Do::Stop);
        assert_eq!(l.up(Mode::Hold, t + ms(5100)), Do::Nothing);
        assert!(!l.locked());
    }

    #[test]
    fn a_single_quick_tap_stops_after_the_wait() {
        let t = Instant::now();
        let mut l = Latch::default();
        l.down(Mode::Hold, false, t);
        assert_eq!(l.up(Mode::Hold, t + ms(80)), Do::Wait);
        assert_eq!(l.wait_over(), Do::Stop);
        assert_eq!(l.down(Mode::Hold, false, t + ms(600)), Do::Start);
    }

    #[test]
    fn a_lock_whose_turn_ended_elsewhere_starts_again_on_one_press() {
        let t = Instant::now();
        let mut l = Latch::default();
        l.down(Mode::Hold, false, t);
        l.up(Mode::Hold, t + ms(50));
        l.down(Mode::Hold, true, t + ms(100));
        assert_eq!(l.down(Mode::Hold, false, t + ms(9000)), Do::Start);
    }

    #[test]
    fn toggle_starts_and_stops_on_presses_alone() {
        let t = Instant::now();
        let mut l = Latch::default();
        assert_eq!(l.down(Mode::Toggle, false, t), Do::Start);
        assert_eq!(l.up(Mode::Toggle, t + ms(50)), Do::Nothing);
        assert_eq!(l.down(Mode::Toggle, true, t + ms(3000)), Do::Stop);
        assert_eq!(l.up(Mode::Toggle, t + ms(3050)), Do::Nothing);
        assert_eq!(Mode::from_saved(Mode::Toggle.saved()), Mode::Toggle);
        assert_eq!(Mode::from_saved("anything else"), Mode::Hold);
    }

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
