//! What every Heimdall client shares, whatever it looks like: the engine
//! (connections, encryption, talk turns, moderation), audio, the app's data
//! folder and saved logins, and the diagnostic log. The desktop app and the
//! terminal client are front ends on top of it: they send it commands and
//! show or speak its events.

pub mod audio;
pub mod audio_settings;
pub mod commands;
pub mod control;
pub mod crash;
pub mod emoji;
pub mod engine;
pub mod history;
pub mod links;
pub mod logs;
pub mod oauth;
pub mod report;
pub mod secret;
pub mod settings;
pub mod sound_styles;
pub mod sounds;
pub mod talk_latch;
pub mod terminal;
pub mod transport;

/// This build's version, such as `0.1.1-dev.57` for a dev build or `0.1.0`
/// for a release (see heimdall-build).
pub const VERSION: &str = env!("HEIMDALL_VERSION");

/// This build in full, for bug reports: the version, the commit and its
/// date, and the protocol commit, such as
/// `0.1.1-dev.57, commit b3861fa1c2d3 (2026-12-10), protocol 3793542abcde`.
pub const BUILD_INFO: &str = env!("HEIMDALL_BUILD_INFO");

/// The rules a new password must meet, checked in the app: the server
/// never sees the password to check it (logins use OPAQUE).
pub use heimdall_opaque::{MAX_PASSWORD_CHARS, MIN_PASSWORD_CHARS, check_new_password};

/// For serde: a setting that is on unless it says otherwise.
pub(crate) fn yes() -> bool {
    true
}
