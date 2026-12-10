//! The app's side of the control socket, the part that needs no window:
//! when to serve it, what to say when it cannot be served, and which talk
//! turns this app started and which another program did.

use std::io;

/// What to do with the control socket now.
#[derive(Debug, PartialEq, Eq)]
pub enum ControlChange {
    Serve,
    Stop,
}

/// The socket is served while logged in (an engine runs) and the option
/// is on; otherwise it is not.
pub fn control_change(
    option_on: bool,
    engine_running: bool,
    serving: bool,
) -> Option<ControlChange> {
    match (option_on && engine_running, serving) {
        (true, false) => Some(ControlChange::Serve),
        (false, true) => Some(ControlChange::Stop),
        _ => None,
    }
}

/// What to tell the user when the socket could not be served.
pub fn control_problem(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::AddrInUse {
        "Another Heimdall already serves the control socket, so scripts reach that one, not this app."
            .into()
    } else {
        format!("Scripts and other programs cannot control Heimdall: {e}.")
    }
}

/// A change in talking, from the engine's `Talking` events.
#[derive(Debug, PartialEq, Eq)]
pub enum TurnChange {
    /// A turn began; `here` if this app asked for it, otherwise a script
    /// or another program did, through the control socket.
    Started { here: bool },
    /// The turn ended.
    Ended { here: bool },
    /// Nothing changed, such as a turn refused before it began.
    Same,
}

/// Tells the turns this app asked for from those another program asked
/// for. Every start this app sends is counted; the engine answers each
/// with talking on, or with talking off when it refuses.
#[derive(Debug, Default)]
pub struct Turns {
    /// Starts sent and not yet answered.
    asked: u32,
    /// In a turn, as the engine says.
    on: bool,
    /// This app started the turn.
    here: bool,
}

impl Turns {
    /// This app asked the engine to start talking.
    pub fn asked(&mut self) {
        self.asked += 1;
    }

    /// The engine says talking is now `on`.
    pub fn talking(&mut self, on: bool) -> TurnChange {
        match (on, self.on) {
            (true, false) => {
                self.here = self.asked > 0;
                self.asked = self.asked.saturating_sub(1);
                self.on = true;
                TurnChange::Started { here: self.here }
            }
            (false, true) => {
                self.on = false;
                TurnChange::Ended { here: self.here }
            }
            (false, false) => {
                // A start refused: it was answered.
                self.asked = self.asked.saturating_sub(1);
                TurnChange::Same
            }
            (true, true) => TurnChange::Same,
        }
    }

    /// In a turn another program started. This app's own safety stops
    /// (focus lost, a menu opened) leave such a turn to that program.
    pub fn foreign(&self) -> bool {
        self.on && !self.here
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn served_while_logged_in_with_the_option_on() {
        use ControlChange::*;
        assert_eq!(control_change(true, true, false), Some(Serve));
        assert_eq!(control_change(true, true, true), None);
        // Logged out, or the option turned off: stop.
        assert_eq!(control_change(true, false, true), Some(Stop));
        assert_eq!(control_change(false, true, true), Some(Stop));
        assert_eq!(control_change(false, true, false), None);
        assert_eq!(control_change(false, false, false), None);
        assert_eq!(control_change(true, false, false), None);
    }

    #[test]
    fn another_heimdall_serving_is_explained() {
        let busy = io::Error::new(io::ErrorKind::AddrInUse, "in use");
        assert!(control_problem(&busy).starts_with("Another Heimdall already serves"));
        let other = io::Error::other("no pipes left");
        assert_eq!(
            control_problem(&other),
            "Scripts and other programs cannot control Heimdall: no pipes left."
        );
    }

    #[test]
    fn own_turns_and_others_are_told_apart() {
        let mut turns = Turns::default();
        // A turn this app asked for.
        turns.asked();
        assert_eq!(turns.talking(true), TurnChange::Started { here: true });
        assert!(!turns.foreign());
        assert_eq!(turns.talking(false), TurnChange::Ended { here: true });

        // A turn a script asked for.
        assert_eq!(turns.talking(true), TurnChange::Started { here: false });
        assert!(turns.foreign());
        assert_eq!(turns.talking(false), TurnChange::Ended { here: false });
        assert!(!turns.foreign());

        // A start refused does not make the next script turn look like ours.
        turns.asked();
        assert_eq!(turns.talking(false), TurnChange::Same);
        assert_eq!(turns.talking(true), TurnChange::Started { here: false });
        assert_eq!(turns.talking(false), TurnChange::Ended { here: false });

        // A quick tap: started and stopped before the engine answered.
        turns.asked();
        assert_eq!(turns.talking(true), TurnChange::Started { here: true });
        assert_eq!(turns.talking(false), TurnChange::Ended { here: true });
    }
}
