//! The app's side of the control socket, the part that needs no window:
//! when to serve it, what to say when it cannot be served, and what to
//! say when a script starts or stops talking.

use std::io;

use heimdall_core::engine::target_name;
use heimdall_proto::Target;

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

/// What to say when the engine says talking is `on`, after it was
/// `was_on`. A turn a script starts or ends through the control socket is
/// announced; this app's own turns are not, as the user pressed talk.
pub fn talking_news(was_on: bool, on: bool, to: Option<&Target>, scripted: bool) -> Option<String> {
    if !scripted || was_on == on {
        return None;
    }
    Some(match (on, to) {
        (true, Some(to)) => format!("A script started talking to {}.", target_name(to)),
        (true, None) => "A script started talking.".into(),
        (false, _) => "Stopped talking.".into(),
    })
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
    fn script_turns_are_announced_with_where() {
        let lobby = Target::Channel("Lobby".into());
        assert_eq!(
            talking_news(false, true, Some(&lobby), true).as_deref(),
            Some("A script started talking to Lobby.")
        );
        assert_eq!(
            talking_news(true, false, Some(&lobby), true).as_deref(),
            Some("Stopped talking.")
        );
        // Already said; and this app's own turns are not announced.
        assert_eq!(talking_news(true, true, Some(&lobby), true), None);
        assert_eq!(talking_news(false, true, Some(&lobby), false), None);
        assert_eq!(talking_news(true, false, Some(&lobby), false), None);
    }
}
