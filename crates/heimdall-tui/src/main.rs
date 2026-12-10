//! Heimdall as a full-screen terminal app: the conversation list, the
//! chosen conversation's history, an activity log and a command line, for
//! a Linux console or terminal with a screen reader (Speakup, Fenrir,
//! Orca). It needs no desktop: a server, a Raspberry Pi or SSH will do.
//! If another Heimdall program already runs on this computer, it works
//! that one through its control socket instead of logging in again.
//! Linux only.

// What is shown and how keys change it: built everywhere, so its tests
// run everywhere.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod model;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod view;

#[cfg(target_os = "linux")]
mod app;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    app::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("heimdall-tui runs on Linux. Use the Heimdall desktop app here.");
    std::process::ExitCode::FAILURE
}
