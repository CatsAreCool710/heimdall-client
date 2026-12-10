//! What every Heimdall client shares, whatever it looks like: the engine
//! (connections, encryption, talk turns, moderation), audio, the app's data
//! folder and saved logins, and the diagnostic log. The desktop app and the
//! terminal client are front ends on top of it: they send it commands and
//! show or speak its events.

pub mod audio;
pub mod commands;
pub mod control;
pub mod engine;
pub mod history;
pub mod links;
pub mod logs;
pub mod oauth;
pub mod sounds;
pub mod terminal;
pub mod transport;
