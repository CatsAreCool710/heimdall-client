//! The client's connection to a server: logging in, keeping the lists,
//! talking and listening. It knows nothing about windows; the UI sends it
//! [`Command`]s and gets [`Event`]s back.
//!
//! Audio goes through the [`Mic`] and [`Speaker`] traits so tests can run
//! the engine without sound devices.
//!
//! The engine keeps two connections (see `docs/privacy.md`). The account
//! connection logs in and carries what is the account's own: its keys and
//! devices, its vault (the lists, sealed so only its devices can read them),
//! its inbox of sealed invitations, and linking new devices. The room
//! connection is anonymous: it shows a pass and opens each conversation's
//! room by proving it knows the room's key. There the engine keeps each
//! room's MLS group up to date (see `heimdall-e2ee`), says it is here with
//! sealed notes, and seals every audio frame, so the server passes on only
//! what it cannot open and cannot tell whose connection it is.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Context;
use futures_util::{SinkExt, StreamExt};
use heimdall_e2ee::account::clean_code;
use heimdall_e2ee::{
    AccountSecret, Applied, Device, Invite, Link, LocalKey, Member, RoomKey, link_code,
    safety_words,
};
use heimdall_proto::passes::PassRequest;
use heimdall_proto::{
    AccountInfo, AudioDown, AudioUp, Availability, ChannelInfo, ClientMessage, ContactInfo,
    DEFAULT_PORT, DeviceCert, ECHO, IdentityInfo, InboxItem, PROTOCOL_VERSION, Pass, PassKey,
    PendingSignup, RoomCommit, RoomEvent, RoomRequest, ServerMessage, SignupMode, Status, Target,
    address_key, is_echo,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio_tungstenite::tungstenite::Message;

use crate::audio::Tone;

mod moderation;
pub use moderation::Moderate;

/// How to log in.
#[derive(Debug, Clone)]
pub struct Login {
    /// A host, host:port, or a ws:// or wss:// URL. Empty to find the
    /// server from the address's domain.
    pub server: String,
    /// An address, name@domain. A bare name works when `server` is given.
    pub username: String,
    pub secret: Secret,
    /// To stay logged in on this device: a name for it, shown on the
    /// account page. The server then hands back a device token
    /// ([`Event::DeviceToken`]) to log in with next time.
    pub remember_as: Option<String>,
    /// Where this device keeps its encryption keys for the account
    /// (`crate::links::key_store`). `None` keeps them in memory only, so
    /// each session is a new device; fine for tests.
    pub key_store: Option<PathBuf>,
}

#[derive(Clone)]
pub enum Secret {
    Password(String),
    /// A saved device token, or a one-time login link's token.
    Token(String),
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print secrets, not even in debug output.
        f.write_str(match self {
            Secret::Password(_) => "Password(..)",
            Secret::Token(_) => "Token(..)",
        })
    }
}

/// What a `heimdall://login?...` link from the account page carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginLink {
    pub address: String,
    pub server: String,
    pub token: String,
}

/// Reads a login link, such as the app is started with when one is opened.
pub fn parse_login_link(link: &str) -> Option<LoginLink> {
    let url = reqwest::Url::parse(link.trim()).ok()?;
    if url.scheme() != "heimdall" || url.host_str() != Some("login") {
        return None;
    }
    let get = |key: &str| {
        url.query_pairs()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.into_owned())
    };
    let link = LoginLink {
        address: get("address")?,
        server: get("server").unwrap_or_default(),
        token: get("token")?,
    };
    if link.token.is_empty()
        || !(link.server.is_empty()
            || link.server.starts_with("wss://")
            || link.server.starts_with("ws://"))
    {
        return None;
    }
    Some(link)
}

/// The web page for an account, on the host the app connects to:
/// wss://heimdall.example.org/ws gives https://heimdall.example.org/account.
pub fn account_page(websocket: &str) -> Option<String> {
    let url = reqwest::Url::parse(websocket).ok()?;
    let scheme = match url.scheme() {
        "wss" => "https",
        "ws" => "http",
        _ => return None,
    };
    let host = url.host_str()?;
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    };
    Some(match url.port() {
        Some(port) => format!("{scheme}://{host}:{port}/account"),
        None => format!("{scheme}://{host}/account"),
    })
}

/// How a status reads: "away, walking the dog".
pub fn describe_status(status: &Status) -> String {
    if status.message.is_empty() {
        status.availability.label().to_string()
    } else {
        format!("{}, {}", status.availability.label(), status.message)
    }
}

/// What `https://DOMAIN/.well-known/heimdall` says.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Discovery {
    pub domain: String,
    /// Where to connect, such as wss://heimdall.example.org/ws.
    pub websocket: String,
    pub protocol: u32,
}

/// Finds the server for a domain, so users only need their address: users
/// can be kim@example.org while the server runs on heimdall.example.org.
pub async fn discover(domain: &str) -> anyhow::Result<Discovery> {
    discover_at(&format!("https://{domain}/.well-known/heimdall")).await
}

/// Reads a discovery document from `url`.
pub async fn discover_at(url: &str) -> anyhow::Result<Discovery> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let response = client.get(url).send().await?.error_for_status()?;
    let doc: Discovery = response
        .json()
        .await
        .context("the answer was not a Heimdall discovery document")?;
    if !doc.websocket.starts_with("wss://") && !doc.websocket.starts_with("ws://") {
        anyhow::bail!("the discovery document gives no WebSocket address");
    }
    if doc.protocol != PROTOCOL_VERSION {
        anyhow::bail!(
            "the server speaks protocol version {}, and this app speaks version {PROTOCOL_VERSION}. One of them needs updating",
            doc.protocol
        );
    }
    Ok(doc)
}

/// Where to connect for this login.
async fn connect_url(
    login: &Login,
    events: &mut (dyn FnMut(Event) + Send),
) -> anyhow::Result<String> {
    if !login.server.trim().is_empty() {
        return Ok(server_url(&login.server));
    }
    let (_, domain) = heimdall_proto::split_address(login.username.trim());
    let Some(domain) = domain.filter(|d| !d.is_empty()) else {
        anyhow::bail!("Type your full address, like kim@example.org, or fill in the server.");
    };
    let doc = discover(domain)
        .await
        .with_context(|| format!("Could not find the Heimdall server for {domain}"))?;
    events(Event::Say(format!(
        "Found the server for {domain} at {}.",
        doc.websocket
    )));
    Ok(doc.websocket)
}

/// From the UI to the engine.
#[derive(Debug)]
pub enum Command {
    /// Start talking to a conversation (key or button pressed).
    TalkStart(Target),
    /// Stop talking (key or button let go).
    TalkStop,
    /// Add a channel that exists to the list.
    AddChannel(String),
    /// Make a new channel and add it.
    CreateChannel(String),
    /// Add someone as a contact, or add back someone who added us.
    AddContact(String),
    /// Take a channel or contact off the list. A contact's conversation is
    /// closed for both sides.
    Remove(Target),
    /// Say who is online in a channel.
    Who(String),
    /// A channel admin's command, or [`Moderate::Show`] for anyone.
    Moderate {
        channel: String,
        what: Moderate,
    },
    /// Hear only this conversation; `None` hears them all again.
    Solo(Option<Target>),
    SetStatus(Status),
    /// Show the safety words to compare with a contact
    /// ([`Event::SafetyWords`]).
    SafetyWords(String),
    /// Mark a contact verified, or not, after comparing safety words.
    SetVerified(String, bool),
    /// Take a verified contact's new keys, letting their audio through.
    AcceptKeys(String),
    /// On a device the account already has: link the new device that shows
    /// this code.
    LinkDevice(String),
    /// On a device that is not linked: start the account over with new
    /// keys. Other devices then need linking again, and saved lists are
    /// lost.
    StartOver,
    /// New account keys, kept lists: for a lost or stolen device. Every
    /// other device is logged out and must be linked again.
    ChangeKeys,
    /// Make a new recovery key; the old one stops working.
    SetUpRecovery,
    /// Get the account's keys back with a recovery key, on a device that
    /// is not linked.
    Recover(String),
    /// An account request that needs no bookkeeping here, such as
    /// administration or push settings.
    Send(ClientMessage),
    Quit,
}

/// From the engine to the UI.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// Logged in. `server` is the WebSocket URL connected to; `admin` says
    /// whether to offer server administration.
    Connected {
        name: String,
        address: String,
        server: String,
        admin: bool,
    },
    /// The server gave this device a token to log in with next time. Keep
    /// it somewhere safe, such as the system keyring.
    DeviceToken(String),
    /// Our own status, as set from this or another of our devices.
    OwnStatus(Status),
    /// For admins: sign-up setting, waiting sign-ups and accounts.
    Admin {
        signups: SignupMode,
        pending: Vec<PendingSignup>,
        accounts: Vec<AccountInfo>,
    },
    /// The conversation lists, in display order: channels, then contacts
    /// with Echo first.
    Lists {
        channels: Vec<ChannelInfo>,
        contacts: Vec<ContactInfo>,
    },
    /// Something to tell the user, shown in the activity log and spoken.
    Say(String),
    /// A conversation's encryption is set up on this device: talk in it
    /// is sealed so only its members' devices can listen.
    Secured(Target),
    /// Whether we are in a talk turn: from asking for the floor until we
    /// let go, are refused, or are cut off. The floor being granted plays a
    /// tone instead.
    Talking(bool),
    /// This device is not linked to the account yet. Show `code`, to be
    /// typed on a device the account has ([`Command::LinkDevice`]), or
    /// offer to start over ([`Command::StartOver`]).
    NeedsLink { code: String },
    /// This device has the account's keys now.
    Linked,
    /// A new recovery key, to show the user once so they write it down.
    RecoveryKey { words: Vec<String> },
    /// A new device of the account waits to be linked: ask for its code.
    LinkRequested,
    /// The words to compare with a contact, by voice or in person.
    SafetyWords { contact: String, words: Vec<String> },
    /// A contact's keys changed. If they were verified, their audio is held
    /// until [`Command::AcceptKeys`].
    KeysChanged { contact: String, verified: bool },
    /// The server turned the login down (wrong password, a saved login
    /// that was revoked, ...). `Closed` follows with the reason.
    LoginRefused,
    /// The session is over; the text says why.
    Closed(String),
}

/// The microphone side.
pub trait Mic {
    /// Start sending encoded frames to the packet channel.
    fn begin_turn(&self);
    /// Stop; the packet channel then gets one empty packet once the last
    /// frame is out.
    fn end_turn(&self);
}

/// The speaker side.
pub trait Speaker {
    fn voice_started(&mut self, stream: u32);
    /// One encoded frame of an incoming turn.
    fn voice_frame(&mut self, stream: u32, seq: u32, payload: &[u8]);
    fn voice_ended(&mut self, stream: u32);
    fn tone(&mut self, tone: Tone);
}

/// Turns what the user typed into a WebSocket URL.
pub fn server_url(server: &str) -> String {
    let server = server.trim().trim_end_matches('/');
    let (scheme, rest) = match server.split_once("://") {
        Some((scheme, rest)) => (scheme.to_string(), rest),
        None => ("ws".to_string(), server),
    };
    let (host, path) = match rest.split_once('/') {
        Some((host, path)) => (host, format!("/{path}")),
        None => (rest, "/ws".to_string()),
    };
    // Add the default port unless one is given. A bracketed IPv6 address
    // only has a port after the closing bracket.
    let has_port = match host.rfind(']') {
        Some(bracket) => host[bracket..].contains(':'),
        None => host.contains(':'),
    };
    let host = if has_port || scheme == "wss" {
        host.to_string()
    } else {
        format!("{host}:{DEFAULT_PORT}")
    };
    format!("{scheme}://{host}{path}")
}

/// A conversation as people say it: "General" or "Sam".
pub fn target_name(target: &Target) -> &str {
    match target {
        Target::Channel(name) | Target::Contact(name) => name,
    }
}

/// Where our own talk turn stands.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Talk {
    Idle,
    /// Asked for the floor, waiting for the server. Audio is held meanwhile.
    Requesting,
    Talking,
    /// Let go; waiting for the encoder to hand over its last frame.
    Releasing {
        granted: bool,
    },
    /// Let go before the floor was granted, and the encoder is done: the
    /// held frames and the end of the turn go out when the grant arrives.
    Flushed,
}

/// Where a message goes, or what the connection loop should do.
enum Out {
    /// On the logged-in account connection.
    Account(Message),
    /// On the anonymous room connection, once it is admitted: held until
    /// then.
    Room(Message),
    /// On the signed-in room connection, for channels, once it is
    /// admitted: held until then.
    Channel(Message),
    /// A room request: goes on the channel connection if it is about a
    /// channel's room, and on the anonymous one otherwise.
    Request(RoomRequest),
    /// On the room connection at once: showing the pass.
    Handshake(Message),
    /// On the channel connection at once: showing the ticket.
    ChannelHandshake(Message),
    /// Open the room connection; the pass is waiting.
    ConnectRoom,
    /// Open the channel connection; the ticket is waiting.
    ConnectChannel,
}

/// The room a request is about, if any.
fn request_room(request: &RoomRequest) -> Option<&str> {
    match request {
        RoomRequest::Open { room, .. }
        | RoomRequest::Leave { room }
        | RoomRequest::Close { room }
        | RoomRequest::Fetch { room, .. }
        | RoomRequest::Create { room, .. }
        | RoomRequest::Commit { room, .. }
        | RoomRequest::Post { room, .. }
        | RoomRequest::TalkStart { room, .. }
        | RoomRequest::SetPolicy { room, .. }
        | RoomRequest::SetAdminKey { room, .. }
        | RoomRequest::Kick { room, .. }
        | RoomRequest::Watch { room, .. }
        | RoomRequest::Unwatch { room, .. } => Some(room),
        _ => None,
    }
}

fn account(msg: ClientMessage) -> Out {
    Out::Account(Message::Text(msg.to_json().into()))
}

fn room(msg: RoomRequest) -> Out {
    Out::Request(msg)
}

/// Which connection something came on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Conn {
    Account,
    Room,
}

/// Whose keys seal our turn's audio.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// The Echo contact: a key that never leaves this device.
    Echo,
    /// A room, by id.
    Room(String),
}

/// An incoming talk turn.
struct Incoming {
    from: String,
    source: Source,
    /// A verified contact whose keys changed: not played until accepted.
    held: bool,
    /// Already told the user a frame would not open.
    warned: bool,
    /// Frames played and frames that would not open, for the log.
    frames: u32,
    failed: u32,
}

/// What members post to a room, sealed with its group's keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Note {
    /// Here, with this status. `hello` asks the others to say they are
    /// here too.
    Presence {
        #[serde(default)]
        status: Status,
        #[serde(default)]
        hello: bool,
    },
    /// Sent with a request to talk, so listeners know who it is.
    Talk,
}

/// A note as sealed: its body, stamped with the time, and the sending
/// device's signature on it, so no other member can pass a note off as
/// someone else's and an old one cannot be played again later.
#[derive(Serialize, Deserialize)]
struct SignedNote {
    body: String,
    signature: String,
}

#[derive(Serialize, Deserialize)]
struct Stamped {
    /// Seconds since 1970.
    at: u64,
    #[serde(flatten)]
    note: Note,
}

/// Passes kept on the device for later room connections.
const PASS_STOCK: usize = 8;

/// How long the server keeps invitations, in days.
const INVITE_DAYS: u64 = 30;

/// How far a note's time may be from ours: clocks differ a little.
const NOTE_FRESH_SECONDS: u64 = 300;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// What the account keeps in its vault, sealed so only its devices can
/// read it: the lists and the status. The server sees only its size.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
struct Vault {
    #[serde(default)]
    channels: Vec<String>,
    #[serde(default)]
    contacts: Vec<SavedContact>,
    #[serde(default)]
    status: Status,
    /// Goes up with every save, so an older copy handed back by the server
    /// can be told from the newest.
    #[serde(default)]
    counter: u64,
    /// Admin keys of channels we are an admin of, by channel (lower case),
    /// base64.
    #[serde(default)]
    admin_keys: std::collections::BTreeMap<String, String>,
    /// The admin key trusted for each channel, public, base64: the first
    /// seen, or one it handed over to since.
    #[serde(default)]
    channel_keys: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct SavedContact {
    /// As the directory spells it.
    name: String,
    /// The identity key trusted for them, base64: the first one seen, or
    /// one accepted since.
    key: String,
    #[serde(default)]
    verified: bool,
    /// New keys seen while verified, waiting to be accepted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    new_key: Option<String>,
    /// The key of the room the two share, base64.
    room: String,
    /// We added them. False while they added us and we have not added
    /// them back.
    added: bool,
    /// When the room in `room` was settled (seconds since 1970): an
    /// invitation older than this is an old one played again.
    #[serde(default)]
    since: u64,
}

impl SavedContact {
    fn room_key(&self) -> Option<RoomKey> {
        let bytes: [u8; 32] = heimdall_proto::from_b64(&self.room)?.try_into().ok()?;
        Some(RoomKey::from_bytes(bytes))
    }

    /// The keys trusted for them. A new key waiting to be accepted is not
    /// one of them: until then their new devices stay out of the room.
    fn keys(&self) -> Vec<Vec<u8>> {
        heimdall_proto::from_b64(&self.key).into_iter().collect()
    }
}

type Edit = Box<dyn Fn(&mut Vault) + Send>;

/// A room this device follows.
struct Room {
    key: RoomKey,
    conversation: Target,
    closable: bool,
    /// The server said we are in.
    opened: bool,
    /// The room's other connections, by number, with whose they are once
    /// their presence said.
    subs: HashMap<u32, Option<String>>,
    /// A `Fetch` is out.
    fetching: bool,
    /// Changes turned away in a row; after a few, give up until something
    /// changes.
    failures: u32,
    /// [`Event::Secured`] was sent and our presence posted.
    secured: bool,
    /// The user heard about a failure already.
    warned: bool,
    /// Every member of the group checks out and is known: only then does
    /// audio go to it. A member who should not be there could otherwise
    /// listen until they are taken out.
    clean: bool,
    /// For a channel: its admin key and rules.
    channel: Option<moderation::ChannelInfo>,
}

impl Room {
    fn conversation_name(&self) -> &str {
        target_name(&self.conversation)
    }
}

/// What the directory said about an account.
struct Listing {
    name: String,
    identity: Option<IdentityInfo>,
    devices: Vec<DeviceCert>,
}

/// Turned-away changes to try again before giving up.
const MAX_GROUP_FAILURES: u32 = 5;

/// Frames held while waiting for the floor: two seconds.
const MAX_HELD: usize = 100;

/// Least time between two directory lookups of one account, unless asked.
const LOOKUP_EVERY: Duration = Duration::from_secs(30);

/// Soonest to look an account up again when a member shows keys or a
/// device the directory did not list.
const RECHECK_AFTER: Duration = Duration::from_secs(3);

/// Echo's streams are numbered by the account connection, rooms' by the
/// room connection; this bit keeps them apart for the speaker.
const ECHO_STREAM: u32 = 0x8000_0000;

/// Who is allowed in a room's group.
struct Policy {
    me: String,
    my_key: Vec<u8>,
    my_devices: HashSet<String>,
    /// For a contact's room: their address. Nobody else belongs.
    contact: Option<String>,
    pins: HashMap<String, Vec<Vec<u8>>>,
    directory: HashMap<String, (Option<Vec<u8>>, HashSet<String>)>,
    /// Addresses being looked up again because a member showed keys the
    /// directory did not have: kept, unheard, until it answers.
    refreshing: HashSet<String>,
    /// A channel's rules: who is banned, which servers' accounts may join.
    rules: Option<heimdall_proto::moderation::Policy>,
}

impl Policy {
    fn keep(&self, m: &Member) -> bool {
        if m.address == self.me {
            return m.identity_key == self.my_key && self.my_devices.contains(&m.device);
        }
        if self.contact.as_ref().is_some_and(|c| *c != m.address) {
            return false;
        }
        if self.rules.as_ref().is_some_and(|r| !r.allows(&m.address)) {
            return false;
        }
        if self.refreshing.contains(&m.address) {
            return true;
        }
        if let Some(pins) = self.pins.get(&m.address)
            && !pins.contains(&m.identity_key)
        {
            return false;
        }
        match self.directory.get(&m.address) {
            Some((key, devices)) => {
                key.as_ref() == Some(&m.identity_key) && devices.contains(&m.device)
            }
            // Not looked up yet: kept until the directory answers, but
            // the room is not clean meanwhile.
            None => true,
        }
    }

    /// Whether the directory has said who `m` is.
    fn known(&self, m: &Member) -> bool {
        m.address == self.me
            || (self.directory.contains_key(&m.address) && !self.refreshing.contains(&m.address))
    }
}

struct Session<'a, M: Mic, S: Speaker> {
    url: String,
    mic: &'a M,
    speaker: &'a mut S,
    events: &'a mut (dyn FnMut(Event) + Send),
    /// Our name as the server spells it, and our address in lower case.
    me: String,
    address: String,
    domain: String,
    talk: Talk,
    /// When we asked for the floor, to give up if no answer comes.
    asked_at: Option<tokio::time::Instant>,
    held: Vec<Vec<u8>>,
    seq: u32,
    talk_to: Option<Source>,
    my_stream: Option<u32>,
    streams: HashMap<(Conn, u32), Incoming>,
    keys: Device,
    echo: LocalKey,
    /// The account's published keys and devices.
    identity: Option<IdentityInfo>,
    devices: Vec<DeviceCert>,
    pass_keys: Vec<PassKey>,
    pass_request: Option<PassRequest>,
    pass: Option<Pass>,
    /// Passes kept for later connections ([`PASS_STOCK`]).
    spare: Vec<Pass>,
    /// The room connection's challenge, once it is in.
    challenge: Option<Vec<u8>>,
    /// The channel connection's challenge, once it is in. Channels open
    /// on a connection signed in as this account, so the server can keep
    /// banned accounts out; contacts' rooms stay on the anonymous one.
    channel_challenge: Option<Vec<u8>>,
    /// The ticket that opens the channel connection, until it is shown.
    channel_ticket: Option<Vec<u8>>,
    /// Room ids that are channels', which go on the channel connection.
    channel_ids: HashSet<String>,
    /// Waiting to be linked: our side, with the code shown.
    link: Option<Link>,
    /// Linking another device: the code typed.
    linking: Option<String>,
    vault: Vault,
    vault_version: u64,
    vault_loaded: bool,
    /// Changes not yet saved, applied again on top of what another device
    /// saved meanwhile.
    edits: Vec<Edit>,
    /// How many of `edits` the save on its way holds.
    saving: Option<usize>,
    rooms: HashMap<String, Room>,
    statuses: HashMap<String, Status>,
    /// Contacts seen online, to say when that changes.
    online: HashSet<String>,
    directory: HashMap<String, Listing>,
    looked_up: HashMap<String, Instant>,
    /// Accounts being added, waiting for the directory.
    adding: HashSet<String>,
    /// Channel lookups: query to whether it was to create the channel.
    channel_asks: HashMap<String, bool>,
    /// Admin keys of channels asked to be made, until the server answers.
    creating: HashMap<String, heimdall_e2ee::ChannelAdmin>,
    /// Channel rule changes this device made that the server has not
    /// taken yet, by room.
    pending_rules: HashMap<String, moderation::PendingRules>,
    /// Only this conversation is heard, while set.
    solo: Option<Target>,
    inbox: Vec<InboxItem>,
    /// Invitations waiting for the directory to confirm their sender.
    invites: Vec<(i64, Invite)>,
    /// We made the account's keys and wait for the server to take them:
    /// another new device may have set the account up first.
    provisional: bool,
    /// The sealed lists last sent, kept on this device once saved.
    sent_vault: Option<Vec<u8>>,
    /// A recovery key typed in, waiting for the server's sealed copy.
    recovering: Option<String>,
    /// See [`Policy::refreshing`].
    refreshing: HashSet<String>,
    /// Told the user a request waits for the room connection.
    waiting_said: bool,
    /// Logged out for good: delete the keys when the session ends.
    wipe: bool,
    /// Set to end the session, with the reason.
    end: Option<String>,
}

/// Logs in and runs until the connection closes or the UI quits.
pub async fn run<M: Mic, S: Speaker>(
    login: Login,
    mic: &M,
    mut packets: UnboundedReceiver<Vec<u8>>,
    speaker: &mut S,
    mut commands: UnboundedReceiver<Command>,
    events: &mut (dyn FnMut(Event) + Send),
) {
    let reason = match session(login, mic, &mut packets, speaker, &mut commands, events).await {
        Ok(reason) => reason,
        Err(e) => {
            tracing::warn!("session ended: {e:#}");
            format!("{e:#}")
        }
    };
    tracing::info!("closed: {reason}");
    events(Event::Closed(reason));
}

type WsStream =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

/// How long to wait for the server to give us the floor.
const FLOOR_WAIT: Duration = Duration::from_secs(5);

/// Sleeps until `at`, or forever without one.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// The next message on the room connection, or never if there is none.
async fn next_room(
    rx: &mut Option<futures_util::stream::SplitStream<WsStream>>,
) -> Option<Result<Message, tokio_tungstenite::tungstenite::Error>> {
    match rx {
        Some(rx) => rx.next().await,
        None => std::future::pending().await,
    }
}

async fn session<M: Mic, S: Speaker>(
    login: Login,
    mic: &M,
    packets: &mut UnboundedReceiver<Vec<u8>>,
    speaker: &mut S,
    commands: &mut UnboundedReceiver<Command>,
    events: &mut (dyn FnMut(Event) + Send),
) -> anyhow::Result<String> {
    let url = connect_url(&login, events).await?;
    tracing::info!(key_store = ?login.key_store, username = %login.username, "opening keys");
    let mut keys = Device::open(login.key_store.as_deref())
        .await
        .context("Could not open this device's encryption keys")?;
    tracing::info!(
        device = keys.id(),
        bound_to = keys.address(),
        has_secret = keys.secret().is_some(),
        "keys opened"
    );
    // Passes left over from earlier: one of them opens the room
    // connection, so the pass shown was not handed out just before.
    let spare: Vec<Pass> = keys
        .recall("passes")
        .await?
        .and_then(|j| serde_json::from_str(&j).ok())
        .unwrap_or_default();
    let echo = LocalKey::new()?;
    tracing::info!("connecting to {url}");
    let (ws, _) = tokio_tungstenite::connect_async(&url)
        .await
        .with_context(|| format!("Could not connect to {url}"))?;
    let (mut acc_tx, mut acc_rx) = ws.split();
    let mut room_tx: Option<futures_util::stream::SplitSink<WsStream, Message>> = None;
    let mut room_rx = None;
    // Room requests made before the room connection is admitted.
    let mut room_queue: Vec<Message> = Vec::new();
    let mut chan_tx: Option<futures_util::stream::SplitSink<WsStream, Message>> = None;
    let mut chan_rx = None;
    let mut chan_queue: Vec<Message> = Vec::new();

    let device = login.remember_as.clone();
    let key_device = Some(keys.id().to_string());
    let first = match login.secret {
        Secret::Password(password) => ClientMessage::Login {
            username: login.username,
            password,
            protocol: PROTOCOL_VERSION,
            device,
            key_device,
        },
        Secret::Token(token) => ClientMessage::TokenLogin {
            token,
            protocol: PROTOCOL_VERSION,
            device,
            key_device,
        },
    };
    acc_tx.send(Message::Text(first.to_json().into())).await?;

    let mut s = Session {
        url: url.clone(),
        mic,
        speaker,
        events,
        me: String::new(),
        address: String::new(),
        domain: String::new(),
        talk: Talk::Idle,
        asked_at: None,
        held: Vec::new(),
        seq: 0,
        talk_to: None,
        my_stream: None,
        streams: HashMap::new(),
        keys,
        echo,
        identity: None,
        devices: Vec::new(),
        pass_keys: Vec::new(),
        pass_request: None,
        pass: None,
        spare,
        challenge: None,
        channel_challenge: None,
        channel_ticket: None,
        channel_ids: HashSet::new(),
        link: None,
        linking: None,
        vault: Vault::default(),
        vault_version: 0,
        vault_loaded: false,
        edits: Vec::new(),
        saving: None,
        rooms: HashMap::new(),
        statuses: HashMap::new(),
        online: HashSet::new(),
        directory: HashMap::new(),
        looked_up: HashMap::new(),
        adding: HashSet::new(),
        channel_asks: HashMap::new(),
        creating: HashMap::new(),
        pending_rules: HashMap::new(),
        solo: None,
        inbox: Vec::new(),
        invites: Vec::new(),
        provisional: false,
        sent_vault: None,
        recovering: None,
        refreshing: HashSet::new(),
        waiting_said: false,
        wipe: false,
        end: None,
    };

    loop {
        let floor_deadline = s.floor_deadline();
        let out = tokio::select! {
            _ = sleep_until(floor_deadline) => {
                s.floor_timeout();
                Vec::new()
            }

            msg = acc_rx.next() => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => return Ok(format!("Connection lost: {e}")),
                    None => return Ok("The server closed the connection.".into()),
                };
                match msg {
                    Message::Text(t) => {
                        let Ok(event) = ServerMessage::from_json(t.as_str()) else {
                            s.say("Got a message from the server that this version does not understand.");
                            continue;
                        };
                        if let ServerMessage::Error { message } = &event
                            && s.me.is_empty()
                        {
                            // Refused at login.
                            (s.events)(Event::LoginRefused);
                            return Ok(message.clone());
                        }
                        s.server_message(event).await?
                    }
                    Message::Binary(bytes) => {
                        s.audio_in(Conn::Account, &bytes);
                        Vec::new()
                    }
                    Message::Close(_) => return Ok("The server closed the connection.".into()),
                    _ => Vec::new(),
                }
            }

            msg = next_room(&mut room_rx) => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => return Ok(format!("Connection lost: {e}")),
                    None => return Ok("The server closed the connection for conversations.".into()),
                };
                match msg {
                    Message::Text(t) => match RoomEvent::from_json(t.as_str()) {
                        Ok(event) => s.room_event(event),
                        Err(_) => {
                            s.say("Got a message from the server that this version does not understand.");
                            Vec::new()
                        }
                    },
                    Message::Binary(bytes) => {
                        s.audio_in(Conn::Room, &bytes);
                        Vec::new()
                    }
                    Message::Close(_) => return Ok("The server closed the connection for conversations.".into()),
                    _ => Vec::new(),
                }
            }

            msg = next_room(&mut chan_rx) => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => return Ok(format!("Connection lost: {e}")),
                    None => return Ok("The server closed the connection for channels.".into()),
                };
                match msg {
                    Message::Text(t) => match RoomEvent::from_json(t.as_str()) {
                        Ok(event) => s.channel_event(event),
                        Err(_) => {
                            s.say("Got a message from the server that this version does not understand.");
                            Vec::new()
                        }
                    },
                    // Stream numbers are the server's for both room
                    // connections, so they never clash.
                    Message::Binary(bytes) => {
                        s.audio_in(Conn::Room, &bytes);
                        Vec::new()
                    }
                    Message::Close(_) => return Ok("The server closed the connection for channels.".into()),
                    _ => Vec::new(),
                }
            }

            packet = packets.recv() => {
                let Some(packet) = packet else { return Ok("The microphone stopped.".into()) };
                s.mic_packet(packet)
            }

            command = commands.recv() => {
                match command {
                    None | Some(Command::Quit) => break,
                    Some(command) => s.command(command).await?,
                }
            }
        };
        for o in out {
            let o = match o {
                Out::Request(request) => {
                    let channel = request_room(&request).is_some_and(|r| s.channel_ids.contains(r));
                    let m = Message::Text(request.to_json().into());
                    if channel {
                        Out::Channel(m)
                    } else {
                        Out::Room(m)
                    }
                }
                o => o,
            };
            match o {
                Out::Request(_) => unreachable!("routed above"),
                Out::Account(m) => acc_tx.send(m).await?,
                Out::Channel(m) => match &mut chan_tx {
                    Some(tx) if s.channel_challenge.is_some() => tx.send(m).await?,
                    _ => chan_queue.push(m),
                },
                Out::ChannelHandshake(m) => {
                    if let Some(tx) = &mut chan_tx {
                        tx.send(m).await?;
                    }
                }
                Out::ConnectChannel => {
                    if chan_tx.is_some() {
                        continue;
                    }
                    let (ws, _) = tokio::time::timeout(
                        Duration::from_secs(15),
                        tokio_tungstenite::connect_async(&url),
                    )
                    .await
                    .map_err(|_| anyhow::anyhow!("timed out"))
                    .and_then(|r| r.map_err(Into::into))
                    .with_context(|| format!("Could not connect to {url} for channels"))?;
                    let (mut tx, rx) = ws.split();
                    let hello = RoomRequest::Hello {
                        protocol: PROTOCOL_VERSION,
                    };
                    tx.send(Message::Text(hello.to_json().into())).await?;
                    tracing::info!("channel connection opened");
                    chan_tx = Some(tx);
                    chan_rx = Some(rx);
                }
                Out::Room(m) => match &mut room_tx {
                    Some(tx) if s.challenge.is_some() => tx.send(m).await?,
                    _ => room_queue.push(m),
                },
                Out::Handshake(m) => {
                    if let Some(tx) = &mut room_tx {
                        tx.send(m).await?;
                    }
                }
                Out::ConnectRoom => {
                    if room_tx.is_some() {
                        continue;
                    }
                    let (ws, _) = tokio::time::timeout(
                        Duration::from_secs(15),
                        tokio_tungstenite::connect_async(&url),
                    )
                    .await
                    .map_err(|_| anyhow::anyhow!("timed out"))
                    .and_then(|r| r.map_err(Into::into))
                    .with_context(|| format!("Could not connect to {url} for conversations"))?;
                    let (mut tx, rx) = ws.split();
                    let hello = RoomRequest::Hello {
                        protocol: PROTOCOL_VERSION,
                    };
                    tx.send(Message::Text(hello.to_json().into())).await?;
                    tracing::info!("room connection opened");
                    room_tx = Some(tx);
                    room_rx = Some(rx);
                }
            }
        }
        if s.challenge.is_some()
            && let Some(tx) = &mut room_tx
        {
            for m in room_queue.drain(..) {
                tx.send(m).await?;
            }
        }
        if s.channel_challenge.is_some()
            && let Some(tx) = &mut chan_tx
        {
            for m in chan_queue.drain(..) {
                tx.send(m).await?;
            }
        }
        if let Some(reason) = s.end.take() {
            return Ok(reason);
        }
    }

    let _ = acc_tx.send(Message::Close(None)).await;
    if let Some(tx) = &mut room_tx {
        let _ = tx.send(Message::Close(None)).await;
    }
    if let Some(tx) = &mut chan_tx {
        let _ = tx.send(Message::Close(None)).await;
    }
    if s.wipe {
        // Logged out for good: this install's keys go too.
        s.keys
            .destroy()
            .await
            .context("Deleting this device's encryption keys")?;
    }
    Ok("Logged out.".into())
}

/// The local part of an address, for when nothing better is known.
fn local_part(address: &str) -> &str {
    address.split('@').next().unwrap_or(address)
}

/// Eight digits as people read them: 1234 5678.
fn spaced(code: &str) -> String {
    let (a, b) = code.split_at(code.len() / 2);
    format!("{a} {b}")
}

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::debug!("said: {text}");
        (self.events)(Event::Say(text));
    }

    fn emit(&mut self, event: Event) {
        (self.events)(event);
    }

    fn contact(&self, name: &str) -> Option<&SavedContact> {
        self.vault
            .contacts
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name.trim()))
    }

    fn contact_address(&self, name: &str) -> String {
        format!("{}@{}", name.trim().to_lowercase(), self.domain)
    }

    /// How to call someone: their contact name, the directory's spelling,
    /// or the start of their address.
    fn display(&self, address: &str) -> String {
        let address = address.to_lowercase();
        if let Some(c) = self
            .vault
            .contacts
            .iter()
            .find(|c| self.contact_address(&c.name) == address)
        {
            return c.name.clone();
        }
        if let Some(l) = self.directory.get(&address) {
            return l.name.clone();
        }
        local_part(&address).to_string()
    }

    // --- the lists --------------------------------------------------------

    /// Whether a contact's device is in our shared room: they added us back.
    fn mutual(&mut self, c: &SavedContact) -> bool {
        let address = self.contact_address(&c.name);
        let Some(id) = c.room_key().map(|k| k.id()) else {
            return false;
        };
        self.keys.members(&id).iter().any(|m| m.address == address)
    }

    fn here(&self, id: &str) -> HashSet<String> {
        self.rooms
            .get(id)
            .map(|r| r.subs.values().flatten().cloned().collect())
            .unwrap_or_default()
    }

    fn lists_changed(&mut self) {
        let channels = self
            .vault
            .channels
            .iter()
            .map(|name| {
                let id = RoomKey::for_channel(name, &self.domain).id();
                let others = self
                    .here(&id)
                    .iter()
                    .filter(|a| **a != self.address)
                    .count();
                ChannelInfo {
                    name: name.clone(),
                    online: others as u32 + 1,
                }
            })
            .collect();
        let mut contacts = vec![ContactInfo {
            name: ECHO.into(),
            online: true,
            mutual: true,
            status: Status::default(),
            verified: false,
        }];
        for c in self.vault.contacts.clone().into_iter().filter(|c| c.added) {
            let address = self.contact_address(&c.name);
            let online = c
                .room_key()
                .is_some_and(|k| self.here(&k.id()).contains(&address));
            contacts.push(ContactInfo {
                name: c.name.clone(),
                online,
                mutual: self.mutual(&c),
                status: if online {
                    self.statuses.get(&address).cloned().unwrap_or_default()
                } else {
                    Status::default()
                },
                verified: c.verified,
            });
        }
        self.emit(Event::Lists { channels, contacts });
    }

    /// Says when contacts come online or go.
    fn presence_changed(&mut self) {
        for c in self.vault.contacts.clone().into_iter().filter(|c| c.added) {
            let address = self.contact_address(&c.name);
            let online = c
                .room_key()
                .is_some_and(|k| self.here(&k.id()).contains(&address));
            if online && self.online.insert(address.clone()) {
                let status = self.statuses.get(&address).cloned().unwrap_or_default();
                if status.availability == Availability::Available && status.message.is_empty() {
                    self.say(format!("{} is online.", c.name));
                } else {
                    self.say(format!("{} is {}.", c.name, describe_status(&status)));
                }
            } else if !online && self.online.remove(&address) {
                self.say(format!("{} is offline.", c.name));
            }
        }
        self.lists_changed();
    }

    // --- the vault --------------------------------------------------------

    /// Changes the vault here and saves it.
    fn edit(&mut self, f: impl Fn(&mut Vault) + Send + 'static) -> Vec<Out> {
        f(&mut self.vault);
        self.edits.push(Box::new(f));
        let mut out = self.save_vault();
        out.extend(self.vault_changed());
        out
    }

    fn save_vault(&mut self) -> Vec<Out> {
        if self.saving.is_some() || self.edits.is_empty() || !self.vault_loaded {
            return Vec::new();
        }
        let Some(secret) = self.keys.secret() else {
            return Vec::new();
        };
        self.vault.counter += 1;
        let Ok(plain) = serde_json::to_vec(&self.vault) else {
            return Vec::new();
        };
        let data = secret.seal_vault(&plain);
        self.saving = Some(self.edits.len());
        self.sent_vault = Some(data.clone());
        vec![account(ClientMessage::VaultPut {
            version: self.vault_version,
            data,
        })]
    }

    /// What another device saved, or what was there when ours was turned
    /// away: our unsaved changes go on top of it.
    async fn got_vault(&mut self, version: u64, data: Option<Vec<u8>>) -> anyhow::Result<Vec<Out>> {
        self.vault_version = version;
        self.saving = None;
        self.sent_vault = None;
        let open = |s: &Self, sealed: &[u8]| -> Option<Vault> {
            let plain = s.keys.secret()?.open_vault(sealed).ok()?;
            serde_json::from_slice(&plain).ok()
        };
        // This device's copy of the newest lists it saw.
        let local = self
            .keys
            .recall("vault")
            .await?
            .and_then(|b| heimdall_proto::from_b64(&b))
            .and_then(|sealed| open(self, &sealed).map(|v| (v, sealed)));
        let server = data.as_ref().map(|sealed| (open(self, sealed), sealed));
        let mut overwrite = false;
        let mut vault = match (server, local) {
            // The server's copy is as new as ours, or newer.
            (Some((Some(theirs), sealed)), local)
                if local
                    .as_ref()
                    .is_none_or(|(l, _)| theirs.counter >= l.counter) =>
            {
                self.keys
                    .remember("vault", &heimdall_proto::to_b64(sealed))
                    .await?;
                theirs
            }
            // Missing, older or unreadable while ours opens: the server
            // lost it or is handing back an old copy. Ours wins.
            (_, Some((ours, _))) => {
                tracing::warn!("the server's copy of the lists is older or missing");
                self.say("The server gave back an older copy of your lists, or none. Using this device's copy.");
                overwrite = true;
                ours
            }
            (None, None) => Vault::default(),
            (Some(_), None) => {
                self.say("Your saved lists were sealed with keys this account no longer has, so they start empty.");
                overwrite = true;
                Vault::default()
            }
        };
        for edit in &self.edits {
            edit(&mut vault);
        }
        let status_changed = vault.status != self.vault.status;
        let first = !self.vault_loaded;
        self.vault = vault;
        self.vault_loaded = true;
        if overwrite {
            self.edits.push(Box::new(|_| {}));
        }
        let mut out = self.save_vault();
        out.extend(self.vault_changed());
        if status_changed {
            let status = self.vault.status.clone();
            self.emit(Event::OwnStatus(status));
            out.extend(self.announce_all(false));
        }
        if first {
            out.extend(self.process_inbox());
            out.extend(self.lookup_contacts());
        }
        Ok(out)
    }

    /// The vault changed: follow its rooms and show its lists.
    fn vault_changed(&mut self) -> Vec<Out> {
        let out = self.sync_rooms();
        self.presence_changed();
        out
    }

    // --- rooms --------------------------------------------------------------

    /// The rooms to follow: every channel, and contacts we added.
    fn wanted(&self) -> Vec<(RoomKey, Target, bool)> {
        let mut want: Vec<(RoomKey, Target, bool)> = self
            .vault
            .channels
            .iter()
            .map(|name| {
                (
                    RoomKey::for_channel(name, &self.domain),
                    Target::Channel(name.clone()),
                    false,
                )
            })
            .collect();
        for c in self.vault.contacts.iter().filter(|c| c.added) {
            if let Some(key) = c.room_key() {
                want.push((key, Target::Contact(c.name.clone()), true));
            }
        }
        want
    }

    fn sync_rooms(&mut self) -> Vec<Out> {
        if !self.vault_loaded {
            return Vec::new();
        }
        let want = self.wanted();
        let ids: HashSet<String> = want.iter().map(|(k, _, _)| k.id()).collect();
        let gone: Vec<String> = self
            .rooms
            .keys()
            .filter(|id| !ids.contains(*id))
            .cloned()
            .collect();
        let mut out = Vec::new();
        for id in gone {
            self.rooms.remove(&id);
            self.keys.forget(&id);
            out.push(room(RoomRequest::Leave { room: id }));
        }
        for (key, conversation, closable) in want {
            let id = key.id();
            if let Some(r) = self.rooms.get_mut(&id) {
                // A channel's spelling, or a contact's name, may change.
                r.conversation = conversation;
                continue;
            }
            if matches!(conversation, Target::Channel(_)) {
                self.channel_ids.insert(id.clone());
            }
            self.rooms.insert(
                id.clone(),
                Room {
                    key,
                    conversation,
                    closable,
                    opened: false,
                    subs: HashMap::new(),
                    fetching: false,
                    failures: 0,
                    secured: false,
                    warned: false,
                    clean: false,
                    channel: None,
                },
            );
            out.extend(self.open_room(&id));
        }
        out
    }

    fn open_room(&self, id: &str) -> Option<Out> {
        let challenge = if self.channel_ids.contains(id) {
            self.channel_challenge.as_ref()?
        } else {
            self.challenge.as_ref()?
        };
        let r = self.rooms.get(id)?;
        Some(room(RoomRequest::Open {
            room: id.to_string(),
            auth_key: r.key.auth_key(),
            proof: r.key.prove(challenge),
            watch: None,
        }))
    }

    /// The room of a conversation in our lists.
    fn room_of(&self, target: &Target) -> Option<String> {
        self.rooms
            .iter()
            .find(|(_, r)| r.conversation == *target)
            .map(|(id, _)| id.clone())
    }

    fn room_name(&self, id: &str) -> String {
        self.rooms
            .get(id)
            .map(|r| target_name(&r.conversation).to_string())
            .unwrap_or_default()
    }

    /// Asks the server where a room's group stands.
    fn fetch(&mut self, id: &str) -> Option<Out> {
        if self.keys.is_waiting(id) {
            return None;
        }
        let from_epoch = self.keys.epoch(id);
        let r = self.rooms.get_mut(id)?;
        if r.fetching || !r.opened {
            return None;
        }
        r.fetching = true;
        Some(room(RoomRequest::Fetch {
            room: id.to_string(),
            from_epoch,
        }))
    }

    /// Tells the user once that a conversation's encryption is stuck.
    fn group_failed(&mut self, id: &str, why: impl std::fmt::Display) {
        let Some(r) = self.rooms.get_mut(id) else {
            return;
        };
        if !std::mem::replace(&mut r.warned, true) {
            let name = target_name(&r.conversation).to_string();
            self.say(format!("Could not set up encryption for {name}: {why}."));
        }
    }

    fn commit_message(id: &str, c: heimdall_e2ee::Commit) -> Out {
        room(RoomRequest::Commit {
            room: id.to_string(),
            epoch: c.epoch,
            commit: c.commit,
            group_info: c.group_info,
        })
    }

    fn policy(&self, id: &str) -> Policy {
        let mut pins: HashMap<String, Vec<Vec<u8>>> = HashMap::new();
        for c in &self.vault.contacts {
            pins.insert(self.contact_address(&c.name), c.keys());
        }
        let contact = self.rooms.get(id).and_then(|r| match &r.conversation {
            Target::Contact(name) => Some(self.contact_address(name)),
            Target::Channel(_) => None,
        });
        Policy {
            me: self.address.clone(),
            my_key: self
                .identity
                .as_ref()
                .map(|i| i.identity_key.clone())
                .unwrap_or_default(),
            my_devices: self.devices.iter().map(|d| d.device.clone()).collect(),
            contact,
            pins,
            refreshing: self.refreshing.clone(),
            rules: self.channel_rules(id),
            directory: self
                .directory
                .iter()
                .map(|(address, l)| {
                    let key = l.identity.as_ref().map(|i| i.identity_key.clone());
                    (
                        address.clone(),
                        (key, l.devices.iter().map(|d| d.device.clone()).collect()),
                    )
                })
                .collect(),
        }
    }

    /// Takes members out of a room's group who should not be there.
    fn tidy(&mut self, id: &str) -> Vec<Out> {
        let (out, clean) = self.tidy_room(id);
        if let Some(r) = self.rooms.get_mut(id)
            && r.clean != clean
        {
            tracing::debug!(room = %r.conversation_name(), clean, "room membership checked");
            r.clean = clean;
        }
        out
    }

    /// Takes out who should not be there; also says whether everyone left
    /// checks out.
    fn tidy_room(&mut self, id: &str) -> (Vec<Out>, bool) {
        if !self.keys.is_ready(id) || self.keys.is_waiting(id) {
            return (Vec::new(), false);
        }
        let Some(key) = self.rooms.get(id).map(|r| r.key.clone()) else {
            return (Vec::new(), false);
        };
        let policy = self.policy(id);
        match self.keys.tidy(&key, &|m| policy.keep(m)) {
            Ok(Some(c)) => (vec![Self::commit_message(id, c)], false),
            Ok(None) => {
                let members = self.keys.members(id);
                let clean = !members.is_empty() && members.iter().all(|m| policy.known(m));
                (Vec::new(), clean)
            }
            Err(e) => {
                self.group_failed(id, e);
                (Vec::new(), false)
            }
        }
    }

    /// Whether audio may go to the room now.
    fn room_clean(&self, id: &str) -> bool {
        self.rooms.get(id).is_some_and(|r| r.clean)
    }

    fn tidy_all(&mut self) -> Vec<Out> {
        let ids: Vec<String> = self.rooms.keys().cloned().collect();
        ids.iter().flat_map(|id| self.tidy(id)).collect()
    }

    /// The group is current: the first time, say so and tell the room we
    /// are here; then take out who does not belong, and look up whoever is
    /// new.
    fn in_sync(&mut self, id: &str) -> Vec<Out> {
        let ready = self.keys.is_ready(id);
        let Some(r) = self.rooms.get_mut(id) else {
            return Vec::new();
        };
        r.failures = 0;
        r.warned = false;
        let newly = ready && !std::mem::replace(&mut r.secured, true);
        let conversation = r.conversation.clone();
        let mut out = Vec::new();
        if newly {
            self.emit(Event::Secured(conversation));
            out.extend(self.announce(id, None, true));
            self.lists_changed();
        }
        let members = self.keys.members(id);
        let unknown: HashSet<String> = members
            .iter()
            .map(|m| m.address.clone())
            .filter(|a| *a != self.address && !self.directory.contains_key(a))
            .collect();
        for address in unknown {
            out.extend(self.lookup(&address, false));
        }
        // Members whose keys or devices the directory did not list: their
        // account may have changed since we looked. Ask again, at most
        // every few seconds, before deciding.
        let changed: HashSet<String> = members
            .iter()
            .filter(|m| m.address != self.address)
            .filter(|m| {
                self.directory.get(&m.address).is_some_and(|l| {
                    l.identity.as_ref().map(|i| &i.identity_key) != Some(&m.identity_key)
                        || !l.devices.iter().any(|d| d.device == m.device)
                })
            })
            .map(|m| m.address.clone())
            .collect();
        for address in changed {
            let recent = self
                .looked_up
                .get(&address)
                .is_some_and(|at| at.elapsed() < RECHECK_AFTER);
            if !recent && self.refreshing.insert(address.clone()) {
                out.extend(self.lookup(&address, true));
            }
        }
        out.extend(self.tidy(id));
        out
    }

    fn room_state(
        &mut self,
        id: String,
        epoch: Option<u64>,
        commits: Vec<RoomCommit>,
        group_info: Option<Vec<u8>>,
    ) -> Vec<Out> {
        let Some(r) = self.rooms.get_mut(&id) else {
            return Vec::new();
        };
        r.fetching = false;
        let (key, closable) = (r.key.clone(), r.closable);
        if self.keys.is_waiting(&id) {
            return Vec::new();
        }
        let Some(epoch) = epoch else {
            // Nobody has started this room's group yet.
            return match self.keys.create(&key) {
                Ok(info) => vec![room(RoomRequest::Create {
                    room: id,
                    group_info: info,
                    closable,
                })],
                Err(e) => {
                    self.group_failed(&id, e);
                    Vec::new()
                }
            };
        };
        if group_info.is_none()
            && let Some(local) = self.keys.epoch(&id)
            && local <= epoch
        {
            let mut caught_up = true;
            for c in commits {
                if !matches!(
                    self.keys.apply(&key, c.epoch, &c.commit),
                    Ok(Applied::Merged | Applied::Stale)
                ) {
                    caught_up = false;
                    break;
                }
            }
            if caught_up && self.keys.epoch(&id) == Some(epoch) {
                let out = self.in_sync(&id);
                self.lists_changed();
                return out;
            }
            // Could not follow along: join afresh.
            self.keys.forget(&id);
            return self.fetch(&id).into_iter().collect();
        }
        let Some(info) = group_info else {
            self.keys.forget(&id);
            return self.fetch(&id).into_iter().collect();
        };
        match self.keys.join(&key, epoch, &info) {
            Ok(c) => vec![Self::commit_message(&id, c)],
            Err(e) => {
                self.group_failed(&id, e);
                Vec::new()
            }
        }
    }

    fn room_accepted(&mut self, id: String, epoch: u64) -> Vec<Out> {
        if !self.rooms.contains_key(&id) {
            return Vec::new();
        }
        match self.keys.accepted(&id, epoch) {
            Ok(()) => self.in_sync(&id),
            Err(_) => {
                self.keys.forget(&id);
                self.fetch(&id).into_iter().collect()
            }
        }
    }

    fn room_rejected(&mut self, id: String, reason: String) -> Vec<Out> {
        self.keys.rejected(&id);
        let Some(r) = self.rooms.get_mut(&id) else {
            return Vec::new();
        };
        r.fetching = false;
        r.failures += 1;
        if r.failures > MAX_GROUP_FAILURES {
            self.group_failed(&id, reason);
            return Vec::new();
        }
        // Usually someone else's change came first: catch up and retry.
        self.fetch(&id).into_iter().collect()
    }

    fn room_committed(&mut self, id: String, epoch: u64, commit: Vec<u8>) -> Vec<Out> {
        let Some(key) = self.rooms.get(&id).map(|r| r.key.clone()) else {
            return Vec::new();
        };
        let out = match self.keys.apply(&key, epoch, &commit) {
            Ok(Applied::Merged) => self.in_sync(&id),
            Ok(Applied::Stale) => Vec::new(),
            Ok(Applied::Behind | Applied::NotInGroup | Applied::Removed) => {
                if let Some(r) = self.rooms.get_mut(&id) {
                    r.secured = false;
                }
                self.fetch(&id).into_iter().collect()
            }
            Err(e) => {
                let name = self.room_name(&id);
                self.say(format!(
                    "A change to the encryption of {name} did not check out, so this device joins it afresh: {e}."
                ));
                self.keys.forget(&id);
                self.fetch(&id).into_iter().collect()
            }
        };
        // Someone may have joined or left the group.
        self.lists_changed();
        out
    }

    // --- presence and notes -------------------------------------------------

    /// Seals a note for a room.
    fn seal(&mut self, id: &str, note: &Note) -> Option<Vec<u8>> {
        let body = serde_json::to_string(&Stamped {
            at: unix_now(),
            note: note.clone(),
        })
        .ok()?;
        let signature = heimdall_proto::to_b64(&self.keys.sign(id, body.as_bytes()));
        let plain = serde_json::to_vec(&SignedNote { body, signature }).ok()?;
        self.keys.encrypt(id, &plain).ok()
    }

    /// Opens a note from a room: who sent it, signed by their device and
    /// fresh, or `None`.
    fn open_note(&mut self, id: &str, sealed: &[u8]) -> Option<(Note, Member)> {
        let (plain, member) = self.keys.decrypt(id, sealed).ok()?;
        let member = member?;
        let signed: SignedNote = serde_json::from_slice(&plain).ok()?;
        let signature = heimdall_proto::from_b64(&signed.signature)?;
        if !member.verify(id, signed.body.as_bytes(), &signature) {
            tracing::warn!("a note whose signature does not match its sender");
            return None;
        }
        let stamped: Stamped = serde_json::from_str(&signed.body).ok()?;
        if stamped.at.abs_diff(unix_now()) > NOTE_FRESH_SECONDS {
            tracing::warn!(at = stamped.at, "a stale note, perhaps replayed");
            return None;
        }
        Some((stamped.note, member))
    }

    /// Tells a room, or one connection in it, that we are here.
    fn announce(&mut self, id: &str, to: Option<u32>, hello: bool) -> Option<Out> {
        if !self.keys.is_ready(id) {
            return None;
        }
        let note = Note::Presence {
            status: self.vault.status.clone(),
            hello,
        };
        let data = self.seal(id, &note)?;
        Some(room(RoomRequest::Post {
            room: id.to_string(),
            to,
            data,
        }))
    }

    fn announce_all(&mut self, hello: bool) -> Vec<Out> {
        let ids: Vec<String> = self.rooms.keys().cloned().collect();
        ids.iter()
            .filter_map(|id| self.announce(id, None, hello))
            .collect()
    }

    fn posted(&mut self, id: String, from: u32, data: Vec<u8>) -> Vec<Out> {
        let Some((note, member)) = self.open_note(&id, &data) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Note::Presence { status, hello } = note {
            let Some(r) = self.rooms.get_mut(&id) else {
                return out;
            };
            r.subs.insert(from, Some(member.address.clone()));
            if member.address != self.address {
                self.statuses.insert(member.address.clone(), status);
            }
            if hello {
                out.extend(self.announce(&id, Some(from), false));
            }
            if !self.directory.contains_key(&member.address) && member.address != self.address {
                out.extend(self.lookup(&member.address, false));
            }
            self.presence_changed();
        }
        out
    }

    /// Who sealed a note, by name, if anyone we know.
    fn note_sender(&mut self, id: &str, note: &[u8]) -> Option<String> {
        let (note, member) = self.open_note(id, note)?;
        matches!(note, Note::Talk).then(|| self.display(&member.address))
    }

    // --- the directory, contacts and invitations --------------------------

    /// Asks the directory about an account, unless it was asked lately.
    fn lookup(&mut self, address: &str, force: bool) -> Option<Out> {
        let address = address.to_lowercase();
        if !force
            && self
                .looked_up
                .get(&address)
                .is_some_and(|at| at.elapsed() < LOOKUP_EVERY)
        {
            return None;
        }
        self.looked_up.insert(address.clone(), Instant::now());
        Some(room(RoomRequest::Directory { name: address }))
    }

    /// Looks up every contact, to notice keys and devices that changed.
    fn lookup_contacts(&mut self) -> Vec<Out> {
        let addresses: Vec<String> = self
            .vault
            .contacts
            .iter()
            .map(|c| self.contact_address(&c.name))
            .collect();
        addresses
            .iter()
            .filter_map(|a| self.lookup(a, false))
            .collect()
    }

    /// A contact's device came or went: their devices or keys may have
    /// changed.
    fn check_contact_of(&mut self, id: &str) -> Option<Out> {
        let Some(Target::Contact(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return None;
        };
        let address = self.contact_address(&name);
        // A contact's room has few connections, so asking each time is
        // cheap, and a key change is noticed at once.
        self.lookup(&address, true)
    }

    fn directory_entry(
        &mut self,
        name: String,
        identity: Option<IdentityInfo>,
        devices: Vec<DeviceCert>,
    ) -> Vec<Out> {
        let address = self.contact_address(&name);
        self.refreshing.remove(&address);
        let listing = Listing {
            name: name.clone(),
            identity: identity.filter(IdentityInfo::verify),
            devices,
        };
        // Only certificates the account's key signed count.
        let key = listing.identity.as_ref().map(|i| i.identity_key.clone());
        let devices = listing
            .devices
            .into_iter()
            .filter(|d| key.as_ref().is_some_and(|k| d.verify(k)) && d.address == address)
            .collect();
        self.directory
            .insert(address.clone(), Listing { devices, ..listing });

        let mut out = Vec::new();
        if self.adding.remove(&address) {
            out.extend(self.finish_add(&address));
        }
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.invites)
            .into_iter()
            .partition(|(_, i)| i.from.eq_ignore_ascii_case(&address));
        self.invites = rest;
        for (id, invite) in mine {
            out.extend(self.invitation(id, invite));
        }
        if let Some(key) = key {
            out.extend(self.check_keys(&address, key));
        }
        out.extend(self.tidy_all());
        out
    }

    /// Compares an account's published key with the one trusted for them.
    fn check_keys(&mut self, address: &str, key: Vec<u8>) -> Vec<Out> {
        let Some(c) = self
            .vault
            .contacts
            .iter()
            .find(|c| self.contact_address(&c.name) == address)
            .cloned()
        else {
            return Vec::new();
        };
        let new_key = heimdall_proto::to_b64(&key);
        if c.keys().contains(&key) || c.new_key.as_ref() == Some(&new_key) {
            return Vec::new();
        }
        let name = c.name.clone();
        if c.verified {
            self.say(format!(
                "Warning: {name}'s keys changed since you verified them. Their audio is held until you accept the new keys. Compare safety words with {name} first, in person or by phone."
            ));
            self.emit(Event::KeysChanged {
                contact: name.clone(),
                verified: true,
            });
            self.edit(move |v| {
                if let Some(c) = v.contacts.iter_mut().find(|c| c.name == name) {
                    c.new_key = Some(new_key.clone());
                }
            })
        } else {
            self.say(format!(
                "{name}'s keys changed, perhaps because they set up the app again. Compare safety words with them if you want to be sure."
            ));
            self.emit(Event::KeysChanged {
                contact: name.clone(),
                verified: false,
            });
            self.edit(move |v| {
                if let Some(c) = v.contacts.iter_mut().find(|c| c.name == name) {
                    c.key = new_key.clone();
                }
            })
        }
    }

    fn add_contact(&mut self, name: &str) -> Vec<Out> {
        let (local, domain) = heimdall_proto::split_address(name.trim());
        let local = local.trim().to_string();
        if is_echo(&local) {
            self.say(format!("{ECHO} is always in your contacts."));
            return Vec::new();
        }
        if domain.is_some_and(|d| !d.eq_ignore_ascii_case(&self.domain)) {
            self.say("Contacts on other servers are not supported yet.");
            return Vec::new();
        }
        if local.is_empty() {
            return Vec::new();
        }
        let address = self.contact_address(&local);
        if address == self.address {
            self.say("That is you.");
            return Vec::new();
        }
        if let Some(c) = self.contact(&local)
            && c.added
        {
            let name = c.name.clone();
            self.say(format!("{name} is already in your contacts."));
            return Vec::new();
        }
        let out = self.lookup(&address, true);
        self.adding.insert(address);
        out.into_iter().collect()
    }

    /// The directory answered about someone being added.
    fn finish_add(&mut self, address: &str) -> Vec<Out> {
        let Some(listing) = self.directory.get(address) else {
            return Vec::new();
        };
        let name = listing.name.clone();
        let Some(identity) = listing.identity.clone() else {
            self.say(format!(
                "There is no account called {}.",
                local_part(address)
            ));
            return Vec::new();
        };
        let key = heimdall_proto::to_b64(&identity.identity_key);
        // They added us first: join the room they made.
        if let Some(c) = self.contact(&name).cloned()
            && !c.added
            && c.keys().contains(&identity.identity_key)
        {
            self.say(format!("Added {name}. You can talk to each other now."));
            return self.edit(move |v| {
                if let Some(c) = v
                    .contacts
                    .iter_mut()
                    .find(|c| c.name.eq_ignore_ascii_case(&name))
                {
                    c.added = true;
                }
            });
        }
        let Some(secret) = self.keys.secret() else {
            return Vec::new();
        };
        let room_key = RoomKey::random();
        let invite = match secret.invite(
            &self.address,
            address,
            &identity,
            &room_key.to_bytes(),
            None,
        ) {
            Ok(sealed) => sealed,
            Err(e) => {
                self.say(format!("Could not invite {name}: {e}."));
                return Vec::new();
            }
        };
        self.say(format!(
            "Added {name}. You can talk once {name} adds you back."
        ));
        let saved = SavedContact {
            name: name.clone(),
            key,
            verified: false,
            new_key: None,
            room: heimdall_proto::to_b64(&room_key.to_bytes()),
            added: true,
            since: unix_now(),
        };
        let mut out = vec![room(RoomRequest::Deliver {
            to: address.to_string(),
            data: invite,
        })];
        out.extend(self.edit(move |v| {
            v.contacts
                .retain(|c| !c.name.eq_ignore_ascii_case(&saved.name));
            v.contacts.push(saved.clone());
        }));
        out
    }

    /// Opens the notes in the inbox, once there is somewhere to check them.
    fn process_inbox(&mut self) -> Vec<Out> {
        if self.challenge.is_none() || !self.vault_loaded {
            return Vec::new();
        }
        let Some(secret) = self.keys.secret().cloned() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for item in std::mem::take(&mut self.inbox) {
            match secret.open_invite(&self.address, &item.data) {
                Ok(invite)
                    if invite
                        .from
                        .to_lowercase()
                        .ends_with(&format!("@{}", self.domain)) =>
                {
                    out.extend(self.lookup(&invite.from, true));
                    self.invites.push((item.id, invite));
                }
                // Not for us, or not readable: nothing to keep.
                _ => out.push(account(ClientMessage::InboxAck { id: item.id })),
            }
        }
        out
    }

    /// An invitation whose sender the directory has answered about.
    fn invitation(&mut self, item: i64, invite: Invite) -> Vec<Out> {
        let mut out = vec![account(ClientMessage::InboxAck { id: item })];
        // The inbox keeps notes for 30 days; anything older is a replay.
        if invite.time.saturating_add(INVITE_DAYS * 86_400) < unix_now() {
            tracing::warn!("an invitation too old to be real");
            return out;
        }
        let address = invite.from.to_lowercase();
        let Some(listing) = self.directory.get(&address) else {
            return out;
        };
        let name = listing.name.clone();
        if listing.identity.as_ref().map(|i| &i.identity_key) != Some(&invite.identity.identity_key)
        {
            self.say(format!(
                "An invitation from {name} did not match their published keys, so it was ignored."
            ));
            return out;
        }
        if invite.admin.is_some() {
            out.extend(self.admin_granted(&name, &invite));
            return out;
        }
        let Some(bytes) = invite.room_key() else {
            return out;
        };
        let theirs = RoomKey::from_bytes(bytes);
        let room_b64 = heimdall_proto::to_b64(&bytes);
        let key = heimdall_proto::to_b64(&invite.identity.identity_key);
        match self.contact(&name).cloned() {
            None => {
                self.say(format!(
                    "{name} added you as a contact. Add {name} back to talk to each other."
                ));
                let saved = SavedContact {
                    name: name.clone(),
                    key,
                    verified: false,
                    new_key: None,
                    room: room_b64,
                    added: false,
                    since: invite.time,
                };
                out.extend(self.edit(move |v| {
                    if !v
                        .contacts
                        .iter()
                        .any(|c| c.name.eq_ignore_ascii_case(&saved.name))
                    {
                        v.contacts.push(saved.clone());
                    }
                }));
            }
            Some(c) if c.room == room_b64 => {}
            Some(c) if invite.time <= c.since => {
                tracing::warn!("an invitation from {name} older than the room we share");
            }
            // An existing contact moves rooms only on the word of the key
            // already trusted for them: the directory alone could be lying.
            Some(c) if c.key != key => {
                tracing::warn!("an invitation signed with a key not trusted for {name}");
                self.say(format!(
                    "An invitation from {name} was signed with keys you have not accepted for them, so it was ignored."
                ));
            }
            Some(c) => {
                let mine = c.room_key().map(|k| k.id());
                // Both added each other at once: the room with the smaller
                // id wins, on both sides.
                if c.added && mine.as_ref().is_some_and(|m| *m < theirs.id()) {
                    return out;
                }
                if c.added
                    && let Some(mine) = mine
                {
                    out.push(room(RoomRequest::Close { room: mine }));
                } else {
                    self.say(format!(
                        "{name} added you as a contact. Add {name} back to talk to each other."
                    ));
                }
                out.extend(self.edit(move |v| {
                    if let Some(c) = v
                        .contacts
                        .iter_mut()
                        .find(|c| c.name.eq_ignore_ascii_case(&name))
                    {
                        c.room = room_b64.clone();
                        c.since = invite.time;
                    }
                }));
            }
        }
        out
    }

    // --- talk ---------------------------------------------------------------

    /// Seals a frame from the encoder for where our turn goes. `None`
    /// drops it: audio never leaves unencrypted.
    fn audio(&mut self, payload: Vec<u8>) -> Option<Out> {
        let (sealed, conn) = match &self.talk_to {
            Some(Source::Echo) => (self.echo.encrypt(&payload), Conn::Account),
            // Someone who should not be there turned up mid-turn: nothing
            // more goes out until they are taken out.
            Some(Source::Room(id)) if !self.room_clean(id) => return None,
            Some(Source::Room(id)) => (self.keys.encrypt(id, &payload), Conn::Room),
            None => return None,
        };
        let frame = AudioUp {
            seq: self.seq,
            payload: sealed.ok()?,
        }
        .encode();
        self.seq += 1;
        let msg = Message::Binary(frame.into());
        Some(match &self.talk_to {
            Some(Source::Room(id)) if conn == Conn::Room => self.via(id, msg),
            _ => Out::Account(msg),
        })
    }

    /// `msg` on the room connection `id` is on.
    fn via(&self, id: &str, msg: Message) -> Out {
        if self.channel_ids.contains(id) {
            Out::Channel(msg)
        } else {
            Out::Room(msg)
        }
    }

    /// The message that ends our turn.
    fn turn_end(&self) -> Option<Out> {
        match self.talk_to.as_ref()? {
            Source::Echo => Some(account(ClientMessage::EchoEnd)),
            // Ends the turn on the connection it was taken on.
            Source::Room(id) => {
                Some(self.via(id, Message::Text(RoomRequest::TalkEnd.to_json().into())))
            }
        }
    }

    /// Opens an incoming frame and plays it.
    fn audio_in(&mut self, conn: Conn, bytes: &[u8]) {
        let Ok(frame) = AudioDown::decode(bytes) else {
            return;
        };
        let Some(incoming) = self.streams.get_mut(&(conn, frame.stream)) else {
            return;
        };
        if incoming.held {
            return;
        }
        let opened = match &incoming.source {
            Source::Echo => self.echo.decrypt(&frame.payload),
            Source::Room(id) => self
                .keys
                .decrypt(id, &frame.payload)
                .map(|(voice, _)| voice),
        };
        let stream = if conn == Conn::Account {
            frame.stream | ECHO_STREAM
        } else {
            frame.stream
        };
        match opened {
            Ok(voice) => {
                incoming.frames += 1;
                self.speaker.voice_frame(stream, frame.seq, &voice)
            }
            Err(e) if !incoming.warned => {
                tracing::warn!(stream, "a frame would not open: {e:#}");
                incoming.failed += 1;
                incoming.warned = true;
                let from = incoming.from.clone();
                self.say(format!("Could not decrypt {from}'s audio."));
            }
            Err(_) => incoming.failed += 1,
        }
    }

    fn talk_start(&mut self, to: Target) -> Vec<Out> {
        let refuse = |s: &mut Self, why: String| {
            s.speaker.tone(Tone::Busy);
            s.emit(Event::Talking(false));
            s.say(why);
            Vec::new()
        };
        if self.talk != Talk::Idle {
            // The last turn is still being sent.
            return refuse(self, "Still finishing your last turn. Press again.".into());
        }
        let (source, request) = match &to {
            Target::Contact(c) if is_echo(c) => (Source::Echo, account(ClientMessage::EchoStart)),
            _ => {
                let name = target_name(&to).to_string();
                let Some(id) = self.room_of(&to) else {
                    return refuse(self, format!("{name} is not in your lists."));
                };
                if let Target::Contact(_) = &to
                    && let Some(c) = self.contact(&name).cloned()
                {
                    if !self.mutual(&c) {
                        return refuse(self, format!("{name} has not added you back yet."));
                    }
                    if c.new_key.is_some() {
                        return refuse(
                            self,
                            format!(
                                "{name}'s keys changed since you verified them. Verify or accept the new keys before talking."
                            ),
                        );
                    }
                }
                if !self.keys.is_ready(&id) {
                    return refuse(
                        self,
                        format!(
                            "Encryption for {name} is still being set up. Try again in a moment."
                        ),
                    );
                }
                if !self.room_clean(&id) {
                    return refuse(
                        self,
                        format!(
                            "Checking who is in {name}, or taking out someone who should not be there. Try again in a moment."
                        ),
                    );
                }
                let Some(note) = self.seal(&id, &Note::Talk) else {
                    return refuse(self, format!("Encryption for {name} is not ready."));
                };
                (
                    Source::Room(id.clone()),
                    room(RoomRequest::TalkStart {
                        admin: self.takeover(&id),
                        room: id,
                        note,
                    }),
                )
            }
        };
        tracing::debug!(to = target_name(&to), "asking for the floor");
        self.talk_to = Some(source);
        self.mic.begin_turn();
        self.talk = Talk::Requesting;
        self.asked_at = Some(tokio::time::Instant::now());
        self.seq = 0;
        self.emit(Event::Talking(true));
        vec![request]
    }

    /// Lets go of the floor. The end of the turn goes out once the encoder
    /// has flushed.
    fn release(&mut self) {
        let granted = match self.talk {
            Talk::Talking => true,
            Talk::Requesting => false,
            _ => return,
        };
        tracing::debug!(granted, frames = self.seq, "letting go");
        self.mic.end_turn();
        self.talk = Talk::Releasing { granted };
        if granted {
            self.speaker.tone(Tone::OwnEnd);
        }
        self.emit(Event::Talking(false));
    }

    /// A frame from the encoder; returns what to send.
    fn mic_packet(&mut self, packet: Vec<u8>) -> Vec<Out> {
        if packet.is_empty() {
            // End of our turn: the last frame is out.
            match self.talk {
                Talk::Releasing { granted: true } => {
                    tracing::debug!(frames = self.seq, "turn over");
                    self.talk = Talk::Idle;
                    self.held.clear();
                    return self.turn_end().into_iter().collect();
                }
                // Still waiting for the floor; keep what was said.
                Talk::Releasing { granted: false } => self.talk = Talk::Flushed,
                _ => {}
            }
            return Vec::new();
        }
        match self.talk {
            Talk::Talking | Talk::Releasing { granted: true } => {
                self.audio(packet).into_iter().collect()
            }
            Talk::Requesting | Talk::Releasing { granted: false } => {
                if self.held.len() < MAX_HELD {
                    self.held.push(packet);
                }
                Vec::new()
            }
            Talk::Idle | Talk::Flushed => Vec::new(),
        }
    }

    fn granted(&mut self, stream: u32) -> Vec<Out> {
        let mut out = Vec::new();
        self.asked_at = None;
        if self.talk == Talk::Idle {
            // A grant for a turn we gave up on: give the floor back.
            tracing::debug!(stream, "late grant; letting go");
            return self.turn_end().into_iter().collect();
        }
        self.my_stream = Some(stream);
        let was = std::mem::replace(&mut self.talk, Talk::Idle);
        tracing::debug!(stream, held = self.held.len(), state = ?was, "floor granted");
        self.talk = match was {
            Talk::Requesting => {
                self.speaker.tone(Tone::Granted);
                Talk::Talking
            }
            Talk::Releasing { granted: false } => Talk::Releasing { granted: true },
            Talk::Flushed => Talk::Idle,
            other => other,
        };
        if matches!(
            was,
            Talk::Requesting | Talk::Releasing { granted: false } | Talk::Flushed
        ) {
            for p in std::mem::take(&mut self.held) {
                out.extend(self.audio(p));
            }
        }
        if was == Talk::Flushed {
            out.extend(self.turn_end());
        }
        out
    }

    /// When to give up waiting for the floor, if we are waiting.
    fn floor_deadline(&self) -> Option<tokio::time::Instant> {
        match self.talk {
            Talk::Requesting | Talk::Releasing { granted: false } | Talk::Flushed => {
                self.asked_at.map(|at| at + FLOOR_WAIT)
            }
            _ => None,
        }
    }

    /// No answer came to our request for the floor.
    fn floor_timeout(&mut self) {
        tracing::warn!(state = ?self.talk, "no answer to the request to talk");
        self.asked_at = None;
        self.refused("The server did not answer. Try again.".into());
    }

    /// Our request to talk was turned down.
    fn refused(&mut self, why: String) {
        tracing::debug!(state = ?self.talk, "floor refused: {why}");
        match self.talk {
            Talk::Requesting => {
                self.mic.end_turn();
                self.talk = Talk::Idle;
                self.held.clear();
                self.speaker.tone(Tone::Busy);
                self.emit(Event::Talking(false));
            }
            Talk::Releasing { granted: false } | Talk::Flushed => {
                self.talk = Talk::Idle;
                self.held.clear();
                self.speaker.tone(Tone::Busy);
            }
            _ => {}
        }
        self.say(why);
    }

    /// The server cut our turn short.
    fn cut_off(&mut self, reason: Option<String>) {
        self.mic.end_turn();
        if self.talk != Talk::Idle {
            self.talk = Talk::Idle;
            self.held.clear();
            self.speaker.tone(Tone::OwnEnd);
            self.emit(Event::Talking(false));
        }
        self.my_stream = None;
        self.say(format!(
            "Stopped talking: {}.",
            reason.unwrap_or_else(|| "ended by the server".into())
        ));
    }

    fn incoming_start(
        &mut self,
        conn: Conn,
        stream: u32,
        from: String,
        source: Source,
        held: bool,
    ) {
        self.streams.insert(
            (conn, stream),
            Incoming {
                from,
                source,
                held,
                warned: false,
                frames: 0,
                failed: 0,
            },
        );
        tracing::debug!(stream, held, "incoming turn");
        let stream = if conn == Conn::Account {
            stream | ECHO_STREAM
        } else {
            stream
        };
        self.speaker.voice_started(stream);
        self.speaker.tone(Tone::IncomingStart);
    }

    fn incoming_end(&mut self, conn: Conn, stream: u32, reason: Option<String>) {
        let Some(incoming) = self.streams.remove(&(conn, stream)) else {
            return;
        };
        let speaker_stream = if conn == Conn::Account {
            stream | ECHO_STREAM
        } else {
            stream
        };
        tracing::debug!(
            stream,
            frames = incoming.frames,
            failed = incoming.failed,
            "incoming turn over"
        );
        self.speaker.voice_ended(speaker_stream);
        match reason {
            Some(why) => self.say(format!("{} stopped: {why}.", incoming.from)),
            None => self.say(format!("{} done.", incoming.from)),
        }
    }

    // --- linking ------------------------------------------------------------

    /// This device has the account secret: certify it, then get the vault
    /// and a pass for the room connection.
    fn device_ready(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(cert) = self.keys.cert()
            && !self.devices.contains(&cert)
        {
            out.push(account(ClientMessage::SetDevice { cert }));
        }
        out.push(account(ClientMessage::VaultGet));
        // Topped up to the stock; at least one, which also brings the
        // server's current pass keys.
        let want = PASS_STOCK.saturating_sub(self.spare.len()).max(1);
        let request = PassRequest::new(want);
        tracing::info!(
            want,
            spare = self.spare.len(),
            "device ready; asking for passes"
        );
        out.push(account(ClientMessage::PassRequest {
            blinded: request.blinded.clone(),
        }));
        if self.channel_challenge.is_none() {
            out.push(account(ClientMessage::RoomTicket));
        }
        self.pass_request = Some(request);
        out
    }

    /// Waits to be linked by a device the account has.
    fn start_link(&mut self) -> Vec<Out> {
        let code = link_code();
        let link = Link::start(&self.address, &code);
        let out = vec![account(ClientMessage::LinkStart {
            message: link.message.clone(),
        })];
        self.link = Some(link);
        self.say(format!(
            "This device is not linked to your account yet. On a device where you already use Heimdall, choose Link a device and type the code {}. Or start over with new keys, which unlinks your other devices.",
            spaced(&code)
        ));
        self.emit(Event::NeedsLink { code });
        out
    }

    async fn welcome(
        &mut self,
        name: String,
        domain: String,
        identity: Option<IdentityInfo>,
        devices: Vec<DeviceCert>,
        pass_keys: Vec<PassKey>,
    ) -> anyhow::Result<Vec<Out>> {
        self.address = address_key(&name, &domain);
        self.keys
            .bind(&self.address)
            .await
            .context("This device's encryption keys")?;
        self.me = name;
        self.domain = domain.to_lowercase();
        self.devices = devices;
        self.pass_keys = pass_keys;
        self.lists_changed();
        let mut out = Vec::new();
        match (&identity, self.keys.secret().cloned()) {
            (None, secret) => {
                tracing::info!("first device of the account");
                // The account's first device makes its keys.
                let secret = secret.unwrap_or_else(AccountSecret::generate);
                self.keys.set_secret(secret.clone()).await?;
                let info = secret.identity_info();
                self.identity = Some(info.clone());
                out.push(account(ClientMessage::SetIdentity {
                    identity: info,
                    replace: false,
                }));
                // Ready once the server answers with the devices.
                self.provisional = true;
            }
            (Some(published), Some(secret)) if secret.identity_info() == *published => {
                self.identity = identity;
                out.extend(self.device_ready());
            }
            (Some(_), had) => {
                tracing::info!(had_secret = had.is_some(), "this device needs linking");
                self.identity = identity;
                if had.is_some() {
                    self.keys.clear_secret().await?;
                    self.say(
                        "This account started over on another device since this one was last used.",
                    );
                }
                out.extend(self.start_link());
            }
        }
        Ok(out)
    }

    async fn link_answered(
        &mut self,
        message: Vec<u8>,
        sealed: Vec<u8>,
    ) -> anyhow::Result<Vec<Out>> {
        let Some(link) = self.link.take() else {
            return Ok(Vec::new());
        };
        let secret = link.receive(&message, &sealed);
        match secret {
            Ok(secret) if self.identity.as_ref() == Some(&secret.identity_info()) => {
                self.keys.set_secret(secret).await?;
                self.say("This device is linked to your account.");
                self.emit(Event::Linked);
                Ok(self.device_ready())
            }
            Ok(_) => {
                self.say("The keys that came do not match your account's. Try again.");
                Ok(self.start_link())
            }
            Err(_) => {
                self.say("The code did not match. Try again with the new code.");
                Ok(self.start_link())
            }
        }
    }

    /// A new recovery key: the account secret sealed with it goes to the
    /// server, and the words to the user.
    fn set_up_recovery(&mut self) -> Vec<Out> {
        let Some(secret) = self.keys.secret() else {
            self.say("This device has to be linked before it can make a recovery key.");
            return Vec::new();
        };
        let words = heimdall_e2ee::recovery_key();
        let data = match secret.seal_for_recovery(&self.address, &words.join(" ")) {
            Ok(data) => data,
            Err(e) => {
                self.say(format!("Could not make a recovery key: {e}."));
                return Vec::new();
            }
        };
        tracing::info!("made a new recovery key");
        self.emit(Event::RecoveryKey { words });
        vec![account(ClientMessage::RecoveryPut { data })]
    }

    /// The server's sealed copy of the account secret came, for the key
    /// the user typed.
    async fn recovered(&mut self, data: Option<Vec<u8>>) -> anyhow::Result<Vec<Out>> {
        let Some(key) = self.recovering.take() else {
            return Ok(Vec::new());
        };
        if self.link.is_none() {
            return Ok(Vec::new());
        }
        let Some(data) = data else {
            self.say("No recovery key was set up for this account. Link this device from another one, or start over.");
            return Ok(Vec::new());
        };
        match AccountSecret::recover(&self.address, &key, &data) {
            Ok(secret) if self.identity.as_ref() == Some(&secret.identity_info()) => {
                self.link = None;
                self.keys.set_secret(secret).await?;
                tracing::info!("restored the account keys with the recovery key");
                self.say("Your account's keys are restored. This device is ready.");
                self.emit(Event::Linked);
                Ok(self.device_ready())
            }
            Ok(_) => {
                self.say("That recovery key is for keys this account no longer uses. Link this device from another one, or start over.");
                Ok(Vec::new())
            }
            Err(e) => {
                self.say(format!(
                    "Could not restore: {e}. Check the words and try again."
                ));
                Ok(Vec::new())
            }
        }
    }

    async fn start_over(&mut self) -> anyhow::Result<Vec<Out>> {
        if self.link.is_none() {
            self.say("This device is linked already. Starting over is for a device that cannot be linked.");
            return Ok(Vec::new());
        }
        self.link = None;
        let secret = AccountSecret::generate();
        self.keys.set_secret(secret.clone()).await?;
        let info = secret.identity_info();
        self.identity = Some(info.clone());
        self.devices.clear();
        self.say("Started over with new keys. Your other devices need linking again, and your lists start empty.");
        self.emit(Event::Linked);
        let mut out = vec![account(ClientMessage::SetIdentity {
            identity: info,
            replace: true,
        })];
        out.extend(self.device_ready());
        // The old recovery key opens the old keys only.
        out.extend(self.set_up_recovery());
        Ok(out)
    }

    /// Makes new account keys on this device and keeps the lists, so a
    /// lost device, which still has the old keys, is shut out: it can no
    /// longer read the lists, sign as this account, or join its rooms.
    async fn change_keys(&mut self) -> anyhow::Result<Vec<Out>> {
        if self.keys.secret().is_none() || !self.vault_loaded {
            self.say("This device has to be linked and connected before it can change the account's keys.");
            return Ok(Vec::new());
        }
        let secret = AccountSecret::generate();
        self.keys.set_secret(secret.clone()).await?;
        let info = secret.identity_info();
        self.identity = Some(info.clone());
        self.devices.clear();
        tracing::info!("changed the account's keys");
        let mut out = vec![account(ClientMessage::SetIdentity {
            identity: info,
            replace: true,
        })];
        if let Some(cert) = self.keys.cert() {
            out.push(account(ClientMessage::SetDevice { cert }));
        }
        // The lists, sealed again with the new keys.
        self.edits.push(Box::new(|_| {}));
        out.extend(self.save_vault());
        // Our places in the groups carry the old keys: join each again.
        let ids: Vec<String> = self.rooms.keys().cloned().collect();
        for id in &ids {
            self.keys.forget(id);
            if let Some(r) = self.rooms.get_mut(id) {
                r.secured = false;
                r.clean = false;
                r.fetching = false;
            }
            out.extend(self.fetch(id));
        }
        self.say("New keys made. Your other devices are logged out and need linking again, and your contacts will hear that your keys changed. Your lists are kept.");
        // The old recovery key would open the old keys only, and whoever
        // has the lost device may know it.
        out.extend(self.set_up_recovery());
        Ok(out)
    }

    // --- handlers -------------------------------------------------------------

    async fn command(&mut self, command: Command) -> anyhow::Result<Vec<Out>> {
        Ok(match command {
            Command::TalkStart(to) => self.talk_start(to),
            Command::TalkStop => {
                self.release();
                Vec::new()
            }
            Command::AddChannel(name) | Command::CreateChannel(name)
                if self
                    .vault
                    .channels
                    .iter()
                    .any(|c| c.eq_ignore_ascii_case(name.trim())) =>
            {
                self.say(format!("{} is already in your channels.", name.trim()));
                Vec::new()
            }
            Command::AddChannel(_) | Command::CreateChannel(_) | Command::AddContact(_)
                if self.challenge.is_none() && !self.waiting_said =>
            {
                // Said once; the request itself waits below.
                self.waiting_said = true;
                self.say("Still connecting for conversations. This goes through once connected.");
                return Box::pin(self.command(command)).await;
            }
            Command::AddChannel(name) => {
                self.channel_asks.insert(name.clone(), false);
                vec![room(RoomRequest::ChannelFind { name })]
            }
            Command::CreateChannel(name) => {
                self.channel_asks.insert(name.clone(), true);
                let admin_key = Some(self.new_channel_admin(&name));
                vec![room(RoomRequest::ChannelCreate { name, admin_key })]
            }
            Command::AddContact(name) => self.add_contact(&name),
            Command::Remove(Target::Channel(name)) => {
                self.say(format!("Removed {name}."));
                self.edit(move |v| v.channels.retain(|c| !c.eq_ignore_ascii_case(&name)))
            }
            Command::Remove(Target::Contact(name)) => {
                if is_echo(&name) {
                    self.say(format!("{ECHO} cannot be removed."));
                    return Ok(Vec::new());
                }
                let mut out = Vec::new();
                if let Some(id) = self
                    .contact(&name)
                    .and_then(SavedContact::room_key)
                    .map(|k| k.id())
                {
                    out.push(room(RoomRequest::Close { room: id }));
                }
                self.say(format!("Removed {name}."));
                out.extend(
                    self.edit(move |v| v.contacts.retain(|c| !c.name.eq_ignore_ascii_case(&name))),
                );
                out
            }
            Command::Moderate { channel, what } => self.moderate(&channel, what),
            Command::Solo(target) => {
                match &target {
                    Some(t) => self.say(format!("Solo: only {} is heard.", target_name(t))),
                    None => self.say("Solo off: every conversation is heard."),
                }
                self.solo = target;
                Vec::new()
            }
            Command::Who(channel) => {
                let id = RoomKey::for_channel(&channel, &self.domain).id();
                let mut names: Vec<String> = self
                    .here(&id)
                    .iter()
                    .filter(|a| **a != self.address)
                    .map(|a| self.display(a))
                    .collect();
                names.sort();
                if names.is_empty() {
                    self.say(format!("Nobody else is online in {channel}."));
                } else {
                    self.say(format!("Online in {channel}: {}.", names.join(", ")));
                }
                Vec::new()
            }
            Command::SetStatus(status) => {
                self.emit(Event::OwnStatus(status.clone()));
                let mut out = self.edit(move |v| v.status = status.clone());
                out.extend(self.announce_all(false));
                out
            }
            Command::SafetyWords(name) => {
                let Some(c) = self.contact(&name).cloned() else {
                    return Ok(Vec::new());
                };
                // New keys waiting to be accepted are the ones to check.
                let theirs = c.new_key.as_ref().unwrap_or(&c.key);
                let (Some(mine), Some(theirs)) = (
                    self.identity.as_ref().map(|i| i.identity_key.clone()),
                    heimdall_proto::from_b64(theirs),
                ) else {
                    return Ok(Vec::new());
                };
                let words = safety_words(
                    &self.address,
                    &mine,
                    &self.contact_address(&c.name),
                    &theirs,
                );
                self.emit(Event::SafetyWords {
                    contact: c.name.clone(),
                    words: words.into_iter().map(str::to_string).collect(),
                });
                Vec::new()
            }
            Command::SetVerified(name, verified) => {
                let Some(c) = self.contact(&name).cloned() else {
                    return Ok(Vec::new());
                };
                if c.new_key.is_some() && verified {
                    self.say(format!("Accept {}'s new keys first.", c.name));
                    return Ok(Vec::new());
                }
                self.say(if verified {
                    format!("Marked {} as verified.", c.name)
                } else {
                    format!("{} is no longer marked verified.", c.name)
                });
                self.edit(move |v| {
                    if let Some(c) = v
                        .contacts
                        .iter_mut()
                        .find(|c| c.name == name || c.name.eq_ignore_ascii_case(&name))
                    {
                        c.verified = verified;
                    }
                })
            }
            Command::AcceptKeys(name) => {
                let Some(c) = self.contact(&name).cloned() else {
                    return Ok(Vec::new());
                };
                if c.new_key.is_none() {
                    return Ok(Vec::new());
                }
                self.say(format!(
                    "Accepted {}'s new keys. They are no longer marked verified; compare safety words again to verify them.",
                    c.name
                ));
                let mut out = self.edit(move |v| {
                    if let Some(c) = v
                        .contacts
                        .iter_mut()
                        .find(|c| c.name.eq_ignore_ascii_case(&name))
                    {
                        if let Some(new) = c.new_key.take() {
                            c.key = new;
                        }
                        c.verified = false;
                    }
                });
                out.extend(self.tidy_all());
                out
            }
            Command::LinkDevice(code) => {
                if self.keys.secret().is_none() {
                    self.say("This device is not linked itself yet.");
                    return Ok(Vec::new());
                }
                self.linking = Some(clean_code(&code));
                vec![account(ClientMessage::LinkFetch)]
            }
            Command::StartOver => self.start_over().await?,
            Command::ChangeKeys => self.change_keys().await?,
            Command::SetUpRecovery => self.set_up_recovery(),
            Command::Recover(key) => {
                if self.link.is_none() {
                    self.say("This device has the account's keys already.");
                    Vec::new()
                } else {
                    self.recovering = Some(key);
                    vec![account(ClientMessage::RecoveryGet)]
                }
            }
            Command::Send(msg) => {
                if msg == ClientMessage::ForgetDevice {
                    self.wipe = true;
                }
                vec![account(msg)]
            }
            Command::Quit => Vec::new(),
        })
    }

    /// Handles a message on the account connection; returns what to send.
    async fn server_message(&mut self, event: ServerMessage) -> anyhow::Result<Vec<Out>> {
        let mut out = Vec::new();
        match event {
            ServerMessage::Welcome {
                name,
                address,
                domain,
                server,
                admin,
                device_token,
                identity,
                devices,
                pass_keys,
                ..
            } => {
                self.say(format!("Logged in to {server} as {address}."));
                if let Some(token) = device_token {
                    self.emit(Event::DeviceToken(token));
                }
                self.emit(Event::Connected {
                    name: name.clone(),
                    address,
                    server: self.url.clone(),
                    admin,
                });
                out.extend(
                    self.welcome(name, domain, identity, devices, pass_keys)
                        .await?,
                );
            }
            ServerMessage::IdentityChanged { identity } => {
                let ours = self.keys.secret().map(AccountSecret::identity_info);
                self.identity = Some(identity.clone());
                if std::mem::take(&mut self.provisional) {
                    // Another new device set the account up first: link
                    // to it instead.
                    self.keys.clear_secret().await?;
                    out.extend(self.start_link());
                } else if ours.as_ref() != Some(&identity) {
                    if ours.is_some() {
                        self.keys.clear_secret().await?;
                        self.end = Some(
                            "This account's keys were set up on another device. Log in again to link this device."
                                .into(),
                        );
                    } else {
                        out.extend(self.start_link());
                    }
                }
            }
            ServerMessage::Devices { devices } => {
                self.devices = devices;
                if std::mem::take(&mut self.provisional) {
                    out.extend(self.device_ready());
                    // A new account: a recovery key from the start.
                    out.extend(self.set_up_recovery());
                }
                out.extend(self.tidy_all());
            }
            ServerMessage::Recovery { data } => out.extend(self.recovered(data).await?),
            ServerMessage::Vault { version, data }
            | ServerMessage::VaultConflict { version, data } => {
                out.extend(self.got_vault(version, data).await?);
            }
            ServerMessage::VaultSaved { version } => {
                self.vault_version = version;
                if let Some(sent) = self.sent_vault.take() {
                    self.keys
                        .remember("vault", &heimdall_proto::to_b64(&sent))
                        .await?;
                }
                if let Some(n) = self.saving.take() {
                    self.edits.drain(..n.min(self.edits.len()));
                }
                out.extend(self.save_vault());
            }
            ServerMessage::VaultChanged { version } => {
                if version > self.vault_version
                    && self.saving.is_none()
                    && self.keys.secret().is_some()
                {
                    out.push(account(ClientMessage::VaultGet));
                }
            }
            ServerMessage::Inbox { items } => {
                self.inbox.extend(items);
                out.extend(self.process_inbox());
            }
            ServerMessage::LinkWaiting => {
                if self.keys.secret().is_some() {
                    self.say("A new device is waiting to be linked. Choose Link a device and type the code it shows.");
                    self.emit(Event::LinkRequested);
                }
            }
            ServerMessage::LinkPending { message } => {
                let (Some(code), Some(secret)) = (self.linking.take(), self.keys.secret().cloned())
                else {
                    return Ok(out);
                };
                let link = Link::start(&self.address, &code);
                let ours = link.message.clone();
                match link.send(&message, &secret) {
                    Ok(sealed) => {
                        out.push(account(ClientMessage::LinkAnswer {
                            message: ours,
                            sealed,
                        }));
                        self.say("Sent your keys to the new device. If the code was right, it is linked now.");
                    }
                    Err(e) => self.say(format!("Could not link the device: {e}.")),
                }
            }
            ServerMessage::LinkAnswered { message, sealed } => {
                out.extend(self.link_answered(message, sealed).await?)
            }
            ServerMessage::Passes {
                day,
                evaluated,
                proof,
                pass_keys,
            } => {
                tracing::info!(day, "got passes");
                let Some(request) = self.pass_request.take() else {
                    tracing::warn!("passes that were not asked for");
                    return Ok(out);
                };
                // Days new since login. A day already known keeps its key:
                // a server changing it is caught on the room connection.
                for key in pass_keys {
                    if !self.pass_keys.iter().any(|k| k.day == key.day) {
                        self.pass_keys.push(key);
                    }
                }
                let newest = self.pass_keys.iter().map(|k| k.day).max().unwrap_or(0);
                self.pass_keys.retain(|k| k.day + 2 > newest);
                let Some(key) = self.pass_keys.iter().find(|k| k.day == day) else {
                    self.end =
                        Some("The server signed passes with a key it did not publish.".into());
                    return Ok(out);
                };
                match request.finish(day, &key.key, &evaluated, &proof) {
                    Ok(passes) => {
                        // New ones go to the back; the oldest still good
                        // is shown first, so it was handed out earlier.
                        self.spare.extend(passes);
                        let keys = &self.pass_keys;
                        self.spare.retain(|p| keys.iter().any(|k| k.day == p.day));
                        self.spare.sort_by_key(|p| p.day);
                        if !self.spare.is_empty() {
                            self.pass = Some(self.spare.remove(0));
                            out.push(Out::ConnectRoom);
                        }
                        let kept = serde_json::to_string(&self.spare)?;
                        self.keys.remember("passes", &kept).await?;
                    }
                    Err(e) => self.end = Some(format!("Could not use the server's passes: {e}")),
                }
            }
            ServerMessage::EchoGranted { stream } => out.extend(self.granted(stream)),
            ServerMessage::EchoStarted { stream } => {
                // No announcement: speech here would talk over the start
                // of the playback. The incoming tone says it.
                self.incoming_start(Conn::Account, stream, ECHO.into(), Source::Echo, false);
            }
            ServerMessage::EchoEnded { stream, reason } => {
                if self.my_stream == Some(stream) && self.talk_to == Some(Source::Echo) {
                    self.cut_off(reason);
                } else {
                    self.incoming_end(Conn::Account, stream, reason);
                }
            }
            ServerMessage::AdminState {
                signups,
                pending,
                accounts,
            } => {
                self.emit(Event::Admin {
                    signups,
                    pending,
                    accounts,
                });
            }
            ServerMessage::Notice { message } => self.say(message),
            ServerMessage::RoomTicket { ticket } => {
                self.channel_ticket = Some(ticket);
                out.push(Out::ConnectChannel);
            }
            ServerMessage::Error { message } => {
                tracing::warn!("server error: {message}");
                if self.talk_to == Some(Source::Echo) {
                    self.refused(message)
                } else {
                    self.say(message)
                }
            }
        }
        Ok(out)
    }

    /// Handles a message on the room connection; returns what to send.
    /// An event on the channel connection: its handshake here, the rest
    /// as on the anonymous one.
    fn channel_event(&mut self, event: RoomEvent) -> Vec<Out> {
        match event {
            RoomEvent::Keys { .. } => match self.channel_ticket.take() {
                Some(ticket) => {
                    let msg = RoomRequest::Ticket { ticket };
                    vec![Out::ChannelHandshake(Message::Text(msg.to_json().into()))]
                }
                None => {
                    self.end = Some("Could not connect for channels: no ticket.".into());
                    Vec::new()
                }
            },
            RoomEvent::Ready { challenge } => {
                self.channel_challenge = Some(challenge);
                let ids: Vec<String> = self
                    .rooms
                    .keys()
                    .filter(|id| self.channel_ids.contains(*id))
                    .cloned()
                    .collect();
                ids.iter().filter_map(|id| self.open_room(id)).collect()
            }
            event => self.room_event(event),
        }
    }

    fn room_event(&mut self, event: RoomEvent) -> Vec<Out> {
        let mut out = Vec::new();
        match event {
            RoomEvent::Keys { pass_keys } => {
                // The same keys everyone gets, or the server could tell
                // whose passes these are.
                // Every day both sides know must have the same key, and
                // the pass's own day must be among them.
                let agree = pass_keys.iter().all(|k| {
                    self.pass_keys
                        .iter()
                        .find(|m| m.day == k.day)
                        .is_none_or(|m| m == k)
                });
                let pass_day = self.pass.as_ref().map(|p| p.day);
                let same = agree
                    && pass_keys.iter().any(|k| Some(k.day) == pass_day)
                    && self.pass_keys.iter().any(|k| Some(k.day) == pass_day);
                match self.pass.take() {
                    Some(pass) if same => {
                        let msg = RoomRequest::Pass { pass };
                        out.push(Out::Handshake(Message::Text(msg.to_json().into())));
                    }
                    _ => {
                        self.end = Some(
                            "The server gave this device's conversations different keys than its account, which would let it tell whose they are. Not connecting."
                                .into(),
                        )
                    }
                }
            }
            RoomEvent::Ready { challenge } => {
                self.challenge = Some(challenge);
                let ids: Vec<String> = self
                    .rooms
                    .keys()
                    .filter(|id| !self.channel_ids.contains(*id))
                    .cloned()
                    .collect();
                out.extend(ids.iter().filter_map(|id| self.open_room(id)));
                out.extend(self.process_inbox());
                out.extend(self.lookup_contacts());
            }
            RoomEvent::DirectoryEntry {
                name,
                identity,
                devices,
            } => out.extend(self.directory_entry(name, identity, devices)),
            RoomEvent::Channel {
                query,
                name,
                created,
            } => {
                let create = self.channel_asks.remove(&query).unwrap_or(false);
                match name {
                    Some(name) => {
                        if created {
                            out.extend(self.channel_created(&query, &name));
                        } else {
                            self.creating.remove(&query);
                        }
                        // Said each time, so nobody joins without knowing.
                        let verb = if created { "Created" } else { "Added" };
                        self.say(format!(
                            "{verb} {name}. Channels are public: the server can see who is in them."
                        ));
                        out.extend(self.edit(move |v| {
                            if !v.channels.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                                v.channels.push(name.clone());
                            }
                        }));
                    }
                    None if create => self.say(format!(
                        "There is a channel called {} already. Add it instead.",
                        query.trim()
                    )),
                    None => self.say(format!("There is no channel called {}.", query.trim())),
                }
            }
            RoomEvent::Delivered { .. } => {}
            RoomEvent::Opened {
                room: id,
                others,
                talk_limit,
                channel,
                ..
            } => {
                if let Some(r) = self.rooms.get_mut(&id) {
                    r.opened = true;
                    r.subs = others.into_iter().map(|s| (s, None)).collect();
                }
                out.extend(self.channel_state(&id, channel, talk_limit));
                out.extend(self.fetch(&id));
            }
            RoomEvent::ChannelChanged {
                room: id,
                state,
                talk_limit,
            } => out.extend(self.rules_changed(&id, state, talk_limit)),
            RoomEvent::RulesOutdated {
                room: id,
                state,
                talk_limit,
            } => out.extend(self.rules_outdated(&id, state, talk_limit)),
            RoomEvent::Kicked { room: id } => out.extend(self.kicked(&id)),
            RoomEvent::Banned { room: id } => out.extend(self.banned(&id)),
            RoomEvent::Joined { room: id, sub } => {
                if let Some(r) = self.rooms.get_mut(&id) {
                    r.subs.insert(sub, None);
                }
                out.extend(self.check_contact_of(&id));
            }
            RoomEvent::Left { room: id, sub } => {
                if let Some(r) = self.rooms.get_mut(&id) {
                    r.subs.remove(&sub);
                }
                self.presence_changed();
                out.extend(self.check_contact_of(&id));
            }
            RoomEvent::Closed { room: id } => {
                let Some(r) = self.rooms.remove(&id) else {
                    return out;
                };
                self.keys.forget(&id);
                if let Target::Contact(name) = r.conversation {
                    self.say(format!("{name} removed you as a contact."));
                    out.extend(
                        self.edit(move |v| {
                            v.contacts.retain(|c| !c.name.eq_ignore_ascii_case(&name))
                        }),
                    );
                }
            }
            RoomEvent::State {
                room: id,
                epoch,
                commits,
                group_info,
            } => out.extend(self.room_state(id, epoch, commits, group_info)),
            RoomEvent::Accepted { room: id, epoch } => out.extend(self.room_accepted(id, epoch)),
            RoomEvent::Rejected { room: id, reason } => out.extend(self.room_rejected(id, reason)),
            RoomEvent::Committed {
                room: id,
                epoch,
                commit,
            } => out.extend(self.room_committed(id, epoch, commit)),
            RoomEvent::Posted {
                room: id,
                from,
                data,
            } => out.extend(self.posted(id, from, data)),
            RoomEvent::TalkGranted { stream, .. } => out.extend(self.granted(stream)),
            RoomEvent::Busy { room: id, note } => {
                // The talker's note was opened when their turn began, and
                // will not open twice; their name is known from then.
                let known = self.streams.values().find_map(|i| match &i.source {
                    Source::Room(r) if *r == id => Some(i.from.clone()),
                    _ => None,
                });
                let who = known
                    .or_else(|| self.note_sender(&id, &note))
                    .unwrap_or_else(|| "Someone".into());
                self.refused(format!("{who} is talking. Wait for them to finish."));
            }
            RoomEvent::TalkStarted {
                room: id,
                stream,
                note,
                ..
            } => {
                let from = self
                    .note_sender(&id, &note)
                    .unwrap_or_else(|| "Someone".into());
                let conversation = self.rooms.get(&id).map(|r| r.conversation.clone());
                if let (Some(solo), Some(c)) = (&self.solo, &conversation)
                    && solo != c
                {
                    // Solo on another conversation: not heard, not said.
                    tracing::debug!(%from, "not heard: solo");
                    return out;
                }
                let held = match &conversation {
                    Some(Target::Contact(name)) => {
                        self.contact(name).is_some_and(|c| c.new_key.is_some())
                    }
                    _ => false,
                };
                self.incoming_start(Conn::Room, stream, from.clone(), Source::Room(id), held);
                self.say(match conversation {
                    _ if held => format!("{from} is talking, but their audio is held until you accept their new keys."),
                    Some(Target::Channel(c)) => format!("{from} talking in {c}."),
                    _ => format!("{from} talking to you."),
                });
            }
            RoomEvent::TalkEnded { stream, reason, .. } => {
                if self.my_stream == Some(stream)
                    && matches!(self.talk_to, Some(Source::Room(_)))
                    && reason.is_some()
                {
                    self.cut_off(reason);
                } else {
                    self.incoming_end(Conn::Room, stream, reason);
                }
            }
            RoomEvent::Error { message } => {
                tracing::warn!("room connection error: {message}");
                if matches!(self.talk_to, Some(Source::Room(_))) {
                    self.refused(message)
                } else {
                    self.say(message)
                }
            }
        }
        out
    }
}

/// A running engine on its own thread.
pub struct Handle {
    commands: UnboundedSender<Command>,
}

impl Handle {
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        let _ = self.commands.send(Command::Quit);
    }
}

/// Starts the engine with the real microphone and speakers on a thread of
/// its own. `notify` is called from that thread for every event.
pub fn start(login: Login, mut notify: impl FnMut(Event) + Send + 'static) -> Handle {
    let (commands_tx, commands_rx) = unbounded_channel();
    std::thread::Builder::new()
        .name("heimdall-engine".into())
        .spawn(move || {
            // Multi-threaded: the key store blocks in place for its database.
            let runtime = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
            {
                Ok(r) => r,
                Err(e) => return notify(Event::Closed(format!("Could not start: {e}"))),
            };
            let (packets_tx, packets_rx) = unbounded_channel();
            // Audio devices are opened here: cpal streams must stay on the
            // thread that made them on some platforms.
            let mic = match crate::audio::Capture::start(packets_tx.clone()) {
                Ok(c) => {
                    notify(Event::Say(format!("Microphone: {}.", c.device_name)));
                    Some(c)
                }
                Err(e) => {
                    notify(Event::Say(format!(
                        "No microphone, so you can listen but not talk: {e:#}."
                    )));
                    None
                }
            };
            let mut speaker = match crate::audio::Speakers::start() {
                Ok(s) => {
                    notify(Event::Say(format!("Speakers: {}.", s.device_name())));
                    Some(s)
                }
                Err(e) => {
                    notify(Event::Say(format!("No speakers: {e:#}.")));
                    None
                }
            };
            let mic = OptionalMic {
                mic,
                packets: packets_tx,
            };
            runtime.block_on(run(
                login,
                &mic,
                packets_rx,
                &mut speaker,
                commands_rx,
                &mut notify,
            ));
        })
        .expect("engine thread");
    Handle {
        commands: commands_tx,
    }
}

/// A microphone that may be missing. Without one, a turn sends nothing.
struct OptionalMic {
    mic: Option<crate::audio::Capture>,
    packets: UnboundedSender<Vec<u8>>,
}

impl Mic for OptionalMic {
    fn begin_turn(&self) {
        if let Some(m) = &self.mic {
            m.begin_turn();
        }
    }
    fn end_turn(&self) {
        match &self.mic {
            Some(m) => m.end_turn(),
            // Nothing to flush: finish the turn straight away.
            None => {
                let _ = self.packets.send(Vec::new());
            }
        }
    }
}

impl<T: Speaker> Speaker for Option<T> {
    fn voice_started(&mut self, stream: u32) {
        if let Some(s) = self {
            s.voice_started(stream);
        }
    }
    fn voice_frame(&mut self, stream: u32, seq: u32, payload: &[u8]) {
        if let Some(s) = self {
            s.voice_frame(stream, seq, payload);
        }
    }
    fn voice_ended(&mut self, stream: u32) {
        if let Some(s) = self {
            s.voice_ended(stream);
        }
    }
    fn tone(&mut self, tone: Tone) {
        if let Some(s) = self {
            s.tone(tone);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::server_url;

    #[test]
    fn links() {
        use super::{LoginLink, account_page, parse_login_link};
        assert_eq!(
            parse_login_link(
                "heimdall://login?address=Kim%40example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&token=abc"
            ),
            Some(LoginLink {
                address: "Kim@example.org".into(),
                server: "wss://ptt.example.org/ws".into(),
                token: "abc".into()
            })
        );
        assert_eq!(
            parse_login_link("https://evil.example/login?address=a&token=b"),
            None
        );
        assert_eq!(
            parse_login_link("heimdall://login?address=a&server=https%3A%2F%2Fx&token=b"),
            None
        );
        assert_eq!(parse_login_link("heimdall://login?address=a"), None);
        assert_eq!(
            account_page("wss://ptt.example.org/ws").as_deref(),
            Some("https://ptt.example.org/account")
        );
        assert_eq!(
            account_page("ws://127.0.0.1:7373/ws").as_deref(),
            Some("http://127.0.0.1:7373/account")
        );
    }

    #[test]
    fn urls() {
        assert_eq!(server_url("127.0.0.1"), "ws://127.0.0.1:7373/ws");
        assert_eq!(server_url("example.org:9000"), "ws://example.org:9000/ws");
        assert_eq!(server_url("ws://example.org"), "ws://example.org:7373/ws");
        assert_eq!(
            server_url("wss://ptt.example.org"),
            "wss://ptt.example.org/ws"
        );
        assert_eq!(
            server_url("wss://ptt.example.org/heimdall/ws/"),
            "wss://ptt.example.org/heimdall/ws"
        );
        assert_eq!(server_url("[::1]"), "ws://[::1]:7373/ws");
        assert_eq!(server_url("[::1]:8000"), "ws://[::1]:8000/ws");
    }
}
