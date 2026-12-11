//! The Heimdall engine for phone apps: heimdall-core behind UniFFI, which
//! writes the Kotlin side.
//!
//! Commands and events cross as JSON, one [`Command`] or [`Event`] each,
//! exactly as on the control socket (see `heimdall_core::control`), so
//! scripts, terminals and phones share one documented format. Only a few
//! calls are typed: [`setup`], [`start_session`], [`Session`]'s methods,
//! and the callbacks.
//!
//! Audio crosses as Opus frames, through the engine's [`Mic`] and
//! [`Speaker`] traits, which the app implements ([`MicControl`],
//! [`VoiceOut`]): it records and plays with the system's own audio, and so
//! sets audio usage, focus, routing and Bluetooth itself. The Opus coding
//! stays the engine's own ([`VoiceEncoder`], [`VoiceDecoder`]).
//!
//! What Rust cannot reach on a phone comes from the app: a credential
//! store ([`KeySafe`]) and the app's data folder, given to [`setup`]; and on
//! Android, the system's certificate checks (`android::init`).

use std::sync::Arc;

use heimdall_core::audio::{MicEncoder, StreamDecoder, Tone};
use heimdall_core::engine::{self, Command, Event, Hidden, Mic, Speaker};
use heimdall_core::links;
use parking_lot::Mutex;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

#[cfg(target_os = "android")]
mod android;
mod checks;

pub use checks::{check_storage, check_tls};

uniffi::setup_scaffolding!();

/// Samples in one Opus frame (20 ms at 48 kHz).
pub const FRAME_SAMPLES: u32 = heimdall_proto::FRAME_SAMPLES as u32;

/// The rate voice is coded at, in Hz.
pub const SAMPLE_RATE: u32 = heimdall_proto::SAMPLE_RATE;

#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum MobileError {
    /// A command that is not one, as JSON.
    #[error("not a command: {0}")]
    NotACommand(String),
    /// The app's credential store failed.
    #[error("{0}")]
    KeySafe(String),
    /// A self-check found a problem (see `checks`).
    #[error("{0}")]
    Check(String),
}

impl From<uniffi::UnexpectedUniFFICallbackError> for MobileError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        MobileError::KeySafe(e.reason)
    }
}

/// This build's version, and the build in full for bug reports.
#[uniffi::export]
pub fn version() -> String {
    heimdall_core::VERSION.to_string()
}

#[uniffi::export]
pub fn build_info() -> String {
    heimdall_core::BUILD_INFO.to_string()
}

// ---------------------------------------------------------------------------
// Setup
// ---------------------------------------------------------------------------

/// A credential store the app keeps: on Android, values sealed with Tink
/// under a key in the Android Keystore, kept in DataStore. Holds the
/// device token and the key store's key, by name.
#[uniffi::export(with_foreign)]
pub trait KeySafe: Send + Sync {
    /// The value, or null if there is none.
    fn get(&self, name: String) -> Result<Option<String>, MobileError>;
    fn set(&self, name: String, value: String) -> Result<(), MobileError>;
    /// Deleting what is not there is not an error.
    fn delete(&self, name: String) -> Result<(), MobileError>;
}

struct SafeBridge(Arc<dyn KeySafe>);

impl links::KeySafe for SafeBridge {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        self.0.get(name.to_string()).map_err(|e| e.to_string())
    }
    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        self.0
            .set(name.to_string(), value.to_string())
            .map_err(|e| e.to_string())
    }
    fn delete(&self, name: &str) -> Result<(), String> {
        self.0.delete(name.to_string()).map_err(|e| e.to_string())
    }
}

/// Call once when the app starts, before anything else: `data_dir` is the
/// app's own private folder (Android's `filesDir`), where keys, history,
/// logs and crash reports go; `safe` keeps the secrets.
#[uniffi::export]
pub fn setup(data_dir: String, safe: Arc<dyn KeySafe>) {
    links::use_data_dir(data_dir.into());
    links::use_key_safe(Arc::new(SafeBridge(safe)));
    heimdall_core::logs::init(heimdall_core::logs::Level::Normal);
    heimdall_core::crash::install("Heimdall for Android");
}

/// Where an account's encryption keys are kept on this device, in the data
/// folder given to [`setup`]; null if there is none.
#[uniffi::export]
pub fn key_store_path(address: String) -> Option<String> {
    links::key_store(&address).map(|p| p.to_string_lossy().into_owned())
}

/// A saved device token for an address, as [`start_session`] takes it.
#[uniffi::export]
pub fn saved_token(address: String) -> Option<String> {
    links::saved_token(&address).map(|t| t.expose().to_string())
}

// ---------------------------------------------------------------------------
// Logging in
// ---------------------------------------------------------------------------

/// How to log in; see `heimdall_core::engine::Login`.
#[derive(uniffi::Record)]
pub struct LoginInfo {
    /// A host, host:port, or a ws:// or wss:// URL; empty to find the
    /// server from the address.
    pub server: String,
    pub username: String,
    pub secret: LoginSecret,
    /// A name for this device, to stay logged in on it.
    pub remember_as: Option<String>,
    /// Where the account's keys are kept ([`key_store_path`]); null keeps
    /// them in memory for this session only.
    pub key_store: Option<String>,
    /// Keep trying even if the first connection fails, as in the
    /// background after a restart.
    pub keep_trying: bool,
}

#[derive(uniffi::Enum)]
pub enum LoginSecret {
    Password {
        password: String,
    },
    /// A saved device token, or a login link's one-time token.
    Token {
        token: String,
    },
    /// Make the account first, then log in.
    Signup {
        password: String,
        invite: Option<String>,
        note: String,
    },
}

impl From<LoginInfo> for engine::Login {
    fn from(l: LoginInfo) -> Self {
        engine::Login {
            server: l.server,
            username: l.username,
            secret: match l.secret {
                LoginSecret::Password { password } => {
                    engine::Secret::Password(Hidden::new(password))
                }
                LoginSecret::Token { token } => engine::Secret::Token(Hidden::new(token)),
                LoginSecret::Signup {
                    password,
                    invite,
                    note,
                } => engine::Secret::Signup {
                    password: Hidden::new(password),
                    invite,
                    note,
                },
            },
            remember_as: l.remember_as,
            key_store: l.key_store.map(Into::into),
            keep_trying: l.keep_trying,
        }
    }
}

/// What a `heimdall://login?...` link holds.
#[derive(uniffi::Record)]
pub struct LoginLinkInfo {
    pub address: String,
    pub server: String,
    pub token: String,
}

/// Reads a login link; null if it is not one.
#[uniffi::export]
pub fn parse_login_link(link: String) -> Option<LoginLinkInfo> {
    engine::parse_login_link(&link).map(|l| LoginLinkInfo {
        address: l.address,
        server: l.server,
        token: l.token.expose().to_string(),
    })
}

// ---------------------------------------------------------------------------
// Callbacks
// ---------------------------------------------------------------------------

/// Gets every [`Event`], as one line of JSON, on the engine's thread.
#[uniffi::export(with_foreign)]
pub trait EventSink: Send + Sync {
    fn event(&self, json: String);
}

/// The microphone, as the app runs it. Between `begin_turn` and
/// `end_turn` it sends encoded frames with [`Session::mic_frame`]; after
/// `end_turn` it sends what is left and then [`Session::mic_turn_ended`].
#[uniffi::export(with_foreign)]
pub trait MicControl: Send + Sync {
    fn begin_turn(&self);
    fn end_turn(&self);
}

/// Where incoming voice and the engine's sounds go. Frames are Opus, to be
/// decoded with a [`VoiceDecoder`] per stream.
#[uniffi::export(with_foreign)]
pub trait VoiceOut: Send + Sync {
    fn voice_started(&self, stream: u32);
    fn voice_frame(&self, stream: u32, seq: u32, payload: Vec<u8>);
    fn voice_ended(&self, stream: u32);
    /// How loud to play a stream from its start, 1.0 as it comes: the
    /// volume set for that person or channel. Scale the decoded samples.
    fn voice_gain(&self, stream: u32, gain: f32);
    /// A sound for something that happened, by its sound pack name, such
    /// as `incoming_start` or `connection_lost`.
    fn tone(&self, name: String);
}

struct MicBridge(Arc<dyn MicControl>);

impl Mic for MicBridge {
    fn begin_turn(&self) {
        self.0.begin_turn();
    }
    fn end_turn(&self) {
        self.0.end_turn();
    }
}

struct VoiceBridge(Arc<dyn VoiceOut>);

impl Speaker for VoiceBridge {
    fn voice_started(&mut self, stream: u32) {
        self.0.voice_started(stream);
    }
    fn voice_frame(&mut self, stream: u32, seq: u32, payload: &[u8]) {
        self.0.voice_frame(stream, seq, payload.to_vec());
    }
    fn voice_ended(&mut self, stream: u32) {
        self.0.voice_ended(stream);
    }
    fn tone(&mut self, tone: Tone) {
        self.0.tone(tone.name().to_string());
    }
    fn voice_gain(&mut self, stream: u32, gain: f32) {
        self.0.voice_gain(stream, gain);
    }
}

// ---------------------------------------------------------------------------
// A session
// ---------------------------------------------------------------------------

/// A running engine, logged in or trying to. Dropping it logs out of this
/// session (as [`Session::stop`]).
#[derive(uniffi::Object)]
pub struct Session {
    commands: UnboundedSender<Command>,
    packets: UnboundedSender<Vec<u8>>,
}

/// Starts the engine on a thread of its own. Events, including the end of
/// the session (`Closed`), arrive through `events`.
#[uniffi::export]
pub fn start_session(
    login: LoginInfo,
    mic: Arc<dyn MicControl>,
    voice: Arc<dyn VoiceOut>,
    events: Arc<dyn EventSink>,
) -> Arc<Session> {
    let (commands_tx, commands_rx) = unbounded_channel();
    let (packets_tx, packets_rx) = unbounded_channel();
    let login: engine::Login = login.into();
    let spawned = std::thread::Builder::new()
        .name("heimdall-engine".into())
        .spawn(move || {
            let mut notify = move |event: Event| send_event(&*events, &event);
            // Multi-threaded: the key store blocks in place for its database.
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => return notify(Event::Closed(format!("Could not start: {e}"))),
            };
            let mic = MicBridge(mic);
            let mut speaker = VoiceBridge(voice);
            runtime.block_on(engine::run(
                login,
                &mic,
                packets_rx,
                &mut speaker,
                commands_rx,
                &mut notify,
            ));
        });
    if let Err(e) = spawned {
        tracing::error!("could not start the engine's thread: {e}");
    }
    Arc::new(Session {
        commands: commands_tx,
        packets: packets_tx,
    })
}

fn send_event(sink: &dyn EventSink, event: &Event) {
    match serde_json::to_string(event) {
        Ok(json) => sink.event(json),
        Err(e) => tracing::warn!("an event that is not JSON: {e}"),
    }
}

#[uniffi::export]
impl Session {
    /// Sends a [`Command`], as the control socket's JSON, such as
    /// `"TalkStop"` or `{"TalkStart":{"kind":"channel","name":"Lobby"}}`.
    pub fn send(&self, command: String) -> Result<(), MobileError> {
        let command: Command =
            serde_json::from_str(&command).map_err(|e| MobileError::NotACommand(e.to_string()))?;
        let _ = self.commands.send(command);
        Ok(())
    }

    /// One encoded frame of the turn being talked.
    pub fn mic_frame(&self, frame: Vec<u8>) {
        if !frame.is_empty() {
            let _ = self.packets.send(frame);
        }
    }

    /// The turn's last frame is sent.
    pub fn mic_turn_ended(&self) {
        let _ = self.packets.send(Vec::new());
    }

    /// Logs out of this session; `Closed` follows.
    pub fn stop(&self) {
        let _ = self.commands.send(Command::Quit);
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
    }
}

// ---------------------------------------------------------------------------
// Opus, as the engine codes it
// ---------------------------------------------------------------------------

/// Codes microphone samples into the frames a turn sends.
#[derive(uniffi::Object)]
pub struct VoiceEncoder(Mutex<MicEncoder>);

#[uniffi::export]
impl VoiceEncoder {
    /// For mono samples at `input_rate` Hz.
    #[uniffi::constructor]
    pub fn new(input_rate: u32) -> Arc<Self> {
        Arc::new(VoiceEncoder(Mutex::new(MicEncoder::new(input_rate))))
    }

    /// Takes samples; returns the frames now complete.
    pub fn push(&self, samples: Vec<f32>) -> Vec<Vec<u8>> {
        self.0.lock().push(&samples)
    }

    /// Ends the turn: the last frame, padded with silence, if any.
    pub fn flush(&self) -> Option<Vec<u8>> {
        self.0.lock().flush()
    }

    /// Starts afresh for the next turn.
    pub fn reset(&self) {
        self.0.lock().reset();
    }
}

/// Decodes one incoming stream, concealing lost frames, at the rate the
/// app plays at.
#[derive(uniffi::Object)]
pub struct VoiceDecoder(Mutex<StreamDecoder>);

#[uniffi::export]
impl VoiceDecoder {
    #[uniffi::constructor]
    pub fn new(output_rate: u32) -> Arc<Self> {
        Arc::new(VoiceDecoder(Mutex::new(StreamDecoder::new(output_rate))))
    }

    /// Mono samples for frame `seq` of the stream.
    pub fn decode(&self, seq: u32, frame: Vec<u8>) -> Vec<f32> {
        self.0.lock().decode(seq, &frame)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_are_the_control_sockets_json() {
        let (tx, mut rx) = unbounded_channel();
        let (packets, _) = unbounded_channel();
        let session = Session {
            commands: tx,
            packets,
        };
        session
            .send(r#"{"TalkStart":{"kind":"channel","name":"Lobby"}}"#.into())
            .unwrap();
        session.send(r#""TalkStop""#.into()).unwrap();
        assert!(matches!(rx.try_recv(), Ok(Command::TalkStart(_))));
        assert_eq!(rx.try_recv().ok(), Some(Command::TalkStop));
        assert!(matches!(
            session.send("talk".into()),
            Err(MobileError::NotACommand(_))
        ));
    }

    #[test]
    fn events_are_one_line_of_json() {
        struct Lines(Mutex<Vec<String>>);
        impl EventSink for Lines {
            fn event(&self, json: String) {
                self.0.lock().push(json);
            }
        }
        let lines = Lines(Mutex::new(Vec::new()));
        send_event(&lines, &Event::Say("Kim is talking in Lobby.".into()));
        assert_eq!(
            *lines.0.lock(),
            [r#"{"Say":"Kim is talking in Lobby."}"#.to_string()]
        );
    }

    #[test]
    fn voice_codes_and_decodes_as_the_engine_does() {
        let encoder = VoiceEncoder::new(SAMPLE_RATE);
        let tone: Vec<f32> = (0..FRAME_SAMPLES * 2)
            .map(|i| (i as f32 * 0.05).sin() * 0.3)
            .collect();
        let frames = encoder.push(tone);
        assert_eq!(frames.len(), 2);
        assert!(encoder.flush().is_none());
        let decoder = VoiceDecoder::new(SAMPLE_RATE);
        for (seq, frame) in frames.into_iter().enumerate() {
            assert_eq!(
                decoder.decode(seq as u32, frame).len(),
                FRAME_SAMPLES as usize
            );
        }
    }

    #[test]
    fn storage_check_uses_the_apps_safe() {
        #[derive(Default)]
        struct MemorySafe(Mutex<std::collections::HashMap<String, String>>);
        impl KeySafe for MemorySafe {
            fn get(&self, name: String) -> Result<Option<String>, MobileError> {
                Ok(self.0.lock().get(&name).cloned())
            }
            fn set(&self, name: String, value: String) -> Result<(), MobileError> {
                self.0.lock().insert(name, value);
                Ok(())
            }
            fn delete(&self, name: String) -> Result<(), MobileError> {
                self.0.lock().remove(&name);
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let safe = Arc::new(MemorySafe::default());
        links::use_data_dir(dir.path().to_path_buf());
        links::use_key_safe(Arc::new(SafeBridge(safe.clone())));
        let said = check_storage().unwrap();
        assert!(said.starts_with("The encrypted history works"), "{said}");
        // The key went to the safe, never to a file, and is gone again.
        assert!(safe.0.lock().is_empty());
        let keys = dir.path().join("keys");
        let left: Vec<_> = std::fs::read_dir(&keys)
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn login_links_are_read() {
        assert!(parse_login_link("https://example.org".into()).is_none());
    }
}
