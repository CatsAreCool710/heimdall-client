//! What every Heimdall client shares, whatever it looks like: the engine
//! (connections, encryption, talk turns, moderation), audio, the app's data
//! folder and saved logins, and the diagnostic log. The desktop app and the
//! terminal client are front ends on top of it: they send it commands and
//! show or speak its events.

pub mod audio;
pub mod commands;
pub mod control;
pub mod crash;
pub mod engine;
pub mod history;
pub mod links;
pub mod logs;
pub mod oauth;
pub mod report;
pub mod secret;
pub mod settings;
pub mod sounds;
pub mod terminal;
pub mod transport;

/// The rules a new password must meet, checked in the app: the server
/// never sees the password to check it (logins use OPAQUE).
pub use heimdall_opaque::{MAX_PASSWORD_CHARS, MIN_PASSWORD_CHARS, check_new_password};
