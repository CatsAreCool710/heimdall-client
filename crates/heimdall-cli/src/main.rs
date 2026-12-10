//! Heimdall in a terminal, in the spirit of barnard: one line in, lines
//! out, so a console screen reader (Speakup, Fenrir) or a terminal one
//! (Orca) reads everything as it comes. F1 or Enter on an empty line
//! starts and stops talking; F10 quits. Linux only.

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod commands;

#[cfg(target_os = "linux")]
mod app;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    app::main()
}

#[cfg(not(target_os = "linux"))]
fn main() -> std::process::ExitCode {
    eprintln!("heimdall-cli runs on Linux. Use the Heimdall desktop app here.");
    std::process::ExitCode::FAILURE
}
