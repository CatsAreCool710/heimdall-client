//! The Heimdall engine for phone apps: heimdall-core behind UniFFI, which
//! writes the Kotlin side.
//!
//! Commands and events cross as JSON, one [`Command`] or [`Event`] each,
//! exactly as on the control socket (see `heimdall_core::control`), so
//! scripts, terminals and phones share one documented format. Only a few
//! calls are typed: [`setup`], [`start_session`], [`Session`]'s methods,
//! and the callbacks.
//!
//! Sound is the engine's own, played and recorded through AAudio straight
//! from Rust, for the least delay the phone gives. The app does what only
//! it can ([`AudioRouting`]): audio focus, and where voice plays.
//!
//! What Rust cannot reach on a phone comes from the app: a credential
//! store ([`KeySafe`]) and the app's data folder, given to [`setup`]; and on
//! Android, the system's certificate checks (`android::init`).

use std::sync::Arc;

use heimdall_core::audio::{Capture, Speakers};
use heimdall_core::engine::{self, Command, Event, Hidden, Mic};
use heimdall_core::links;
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
    /// A browser login could not start or finish: what to show.
    #[error("{0}")]
    Login(String),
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
    // The sound pack chosen last time, as the desktop apps start.
    for problem in heimdall_core::sounds::restore() {
        tracing::warn!("{problem}");
    }
}

/// Where an account's encryption keys are kept on this device, in the data
/// folder given to [`setup`]; null if there is none.
#[uniffi::export]
pub fn key_store_path(address: String) -> Option<String> {
    links::key_store(&address).map(|p| p.to_string_lossy().into_owned())
}

/// Whether this phone stays logged in to an address: a device token is
/// saved for it, to log in with [`LoginSecret::Saved`]. The token itself
/// never leaves the engine.
#[uniffi::export]
pub fn has_saved_login(address: String) -> bool {
    links::saved_token(&address).is_some()
}

/// Logs out of an address on this phone for good: its saved token is
/// forgotten. Its keys stay, so logging in again is the same device.
#[uniffi::export]
pub fn forget_saved_login(address: String) {
    links::forget_token(&address);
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
    /// The device token saved for `username` when it last logged in
    /// with `remember_as` ([`has_saved_login`]).
    Saved,
    /// A `heimdall://login?...` link from the account page; its address
    /// and server are used when `username` and `server` are empty.
    Link {
        link: String,
    },
    /// A browser login once approved ([`BrowserLogin::finish`]); its
    /// server is used when `server` is empty. Its token stays in the
    /// engine.
    Browser {
        login: Arc<BrowserLogin>,
    },
    /// Make the account first, then log in.
    Signup {
        password: String,
        invite: Option<String>,
        note: String,
    },
}

impl TryFrom<LoginInfo> for engine::Login {
    type Error = String;

    fn try_from(l: LoginInfo) -> Result<Self, String> {
        let (mut server, mut username) = (l.server, l.username);
        let secret = match l.secret {
            LoginSecret::Password { password } => engine::Secret::Password(Hidden::new(password)),
            LoginSecret::Saved => match links::saved_token(&username) {
                Some(token) => engine::Secret::Token(token),
                None => return Err(format!("This phone is not logged in to {username}.")),
            },
            LoginSecret::Link { link } => {
                let Some(link) = engine::parse_login_link(&link) else {
                    return Err("That is not a login link.".into());
                };
                if username.is_empty() {
                    username = link.address;
                }
                if server.is_empty() {
                    server = link.server;
                }
                engine::Secret::Token(link.token)
            }
            LoginSecret::Browser { login } => {
                let Some(token) = login
                    .token
                    .lock()
                    .map_err(|_| "The browser login failed.")?
                    .take()
                else {
                    return Err("Approve the login in the browser first.".into());
                };
                if server.is_empty() {
                    server = login.websocket.clone();
                }
                engine::Secret::Token(token)
            }
            LoginSecret::Signup {
                password,
                invite,
                note,
            } => engine::Secret::Signup {
                password: Hidden::new(password),
                invite,
                note,
            },
        };
        Ok(engine::Login {
            server,
            username,
            secret,
            remember_as: l.remember_as,
            key_store: l.key_store.map(Into::into),
            keep_trying: l.keep_trying,
        })
    }
}

/// Keeps device tokens in the engine, as the desktop app does
/// ([`links::Tokens`]). [`Event::DeviceToken`] is not passed on, so a
/// token never reaches the app's code or its logs.
fn filter(tokens: &mut links::Tokens, event: Event) -> Option<Event> {
    let problem = tokens
        .event(&event)
        .and_then(Result::err)
        .map(|e| format!("Could not save the login on this phone: {}", e.why));
    match event {
        Event::DeviceToken(_) => problem.map(Event::Say),
        other => {
            if let Some(problem) = problem {
                tracing::warn!("{problem}");
            }
            Some(other)
        }
    }
}

/// Logging in through the browser: the app shows [`BrowserLogin::user_code`]
/// and opens [`BrowserLogin::page`], where the person logs in (a passkey,
/// a password manager, two-step verification) and approves the code.
/// [`BrowserLogin::finish`] waits for that; then
/// [`LoginSecret::Browser`] logs in. The login it gets is used up by the
/// server, which gives one for this phone in its place: kept when
/// `remember_as` is set.
#[derive(uniffi::Object)]
pub struct BrowserLogin {
    user_code: String,
    page: String,
    expires_in_seconds: u64,
    websocket: String,
    waiting: std::sync::Mutex<Option<heimdall_core::oauth::DeviceLogin>>,
    cancel: std::sync::atomic::AtomicBool,
    token: std::sync::Mutex<Option<Hidden>>,
}

#[uniffi::export]
impl BrowserLogin {
    /// Finds the server (`server` as typed, or from `address`), and gets
    /// a code to approve. Blocks: call it off the main thread.
    #[uniffi::constructor]
    pub fn start(
        server: String,
        address: String,
        app_name: String,
    ) -> Result<Arc<Self>, MobileError> {
        let login = heimdall_core::oauth::DeviceLogin::start(&server, &address, &app_name)
            .map_err(|e| MobileError::Login(format!("{e:#}.")))?;
        Ok(Arc::new(BrowserLogin {
            user_code: login.user_code.clone(),
            // The page with the code filled in, where the server offers it.
            page: login
                .verification_uri_complete
                .clone()
                .unwrap_or_else(|| login.verification_uri.clone()),
            expires_in_seconds: login.expires_in.as_secs(),
            websocket: login.websocket.clone(),
            waiting: std::sync::Mutex::new(Some(login)),
            cancel: std::sync::atomic::AtomicBool::new(false),
            token: std::sync::Mutex::new(None),
        }))
    }

    /// The code to check on the page, such as BCDF-GHJK.
    pub fn user_code(&self) -> String {
        self.user_code.clone()
    }

    /// The page to open in the browser.
    pub fn page(&self) -> String {
        self.page.clone()
    }

    /// How long the code lasts.
    pub fn expires_in_seconds(&self) -> u64 {
        self.expires_in_seconds
    }

    /// Waits until the code is approved, denied or expires, or
    /// [`BrowserLogin::cancel`]. Blocks: call it off the main thread.
    pub fn finish(&self) -> Result<(), MobileError> {
        let login = self
            .waiting
            .lock()
            .map_err(|_| MobileError::Login("The browser login failed.".into()))?
            .take()
            .ok_or_else(|| MobileError::Login("This browser login was used already.".into()))?;
        let token = login
            .finish(&self.cancel)
            .map_err(|e| MobileError::Login(format!("{e:#}.")))?;
        *self
            .token
            .lock()
            .map_err(|_| MobileError::Login("The browser login failed.".into()))? = Some(token);
        Ok(())
    }

    /// Stops waiting: [`BrowserLogin::finish`] returns an error.
    pub fn cancel(&self) {
        self.cancel
            .store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// What a `heimdall://login?...` link is for, to show before using it
/// ([`LoginSecret::Link`]). Its token stays in the engine.
#[derive(uniffi::Record)]
pub struct LoginLinkInfo {
    pub address: String,
    pub server: String,
}

/// Reads a login link; null if it is not one.
#[uniffi::export]
pub fn parse_login_link(link: String) -> Option<LoginLinkInfo> {
    engine::parse_login_link(&link).map(|l| LoginLinkInfo {
        address: l.address,
        server: l.server,
    })
}

/// What [`check_server_settings`] found about an owner's change.
#[derive(uniffi::Record)]
pub struct SettingsCheck {
    /// Why the server would refuse it, as a sentence; null when it may be sent.
    pub problem: Option<String>,
    /// Whether it changes anything at all.
    pub changes: bool,
    /// Whether it keeps less history than now, which deletes the rest for
    /// everyone: ask before sending it.
    pub less_history: bool,
}

/// Checks a Server settings change, as JSON (`SettingsChange`), against
/// the settings now (`ServerSettings`), as the server will check it.
#[uniffi::export]
pub fn check_server_settings(now: String, change: String) -> SettingsCheck {
    let refused = |problem: String| SettingsCheck {
        problem: Some(problem),
        changes: false,
        less_history: false,
    };
    let (now, change) = match (
        serde_json::from_str::<heimdall_proto::ServerSettings>(&now),
        serde_json::from_str::<heimdall_proto::SettingsChange>(&change),
    ) {
        (Ok(now), Ok(change)) => (now, change),
        (Err(e), _) | (_, Err(e)) => {
            return refused(format!("Those settings could not be read: {e}."));
        }
    };
    match now.changed(&change) {
        Ok(next) => {
            let (was, will) = (now.history, next.history);
            SettingsCheck {
                problem: None,
                changes: next != now,
                less_history: will.text_days < was.text_days
                    || will.text_count < was.text_count
                    || will.voice_hours < was.voice_hours
                    || will.voice_count < was.voice_count,
            }
        }
        Err(problem) => {
            let mut said = problem;
            if let Some(first) = said.get(..1) {
                said.replace_range(..1, &first.to_uppercase());
            }
            refused(format!("{said}."))
        }
    }
}

/// The least server role that may send an `AdminRequest`, given as JSON
/// (`{"action":"channels"}`): "moderator", "admin" or "owner". Null for
/// JSON that is not one. Offer each staff member only what their role
/// (`role` in `Connected` and `AdminChanged`) reaches.
#[uniffi::export]
pub fn admin_request_needs(request: String) -> Option<String> {
    serde_json::from_str::<heimdall_proto::AdminRequest>(&request)
        .ok()
        .map(|r| r.needs().name().to_string())
}

/// The least level on a channel's staff that may do a `Moderate`, given
/// as JSON (`{"Kick":"sam"}`, `"Close"`): "moderator", "admin" or
/// "owner". Null for JSON that is not one. Offer each only what the
/// channel's `level` reaches; choosing anyone above a moderator also
/// needs an owner.
#[uniffi::export]
pub fn moderate_needs(what: String) -> Option<String> {
    serde_json::from_str::<engine::Moderate>(&what)
        .ok()
        .map(|m| m.needs().name().to_string())
}

// ---------------------------------------------------------------------------
// Callbacks
// ---------------------------------------------------------------------------

/// Gets every [`Event`], as one line of JSON, on the engine's thread.
#[uniffi::export(with_foreign)]
pub trait EventSink: Send + Sync {
    fn event(&self, json: String);
}

/// Where incoming voice plays.
#[derive(uniffi::Record, Debug, Clone, Copy, Default)]
pub struct OutputRoute {
    /// What it plays as.
    pub usage: VoiceUsage,
    /// An output's id from AudioManager, or 0 for the one Android picks.
    pub device_id: i32,
}

/// Which microphone, and how it is opened.
#[derive(uniffi::Record, Debug, Clone, Copy, Default)]
pub struct InputRoute {
    /// An input's id from AudioManager, or 0 for the one Android picks.
    pub device_id: i32,
    pub preset: InputPreset,
}

/// How the microphone is opened: as for a call (Android's own echo
/// canceller and noise suppressor; a Bluetooth headset goes to call
/// quality), as for speech recognition (no call path, so a Bluetooth
/// headset stays on media quality), or plain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum InputPreset {
    #[default]
    Communication,
    Recognition,
    Generic,
}

/// What incoming voice plays as: media (the fastest, and not lowered under
/// the screen reader), a call (as the earpiece needs, never silenced by Do
/// Not Disturb), an alarm, or accessibility (at the screen reader's volume,
/// never silenced).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum VoiceUsage {
    #[default]
    Media,
    Call,
    Alarm,
    Accessibility,
}

/// What the app does for sound. Called from the engine's sound threads.
#[uniffi::export(with_foreign)]
pub trait AudioRouting: Send + Sync {
    /// The speakers are about to play (`true`): take audio focus and route
    /// the sound; or they have stopped (`false`): let them go.
    fn output_active(&self, active: bool);
    /// The microphone is about to open, or has closed: including while
    /// VOX only listens. For the foreground service's microphone type.
    fn input_active(&self, active: bool);
    /// Your voice starts going out (`true`: a turn began, by the talk key
    /// or VOX) or stops. Take audio focus and the call audio mode only
    /// for this, not for listening alone.
    fn input_sending(&self, sending: bool);
    /// Where to play, asked as the speakers open.
    fn output_route(&self) -> OutputRoute;
    /// Which microphone, and how, asked as it opens.
    fn input_route(&self) -> InputRoute;
    /// The microphone stream's audio session, once open, for Android's own
    /// effects on it (noise suppressor, echo canceller, automatic gain).
    fn input_session(&self, session_id: i32);
    /// One of the engine's sounds is played, by name ([`sounds`]), or would
    /// be if it were on: for its vibration.
    fn tone_played(&self, name: String);
}

/// This device's audio settings (the engine's audio.json) as JSON: noise
/// suppression, what other conversations do while you talk, hearing
/// yourself, sounds and their volume, away minutes.
#[uniffi::export]
pub fn audio_settings() -> String {
    serde_json::to_string(&heimdall_core::audio_settings::get()).unwrap_or_default()
}

/// Changes some of the audio settings: [`audio_settings`]'s keys given in
/// `patch`, a JSON object, take its values; the rest stay. Kept for next
/// time. Returns what went wrong, or `None`.
#[uniffi::export]
pub fn update_audio_settings(patch: String) -> Option<String> {
    let mut problem = None;
    let result = heimdall_core::audio_settings::update(|now| match patched(now, &patch) {
        Ok(next) => *now = next,
        Err(e) => problem = Some(e),
    });
    problem.or_else(|| result.err().map(|e| format!("{e:#}")))
}

/// One of the engine's sounds: its name, as the audio settings' `sounds_off`
/// and the haptics know it, and what it means.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SoundInfo {
    pub name: String,
    pub about: String,
    /// It plays; otherwise it is turned off.
    pub on: bool,
    /// The sound pack in use has its own file for it; otherwise it is built in.
    pub own: bool,
    /// How it is felt: the vibration that goes with the built-in sound of
    /// the style in use, following what is heard.
    pub feel: Vec<SoundPulse>,
}

/// One pulse of a sound's vibration.
#[derive(Debug, Clone, Copy, uniffi::Record)]
pub struct SoundPulse {
    /// When it starts, from the start of the sound.
    pub at_ms: u32,
    pub feel: SoundFeel,
}

/// How a pulse feels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum SoundFeel {
    /// A short, firm knock: a note.
    Thud,
    /// Quickly stronger: a note higher than the one before.
    Rise,
    /// Quickly weaker: a note lower than the one before.
    Fall,
    /// Slowly stronger: a long rising sweep.
    SlowRise,
    /// A buzz: noise, or a burst of data.
    Spin,
}

/// Every sound, in the order they are listed to the user.
#[uniffi::export]
pub fn sounds() -> Vec<SoundInfo> {
    use heimdall_core::sound_styles::{Feel, feel};
    heimdall_core::sounds::rows()
        .into_iter()
        .map(|r| SoundInfo {
            name: r.tone.name().into(),
            about: r.tone.describe().into(),
            on: r.on,
            own: r.own,
            feel: feel(r.tone)
                .into_iter()
                .map(|p| SoundPulse {
                    at_ms: p.at_ms,
                    feel: match p.feel {
                        Feel::Thud => SoundFeel::Thud,
                        Feel::Rise => SoundFeel::Rise,
                        Feel::Fall => SoundFeel::Fall,
                        Feel::SlowRise => SoundFeel::SlowRise,
                        Feel::Spin => SoundFeel::Spin,
                    },
                })
                .collect(),
        })
        .collect()
}

/// A style of built-in sounds.
#[derive(Debug, Clone, uniffi::Record)]
pub struct SoundStyleInfo {
    /// How it is chosen: [`choose_sound_style`] takes it.
    pub name: String,
    /// Its name, for the user.
    pub label: String,
    /// What it sounds like, for the user.
    pub about: String,
}

/// The styles of built-in sounds, in the order they are listed to the user.
#[uniffi::export]
pub fn sound_styles() -> Vec<SoundStyleInfo> {
    heimdall_core::sound_styles::SoundStyle::ALL
        .iter()
        .map(|s| SoundStyleInfo {
            name: s.name().into(),
            label: s.label().into(),
            about: s.describe().into(),
        })
        .collect()
}

/// The style of built-in sounds in use, by name.
#[uniffi::export]
pub fn sound_style() -> String {
    heimdall_core::sound_styles::current().name().into()
}

/// Plays a style of built-in sounds from now on, by name, and plays its
/// "You can talk" to hear it. Returns what went wrong, if anything.
#[uniffi::export]
pub fn choose_sound_style(name: String) -> Option<String> {
    let Some(style) = heimdall_core::sound_styles::SoundStyle::named(&name) else {
        return Some(format!("There is no sound style {name}."));
    };
    heimdall_core::sound_styles::choose(style)
        .err()
        .map(|e| format!("Could not change the sounds: {e:#}."))
}

/// The sound packs installed (folders in the data folder's `sounds`), by name.
#[uniffi::export]
pub fn sound_packs() -> Vec<String> {
    heimdall_core::sounds::packs()
}

/// The folder sound packs are installed in, for the app to add one.
#[uniffi::export]
pub fn sound_packs_dir() -> Option<String> {
    heimdall_core::sounds::sounds_dir().map(|d| d.to_string_lossy().into_owned())
}

/// The sound pack in use, or `None` for the built-in sounds.
#[uniffi::export]
pub fn sound_pack() -> Option<String> {
    heimdall_core::sounds::current()
}

/// Plays a pack from now on and remembers it; `None` for the built-in
/// sounds. Returns what would not load, to tell the user.
#[uniffi::export]
pub fn choose_sound_pack(name: Option<String>) -> Vec<String> {
    match heimdall_core::sounds::choose(name.as_deref()) {
        Ok(problems) => problems,
        Err(e) => vec![format!("{e:#}")],
    }
}

/// Plays one sound, even if it is turned off, to hear what it is.
#[uniffi::export]
pub fn preview_sound(name: String) {
    if let Some(tone) = heimdall_core::sounds::tone_named(&name) {
        heimdall_core::sounds::preview(tone);
    }
}

/// Makes `file` the pack's sound `name`; with the built-in sounds in use,
/// they are first written out as the pack "My sounds", which is chosen.
/// Returns what went wrong, or `None`.
#[uniffi::export]
pub fn set_sound_file(name: String, file: String) -> Option<String> {
    let tone = heimdall_core::sounds::tone_named(&name)?;
    let result = (|| {
        if heimdall_core::sounds::current().is_none() {
            if !heimdall_core::sounds::packs()
                .iter()
                .any(|p| p == MY_SOUNDS)
            {
                heimdall_core::sounds::write_default_pack(MY_SOUNDS)?;
            }
            heimdall_core::sounds::choose(Some(MY_SOUNDS))?;
        }
        heimdall_core::sounds::set_file(tone, std::path::Path::new(&file))
    })();
    result.err().map(|e| format!("{e:#}"))
}

/// The pack made when a sound is first changed with the built-in ones in use.
const MY_SOUNDS: &str = "My sounds";

/// Takes the pack's own file for `name` out, so the built-in sound plays.
#[uniffi::export]
pub fn use_built_in_sound(name: String) -> Option<String> {
    let tone = heimdall_core::sounds::tone_named(&name)?;
    heimdall_core::sounds::use_built_in(tone)
        .err()
        .map(|e| format!("{e:#}"))
}

/// `now` with `patch`'s keys put in, or what is wrong with it.
fn patched(
    now: &heimdall_core::audio_settings::AudioSettings,
    patch: &str,
) -> Result<heimdall_core::audio_settings::AudioSettings, String> {
    let mut value = serde_json::to_value(now).map_err(|e| e.to_string())?;
    let changes = match serde_json::from_str(patch).map_err(|e| e.to_string())? {
        serde_json::Value::Object(changes) => changes,
        _ => return Err("the change is not a JSON object".into()),
    };
    if let serde_json::Value::Object(fields) = &mut value {
        fields.extend(changes);
    }
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// Gives the engine the app's side of sound. Once, before the first
/// session; later calls are ignored.
#[uniffi::export]
pub fn use_audio_routing(routing: Arc<dyn AudioRouting>) {
    #[cfg(target_os = "android")]
    heimdall_core::audio::use_android_audio(Arc::new(RoutingBridge(routing)));
    #[cfg(not(target_os = "android"))]
    let _ = routing;
}

#[cfg(target_os = "android")]
struct RoutingBridge(Arc<dyn AudioRouting>);

#[cfg(target_os = "android")]
impl heimdall_core::audio::AndroidAudio for RoutingBridge {
    fn output_active(&self, active: bool) {
        self.0.output_active(active);
    }
    fn input_active(&self, active: bool) {
        self.0.input_active(active);
    }
    fn input_sending(&self, sending: bool) {
        self.0.input_sending(sending);
    }
    fn input_session(&self, session_id: i32) {
        self.0.input_session(session_id);
    }
    fn tone_played(&self, name: &str) {
        self.0.tone_played(name.to_string());
    }
    fn output_route(&self) -> heimdall_core::audio::OutputRoute {
        let r = self.0.output_route();
        use heimdall_core::audio::VoiceUsage as Core;
        heimdall_core::audio::OutputRoute {
            usage: match r.usage {
                VoiceUsage::Media => Core::Media,
                VoiceUsage::Call => Core::Call,
                VoiceUsage::Alarm => Core::Alarm,
                VoiceUsage::Accessibility => Core::Accessibility,
            },
            device_id: r.device_id,
        }
    }
    fn input_route(&self) -> heimdall_core::audio::InputRoute {
        let r = self.0.input_route();
        use heimdall_core::audio::InputPreset as Core;
        heimdall_core::audio::InputRoute {
            device_id: r.device_id,
            preset: match r.preset {
                InputPreset::Communication => Core::Communication,
                InputPreset::Recognition => Core::Recognition,
                InputPreset::Generic => Core::Generic,
            },
        }
    }
}

/// The phone's microphone, or none: then a turn sends nothing.
struct PhoneMic {
    mic: Option<Capture>,
    packets: UnboundedSender<Vec<u8>>,
}

impl Mic for PhoneMic {
    fn begin_turn(&self, quality: heimdall_core::audio::Quality) {
        if let Some(m) = &self.mic {
            m.begin_turn(quality);
        }
    }
    fn end_turn(&self) {
        match &self.mic {
            Some(m) => m.end_turn(),
            // Nothing to send: the turn ends at once.
            None => {
                let _ = self.packets.send(Vec::new());
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The talk button
// ---------------------------------------------------------------------------

/// What to do about a press or release of the talk button.
#[derive(uniffi::Enum, Debug, PartialEq, Eq)]
pub enum TalkAction {
    Start,
    Stop,
    /// A double tap: the turn stays on after the button is let go.
    Lock,
    /// A quick tap let go: keep talking a moment, then call
    /// [`TalkKey::wait_over`] (after [`DOUBLE_TAP_MS`]), in case a second
    /// tap locks the turn.
    Wait,
    Nothing,
}

/// How quick a double tap on the talk button is, in milliseconds.
#[uniffi::export]
pub fn double_tap_ms() -> u64 {
    heimdall_core::talk_latch::DOUBLE_TAP.as_millis() as u64
}

/// The talk button's presses and releases, turned into starting, stopping
/// and locking a turn, as the desktop's talk key does: hold to talk, a
/// double tap keeps talking, or with `toggle` each press starts or stops.
#[derive(uniffi::Object, Default)]
pub struct TalkKey(std::sync::Mutex<heimdall_core::talk_latch::Latch>);

fn talk_mode(toggle: bool) -> heimdall_core::talk_latch::Mode {
    if toggle {
        heimdall_core::talk_latch::Mode::Toggle
    } else {
        heimdall_core::talk_latch::Mode::Hold
    }
}

impl From<heimdall_core::talk_latch::Do> for TalkAction {
    fn from(d: heimdall_core::talk_latch::Do) -> Self {
        use heimdall_core::talk_latch::Do;
        match d {
            Do::Start => TalkAction::Start,
            Do::Stop => TalkAction::Stop,
            Do::Lock => TalkAction::Lock,
            Do::Wait => TalkAction::Wait,
            Do::Nothing => TalkAction::Nothing,
        }
    }
}

#[uniffi::export]
impl TalkKey {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(TalkKey::default())
    }

    /// The button went down; `talking` says whether a turn is on.
    pub fn down(&self, toggle: bool, talking: bool) -> TalkAction {
        self.latch()
            .down(talk_mode(toggle), talking, std::time::Instant::now())
            .into()
    }

    /// The button came up.
    pub fn up(&self, toggle: bool) -> TalkAction {
        self.latch()
            .up(talk_mode(toggle), std::time::Instant::now())
            .into()
    }

    /// The wait after a quick tap is over.
    pub fn wait_over(&self) -> TalkAction {
        self.latch().wait_over().into()
    }

    /// The turn ended some other way: forget any tap or lock.
    pub fn reset(&self) {
        self.latch().reset();
    }

    /// Whether a double tap keeps the turn on.
    pub fn locked(&self) -> bool {
        self.latch().locked()
    }
}

impl TalkKey {
    fn latch(&self) -> std::sync::MutexGuard<'_, heimdall_core::talk_latch::Latch> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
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
}

/// Starts the engine on a thread of its own. Events, including the end of
/// the session (`Closed`), arrive through `events`.
#[uniffi::export]
pub fn start_session(login: LoginInfo, events: Arc<dyn EventSink>) -> Arc<Session> {
    let (commands_tx, commands_rx) = unbounded_channel();
    let (packets_tx, packets_rx) = unbounded_channel();
    // The microphone's news: a voice heard (hands-free), or too slow.
    let voice_tx = commands_tx.clone();
    let saved_login = matches!(login.secret, LoginSecret::Saved).then(|| login.username.clone());
    let login = engine::Login::try_from(login);
    let spawned = std::thread::Builder::new()
        .name("heimdall-engine".into())
        .spawn(move || {
            let mut tokens = links::Tokens::new(saved_login, None, None);
            let mut notify = move |event: Event| {
                if let Some(event) = filter(&mut tokens, event) {
                    send_event(&*events, &event);
                }
            };
            let login = match login {
                Ok(login) => login,
                Err(e) => return notify(Event::Closed(e)),
            };
            // Multi-threaded: the key store blocks in place for its database.
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => return notify(Event::Closed(format!("Could not start: {e}"))),
            };
            // Opened here, on the engine's thread. On a phone they only
            // take the sound hardware while in use, so this does not fail
            // for want of it.
            let mic = PhoneMic {
                mic: Capture::start(packets_tx.clone())
                    .inspect_err(|e| tracing::warn!("no microphone: {e:#}"))
                    .ok(),
                packets: packets_tx,
            };
            // As the desktop's microphone: a voice heard or gone, for
            // hands-free turns when VOX is on, and the phone being too slow
            // for the microphone's processing, go to the engine.
            if let Some(m) = &mic.mic {
                m.on_news(move |news| {
                    let _ = voice_tx.send(match news {
                        heimdall_core::audio::MicNews::Speaking(on) => Command::VoiceHeard(on),
                        heimdall_core::audio::MicNews::TooSlow { turned_off } => {
                            Command::MicTooSlow(turned_off)
                        }
                    });
                });
            }
            let mut speaker = Speakers::start()
                .inspect_err(|e| tracing::warn!("no speakers: {e:#}"))
                .ok();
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
    })
}

fn send_event(sink: &dyn EventSink, event: &Event) {
    let json = match worded(event) {
        Some(value) => serde_json::to_string(&value),
        None => serde_json::to_string(event),
    };
    match json {
        Ok(json) => sink.event(json),
        Err(e) => tracing::warn!("an event that is not JSON: {e}"),
    }
}

/// An event with history items, with each item's words added as the
/// desktop says them: `line` ("Kim, 14:02: on my way"), `excerpt` (what
/// it says in short, for quoting it), and for a message `announcement`
/// ("Kim in Lobby: on my way", what is read out as it comes). `None` for
/// other events, which go as they are.
fn worded(event: &Event) -> Option<serde_json::Value> {
    let (conversation, items, key) = match event {
        Event::Item {
            conversation, item, ..
        } => (conversation, std::slice::from_ref(item), "Item"),
        Event::History {
            conversation,
            items,
        } => (conversation, items.as_slice(), "History"),
        _ => return None,
    };
    let mut value = serde_json::to_value(event).ok()?;
    let body = value.get_mut(key)?;
    let slots: Vec<&mut serde_json::Value> = match body.get_mut("items") {
        Some(serde_json::Value::Array(list)) => list.iter_mut().collect(),
        _ => vec![body.get_mut("item")?],
    };
    let name = engine::target_name(conversation);
    for (slot, item) in slots.into_iter().zip(items) {
        let serde_json::Value::Object(fields) = slot else {
            continue;
        };
        for (field, words) in item_words(item, name) {
            fields.insert(field.into(), words.into());
        }
    }
    Some(value)
}

/// What [`worded`] adds to an item.
fn item_words(
    item: &heimdall_core::history::HistoryItem,
    conversation: &str,
) -> Vec<(&'static str, String)> {
    let mut words = vec![("line", item.line()), ("excerpt", item.excerpt())];
    if let Some(said) = item.announcement(conversation) {
        words.push(("announcement", said));
    }
    words
}

/// A history item's line again, as the JSON an event gave it: its time
/// reads differently as days pass ("14:02", then "Mon 14:02"). Empty
/// for JSON that is not an item.
#[uniffi::export]
pub fn history_line(item_json: String) -> String {
    serde_json::from_str::<heimdall_core::history::HistoryItem>(&item_json)
        .map(|item| item.line())
        .unwrap_or_default()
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_settings_change_only_the_keys_given() {
        let now = heimdall_core::audio_settings::AudioSettings {
            hear_yourself: true,
            ..Default::default()
        };
        let next = patched(
            &now,
            r#"{"noise_suppression":"medium","while_talking":"silent"}"#,
        )
        .unwrap();
        assert!(next.hear_yourself);
        assert_eq!(
            next.noise_suppression,
            heimdall_core::audio_settings::NoiseSuppression::Medium
        );
        assert_eq!(
            next.while_talking,
            heimdall_core::audio_settings::WhileTalking::Silent
        );
        assert!(patched(&now, "[1]").is_err());
        assert!(patched(&now, r#"{"noise_suppression":"loud"}"#).is_err());
    }
    use parking_lot::Mutex;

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

    /// The data folder and safe are set once per process, as [`setup`]
    /// does: the tests that use them share one of each, one at a time.
    fn app() -> (
        parking_lot::MutexGuard<'static, ()>,
        &'static std::path::Path,
        Arc<MemorySafe>,
    ) {
        static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
        static APP: std::sync::OnceLock<(tempfile::TempDir, Arc<MemorySafe>)> =
            std::sync::OnceLock::new();
        let guard = ONE_AT_A_TIME.lock();
        let (dir, safe) = APP.get_or_init(|| {
            let dir = tempfile::tempdir().unwrap();
            let safe = Arc::new(MemorySafe::default());
            links::use_data_dir(dir.path().to_path_buf());
            links::use_key_safe(Arc::new(SafeBridge(safe.clone())));
            (dir, safe)
        });
        (guard, dir.path(), safe.clone())
    }

    #[test]
    fn history_items_come_with_their_words() {
        use heimdall_core::history::{HistoryItem, ItemKind};
        let item = HistoryItem {
            id: 1,
            room: "room".into(),
            seq: 0,
            uid: "uid".into(),
            at: 0,
            from: "kim@example.org".into(),
            name: "Kim".into(),
            own: false,
            kind: ItemKind::Text {
                text: "on my way".into(),
            },
            reply: None,
            reactions: Vec::new(),
        };
        let lobby = heimdall_proto::Target::Channel("Lobby".into());
        let lines: Mutex<Vec<String>> = Mutex::new(Vec::new());
        struct Lines<'a>(&'a Mutex<Vec<String>>);
        impl EventSink for Lines<'_> {
            fn event(&self, json: String) {
                self.0.lock().push(json);
            }
        }
        send_event(
            &Lines(&lines),
            &Event::Item {
                conversation: lobby.clone(),
                item: item.clone(),
                live: true,
            },
        );
        send_event(
            &Lines(&lines),
            &Event::History {
                conversation: lobby,
                items: vec![item.clone()],
            },
        );
        let sent: Vec<serde_json::Value> = lines
            .lock()
            .iter()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        let one = &sent[0]["Item"]["item"];
        assert_eq!(one["line"], item.line());
        assert_eq!(one["excerpt"], "on my way");
        assert_eq!(one["announcement"], "Kim in Lobby: on my way");
        assert_eq!(sent[1]["History"]["items"][0]["line"], item.line());
        // The item still reads back, and its line can be made again.
        let json = one.to_string();
        assert_eq!(history_line(json), item.line());
    }

    #[test]
    fn commands_are_the_control_sockets_json() {
        let (tx, mut rx) = unbounded_channel();
        let session = Session { commands: tx };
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
    fn the_talk_button_holds_and_locks() {
        let key = TalkKey::new();
        assert_eq!(key.down(false, false), TalkAction::Start);
        assert_eq!(key.up(false), TalkAction::Wait);
        assert_eq!(key.down(false, true), TalkAction::Lock);
        assert!(key.locked());
        assert_eq!(key.up(false), TalkAction::Nothing);
        assert_eq!(key.down(false, true), TalkAction::Stop);
        assert_eq!(key.down(true, false), TalkAction::Start);
        assert_eq!(key.down(true, true), TalkAction::Stop);
        assert_eq!(double_tap_ms(), 200);
    }

    #[test]
    fn storage_check_uses_the_apps_safe() {
        let (_one, dir, safe) = app();
        let said = check_storage().unwrap();
        assert!(said.starts_with("The encrypted history works"), "{said}");
        // The key went to the safe, never to a file, and is gone again.
        assert!(safe.0.lock().is_empty());
        let keys = dir.join("keys");
        let left: Vec<_> = std::fs::read_dir(&keys)
            .map(|d| d.flatten().map(|e| e.file_name()).collect())
            .unwrap_or_default();
        assert!(left.is_empty(), "{left:?}");
    }

    #[test]
    fn a_browser_login_logs_in_once_approved_and_once_only() {
        let browser = |token: Option<&str>| {
            Arc::new(BrowserLogin {
                user_code: "BCDF-GHJK".into(),
                page: "https://heimdall.test/oauth/device".into(),
                expires_in_seconds: 600,
                websocket: "wss://heimdall.test/ws".into(),
                waiting: std::sync::Mutex::new(None),
                cancel: std::sync::atomic::AtomicBool::new(false),
                token: std::sync::Mutex::new(token.map(Hidden::new)),
            })
        };
        let info = |login: Arc<BrowserLogin>, server: &str| LoginInfo {
            server: server.into(),
            username: "kim@heimdall.test".into(),
            secret: LoginSecret::Browser { login },
            remember_as: Some("Phone".into()),
            key_store: None,
            keep_trying: false,
        };
        // Not approved yet: nothing to log in with.
        assert!(engine::Login::try_from(info(browser(None), "")).is_err());
        assert!(browser(None).finish().is_err());
        // Approved: its token, at its server unless one is given.
        let approved = browser(Some("t"));
        let login = engine::Login::try_from(info(approved.clone(), "")).unwrap();
        assert_eq!(login.server, "wss://heimdall.test/ws");
        assert!(matches!(&login.secret, engine::Secret::Token(t) if t.expose() == "t"));
        assert_eq!(login.remember_as.as_deref(), Some("Phone"));
        // The token is used once.
        assert!(engine::Login::try_from(info(approved, "heimdall.test")).is_err());
    }

    #[test]
    fn login_links_are_read() {
        assert!(parse_login_link("https://example.org".into()).is_none());
        let link = "heimdall://login?address=kim%40example.org&server=wss%3A%2F%2Fheimdall.example.org&token=abc";
        let info = parse_login_link(link.into()).expect("a login link");
        assert_eq!(info.address, "kim@example.org");
        let login = engine::Login::try_from(LoginInfo {
            server: String::new(),
            username: String::new(),
            secret: LoginSecret::Link { link: link.into() },
            remember_as: None,
            key_store: None,
            keep_trying: false,
        })
        .expect("a login");
        assert_eq!(login.username, "kim@example.org");
        assert_eq!(login.server, info.server);
    }

    #[test]
    fn tokens_stay_in_the_engine() {
        let (_one, _, safe) = app();
        let address = "kim@example.org";
        let mut tokens = links::Tokens::default();
        assert!(filter(&mut tokens, Event::DeviceToken(Hidden::new("t1"))).is_none());
        assert!(!has_saved_login(address.into()));
        let connected = Event::Connected {
            name: "kim".into(),
            address: address.into(),
            server: "wss://heimdall.example.org".into(),
            role: None,
            quic: true,
            web: true,
            resumed: false,
        };
        assert!(filter(&mut tokens, connected).is_some());
        assert!(has_saved_login(address.into()));
        // A new password's token replaces it.
        assert!(filter(&mut tokens, Event::DeviceToken(Hidden::new("t2"))).is_none());
        assert_eq!(links::saved_token(address).unwrap().expose(), "t2");
        // A saved login the server turns down for good is forgotten.
        let refused = Event::LoginRefused(engine::Refusal::Invalid);
        assert!(filter(&mut tokens, refused).is_some());
        assert!(!has_saved_login(address.into()));
        assert!(safe.0.lock().is_empty());
    }

    #[test]
    fn staff_needs_are_read_from_json() {
        assert_eq!(
            admin_request_needs(r#"{"action":"channels"}"#.into()).as_deref(),
            Some("moderator")
        );
        assert_eq!(
            admin_request_needs(r#"{"action":"block_name","name":"Help"}"#.into()).as_deref(),
            Some("admin")
        );
        assert_eq!(
            admin_request_needs(r#"{"action":"set_role","name":"sam","role":"moderator"}"#.into())
                .as_deref(),
            Some("owner")
        );
        assert_eq!(admin_request_needs("talk".into()), None);
        assert_eq!(
            moderate_needs(r#"{"Kick":"sam"}"#.into()).as_deref(),
            Some("moderator")
        );
        assert_eq!(
            moderate_needs(r#"{"Staff":["sam","moderator"]}"#.into()).as_deref(),
            Some("admin")
        );
        assert_eq!(
            moderate_needs(r#""Close""#.into()).as_deref(),
            Some("owner")
        );
        assert_eq!(moderate_needs("{}".into()), None);
    }

    #[test]
    fn staff_commands_are_the_control_sockets_json() {
        let read = |json: &str| serde_json::from_str::<Command>(json).unwrap();
        assert_eq!(
            read(
                r#"{"Report":{"who":"sam@example.org","conversation":{"kind":"channel","name":"Lobby"},"reason":"spam","quoted":"Sam, 14:02: buy now"}}"#
            ),
            Command::Report {
                who: "sam@example.org".into(),
                conversation: Some(heimdall_proto::Target::Channel("Lobby".into())),
                reason: "spam".into(),
                quoted: Some("Sam, 14:02: buy now".into()),
            }
        );
        assert_eq!(
            read(r#"{"ServerChannel":[{"Remove":"sam"},"Lobby"]}"#),
            Command::ServerChannel(
                engine::ServerChannelAction::Remove("sam".into()),
                "Lobby".into()
            )
        );
        assert_eq!(
            read(r#"{"ServerChannel":["Close","r1"]}"#),
            Command::ServerChannel(engine::ServerChannelAction::Close, "r1".into())
        );
        assert_eq!(
            read(r#"{"Moderate":{"channel":"Lobby","what":{"Staff":["sam",null]}}}"#),
            Command::Moderate {
                channel: "Lobby".into(),
                what: engine::Moderate::Staff("sam".into(), None),
            }
        );
        assert_eq!(
            read(r#"{"Moderate":{"channel":"Lobby","what":"Close"}}"#),
            Command::Moderate {
                channel: "Lobby".into(),
                what: engine::Moderate::Close,
            }
        );
        assert_eq!(
            read(r#"{"ChannelStaff":"Lobby"}"#),
            Command::ChannelStaff("Lobby".into())
        );
    }

    #[test]
    fn staff_events_are_json_the_app_reads() {
        use heimdall_proto::{ServerRole, moderation::Level};
        let json = |event: &Event| {
            struct Lines(Mutex<Vec<String>>);
            impl EventSink for Lines {
                fn event(&self, json: String) {
                    self.0.lock().push(json);
                }
            }
            let lines = Lines(Mutex::new(Vec::new()));
            send_event(&lines, event);
            let line = lines.0.lock().remove(0);
            serde_json::from_str::<serde_json::Value>(&line).unwrap()
        };
        let connected = json(&Event::Connected {
            name: "kim".into(),
            address: "kim@example.org".into(),
            server: "wss://heimdall.example.org".into(),
            role: Some(ServerRole::Moderator),
            quic: true,
            web: true,
            resumed: false,
        });
        assert_eq!(connected["Connected"]["role"], "moderator");
        // No role: no field.
        let changed = json(&Event::AdminChanged { role: None });
        assert_eq!(changed, serde_json::json!({"AdminChanged": {}}));
        let lists = json(&Event::Lists {
            channels: vec![heimdall_proto::ChannelInfo {
                name: "Lobby".into(),
                level: Some(Level::Admin),
                ..Default::default()
            }],
            contacts: Vec::new(),
        });
        assert_eq!(lists["Lists"]["channels"][0]["level"], "admin");
        let channels = json(&Event::ServerChannels(vec![
            heimdall_proto::ServerChannel {
                room: "r1".into(),
                name: None,
                created_at: 5,
                owners: vec!["kim@example.org".into()],
                members: 3,
                online: 1,
                removed: Vec::new(),
            },
        ]));
        assert_eq!(
            channels,
            serde_json::json!({"ServerChannels": [{
                "room": "r1", "created_at": 5, "owners": ["kim@example.org"],
                "members": 3, "online": 1
            }]})
        );
        let staff = json(&Event::ChannelStaff {
            channel: "Lobby".into(),
            staff: vec![engine::StaffMember {
                address: "kim@example.org".into(),
                name: "Kim".into(),
                level: Level::Owner,
            }],
            summary: "Lobby: Owners: Kim.".into(),
        });
        assert_eq!(staff["ChannelStaff"]["staff"][0]["level"], "owner");
        assert_eq!(staff["ChannelStaff"]["summary"], "Lobby: Owners: Kim.");
        let admin = json(&Event::Admin {
            pending: Vec::new(),
            accounts: vec![heimdall_proto::AccountInfo {
                name: "sam".into(),
                role: Some(ServerRole::Admin),
                disabled: false,
                bot: false,
            }],
            bots: Vec::new(),
            settings: serde_json::from_str(
                r#"{"signups":"closed","talk_seconds":60,
                "history":{"text_days":30,"text_count":1000,"voice_hours":24,"voice_count":100},
                "invites":{"members":false,"days":7,"per_member":0},"announcement_days":7}"#,
            )
            .unwrap(),
            reports: vec![heimdall_proto::Report {
                id: 4,
                from: "kim@example.org".into(),
                about: "sam@example.org".into(),
                room: None,
                channel: Some("Lobby".into()),
                reason: "spam".into(),
                quoted: None,
                at: 7,
            }],
            blocked_names: vec!["Help".into()],
        });
        let body = &admin["Admin"];
        assert_eq!(body["accounts"][0]["role"], "admin");
        assert_eq!(body["reports"][0]["id"], 4);
        assert_eq!(body["reports"][0]["channel"], "Lobby");
        assert_eq!(body["blocked_names"][0], "Help");
        assert_eq!(body["settings"]["channels"]["public"], "everyone");
    }

    #[test]
    fn server_settings_are_checked_as_the_server_checks_them() {
        let now = r#"{"signups":"closed","talk_seconds":60,
            "history":{"text_days":30,"text_count":1000,"voice_hours":24,"voice_count":100},
            "invites":{"members":false,"days":7,"per_member":0},"announcement_days":7}"#;
        let fine =
            check_server_settings(now.into(), r#"{"talk_seconds":120,"name":"Lodge"}"#.into());
        assert!(fine.problem.is_none() && fine.changes && !fine.less_history);
        let long = check_server_settings(now.into(), r#"{"talk_seconds":601}"#.into());
        assert!(
            long.problem
                .as_deref()
                .is_some_and(|p| p.starts_with("The talk time limit"))
        );
        let less = check_server_settings(now.into(), r#"{"voice_hours":12}"#.into());
        assert!(less.problem.is_none() && less.less_history);
        let same = check_server_settings(now.into(), "{}".into());
        assert!(same.problem.is_none() && !same.changes);
    }
}
