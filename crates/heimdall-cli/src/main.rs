//! Heimdall in a terminal, in the spirit of barnard: one line in, lines
//! out, so a console screen reader (Speakup, Fenrir) or a terminal one
//! (Orca) reads everything as it comes. F1 or Enter on an empty line
//! starts and stops talking; F10 quits. Linux only.

/// Prints a line, as `println!` does, but never panics when the output is
/// gone (a closed pipe, a terminal hung up, a stopped journal): there is
/// nobody left to tell.
#[cfg(target_os = "linux")]
macro_rules! out {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($arg)*);
    }};
}

/// As [`out!`], to the error output.
#[cfg(target_os = "linux")]
macro_rules! err {
    ($($arg:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($arg)*);
    }};
}

#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod background;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    app::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("heimdall-cli runs on Linux. Use the Heimdall desktop app here.");
    std::process::ExitCode::FAILURE
}
