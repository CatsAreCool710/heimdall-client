//! The talk key's presses and releases, turned into starting, stopping
//! and locking a turn: holding it talks, a double tap keeps talking after
//! it is let go, or each press starts or stops. Shared by the desktop app
//! and the terminal UI, and kept apart from them so it can be tested.

use std::time::{Duration, Instant};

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

    /// A double tap keeps the turn on.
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
}
