//! The client's connection to a server: logging in, keeping the lists,
//! talking and listening. It knows nothing about windows; the UI sends it
//! [`Command`]s and gets [`Event`]s back.
//!
//! Audio goes through the [`Mic`] and [`Speaker`] traits so tests can run
//! the engine without sound devices.
//!
//! The engine keeps one connection, logged in (see `docs/privacy.md`). It
//! carries the account's keys and devices, its vault (the lists, sealed so
//! only its devices can read them), its inbox of sealed invitations,
//! linking new devices, and conversations: the engine opens each room by
//! proving it knows the room's key, keeps the room's MLS group up to date
//! (see `heimdall-e2ee`), says it is here with sealed notes, and seals every
//! audio frame, so the server passes on only what it cannot open.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use anyhow::Context;
use heimdall_e2ee::account::clean_code;
use heimdall_e2ee::{
    AccountSecret, Applied, Device, Invite, Link, LocalKey, Member, RoomKey, TURN_LEN, Turn,
    link_code, new_turn, safety_words,
};
use heimdall_proto::{
    AccountInfo, AdminRequest, AudioDown, AudioUp, Availability, ChannelInfo, ClientMessage,
    ContactInfo, DEFAULT_PORT, DeviceCert, DeviceInfo, ECHO, IdentityInfo, InboxItem, InviteInfo,
    MAX_STATUS_MESSAGE, PROTOCOL_VERSION, PendingBot, PendingSignup, Retention, RoomCommit,
    RoomEvent, RoomRequest, SecurityEvent, ServerMessage, ServerRole, SortOrder, Status, Target,
    address_key, is_echo, same_address, user_key,
};
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

use backon::BackoffBuilder;
use tracing::Instrument;

use crate::audio::Tone;
use crate::history::{History, HistoryItem, Limits};
pub use crate::secret::Hidden;
use crate::transport::{self, Frame, QuicDoc};

mod channels;
mod messages;
mod moderation;
mod people;
pub use moderation::Moderate;

/// A new channel, and how it starts: see [`Command::NewChannel`].
/// Invite-only unless said otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewChannel {
    pub name: String,
    /// Only those invited can join, and the server does not know its
    /// name; otherwise anyone on the server can find it and join. True
    /// if not given.
    #[serde(default = "invite_only_by_default")]
    pub invite_only: bool,
    /// Rules to set once it is made, as its admin: such as
    /// [`Moderate::TalkLimit`], [`Moderate::History`] and
    /// [`Moderate::Welcome`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<Moderate>,
    /// Contacts to invite once it is made, by name or address.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invite: Vec<String>,
}
pub use people::{Hearer, describe_audience};

/// New channels are invite-only unless made public.
fn invite_only_by_default() -> bool {
    true
}

impl Default for NewChannel {
    fn default() -> NewChannel {
        NewChannel {
            name: String::new(),
            invite_only: invite_only_by_default(),
            rules: Vec::new(),
            invite: Vec::new(),
        }
    }
}

/// How to log in.
#[derive(Debug, Clone)]
pub struct Login {
    /// A host, host:port, or a ws:// or wss:// URL. Empty to find the
    /// server from the address's domain. A host alone is reached over TLS
    /// (wss://), unless it is on this computer or the local network.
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
    /// Keep trying even if the very first connection fails, as Heimdall
    /// in the background does: it may start before the network is up.
    /// Without it, a first connection that fails ends the session with
    /// the reason, for the login page to show. Either way, once logged
    /// in, a lost connection is always tried again.
    pub keep_trying: bool,
}

#[derive(Clone)]
pub enum Secret {
    Password(Hidden),
    /// A saved device token, or a one-time login link's token.
    Token(Hidden),
    /// Make the account first, with this password, then log in: as the
    /// server's sign-up setting allows, or as the server invitation
    /// `invite` does. An account that waits for approval ends the session
    /// with [`Event::SignupPending`].
    Signup {
        password: Hidden,
        invite: Option<String>,
        /// For the admins who approve sign-ups.
        note: String,
    },
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never print secrets, not even in debug output.
        f.write_str(match self {
            Secret::Password(_) => "Password(..)",
            Secret::Token(_) => "Token(..)",
            Secret::Signup { .. } => "Signup(..)",
        })
    }
}

/// What a `heimdall://login?...` link from the account page carries.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginLink {
    pub address: String,
    pub server: String,
    pub token: Hidden,
}

/// Makes a login link, as the account page does: what
/// [`parse_login_link`] reads.
pub fn make_login_link(address: &str, server: &str, token: &str) -> String {
    let mut url = reqwest::Url::parse("heimdall://login").expect("a valid URL");
    url.query_pairs_mut()
        .append_pair("address", address)
        .append_pair("server", server)
        .append_pair("token", token);
    url.into()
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
        token: get("token")?.into(),
    };
    // A link is a click away from anyone, so it must not send the app's
    // login in the clear across a network.
    if link.token.is_empty()
        || !(link.server.is_empty() || crate::links::link_server_host(&link.server, "").is_ok())
    {
        return None;
    }
    Some(link)
}

/// The web page for an account, on the host the app connects to:
/// wss://heimdall.example.org/ws gives https://heimdall.example.org/account.
pub fn account_page(websocket: &str) -> Option<String> {
    web_base(websocket).map(|base| format!("{base}/account"))
}

/// The server's web pages and API, on the host the app connects to:
/// wss://heimdall.example.org/ws gives https://heimdall.example.org.
pub fn web_base(websocket: &str) -> Option<String> {
    let mut url = reqwest::Url::parse(websocket).ok()?;
    let scheme = match url.scheme() {
        "wss" => "https",
        "ws" => "http",
        _ => return None,
    };
    url.set_scheme(scheme).ok()?;
    url.host_str()?;
    Some(url.origin().ascii_serialization())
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
    /// Where it takes QUIC, the first choice; none for the WebSocket alone.
    #[serde(default)]
    pub quic: Option<QuicDoc>,
    /// Whether its web pages, and with them logging in through the
    /// browser, are there. Servers that do not say have them.
    #[serde(default = "crate::yes")]
    pub web_login: bool,
}

/// Finds the server for a domain, so users only need their address: users
/// can be kim@example.org while the server runs on heimdall.example.org.
pub async fn discover(domain: &str) -> anyhow::Result<Discovery> {
    discover_on(&format!("https://{domain}")).await
}

/// Reads the discovery document of the web pages at `base`.
pub async fn discover_on(base: &str) -> anyhow::Result<Discovery> {
    discover_at(&format!("{base}/.well-known/heimdall")).await
}

/// Finds the server for `address`'s domain: its discovery document, and
/// a line saying where it is.
async fn discover_address(address: &str) -> anyhow::Result<(Discovery, String)> {
    let (_, domain) = heimdall_proto::split_address(address.trim());
    let Some(domain) = domain.filter(|d| !d.is_empty()) else {
        anyhow::bail!("Type your full address, like kim@example.org, or fill in the server.");
    };
    let doc = discover(domain)
        .await
        .with_context(|| format!("Could not find the Heimdall server for {domain}"))?;
    let found = format!("Found the server for {domain} at {}.", doc.websocket);
    Ok((doc, found))
}

/// Reads a discovery document from `url`.
pub async fn discover_at(url: &str) -> anyhow::Result<Discovery> {
    let client = crate::transport::http_client()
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
    // The password would go in the clear: only to a test server here.
    if doc.websocket.starts_with("ws://") {
        let host = reqwest::Url::parse(&doc.websocket)
            .ok()
            .and_then(|u| {
                u.host_str()
                    .map(|h| h.trim_matches(['[', ']']).to_lowercase())
            })
            .unwrap_or_default();
        if !is_local_host(&host) {
            anyhow::bail!(
                "the server gives an unencrypted address ({host}), so the app will not connect"
            );
        }
    }
    if doc.protocol != PROTOCOL_VERSION {
        anyhow::bail!(
            "the server uses protocol version {} and this app uses version {PROTOCOL_VERSION}. One of them needs updating",
            doc.protocol
        );
    }
    Ok(doc)
}

/// Where to connect for this login: the WebSocket, and QUIC if the server
/// offers it.
async fn connect_route(
    login: &Login,
) -> anyhow::Result<(String, Option<QuicDoc>, bool, Option<String>)> {
    if !login.server.trim().is_empty() {
        // A server typed in: ask it about QUIC, briefly. Without an answer,
        // the WebSocket alone.
        let ws = server_url(&login.server);
        let doc = match web_base(&ws) {
            // Where to find QUIC and its certificate is only taken from a
            // document that came over https, or from a test server here:
            // over plain http anyone in between could point us elsewhere.
            Some(base) if !trusted_base(&base) => {
                tracing::info!("not asking about QUIC over plain http");
                None
            }
            Some(base) => tokio::time::timeout(Duration::from_secs(3), discover_on(&base))
                .await
                .ok()
                .and_then(Result::ok),
            None => None,
        };
        // Without an answer, the web pages are taken to be there.
        let web = doc.as_ref().is_none_or(|d| d.web_login);
        return Ok((ws, doc.and_then(|d| d.quic), web, None));
    }
    let (doc, found) = discover_address(&login.username).await?;
    Ok((doc.websocket, doc.quic, doc.web_login, Some(found)))
}

/// Whether what a server's web pages at `base` say can be trusted for how
/// to connect: they came over https, or from a test server on this
/// computer or the local network.
fn trusted_base(base: &str) -> bool {
    reqwest::Url::parse(base)
        .is_ok_and(|url| url.scheme() == "https" || url.host_str().is_some_and(is_local_host))
}

/// The WebSocket for `server` as typed, or else for the address's domain.
pub(crate) async fn find_server(
    server: &str,
    address: &str,
    events: &mut (dyn FnMut(Event) + Send),
) -> anyhow::Result<String> {
    if !server.trim().is_empty() {
        return Ok(server_url(server));
    }
    let (doc, found) = discover_address(address).await?;
    events(Event::Say(found));
    Ok(doc.websocket)
}

/// Said when talking to the chosen conversation with none chosen.
pub const NOTHING_SELECTED: &str = "No conversation is selected to talk to. Select one in Heimdall, or name it, as in heimdall-cli talk Lobby.";

/// Said when replying with no one heard from yet.
pub const NO_ONE_HEARD: &str =
    "No one has talked to you yet since Heimdall connected, so there is no one to reply to.";

/// Where talking that names no conversation goes ([`Command::Talk`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TalkMode {
    /// The conversation chosen in the program running Heimdall.
    #[default]
    Selected,
    /// The conversation last heard from, so talking answers it; the
    /// chosen one until someone talks.
    LastHeard,
}

/// Where this device's pushes go ([`Command::PushSubscribe`]). Whoever
/// has the endpoint can push to the device, so it is never logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PushTarget {
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
}

impl std::fmt::Debug for PushTarget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PushTarget([REDACTED])")
    }
}

/// From the UI to the engine.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Command {
    /// Start talking to a conversation (key or button pressed).
    TalkStart(Target),
    /// Stop talking (key or button let go).
    TalkStop,
    /// Start talking where the [`TalkMode`] says: for a key binding or
    /// script that names no conversation.
    Talk,
    /// Stop talking if a turn is on, else as [`Command::Talk`].
    TalkToggle,
    /// Start talking to the conversation last heard from, whatever the
    /// [`TalkMode`].
    TalkReply,
    /// The conversation chosen in the program running Heimdall, where
    /// [`Command::Talk`] goes in [`TalkMode::Selected`]. A script setting
    /// it moves the choice in that program too.
    Select(Option<Target>),
    /// Where [`Command::Talk`] goes.
    SetTalkMode(TalkMode),
    /// Add a channel that exists to the list.
    AddChannel(String),
    /// Make a new public channel and add it: anyone on the server can find
    /// it by its name.
    CreateChannel(String),
    /// Make a new invite-only channel and add it: only those invited can
    /// join, and the server does not know its name.
    CreatePrivateChannel(String),
    /// Make a new channel, public or invite-only, set up as it says once
    /// it is made: its rules, and who is invited.
    NewChannel(NewChannel),
    /// Invite a contact to a channel.
    InviteToChannel {
        channel: String,
        who: String,
    },
    /// Join a waiting invitation (by its id in [`Event::Invitations`]).
    AcceptInvitation(String),
    /// Decline a waiting invitation.
    DeclineInvitation(String),
    /// Join invitations from verified contacts at once, or have every
    /// invitation wait.
    SetAutoJoin(bool),
    /// Turn down someone who added you as a contact (by name or address,
    /// from [`Event::ContactRequests`]). They are not told. To accept,
    /// add them back: [`Command::AddContact`].
    DeclineContact(String),
    /// Add a channel from a link someone shared.
    JoinLink(String),
    /// Make a link to a channel, to share: [`Event::ChannelLink`].
    ChannelLink(String),
    /// Add someone as a contact, or add back someone who added us.
    AddContact(String),
    /// Take a channel or contact off the list. A contact's conversation is
    /// closed for both sides.
    Remove(Target),
    /// Say who is online in a channel.
    Who(String),
    /// Say who can hear a conversation, from its encrypted group
    /// ([`Event::Audience`]).
    WhoCanHear(Target),
    /// The name to show instead of the address: sealed in the account's
    /// profile, shared with contacts and fellow members. Empty for none.
    SetDisplayName(String),
    /// Ask the server's admins to mark the account as a bot, saying what
    /// it does and who runs it (`Some`), or take the mark or the request
    /// away (`None`). Only for programs built on the engine, such as
    /// bridges and voice models: the apps people use offer no way to ask.
    AskBot(Option<String>),
    /// The staff of a channel and its rules, as
    /// [`Event::ChannelStaff`], for an app's channel settings: nothing is
    /// said.
    ChannelStaff(String),
    /// As server staff, act on a channel named by its public name or by
    /// its room from [`Event::ServerChannels`].
    ServerChannel(ServerChannelAction, String),
    /// Tell the server's moderators about someone: `who` as typed (a
    /// contact's name or a full address), the conversation it happened
    /// in, why, and what was said, copied out as plain text. Never the
    /// signed message: a report proves nothing outside the server.
    Report {
        who: String,
        conversation: Option<Target>,
        reason: String,
        quoted: Option<String>,
    },
    /// Say "To Testers, 4 can hear" when a turn starts (this device's
    /// setting; on unless told otherwise).
    SayListeners(bool),
    /// Mute a conversation, or not: its messages and nudges are kept but
    /// make no sound and are not spoken.
    SetMuted(Target, bool),
    /// Read a conversation's messages aloud, or not; `None` follows the
    /// app's own setting.
    SetReadAloud(Target, Option<bool>),
    /// How loud a conversation's voices play, in percent (0 to
    /// [`heimdall_proto::MAX_VOLUME`], 100 as they come). A contact's is
    /// their voice everywhere, channels included.
    SetVolume(Target, u16),
    /// This computer's own volume for a conversation, in percent, which
    /// counts instead of the account's; `None` follows the account's again.
    SetLocalVolume(Target, Option<u16>),
    /// Pin a conversation to the top of the lists, or not, on every device
    /// of the account.
    SetPinned(Target, bool),
    /// This device's own pin for a conversation, which counts instead of
    /// the account's; `None` follows the account's again.
    SetLocalPinned(Target, Option<bool>),
    /// How the lists are ordered on every device of the account.
    SetSort(SortOrder),
    /// This device's own order, which counts instead of the account's;
    /// `None` follows the account's again.
    SetLocalSort(Option<SortOrder>),
    /// Mute or unmute a conversation's voices: turns there are dropped
    /// unheard. A contact's is their voice everywhere, channels included.
    SetVoiceMuted(Target, bool),
    /// Hear nobody, or everyone again, on this computer.
    SetDeafened(bool),
    /// Hands-free (VOX) on or off, on this computer: a turn starts when
    /// you speak and ends once you stop.
    SetVox(bool),
    /// From the microphone, with VOX on: you started speaking (true) or
    /// stopped (false).
    VoiceHeard(bool),
    /// From the microphone: this device could not keep up with the
    /// microphone's own processing; true when that is off for the rest of
    /// the turn.
    MicTooSlow(bool),
    /// The microphone and speakers to use, by name from
    /// [`crate::audio::input_devices`] and
    /// [`crate::audio::output_devices`]; `None` for the default. They
    /// change at once, for every Heimdall app on this computer.
    UseDevices {
        microphone: Option<String>,
        speakers: Option<String>,
    },
    /// A channel admin's command, or [`Moderate::Show`] for anyone.
    Moderate {
        channel: String,
        what: Moderate,
    },
    /// Hear only this conversation; `None` hears them all again.
    Solo(Option<Target>),
    /// Get a contact's attention, or a channel's for its admins.
    Nudge(Target),
    /// Send a text message. With `reply_to`, it answers that item of the
    /// conversation's history (its number on this device, as
    /// [`crate::history::HistoryItem::id`]): the link travels inside the
    /// sealed message.
    SendMessage {
        to: Target,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<i64>,
    },
    /// Show a conversation's history on this device ([`Event::History`]).
    History(Target),
    /// Play the next missed turn of a conversation, and the ones after it.
    PlayMissed(Target),
    /// Play one voice item of the history.
    PlayItem {
        conversation: Target,
        id: i64,
    },
    /// Play the last turn played again.
    PlayAgain,
    /// Say the server's message of the day again.
    Motd,
    StopPlaying,
    /// Mark a voice item heard, or not.
    MarkHeard {
        conversation: Target,
        id: i64,
        heard: bool,
    },
    /// Delete an item from this device; with `everywhere`, from the server
    /// too (one's own, or anyone's for a channel's admins).
    DeleteItem {
        conversation: Target,
        id: i64,
        everywhere: bool,
    },
    /// React to an item with an emoji or a short word (`on`), or take the
    /// reaction back: everyone in the conversation sees it.
    React {
        conversation: Target,
        id: i64,
        emoji: String,
        on: bool,
    },
    /// Delete a conversation's history from this device, or every one's.
    ClearHistory(Option<Target>),
    /// How long the server keeps a conversation's history: a contact's for
    /// both sides (the lower setting wins), a channel's for its admins.
    SetRetention(Target, Retention),
    /// How much this device keeps.
    HistoryLimits(Limits),
    SetStatus(Status),
    /// This device has been idle a while (`true`), or is in use again: the
    /// others see it as away while idle, if the account is available. Busy
    /// and invisible stay as they are. The app decides when, from how long
    /// nobody has used the computer.
    SetIdle(bool),
    /// Wake this device by push while it is not connected (UnifiedPush or
    /// Web Push): `endpoint` from the push distributor, `p256dh` and
    /// `auth` base64url, as in Web Push. Give it each time the app
    /// starts, before or after logging in. The engine then watches every
    /// room it opens, so talk there wakes the device, and the server
    /// pushes when the inbox gets something. Needs a kept login.
    PushSubscribe(PushTarget),
    /// No more pushes to this device.
    PushUnsubscribe,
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
    Recover(Hidden),
    /// An account request that needs no bookkeeping here, such as
    /// administration or push settings. [`ClientMessage::ForgetDevice`]
    /// logs out for good: this device's keys are deleted when the session
    /// ends.
    Send(ClientMessage),
    /// The code [`Event::SecondFactorNeeded`] asked for: one from the
    /// authenticator app, or a backup code. [`Command::Quit`] gives the
    /// login up instead.
    SecondFactor(Hidden),
    /// Change the account's password, proving the current one. Both stay
    /// on this device (the change is an OPAQUE login and registration);
    /// [`Event::PasswordChanged`] follows, or a message saying why not.
    ChangePassword {
        current: Hidden,
        new: Hidden,
    },
    /// Gives this session's login back to the server, keeping this
    /// device's keys: for a session that was not to be remembered, on
    /// leaving. The keys are shared with remembered sessions of the account
    /// on this computer, so they must not go.
    GiveBackLogin,
    /// Set the diagnostic log's level in the program running Heimdall,
    /// until it next starts: how a terminal command reaches Heimdall
    /// running in the background.
    Log(crate::logs::Level),
    Quit,
    /// A command from a program connected through the control socket. The
    /// control socket wraps every command it passes on in this, so a talk
    /// turn a script starts can be told from one started here; a program
    /// cannot unwrap it to pass as the one running Heimdall.
    Scripted(Box<Command>),
}

/// An invitation to a channel, waiting for an answer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InvitationInfo {
    /// What to answer it by.
    pub id: String,
    /// Who sent it.
    pub from: String,
    pub channel: String,
    pub private: bool,
    /// The sender is in your contacts.
    pub contact: bool,
    /// The sender is a contact you verified, and the invitation is signed
    /// with the key you verified for them.
    pub verified: bool,
}

/// Someone who added you as a contact, waiting for you to accept (add
/// them back) or decline.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContactRequestInfo {
    /// What commands name them by.
    pub name: String,
    /// Their full address, name@domain, as shown to people.
    pub address: String,
    /// The name they chose to be shown by, once they shared it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    /// When they added you (Unix time).
    pub since: u64,
}

impl ContactRequestInfo {
    /// How it reads in a list: "Jill Ticket (jill@example.org)", or the
    /// address alone.
    pub fn who(&self) -> String {
        match &self.display_name {
            Some(shown) => format!("{shown} ({})", self.address),
            None => self.address.clone(),
        }
    }
}

/// What server staff do to a channel ([`Command::ServerChannel`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ServerChannelAction {
    /// Close it for everyone.
    Close,
    /// Keep an account out of it.
    Remove(String),
    /// Let an account kept out back in.
    Allow(String),
}

/// One of a channel's staff ([`Event::ChannelStaff`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StaffMember {
    pub address: String,
    /// As the user knows them: a contact's name, or the address.
    pub name: String,
    pub level: heimdall_proto::moderation::Level,
}

/// From the engine to the UI.
// A history item travels whole, as the apps keep it: boxing it would
// change every app for a few bytes per event.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Event {
    /// Logged in. `server` is the WebSocket URL connected to; `role` is
    /// this account's place on the server's staff, if any: offer what it
    /// may do ([`AdminRequest::needs`]).
    Connected {
        name: String,
        address: String,
        server: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<ServerRole>,
        /// Over QUIC; false for the WebSocket fallback.
        quic: bool,
        /// Whether the server has its web pages (the account and admin
        /// pages, logging in through the browser): offer them only then.
        #[serde(default = "crate::yes")]
        web: bool,
        /// Logged in again by itself after the connection was lost
        /// ([`Event::Reconnecting`]): the session carries on, so nothing
        /// is set up anew or moved.
        #[serde(default)]
        resumed: bool,
    },
    /// The connection to the server was lost, or the server is
    /// restarting. The session is kept: the engine connects and logs in
    /// again by itself, for as long as it runs, and `Connected` with
    /// `resumed` follows once it is back. Until then, talking and
    /// everything else that needs the server is refused.
    Reconnecting,
    /// The server gave this device a token to log in with next time. Keep
    /// it somewhere safe, such as the system keyring.
    DeviceToken(Hidden),
    /// Our own status, as set from this or another of our devices.
    OwnStatus(Status),
    /// Our own display name, as set from this or another of our devices.
    OwnProfile { display_name: String },
    /// Whether the server's admins marked our account as a bot, and
    /// whether it asked and waits ([`Command::AskBot`]).
    OwnBot { bot: bool, pending: bool },
    /// Who can hear a conversation, from its encrypted group: each account
    /// with a device in it that checks out, you left out; `online`, how
    /// many others are online there now; `strangers`, in a contact's
    /// conversation, anyone in its group besides the two of you.
    Audience {
        conversation: Target,
        hearers: Vec<Hearer>,
        online: u32,
        strangers: Vec<String>,
    },
    /// Something important enough to stop and tell the user, as in a
    /// message box: someone who should not be is in a conversation, or
    /// someone new and unverified joined one before talking there.
    Warning(String),
    /// This account's place on the server's staff changed while logged in.
    AdminChanged {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        role: Option<ServerRole>,
    },
    /// For server staff: what their role lets them see. Waiting sign-ups,
    /// accounts and bot requests for admins and owners; the server's
    /// settings (which only owners change); reports and blocked channel
    /// names for every role.
    Admin {
        pending: Vec<PendingSignup>,
        accounts: Vec<AccountInfo>,
        /// Accounts asking to be marked as bots, with what each does.
        bots: Vec<PendingBot>,
        settings: heimdall_proto::ServerSettings,
        #[serde(default)]
        reports: Vec<heimdall_proto::Report>,
        #[serde(default)]
        blocked_names: Vec<String>,
    },
    /// For server staff: the server's channels ([`AdminRequest::Channels`]).
    ServerChannels(Vec<heimdall_proto::ServerChannel>),
    /// A channel's staff, owners first, and its rules in words as
    /// `channel info` says them: answer to [`Command::ChannelStaff`], and
    /// again whenever the staff change.
    ChannelStaff {
        channel: String,
        staff: Vec<StaffMember>,
        summary: String,
    },
    /// The server's name as its owners set it, if they did: at login and
    /// when it changes.
    ServerName(Option<String>),
    /// The conversation lists, in display order: channels, then contacts
    /// with Echo first; in each, the pinned first, then the rest as
    /// [`Event::Sort`] says.
    Lists {
        channels: Vec<ChannelInfo>,
        contacts: Vec<ContactInfo>,
    },
    /// Invitations to channels waiting to be joined or declined, and
    /// whether those from verified contacts join at once.
    Invitations {
        waiting: Vec<InvitationInfo>,
        auto_join: bool,
    },
    /// People who added you as a contact and wait for an answer.
    ContactRequests { waiting: Vec<ContactRequestInfo> },
    /// Deafened, or not: when logged in, and whenever it changes.
    Deafened(bool),
    /// Hands-free (VOX) on, or not: when logged in, and whenever it
    /// changes.
    Vox(bool),
    /// How the lists are ordered: the account's order, and this device's
    /// own, which counts instead when set. When the lists first come, and
    /// whenever either changes.
    Sort {
        account: SortOrder,
        here: Option<SortOrder>,
    },
    /// A link to a channel, to copy or show. For an invite-only channel it
    /// lets whoever holds it join, until the channel moves to a new key.
    ChannelLink {
        channel: String,
        link: String,
        private: bool,
    },
    /// Something to tell the user, shown in the activity log and spoken.
    Say(String),
    /// A conversation's encryption is set up on this device: talk in it
    /// is sealed so only its members' devices can listen.
    Secured(Target),
    /// Whether we are in a talk turn: from asking for the floor until we
    /// let go, are refused, or are cut off. The floor being granted plays a
    /// tone instead. `to` is the conversation the turn is (or was to be)
    /// in; `scripted` says a program connected through the control socket
    /// asked for it, not the program running Heimdall.
    Talking {
        on: bool,
        to: Option<Target>,
        scripted: bool,
    },
    /// Where talking that names no conversation goes: the mode, the
    /// conversation chosen in the program running Heimdall, and the one
    /// last heard from. Sent when any of them changes.
    TalkTargets {
        mode: TalkMode,
        selected: Option<Target>,
        last_heard: Option<Target>,
    },
    /// This device is not linked to the account yet. Show `code`, to be
    /// typed on a device the account has ([`Command::LinkDevice`]), or
    /// offer to start over ([`Command::StartOver`]).
    NeedsLink { code: String },
    /// This device has the account's keys now.
    Linked,
    /// A new recovery key, to show the user once so they write it down:
    /// its words, with a space between.
    RecoveryKey { words: Hidden },
    /// A login link for another device, as asked for with
    /// `Command::Send(ClientMessage::LoginLink)`: to show as a QR code for
    /// a phone to scan. It works once, within `seconds`; anyone who has it
    /// can log in as this account.
    LoginLink { link: Hidden, seconds: u32 },
    /// A new device of the account waits to be linked: ask for its code.
    LinkRequested,
    /// The words to compare with a contact, by voice or in person: two
    /// rows of words, one for each of the two accounts, in the same order
    /// on both sides.
    SafetyWords {
        contact: String,
        words: Vec<SafetyRow>,
    },
    /// A contact's keys changed. If they were verified, their audio is held
    /// until [`Command::AcceptKeys`].
    KeysChanged { contact: String, verified: bool },
    /// The server turned the login down; `Closed` follows with the reason.
    /// What that means for a saved login is in the [`Refusal`].
    LoginRefused(Refusal),
    /// Someone nudged us, or a channel we are in.
    Nudged { conversation: Target, from: String },
    /// Worth a desktop or phone notification, for an app not in front: a
    /// message, a reaction to ours, a nudge, a contact request or an
    /// invitation. Never for a muted conversation, nor while busy. What
    /// it says is said or shown as usual too.
    Notify { title: String, body: String },
    /// The server's key for push (VAPID, base64url), to give the push
    /// distributor; `None` when the server sends no pushes. After each
    /// login.
    PushKey(Option<String>),
    /// A history item came or changed: a message (`live` when it just
    /// came, to be read out), a turn heard, missed or played.
    Item {
        conversation: Target,
        item: HistoryItem,
        live: bool,
    },
    /// A conversation's history on this device, oldest first.
    History {
        conversation: Target,
        items: Vec<HistoryItem>,
    },
    /// A history item is gone, by its id here.
    ItemRemoved { conversation: Target, id: i64 },
    /// Turns waiting to be played, per conversation.
    Missed(Vec<(Target, u32)>),
    /// From the server's admins, to everyone.
    Announcement { text: String, at: i64 },
    /// The server's message of the day, if any.
    Motd(Option<String>),
    /// How long the server keeps history for us, as we asked.
    Keep(Retention),
    /// How long the server keeps a conversation's history.
    Retention {
        conversation: Target,
        retention: Retention,
    },
    /// The account a sign-up made waits for an admin to approve it; the
    /// session ends (`Closed` follows).
    SignupPending { address: String },
    /// This account's password was changed from here. Other devices are
    /// logged out; a new device token comes as [`Event::DeviceToken`].
    PasswordChanged,
    /// The password was right, and the account has a second factor on:
    /// ask for a code and answer with [`Command::SecondFactor`]. `totp`
    /// says an authenticator app is on (else only backup codes work, as
    /// for an account with passkeys alone, which can also log in through
    /// the browser). `problem` says what was wrong with the code before.
    SecondFactorNeeded { totp: bool, problem: Option<String> },
    /// An answer about the account's second factors, to a
    /// [`ClientMessage::Security`] request sent with [`Command::Send`]. A
    /// new authenticator app's secret and backup codes come here only, so
    /// they are shown, not spoken into the activity log.
    Security(SecurityEvent),
    /// The account's devices that stay logged in, newest first.
    Devices(Vec<DeviceInfo>),
    /// A server invitation was made: `code` and `link` are shown this once.
    /// `scripted` when a program connected through the control socket
    /// asked for it: the socket gives it to that program alone.
    InviteCreated {
        invite: InviteInfo,
        code: String,
        link: String,
        #[serde(default)]
        scripted: bool,
    },
    /// The server invitations this account may see.
    Invites(Vec<InviteInfo>),
    /// The session is over; the text says why.
    Closed(String),
}

/// Whether `msg` asks the server for a new server invitation.
fn asks_invite(msg: &ClientMessage) -> bool {
    matches!(
        msg,
        ClientMessage::Invite {
            request: heimdall_proto::InviteRequest::Create { .. }
        }
    )
}

/// An invitation from the server, with its maker's name on one line.
fn clean_invite(invite: InviteInfo) -> InviteInfo {
    InviteInfo {
        by: invite.by.map(|b| one_line(&b, MAX_SERVER_TEXT)),
        ..invite
    }
}

/// How a device reads in a list: "Kim's laptop (this device), logged in
/// 1 Dec 09:00, last used 14:05".
pub fn describe_device(d: &DeviceInfo) -> String {
    let mut text = d.name.clone();
    if d.this_device {
        text.push_str(" (this device)");
    }
    text.push_str(&format!(
        ", logged in {}",
        crate::history::when(d.created_at)
    ));
    if let Some(seen) = d.last_seen {
        text.push_str(&format!(", last used {}", crate::history::when(seen)));
    }
    text
}

/// How an invite reads in a list: "Invite 3: 1 use left, expires
/// 17 Dec 14:05, created by Kim".
pub fn describe_invite(i: &InviteInfo) -> String {
    let left = if i.uses_left == 1 {
        "1 use left".to_string()
    } else {
        format!("{} uses left", i.uses_left)
    };
    let by = match &i.by {
        Some(by) => format!(", created by {by}"),
        None => ", created on the server".to_string(),
    };
    format!(
        "Invite {}: {left}, expires {}{by}",
        i.id,
        crate::history::when(i.expires_at)
    )
}

/// Why the server turned a login down, as far as a saved login goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Refusal {
    /// The password, or the saved login or link, is not (or no longer)
    /// good: a saved login is forgotten.
    Invalid,
    /// Something only a person can change: the account is disabled or
    /// waits for an admin, or this version is too old for the server. A
    /// saved login is kept, but trying again by itself does not help.
    Blocked,
    /// For now: too many attempts or connections, the server busy or
    /// failing, a login that took too long. A saved login is kept; trying
    /// again later may work.
    ForNow,
}

/// What a refusal at login means, from the server's message. The server
/// says it in words only (the protocol has no code for it), so only the
/// messages it sends for a bad password or a dead login count as
/// [`Refusal::Invalid`]; anything not known is [`Refusal::ForNow`], so a
/// good saved login is never thrown away on a passing fault.
pub fn refusal(message: &str) -> Refusal {
    // Older servers word these in lower case with no final stop; newer
    // ones as sentences. Both count.
    let m = message.trim().trim_end_matches('.').to_lowercase();
    let starts = |s: &str| m.starts_with(s);
    if m == "wrong username or password"
        || m == "wrong address or password"
        || starts("that login link or saved login is no longer valid")
        || starts("this app was not given the right to talk")
        || starts("this app is not allowed to talk")
    {
        Refusal::Invalid
    } else if m == "this account is disabled"
        || m == "this account is waiting for an admin to approve it"
        || starts("this server speaks protocol version")
        || starts("this server uses protocol version")
        || m == "that device id is not valid"
    {
        Refusal::Blocked
    } else {
        Refusal::ForNow
    }
}

/// The microphone side.
pub trait Mic {
    /// Start sending encoded frames to the packet channel, at `quality`.
    fn begin_turn(&self, quality: crate::audio::Quality);
    /// Stop; the packet channel then gets one empty packet once the last
    /// frame is out.
    fn end_turn(&self);
    /// Opens the microphone chosen in [`crate::audio_settings`] in place
    /// of this one. Says which it is, or why there is none.
    fn reopen(&self) -> Result<String, String> {
        Err("the microphone cannot change here".into())
    }
}

/// The speaker side.
pub trait Speaker {
    /// An incoming turn starts, encoded with `codec`.
    fn voice_started(&mut self, stream: u32, codec: crate::audio::Codec);
    /// One encoded frame of an incoming turn.
    fn voice_frame(&mut self, stream: u32, seq: u32, payload: &[u8]);
    fn voice_ended(&mut self, stream: u32);
    /// An incoming turn stops playing now, what is waiting of it dropped,
    /// as deafening or muting its talker does. Speakers that cannot drop
    /// it end it as usual.
    fn voice_cut(&mut self, stream: u32) {
        self.voice_ended(stream);
    }
    fn tone(&mut self, tone: Tone);
    /// How loud to play an incoming turn, from its start: 1.0 as it
    /// comes. Speakers that cannot change it ignore it.
    fn voice_gain(&mut self, _stream: u32, _gain: f32) {}
    /// While you talk, how loud every voice plays, from 0.0 (not at all,
    /// and what is said meanwhile is dropped) to 1.0 (as usual); `None`
    /// once you stop. Speakers that cannot change it ignore it.
    fn duck(&mut self, _gain: Option<f32>) {}
    /// Half duplex: while you talk (`true`), nothing plays but the sounds
    /// of your own turn; every other voice and sound is dropped, not
    /// played later. Speakers that cannot ignore it.
    fn hush(&mut self, _on: bool) {}
    /// Plays a stream `speed` times as fast, its pitch kept: for a stored
    /// turn, just after it starts. Speakers that cannot ignore it.
    fn voice_speed(&mut self, _stream: u32, _speed: f32) {}
    /// Opens the speakers chosen in [`crate::audio_settings`] in place of
    /// these. Says which they are, or why there are none.
    fn reopen(&mut self) -> Result<String, String> {
        Err("the speakers cannot change here".into())
    }
}

/// Turns that go out smoothly, after the quality was lowered, before it
/// goes a step back up.
const SMOOTH_TURNS_TO_RISE: u8 = 3;

/// Said when Echo is asked for after it was removed.
const ECHO_REMOVED: &str =
    "Echo, the test contact, is not in your contacts. Adding a contact named echo brings it back.";

/// How long after connecting to wait for the first contact to come
/// online, before counting them.
const ARRIVALS_FIRST: Duration = Duration::from_secs(3);
/// How long after the last contact came online, or a conversation opened,
/// to wait for more before counting them.
const ARRIVALS_SETTLE: Duration = Duration::from_millis(1500);
/// The longest to wait, from the lists loading, before counting them.
const ARRIVALS_AT_MOST: Duration = Duration::from_secs(10);

/// What is said of the contacts online just after connecting.
pub fn online_count_text(online: usize) -> String {
    match online {
        0 => "No contacts online.".to_string(),
        1 => "1 contact online.".to_string(),
        n => format!("{n} contacts online."),
    }
}

/// How a list row gives a volume set: ", volume 150%", or with this
/// computer's own, ", volume 80% here"; nothing as
/// it comes.
pub fn volume_words(volume: Option<u16>, local: Option<u16>) -> String {
    // Not synced: the account's does not count here.
    let volume = volume.filter(|_| crate::audio_settings::get().sync_volumes);
    match (local, volume) {
        (Some(v), None) if v != 100 => format!(", volume {v}%"),
        (Some(_), None) => String::new(),
        (Some(v), _) => format!(", volume {v}% here"),
        (None, Some(v)) if v != 100 => format!(", volume {v}%"),
        _ => String::new(),
    }
}

/// What is said when someone adds you as a contact.
pub fn contact_request_text(address: &str) -> String {
    format!(
        "{address} wants to add you as a contact. Answer it under Invites and requests, or with contact requests."
    )
}

/// What is said when the server plans a restart: "The server restarts in 5
/// minutes: Updating."
pub fn restart_planned_text(seconds: u32, reason: Option<&str>) -> String {
    let when = heimdall_proto::duration_words(seconds);
    match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(reason) => {
            let end = if reason.ends_with(['.', '!', '?']) {
                ""
            } else {
                "."
            };
            format!("The server restarts in {when}: {reason}{end}")
        }
        None => format!("The server restarts in {when}."),
    }
}

/// Whether a host is this computer or the local network, where a test
/// server may run without TLS: loopback, localhost, a name under
/// .localhost or .test, or a private IP address.
pub fn is_local_host(host: &str) -> bool {
    use std::net::IpAddr;
    let host = host
        .trim_matches(['[', ']'])
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host == "localhost" || host.ends_with(".localhost") || host.ends_with(".test") {
        return true;
    }
    match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => ip.is_loopback() || ip.is_private() || ip.is_link_local(),
        Ok(IpAddr::V6(ip)) => {
            ip.is_loopback()
                || ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| v4.is_loopback() || v4.is_private())
        }
        Err(_) => false,
    }
}

/// Text from elsewhere (the server, other people) made safe to show and
/// speak: no control characters, which could move a terminal's cursor or
/// change its colours, and no marks that reverse the way text reads. Line
/// breaks are kept (only `\n`: the Unicode line and paragraph separators,
/// which some terminals and screen readers also break at, go); tabs become
/// spaces.
pub fn printable(text: &str) -> String {
    text.chars()
        .filter_map(|c| match c {
            '\n' => Some('\n'),
            '\t' => Some(' '),
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{2028}' | '\u{2029}' => None,
            c if c.is_control() => None,
            c => Some(c),
        })
        .collect()
}

/// As [`printable`], on one line and at most `max` characters long.
fn one_line(text: &str, max: usize) -> String {
    let text = printable(text).replace('\n', " ");
    crate::history::cut(text.trim(), max).to_string()
}

/// The longest message from the server shown, in characters.
const MAX_SERVER_TEXT: usize = 500;

/// Turns what the user typed into a WebSocket URL. A host without a scheme
/// is reached over TLS (wss://, on the standard port unless one is given),
/// so the password never goes in the clear; only a test server on this
/// computer or the local network gets plain ws:// on Heimdall's port.
pub fn server_url(server: &str) -> String {
    let server = server.trim().trim_end_matches('/');
    let typed_scheme = server.contains("://");
    let Ok(mut url) = reqwest::Url::parse(&if typed_scheme {
        server.to_string()
    } else {
        format!("wss://{server}")
    }) else {
        // Not an address: connecting says so.
        return server.to_string();
    };
    if !typed_scheme && url.host_str().is_some_and(is_local_host) {
        // Both are special schemes, so this cannot fail.
        let _ = url.set_scheme("ws");
    }
    if url.path() == "/" {
        url.set_path("/ws");
    }
    // The parser leaves out a port that is the scheme's own (80 for
    // ws), so whether one was typed is read from the text.
    let typed_port = url
        .host_str()
        .is_some_and(|host| server.to_ascii_lowercase().contains(&format!("{host}:")));
    if url.scheme() == "ws" && url.port().is_none() && !typed_port {
        let _ = url.set_port(Some(DEFAULT_PORT));
    }
    url.to_string()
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
    /// On the connection now.
    Account(Frame),
    /// A room request: held until the server sends the challenge that
    /// opens rooms, right after login.
    Room(Frame),
}

fn account(msg: ClientMessage) -> Out {
    Out::Account(Frame::Text(msg.to_json()))
}

fn room(request: RoomRequest) -> Out {
    Out::Room(Frame::Text(ClientMessage::Room { request }.to_json()))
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
    /// Who the turn's signed note says is talking: their address and
    /// device. Audio sealed by anyone else in the room is dropped. None for
    /// Echo.
    talker: Option<(String, String)>,
    /// The turn's id: only audio sealed for this turn opens.
    turn: Turn,
    /// What its audio is encoded with.
    codec: crate::audio::Codec,
    /// The first frame's authenticated counter: frames are put in order
    /// by their counters from it, not by the server's numbers.
    base: Option<u64>,
    /// A verified contact whose keys changed: not played until accepted.
    held: bool,
    /// Not heard (solo on another conversation): its audio is dropped.
    ignored: bool,
    /// Its audio as played, by sealed counter, to keep in the history.
    recorded: Vec<(u64, Vec<u8>)>,
    /// When it started, by our clock.
    at: u64,
    started: Instant,
    /// When a frame of it last came: a turn whose end never comes (the
    /// message lost, the server gone quiet) ends here after
    /// [`STREAM_SILENCE`] without one.
    heard: tokio::time::Instant,
    /// Already told the user a frame would not open.
    warned: bool,
    /// The turn's log span.
    span: tracing::Span,
    /// Frames played and frames that would not open, for the log.
    frames: u32,
    failed: u32,
}

/// One account's row of safety words ([`Event::SafetyWords`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SafetyRow {
    /// Whose keys the words stand for: an address.
    pub address: String,
    /// Whether that is this account.
    pub own: bool,
    pub words: Vec<String>,
}

impl SafetyRow {
    /// The row as one line to show or speak: whose keys it stands for,
    /// then its words.
    pub fn line(&self) -> String {
        let whose = if self.own {
            format!("{} (you)", self.address)
        } else {
            self.address.clone()
        };
        format!("{whose}: {}", self.words.join(" "))
    }
}

/// What members post to a room, sealed with its group's keys.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Note {
    /// Here, this available. `hello` asks the others to say they are
    /// here too. `profile` is our profile key and version: the status
    /// message and display name are in the profile.
    Presence {
        #[serde(default)]
        availability: Availability,
        #[serde(default)]
        hello: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<heimdall_e2ee::ProfileShare>,
    },
    /// Sent with a request to talk, so listeners know who it is. `turn`
    /// is the turn's random id: its audio opens only with it. `codec` is
    /// what its audio is encoded with.
    Talk {
        turn: String,
        #[serde(default, skip_serializing_if = "is_opus")]
        codec: crate::audio::Codec,
    },
    /// A text message, sent as an MLS application message. `id` is a UUID
    /// (version 7), so a copy that comes twice shows once. `reply_to` is
    /// the id of the message or turn it answers, if it answers one: sealed
    /// with the rest, so the server does not learn what answers what.
    Text {
        id: String,
        body: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply_to: Option<String>,
    },
    /// Get the others' attention.
    Nudge,
    /// Delete a message or turn (`id`, its own id) for everyone: sent, as
    /// a text message is, by its sender or by one of the channel's admins.
    /// The server's word alone deletes nothing here.
    Remove { id: String },
    /// A reaction to a message or turn (`id`, its own id): an emoji or a
    /// short word, added (`on`) or taken back. Sealed like a message, so
    /// the server does not learn who reacted to what.
    React { id: String, emoji: String, on: bool },
}

fn is_opus(codec: &crate::audio::Codec) -> bool {
    *codec == crate::audio::Codec::Opus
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

/// How long the server keeps invitations, in days.
const INVITE_DAYS: u64 = 30;

/// How far a note's time may be from ours: clocks differ a little.
const NOTE_FRESH_SECONDS: u64 = 300;

/// A difference from the server's clock this big is said: well inside
/// [`NOTE_FRESH_SECONDS`], so it is said before it matters.
const CLOCK_SAY_SECONDS: u64 = 120;

/// How often notes from one sender that were not believed for their time
/// are said.
const CLOCK_TOLD_EVERY: Duration = Duration::from_secs(600);

/// How long a difference between clocks is, in words: "12 minutes",
/// "3 days 4 hours".
fn gap_words(seconds: u64) -> String {
    let span = jiff::Span::new()
        .seconds(
            i64::try_from(seconds)
                .unwrap_or(i64::MAX)
                .min(3_000_000_000),
        )
        .round(
            jiff::SpanRound::new()
                .largest(jiff::Unit::Day)
                .smallest(jiff::Unit::Minute)
                .days_are_24_hours(),
        );
    match span {
        Ok(span) => span_words(&span),
        Err(_) => format!("{} minutes", seconds / 60),
    }
}

/// A span of time in words, as people say it: "1 minute", "1.5 seconds",
/// "3 days 4 hours".
pub(crate) fn span_words(span: &jiff::Span) -> String {
    use jiff::fmt::friendly::{Designator, FractionalUnit, Spacing, SpanPrinter};
    SpanPrinter::new()
        .designator(Designator::Verbose)
        .spacing(Spacing::BetweenUnitsAndDesignators)
        .comma_after_designator(false)
        .fractional(Some(FractionalUnit::Second))
        .span_to_string(span)
}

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
    /// The admins trusted for each channel, by channel (as
    /// [`heimdall_proto::channel_key`] folds its name): the newest roster
    /// of its chain this account accepted, the first seen or one that
    /// follows from it.
    #[serde(default)]
    channel_rosters: std::collections::BTreeMap<String, moderation::TrustedRoster>,
    /// The newest version seen of the signed device lists of this account
    /// and of its contacts, by address: an older list is never taken, on
    /// any device or after a restart.
    #[serde(default)]
    device_lists: std::collections::BTreeMap<String, u64>,
    /// Contacts taken off the list, by us or by them: the keys trusted for
    /// them, so adding them again, or an invitation from them, with other
    /// keys counts as their keys changing rather than someone new.
    #[serde(default)]
    removed: Vec<RemovedContact>,
    /// The newest version of each channel's rules accepted, by channel
    /// (lower case): the server may not hand back older ones, which could
    /// leave out a ban, on another device or after a restart.
    #[serde(default)]
    rules_versions: std::collections::BTreeMap<String, u64>,
    /// Invite-only channels' room keys, base64, by channel (lower case).
    #[serde(default)]
    private_channels: std::collections::BTreeMap<String, String>,
    /// Invitations to channels waiting for an answer.
    #[serde(default)]
    invitations: Vec<channels::Invitation>,
    /// Invitations from verified contacts join at once.
    #[serde(default)]
    auto_join: bool,
    /// Channels the server has everyone join that were offered to this
    /// account already, by channel key: each is joined once, so one left
    /// stays left.
    #[serde(default)]
    server_channels_joined: std::collections::BTreeSet<String>,
    /// How the lists are ordered, after the pinned conversations.
    #[serde(default)]
    sort: SortOrder,
    /// The test contact Echo was taken off the contacts list; adding a
    /// contact named echo brings it back.
    #[serde(default)]
    echo_removed: bool,
    /// Channels declined or left lately, so the server cannot hand an old
    /// invitation to them back.
    #[serde(default)]
    declined: Vec<channels::Declined>,
    /// Channels this account's admins must move to a new key, by room,
    /// with whether the new one is public: kept until the move is made,
    /// so a ban is never left half done by a lost connection.
    #[serde(default)]
    pending_moves: std::collections::BTreeMap<String, bool>,
    /// The display name and the profile key.
    #[serde(default)]
    profile: people::OwnProfile,
    /// Conversations' mute and read-aloud switches, where set.
    #[serde(default)]
    conversations: std::collections::BTreeMap<String, people::ConversationPrefs>,
}

/// What is kept of a contact taken off the list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct RemovedContact {
    name: String,
    /// The identity key trusted for them, base64.
    key: String,
    #[serde(default)]
    verified: bool,
}

/// Removed contacts kept; the oldest go first.
const MAX_REMOVED: usize = 500;

impl Vault {
    /// Takes a contact off the list, remembering the keys trusted for them.
    fn remove_contact(&mut self, name: &str) {
        let (gone, kept): (Vec<SavedContact>, Vec<SavedContact>) =
            std::mem::take(&mut self.contacts)
                .into_iter()
                .partition(|c| c.name.eq_ignore_ascii_case(name.trim()));
        self.contacts = kept;
        for c in gone {
            self.removed
                .retain(|r| !r.name.eq_ignore_ascii_case(&c.name));
            self.removed.push(RemovedContact {
                name: c.name,
                key: c.key,
                verified: c.verified,
            });
        }
        let extra = self.removed.len().saturating_sub(MAX_REMOVED);
        self.removed.drain(..extra);
    }

    /// A contact is on the list again: what was kept of them is in it now.
    fn forget_removed(&mut self, name: &str) {
        self.removed
            .retain(|r| !r.name.eq_ignore_ascii_case(name.trim()));
    }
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
    /// How available each of the room's other connections said it is:
    /// each device of an account says so for itself.
    avail: HashMap<u32, Availability>,
    /// A `Fetch` is out.
    fetching: bool,
    /// Changes turned away in a row; after a few, give up until something
    /// changes.
    failures: u32,
    /// Times someone took this device out of the group; after a few, stop
    /// joining again until the next session.
    removals: u32,
    /// The room was told we are here, with our status, since it was last
    /// found to hold only members who check out.
    announced: bool,
    /// [`Event::Secured`] was sent and our presence posted.
    secured: bool,
    /// The user heard about a failure already.
    warned: bool,
    /// Every member of the group checks out and is known: only then does
    /// audio go to it. A member who should not be there could otherwise
    /// listen until they are taken out.
    clean: bool,
    /// The longest turn here, in seconds; 0 for none known.
    talk_limit: u32,
    /// For a channel: its admins and rules.
    channel: Option<moderation::ChannelInfo>,
    /// How long the server keeps its history, and its newest number there.
    retention: Retention,
    last: u64,
    /// Asked the server for what was said since this device last caught
    /// up.
    caught_up: bool,
    /// The server's sealed copies of a channel's welcome message: their
    /// epochs and bytes. Any may be stale or not the one the rules pin.
    welcome: Vec<(u64, Vec<u8>)>,
    /// The epoch this device sealed the welcome message again for, in the
    /// background, so it does so once.
    resealed: Option<u64>,
    /// Where the channel moved, as the server said.
    moved: Option<channels::Moved>,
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
    /// The devices that are the account's: certified by its identity key
    /// and on its newest signed device list.
    devices: Vec<DeviceCert>,
}

/// How long a device goes before it renews its own keys in a group, so
/// that keys stolen from it once stop opening what is said later.
const RENEW_EVERY: Duration = Duration::from_secs(7 * 24 * 3600);

/// A device also renews its keys in a room after sending this many
/// messages and turns there.
const RENEW_AFTER_SENDING: u32 = 100;

/// How often the rooms are checked for keys due to be renewed.
const RENEW_CHECK: Duration = Duration::from_secs(600);

/// Whether a device's keys in a room are due to be renewed: `age` since it
/// last renewed them (or joined), `sent` messages and turns since, and
/// `spread`, a part of the period that differs per device so that a
/// room's devices do not all renew at the same moment.
fn renew_due(age: Duration, sent: u32, spread: Duration) -> bool {
    sent >= RENEW_AFTER_SENDING || age >= RENEW_EVERY + spread
}

/// Turned-away changes to try again before giving up.
const MAX_GROUP_FAILURES: u32 = 5;

/// Times this device may be taken out of a group and join again in one
/// session. A few are normal while others catch up with changed keys;
/// many more means someone keeps taking us out, and joining again would
/// never end.
const MAX_REMOVALS: u32 = 30;

/// Frames held while waiting for the floor: two seconds.
const MAX_HELD: usize = 100;

/// Least time between two directory lookups of one account, unless asked.
const LOOKUP_EVERY: Duration = Duration::from_secs(30);

/// Soonest to look an account up again when a member shows keys or a
/// device the directory did not list.
const RECHECK_AFTER: Duration = Duration::from_secs(3);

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
    /// Whether `m` belongs in the group by what every member can check
    /// for itself: the directory, the account's signed device list, the
    /// channel's signed rules, and whose room it is. Members who do not
    /// are taken out. Nothing only this account knows counts here, so
    /// that honest members come to the same answer and do not take each
    /// other's members out.
    fn belongs(&self, m: &Member) -> bool {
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
        match self.directory.get(&m.address) {
            Some((key, devices)) => {
                key.as_ref() == Some(&m.identity_key) && devices.contains(&m.device)
            }
            // Not looked up yet: kept until the directory answers, but
            // the room is not clean meanwhile.
            None => true,
        }
    }

    /// Whether `m` is heard and sent to: it belongs, and for a contact
    /// its identity key is one this account trusts for them. A contact
    /// whose keys changed stays in the group, unheard, and nothing is sent
    /// while they are in it, until the user accepts the new keys.
    fn trusted(&self, m: &Member) -> bool {
        if !self.belongs(m) {
            return false;
        }
        m.address == self.me
            || self
                .pins
                .get(&m.address)
                .is_none_or(|pins| pins.contains(&m.identity_key))
    }

    /// Whether the directory has said who `m` is.
    fn known(&self, m: &Member) -> bool {
        m.address == self.me
            || (self.directory.contains_key(&m.address) && !self.refreshing.contains(&m.address))
    }
}

struct Session<'a, M: Mic, S: Speaker> {
    /// What outlives this connection.
    kept: &'a mut Kept,
    /// This session carries on one whose connection was lost.
    resumed: bool,
    /// The server said it is restarting, and when it expects to be back.
    restarting: Option<u32>,
    /// The app asked the server to end this login: the connection
    /// closing next is the answer, not a fault.
    leaving: bool,
    /// The log span of our talk turn, while one is on.
    turn_span: tracing::Span,
    /// The log span of each room, by room id.
    room_spans: HashMap<String, tracing::Span>,
    url: String,
    /// Whether the connection is QUIC.
    quic: bool,
    /// Whether the server's web pages are there, as its discovery
    /// document said (yes when it did not say).
    web: bool,
    /// The address, or bare name, the login was for, as typed. Empty for
    /// a token alone.
    login_as: String,
    mic: &'a M,
    speaker: &'a mut S,
    events: &'a mut (dyn FnMut(Event) + Send),
    /// Our name as the server spells it, and our address in lower case.
    me: String,
    address: String,
    domain: String,
    talk: Talk,
    /// No voices play: from [`crate::audio_settings`] when the session
    /// starts, and as [`Command::SetDeafened`] changes it.
    deafened: bool,
    /// When each sender's notes were last said not to be believed for
    /// their time, so it is said once in a while, not for every one.
    clock_told: HashMap<String, Instant>,
    /// Said this session that the device could not keep up.
    told_too_slow: bool,
    /// The newest server invite asked for came from a program connected
    /// through the control socket: its code goes to that program only.
    invite_scripted: bool,
    /// The turn on was started by VOX, so VOX ends it.
    vox_turn: bool,
    /// When we asked for the floor, to give up if no answer comes.
    asked_at: Option<tokio::time::Instant>,
    /// Requests for the floor we gave up waiting for, whose answers have
    /// not come: the server answers in order, so the next answers are
    /// theirs, not the turn asked for since, whose note and key differ.
    stale_floor: u32,
    /// When we let go of a granted floor, to end the turn even if the
    /// encoder never hands over its last frame.
    released_at: Option<tokio::time::Instant>,
    /// A turn VOX is starting: it never goes ahead past a warning, which
    /// only the talk key does.
    vox_asking: bool,
    /// A device in use went away during a turn: opened again once it is
    /// over.
    reopen_due: bool,
    held: Vec<Vec<u8>>,
    seq: u32,
    talk_to: Option<Source>,
    /// The conversation of our turn, and whether a script asked for it,
    /// for [`Event::Talking`].
    talk_target: Option<Target>,
    talk_scripted: bool,
    /// The conversation chosen in the program running Heimdall.
    selected: Option<Target>,
    /// The conversation last heard from, for replying.
    last_heard: Option<Target>,
    talk_mode: TalkMode,
    my_stream: Option<u32>,
    /// Incoming turns by stream. Echo's and rooms' never share a number:
    /// the server sets `ECHO_STREAM` on Echo's.
    streams: HashMap<u32, Incoming>,
    keys: Device,
    echo: LocalKey,
    /// The account's published keys and devices.
    identity: Option<IdentityInfo>,
    devices: Vec<DeviceCert>,
    /// The challenge that opens rooms, sent right after login.
    challenge: Option<Vec<u8>>,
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
    /// This device has been idle for a while ([`Command::SetIdle`]):
    /// shown as away while the account is available.
    idle: bool,
    /// Where pushes go, once the app asked for them.
    push: Option<PushTarget>,
    /// Whether the server sends pushes: it gave a key.
    push_on: bool,
    /// Rooms watched for push, and when: set again daily, as the server
    /// forgets watches not set again for a month.
    watched: HashMap<String, std::time::Instant>,
    /// Contacts seen online, to say when that changes.
    online: HashSet<String>,
    /// Just after connecting, the contacts there were then, whose coming
    /// online is counted in one sentence rather than said one by one;
    /// `None` once that is said.
    arriving: Option<HashSet<String>>,
    /// When to count them: a moment after the last of them came, and
    /// never later than [`ARRIVALS_AT_MOST`] after the lists loaded.
    arrivals_due: Option<tokio::time::Instant>,
    /// When the lists first loaded, to bound [`Session::arrivals_due`].
    arrivals_from: tokio::time::Instant,
    directory: HashMap<String, Listing>,
    looked_up: HashMap<String, Instant>,
    /// Accounts being added, waiting for the directory.
    adding: HashSet<String>,
    /// Channel lookups: query to whether it was to create the channel.
    channel_asks: HashMap<String, bool>,
    /// The first rosters of channels asked to be made, until the server
    /// answers.
    creating: HashMap<String, moderation::TrustedRoster>,
    /// Invite-only channels asked for, by room: name, key and first roster.
    creating_private: HashMap<String, (String, RoomKey, moderation::TrustedRoster)>,
    /// How channels being made start, by [`heimdall_proto::channel_key`]:
    /// done once this account is seen to be the admin.
    channel_setup: HashMap<String, NewChannel>,
    /// What a channel being made starts with, said once it is made: by
    /// [`heimdall_proto::channel_key`].
    first_rules_told: HashMap<String, Vec<String>>,
    /// This account's signed device list, as the server has it, checked.
    device_list: Option<heimdall_proto::DeviceList>,
    /// The version of the device list this device sent last.
    list_sent: Option<u64>,
    /// The newest version seen this session of other accounts' device
    /// lists, by address; contacts' are in the vault as well.
    list_versions: HashMap<String, u64>,
    /// Accounts whose device list the server rolled back, said once.
    list_warned: HashSet<String>,
    /// Members taken out of a group by another account, waiting for the
    /// directory's newest word on them before they are looked into.
    removals: Vec<heimdall_e2ee::Removal>,
    /// Removals nothing justified that the user was told about: by room
    /// and who made them, once each.
    removals_told: HashSet<(String, String)>,
    /// When this device last renewed its keys in a room (seconds since
    /// 1970), and what it sent there since.
    renewed: HashMap<String, u64>,
    renewed_unsaved: HashSet<String>,
    sent_since: HashMap<String, u32>,
    /// When to look again for rooms whose keys are due to be renewed.
    renew_at: tokio::time::Instant,
    /// See [`renew_due`]: this session's share of the spread.
    renew_spread: Duration,
    /// Channels this device, as an admin, is moving to a new room, by room.
    moves: HashMap<String, channels::PendingMove>,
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
    recovering: Option<Hidden>,
    /// See [`Policy::refreshing`].
    refreshing: HashSet<String>,
    /// Accounts to look up again, and when: see [`Session::recheck_due`].
    recheck: HashMap<String, tokio::time::Instant>,
    /// Logged out for good: delete the keys when the session ends.
    wipe: bool,
    /// The server's message of the day, as it last said.
    motd_now: Option<String>,
    /// Audio for turns not announced yet, with when it came.
    early: Vec<(Instant, Vec<u8>)>,
    /// Our turn's id, for sealing its audio.
    turn: Turn,
    /// When to sound that our turn is nearly at its time limit.
    warn_at: Option<tokio::time::Instant>,
    /// The id of our last Echo turn: only its playback opens.
    echo_turn: Turn,
    /// An Echo recording was made and its playback is still to come.
    echo_pending: bool,
    /// Others' turn ids seen lately, so a note sent again is ignored.
    seen_turns: HashMap<Turn, Instant>,
    /// Set to end the session, with the reason.
    end: Option<String>,
    /// This device's own history.
    history: History,
    /// Makes the tokens that delete what this device sent from the
    /// server's store.
    removal_key: zeroize::Zeroizing<[u8; 32]>,
    /// How many items of a conversation's history to show.
    history_shown: u32,
    /// How long the server keeps history at most.
    server_retention: Retention,
    /// The server's channels as staff last listed them, to name one by.
    server_channels: Vec<heimdall_proto::ServerChannel>,
    /// Who nudged us lately.
    nudges: HashMap<String, Instant>,
    /// A stored turn playing, or waiting to.
    replay: Option<messages::Replay>,
    /// A stored turn being downloaded: room and number.
    downloading: Option<(String, u64)>,
    last_played: Option<(String, i64)>,
    /// Our turn's audio as sent, and when it started.
    own_frames: Vec<(u64, Vec<u8>)>,
    /// What our turn is encoded with.
    own_codec: crate::audio::Codec,
    /// Where automatic quality has brought our turns, from how the
    /// connection kept up.
    auto_quality: crate::audio::Quality,
    /// Half duplex hushed the speakers for our turn.
    hushed: bool,
    /// Our turn began: how it goes out is tallied from now.
    link_begin: bool,
    /// Our turn is over: how it went out is judged.
    link_judge: bool,
    /// Turns that went out smoothly since the quality last changed.
    smooth_turns: u8,
    own_at: u64,
    own_started: Instant,
    /// A password change waiting for the server's answer.
    changing: Option<PasswordChange>,
    /// Others' profiles as this device knows them, by address.
    profiles: HashMap<String, people::KnownProfile>,
    /// For each invite-only conversation, who was in it when this account
    /// last spoke there.
    spoke: HashMap<String, std::collections::BTreeSet<String>>,
    /// This device's own pins, by conversation (as the vault's prefs key
    /// them): true pinned, false not, whatever the account says.
    local_pins: HashMap<String, bool>,
    /// This device's own order for the lists, if it has one.
    local_sort: Option<SortOrder>,
    /// The order last told the app, to tell it again only on a change.
    sort_told: Option<(SortOrder, Option<SortOrder>)>,
    /// `profiles`, `spoke` or the pins and order changed and are to be
    /// kept.
    people_changed: bool,
    /// Who had devices in each group when last looked, by room: joins and
    /// leaves are told from it.
    group_accounts: HashMap<String, std::collections::BTreeSet<String>>,
    /// Strangers in contacts' rooms the user was warned of, by room.
    strangers_told: HashMap<String, std::collections::BTreeSet<String>>,
    /// Our profile key and version as last sent this session.
    profile_sent: Option<heimdall_e2ee::ProfileShare>,
    /// Our display name as last told the UI.
    own_shown: Option<String>,
    /// Where our account stands as a bot, from the server
    /// ([`Event::OwnBot`]).
    own_bot: Option<(bool, bool)>,
    /// Accounts the server's admins marked as bots, by address, from the
    /// directory.
    bots: HashSet<String>,
    /// Whether the server was told to hide this connection.
    hidden_sent: bool,
    /// Say who can hear as a turn starts.
    say_listeners: bool,
}

/// A password change from this device, between its two steps: the OPAQUE
/// login with the current password and the registration of the new one.
struct PasswordChange {
    login: heimdall_opaque::ClientLogin,
    registration: heimdall_opaque::ClientRegistration,
    current: Hidden,
    new: Hidden,
}

/// Why a session ended.
enum End {
    /// For good: logged out, or something only the person can sort out.
    /// The text is the reason `Closed` gives.
    Final(String),
    /// The server turned the login down, with its reason.
    Refused(Refusal, String),
    /// The connection broke, or the server closed it without saying why.
    Lost(String),
    /// The server said it is restarting and closed the connection: it
    /// expects to be back in about this many seconds.
    Restarting(u32),
}

/// The connection broke while sending: counts as [`End::Lost`].
#[derive(Debug)]
struct LinkLost(String);

impl std::fmt::Display for LinkLost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Connection lost: {}", self.0)
    }
}

impl std::error::Error for LinkLost {}

/// What kind of message or command `value` is, for the log: the name of
/// its variant, and nothing of what it carries.
pub fn kind(value: &impl std::fmt::Debug) -> String {
    format!("{value:?}")
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(40)
        .collect()
}

/// Sends on the connection; a failure is the connection being lost.
async fn send_on(link: &mut transport::Link, frame: Frame) -> anyhow::Result<()> {
    if let Frame::Text(text) = &frame
        && tracing::enabled!(tracing::Level::TRACE)
    {
        // The message's kind only: the "type" its JSON starts with.
        let kind: String = text
            .split('"')
            .nth(3)
            .unwrap_or_default()
            .chars()
            .take(40)
            .collect();
        tracing::trace!(message = %kind, "to the server");
    }
    link.send(frame)
        .await
        .map_err(|e| anyhow::Error::new(LinkLost(format!("{e:#}"))))
}

/// What the engine keeps from one connection to the next, so that a lost
/// connection costs a pause and not a trip back to the login page.
struct Kept {
    /// The login to come back with: the device token the session started
    /// with, or the one the server gave it. In memory only.
    token: Option<Hidden>,
    /// The person did not ask to stay logged in on this device: the token
    /// is asked for all the same, to reconnect with, but it is never
    /// handed to the app to save, and it is given back to the server when
    /// the session ends.
    session_only: bool,
    /// Our address once logged in, to log in as again.
    address: String,
    /// Logged in at least once.
    got_in: bool,
    /// Logged in on the connection that just ended.
    in_now: bool,
    /// This device's settings the app gave the engine
    /// ([`Kept::is_setting`]), given to each new connection's session.
    settings: Vec<Command>,
    /// What the server last said was wrong before it closed the
    /// connection, such as that the password was changed: the reason
    /// given if it then refuses the kept login. With when it said so:
    /// only what came just before the connection ended counts.
    told: Option<(String, std::time::Instant)>,
    /// Asked to log out for good while not connected: this device's keys
    /// and history are deleted when the engine stops.
    wipe: bool,
}

impl Kept {
    fn new(login: &Login) -> Kept {
        Kept {
            // A saved device token is still good after a login with it; a
            // one-time link's is not, but the server then gives a new one.
            token: match &login.secret {
                Secret::Token(token) => Some(token.clone()),
                _ => None,
            },
            session_only: login.remember_as.is_none(),
            address: String::new(),
            got_in: false,
            in_now: false,
            settings: Vec::new(),
            told: None,
            wipe: false,
        }
    }

    /// Whether `command` sets something of this device that every
    /// session needs told again.
    fn is_setting(command: &Command) -> bool {
        matches!(
            command,
            Command::SayListeners(_)
                | Command::HistoryLimits(_)
                | Command::Solo(_)
                | Command::Select(_)
                | Command::SetTalkMode(_)
        )
    }

    /// Remembers a setting, in place of the last of its kind.
    fn keep_setting(&mut self, command: &Command) {
        if !Kept::is_setting(command) {
            return;
        }
        self.settings
            .retain(|kept| std::mem::discriminant(kept) != std::mem::discriminant(command));
        self.settings.push(command.clone());
    }

    /// The login for the next connection: the first one as asked, later
    /// ones with the kept token. None if there is nothing to log in with.
    fn login(&self, first: &Login) -> Option<Login> {
        if !self.got_in {
            return Some(first.clone());
        }
        Some(Login {
            server: first.server.clone(),
            username: self.address.clone(),
            secret: Secret::Token(self.token.clone()?),
            remember_as: None,
            key_store: first.key_store.clone(),
            keep_trying: first.keep_trying,
        })
    }
}

/// What a press of the talk key, or anything else that needs the server,
/// is answered with while the connection is down.
pub const NOT_CONNECTED: &str = "Not connected. Reconnecting.";
/// Said once when the connection is lost or the server restarts.
pub const CONNECTION_LOST: &str = "Connection lost. Reconnecting.";
/// Said when the session is back.
pub const RECONNECTED: &str = "Reconnected.";
/// How long before the connection ends what the server said still counts
/// as why it ended.
const TOLD_BEFORE_CLOSING: Duration = Duration::from_secs(10);
/// The longest a server's own estimate of its restart is waited out
/// before trying anyway.
const MAX_RESTART_WAIT: Duration = Duration::from_secs(300);
/// The pauses between tries: 1, 2, 4... seconds, at most this.
const MAX_RETRY_WAIT: Duration = Duration::from_secs(30);

/// The pauses between tries to reconnect: 1, 2, 4... up to 30 seconds,
/// each with a random part so that everyone a server dropped does not
/// come back in the same instant. It never gives up.
fn retry_pauses() -> impl Iterator<Item = Duration> {
    backon::ExponentialBuilder::default()
        .with_min_delay(Duration::from_secs(1))
        .with_max_delay(MAX_RETRY_WAIT)
        .with_factor(2.0)
        .with_jitter()
        .without_max_times()
        .build()
        .map(|pause| pause.min(MAX_RETRY_WAIT))
}

/// Answers a command while there is no connection. Settings are kept for
/// the next session; talking is refused out loud; the rest is refused
/// too, but for what only looks something up, which is let pass in
/// silence. Gives the reason to stop, if asked to.
fn offline_command<S: Speaker>(
    command: Option<Command>,
    kept: &mut Kept,
    speaker: &mut S,
    events: &mut (dyn FnMut(Event) + Send),
) -> Option<String> {
    let Some(command) = command else {
        return Some(LOGGED_OUT.into());
    };
    let (command, scripted) = match command {
        Command::Scripted(inner) => (*inner, true),
        other => (other, false),
    };
    match command {
        Command::Quit => return Some(LOGGED_OUT.into()),
        ref setting if Kept::is_setting(setting) => kept.keep_setting(setting),
        Command::Talk | Command::TalkToggle | Command::TalkReply => {
            speaker.tone(Tone::Busy);
            events(Event::Say(NOT_CONNECTED.into()));
        }
        Command::Log(level) => crate::logs::set_level(level),
        Command::TalkStart(to) => {
            speaker.tone(Tone::Busy);
            events(Event::Talking {
                on: false,
                to: Some(to),
                scripted,
            });
            events(Event::Say(NOT_CONNECTED.into()));
        }
        Command::SetVox(on) => {
            set_vox(on, events);
            events(Event::Say(vox_words(on).into()));
        }
        // Nothing is on, and nothing is asked of the server.
        Command::TalkStop
        | Command::VoiceHeard(_)
        | Command::MicTooSlow(_)
        | Command::StopPlaying
        | Command::History(_)
        | Command::MarkHeard { .. }
        | Command::GiveBackLogin => {}
        Command::Send(ClientMessage::ForgetDevice { device: None }) => {
            // Logging out for good: the keys here go when the engine
            // stops, which the app asks for next. The server cannot be
            // told now.
            kept.wipe = true;
            kept.token = None;
            events(Event::Say(
                "Logged out on this device. The server could not be told: this login stays listed under Devices on your account until you remove it there.".into(),
            ));
        }
        _ => events(Event::Say(NOT_CONNECTED.into())),
    }
    None
}

/// Waits `pause` with no connection, answering commands meanwhile. The
/// reason to stop, if asked to before it is over.
async fn offline<S: Speaker>(
    pause: Duration,
    packets: &mut UnboundedReceiver<Vec<u8>>,
    commands: &mut UnboundedReceiver<Command>,
    kept: &mut Kept,
    speaker: &mut S,
    events: &mut (dyn FnMut(Event) + Send),
) -> Option<String> {
    let until = tokio::time::Instant::now() + pause;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(until) => return None,
            command = commands.recv() => {
                if let Some(reason) = offline_command(command, kept, speaker, events) {
                    return Some(reason);
                }
            }
            packet = packets.recv() => {
                if packet.is_none() {
                    return Some("The microphone stopped.".into());
                }
            }
        }
    }
}

/// Keeps hands-free on or off, and tells the app.
fn set_vox(on: bool, events: &mut dyn FnMut(Event)) {
    if let Err(e) = crate::audio_settings::update(|s| s.vox = on) {
        tracing::warn!("keeping hands-free: {e:#}");
    }
    events(Event::Vox(on));
}

fn vox_words(on: bool) -> &'static str {
    if on {
        "Voice activity on: talking starts when you speak and stops when you go quiet."
    } else {
        "Voice activity off: talk with the push-to-talk key."
    }
}

/// Deletes this device's keys and history for an account, as logging out
/// for good does, when there is no session to do it.
async fn wipe_device(key_store: &std::path::Path) -> anyhow::Result<()> {
    let store_key = crate::links::store_key(key_store).map_err(anyhow::Error::msg)?;
    let keys = Device::open_with_key(Some(key_store), Some(&*store_key)).await?;
    keys.destroy()
        .await
        .context("Deleting this device's encryption keys")?;
    crate::history::destroy(key_store).context("Deleting this device's history")?;
    crate::links::forget_store_key(key_store);
    Ok(())
}

/// Logs in and runs until the UI quits or the session ends for good.
///
/// A connection that is lost, or a server that says it is restarting, does
/// not end the session: the engine says so once ([`Event::Reconnecting`],
/// "Connection lost. Reconnecting.", the connection-lost sound), then
/// connects and logs in again with the device's kept login, pausing 1, 2,
/// 4... up to 30 seconds between tries (after the time a restarting
/// server gave), for as long as it runs. Back in, it says "Reconnected."
/// and the session carries on: its rooms are joined again from the lists.
///
/// The kept login is the device token. When the person did not ask to
/// stay logged in, the engine still asks the server for one, keeps it in
/// memory only, never hands it to the app, and gives it back when the
/// session ends; so reconnecting never asks for the password again, and
/// nothing is left on disk.
///
/// A fault in the engine itself (a panic) is treated like a lost
/// connection: it is said, and the session is taken up again, unless it
/// keeps happening.
///
/// Not tried again: a login the server refuses for good (the password
/// was changed, the device logged out, the keys changed, the account
/// disabled) and a protocol version it does not speak. Those end the
/// session with the reason, as a first login that fails does.
pub async fn run<M: Mic, S: Speaker>(
    login: Login,
    mic: &M,
    mut packets: UnboundedReceiver<Vec<u8>>,
    speaker: &mut S,
    mut commands: UnboundedReceiver<Command>,
    events: &mut (dyn FnMut(Event) + Send),
) {
    use futures_util::FutureExt;
    let mut kept = Kept::new(&login);
    // When the engine last stopped on a fault of its own.
    let mut faults: Vec<std::time::Instant> = Vec::new();
    let reason = loop {
        // A panic in the engine must not leave the app with a session
        // that looks alive and is not: it is caught here, said, and the
        // session is taken up again like after a lost connection. What
        // is kept is plain data, safe to read after a panic. The panic
        // hook has written the crash report by now.
        let ran = std::panic::AssertUnwindSafe(run_kept(
            &login,
            &mut kept,
            mic,
            &mut packets,
            speaker,
            &mut commands,
            events,
        ))
        .catch_unwind()
        .await;
        match ran {
            Ok(reason) => break reason,
            Err(_) => {
                tracing::error!("the engine stopped unexpectedly");
                // Said now, and the app carries on: the next start need
                // not say that Heimdall closed unexpectedly.
                crate::crash::mark_seen();
                faults.retain(|at| at.elapsed() < FAULT_WINDOW);
                faults.push(std::time::Instant::now());
                if faults.len() >= MAX_FAULTS || kept.login(&login).is_none() || !kept.got_in {
                    break ENGINE_STOPPED.to_string();
                }
                mic.end_turn();
                speaker.tone(Tone::ConnectionLost);
                events(Event::Reconnecting);
                events(Event::Say(format!("{ENGINE_STOPPED} Reconnecting.")));
            }
        }
    };
    tracing::info!("closed: {reason}");
    if kept.wipe
        && let Some(key_store) = &login.key_store
        && let Err(e) = wipe_device(key_store).await
    {
        tracing::warn!("deleting this device's keys and history: {e:#}");
    }
    let lost = reason != LOGGED_OUT && reason != LOGIN_CANCELLED;
    if lost {
        speaker.tone(Tone::ConnectionLost);
    }
    events(Event::Closed(reason));
    if lost {
        // Long enough for the sound to play before the speakers close.
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
}

/// What is said when the engine itself stops on a fault.
pub const ENGINE_STOPPED: &str = "Heimdall's connection to the server stopped unexpectedly. A crash report is in the log folder.";
/// The engine is started again after a fault of its own, but not more
/// than this many times in [`FAULT_WINDOW`]: then the fault only repeats.
const MAX_FAULTS: usize = 3;
const FAULT_WINDOW: Duration = Duration::from_secs(120);

/// [`run`] without its handling of the engine's own faults: runs until
/// the session ends for good, and gives the reason.
async fn run_kept<M: Mic, S: Speaker>(
    login: &Login,
    kept: &mut Kept,
    mic: &M,
    packets: &mut UnboundedReceiver<Vec<u8>>,
    speaker: &mut S,
    commands: &mut UnboundedReceiver<Command>,
    events: &mut (dyn FnMut(Event) + Send),
) -> String {
    // The pauses of the outage in progress; None while all is well.
    let mut pauses: Option<Box<dyn Iterator<Item = Duration> + Send>> = None;
    let mut pause: Option<Duration> = None;
    loop {
        if let Some(pause) = pause.take() {
            tracing::info!(
                seconds = pause.as_secs_f32(),
                "waiting before connecting again"
            );
            if let Some(reason) = offline(pause, packets, commands, kept, speaker, events).await {
                break reason;
            }
        }
        let Some(attempt) = kept.login(login) else {
            break "The connection was lost, and this device has no saved login. Log in again."
                .to_string();
        };
        let resumed = kept.got_in;
        kept.in_now = false;
        let span = tracing::info_span!("conn", id = %crate::logs::span_id());
        let ended = async {
            // Finding and reaching the server can take a while when the
            // network is down: while coming back, commands are answered
            // meanwhile, so a press of the talk key is refused at once.
            let route = if resumed {
                let connecting = connect(&attempt);
                tokio::pin!(connecting);
                loop {
                    tokio::select! {
                        route = &mut connecting => break route,
                        command = commands.recv() => {
                            if let Some(reason) =
                                offline_command(command, kept, speaker, events)
                            {
                                return Ok(End::Final(reason));
                            }
                        }
                    }
                }
            } else {
                connect(&attempt).await
            };
            let (route, found) = route?;
            if let Some(found) = found.filter(|_| !resumed) {
                events(Event::Say(found));
            }
            session(
                attempt, route, resumed, kept, mic, packets, speaker, commands, events,
            )
            .await
        }
        .instrument(span)
        .await;

        // Whether to try again, and after how long at least.
        let (why, wait_first) = match ended {
            Ok(End::Final(reason)) => break reason,
            Ok(End::Restarting(seconds)) => (
                "The server is restarting.".to_string(),
                Duration::from_secs(u64::from(seconds)).min(MAX_RESTART_WAIT),
            ),
            Ok(End::Lost(reason)) => (reason, Duration::ZERO),
            Ok(End::Refused(Refusal::ForNow, text)) if kept.got_in || login.keep_trying => {
                (text, Duration::ZERO)
            }
            Ok(End::Refused(refusal, text)) => {
                events(Event::LoginRefused(refusal));
                // What the server said before it closed the connection
                // says more than its refusing the login after.
                break match kept.told.take().filter(|_| resumed) {
                    Some((told, _)) => told,
                    None => text,
                };
            }
            Err(e) => {
                let lost = e.downcast_ref::<LinkLost>().is_some();
                tracing::warn!("session ended: {e:#}");
                // Coming back, anything before the login counts as not
                // reaching the server yet. Logged in, only a broken
                // connection does: any other fault would only repeat.
                if lost || ((resumed || login.keep_trying) && !kept.in_now) {
                    (format!("{e:#}"), Duration::ZERO)
                } else {
                    break format!("{e:#}");
                }
            }
        };
        if !kept.got_in && !login.keep_trying {
            // The first login never got in: for the login page to say.
            break why;
        }
        tracing::info!("connection ended, trying again: {why}");
        if kept.in_now || pauses.is_none() {
            // A new outage: said once, then tried quietly.
            speaker.tone(Tone::ConnectionLost);
            events(Event::Reconnecting);
            events(Event::Say(if kept.got_in {
                CONNECTION_LOST.to_string()
            } else {
                format!("{}. Trying again.", sentence(&why))
            }));
            pauses = None;
        }
        let next = pauses
            .get_or_insert_with(|| Box::new(retry_pauses()))
            .next()
            .unwrap_or(MAX_RETRY_WAIT);
        pause = Some(wait_first + next);
    }
}

/// A connection to the server, not logged in yet.
struct Route {
    url: String,
    web: bool,
    link: transport::Link,
}

/// Finds the server for `login` and connects to it. Also what to say of
/// finding it, if anything.
async fn connect(login: &Login) -> anyhow::Result<(Route, Option<String>)> {
    let (url, quic, web, found) = connect_route(login).await?;
    tracing::info!("connecting to {url}");
    let link = transport::connect(&url, quic.as_ref()).await?;
    Ok((Route { url, web, link }, found))
}

/// How long to wait for the server to give us the floor.
const FLOOR_WAIT: Duration = Duration::from_secs(5);

/// What the server says to a message past its budget, which it drops:
/// older servers say the first, newer ones the second.
const SLOW_DOWN: [&str; 2] = ["slow down", "You are sending too fast. Slow down."];

/// How long the encoder has to hand over a turn's last frame after
/// letting go, before the turn ends without it.
const RELEASE_WAIT: Duration = Duration::from_secs(2);

/// How long an incoming turn may go without a frame before it ends here:
/// voice is sent all through a turn, silence included.
const STREAM_SILENCE: Duration = Duration::from_secs(15);
/// How long before a turn's time limit to sound a warning.
const TIME_WARNING: Duration = Duration::from_secs(5);
/// What a session ended by quitting says.
const LOGGED_OUT: &str = "Logged out.";
/// How long quitting waits for changes to the vault to be saved.
const QUIT_SAVING: Duration = Duration::from_secs(3);
/// What a login given up while it asked for a code says.
const LOGIN_CANCELLED: &str = "Login canceled.";
/// The server closed the connection without saying why.
const SERVER_CLOSED: &str = "The server closed the connection.";
/// How long audio may wait for its turn's start message.
const EARLY_KEEP: Duration = Duration::from_secs(1);
/// At most a second of it.
const MAX_EARLY: usize = 50;
/// Most incoming turns followed at once; more are not heard.
const MAX_INCOMING: usize = 16;

/// Sleeps until `at`, or forever without one.
async fn sleep_until(at: Option<tokio::time::Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

/// What every first message of a login carries besides the secret.
struct Hello {
    username: String,
    device: Option<String>,
    key_device: Option<String>,
}

/// The next frame from the server: `pending`, if a frame is waiting
/// there, or the next one in.
async fn next_frame(
    pending: &mut Option<Frame>,
    link: &mut transport::Link,
) -> Option<Result<Frame, String>> {
    if let Some(frame) = pending.take() {
        return Some(Ok(frame));
    }
    link.recv().await
}

/// A frame as if the server had sent `message` as an error: how a login
/// that fails on this side (a wrong password shows here, not on the
/// server) ends the same way as one the server refuses.
fn error_frame(message: &str) -> Frame {
    Frame::Text(
        ServerMessage::Error {
            message: message.to_string(),
        }
        .to_json(),
    )
}

/// "passwords need 8 characters" as a sentence.
fn capitalize_sentence(text: &str) -> String {
    let text = text.trim().trim_end_matches('.');
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect::<String>() + ".",
        None => String::new(),
    }
}

/// Turns an OPAQUE failure into words for the person.
fn opaque_problem(e: heimdall_opaque::Error) -> String {
    match e {
        heimdall_opaque::Error::WrongPassword => "Wrong address or password.".into(),
        heimdall_opaque::Error::Malformed => {
            "Login failed: the server's reply was not valid. Try again.".into()
        }
        heimdall_opaque::Error::Internal(e) => format!("Login failed: {e}"),
    }
}

/// The steps of a login before the session proper. A token is sent as it
/// is. A password never leaves this device: the login is an OPAQUE
/// exchange (the app runs Argon2 on the password, off the async threads),
/// and an account with a second factor on is asked for a code
/// ([`Event::SecondFactorNeeded`], answered with
/// [`Command::SecondFactor`]). A sign-up registers the password the same
/// way. The server's answer after these steps (a welcome, or why not),
/// to handle as the session's first message; or, as `Err`, why the
/// session ends at once.
async fn login_steps(
    link: &mut transport::Link,
    hello: Hello,
    secret: Secret,
    commands: &mut UnboundedReceiver<Command>,
    events: &mut (dyn FnMut(Event) + Send),
) -> anyhow::Result<Result<Option<Frame>, End>> {
    let Hello {
        username,
        device,
        key_device,
    } = hello;
    // The next frame, or why the connection ended.
    async fn next(link: &mut transport::Link) -> Result<Frame, End> {
        match link.recv().await {
            Some(Ok(frame)) => Ok(frame),
            Some(Err(e)) => Err(End::Lost(format!("Connection lost: {e}"))),
            None => Err(End::Lost(SERVER_CLOSED.into())),
        }
    }
    let send = |msg: ClientMessage| Frame::Text(msg.to_json());
    match secret {
        Secret::Token(token) => {
            let first = ClientMessage::TokenLogin {
                token: token.expose().to_string(),
                protocol: PROTOCOL_VERSION,
                device,
                key_device,
            };
            send_on(link, send(first)).await?;
            Ok(Ok(None))
        }
        Secret::Password(password) => {
            let (client, request) = match heimdall_opaque::login_start(password.expose()) {
                Ok(started) => started,
                Err(e) => return Ok(Ok(Some(error_frame(&opaque_problem(e))))),
            };
            let first = ClientMessage::LoginStart {
                username,
                request,
                protocol: PROTOCOL_VERSION,
                device,
                key_device,
            };
            send_on(link, send(first)).await?;
            let frame = match next(link).await {
                Ok(frame) => frame,
                Err(reason) => return Ok(Err(reason)),
            };
            let response = match &frame {
                Frame::Text(t) => match ServerMessage::from_json(t) {
                    Ok(ServerMessage::LoginChallenge { response }) => response,
                    _ => return Ok(Ok(Some(frame))),
                },
                Frame::Binary(_) => return Ok(Ok(Some(frame))),
            };
            let finished =
                tokio::task::spawn_blocking(move || client.finish(password.expose(), &response))
                    .await?;
            let finalization = match finished {
                Ok(finalization) => finalization,
                Err(e) => return Ok(Ok(Some(error_frame(&opaque_problem(e))))),
            };
            send_on(link, send(ClientMessage::LoginFinish { finalization })).await?;
            // A welcome, or a code to give first.
            loop {
                let frame = match next(link).await {
                    Ok(frame) => frame,
                    Err(reason) => return Ok(Err(reason)),
                };
                let (totp, problem) = match &frame {
                    Frame::Text(t) => match ServerMessage::from_json(t) {
                        Ok(ServerMessage::SecondFactorNeeded { totp, problem }) => (totp, problem),
                        _ => return Ok(Ok(Some(frame))),
                    },
                    Frame::Binary(_) => return Ok(Ok(Some(frame))),
                };
                events(Event::SecondFactorNeeded {
                    totp,
                    problem: problem.map(|p| one_line(&p, MAX_SERVER_TEXT)),
                });
                // Wait for the code, or for the server to give up.
                let code = loop {
                    tokio::select! {
                        command = commands.recv() => match command {
                            None | Some(Command::Quit) => {
                                return Ok(Err(End::Final(LOGIN_CANCELLED.into())));
                            }
                            Some(Command::SecondFactor(code)) => break code,
                            Some(other) => {
                                tracing::info!(
                                    command = %kind(&other),
                                    "a command while logging in; ignored"
                                );
                            }
                        },
                        frame = next(link) => match frame {
                            Ok(frame) => return Ok(Ok(Some(frame))),
                            Err(reason) => return Ok(Err(reason)),
                        },
                    }
                };
                send_on(
                    link,
                    send(ClientMessage::LoginCode {
                        code: code.expose().trim().to_string(),
                    }),
                )
                .await?;
            }
        }
        Secret::Signup {
            password,
            invite,
            note,
        } => {
            if let Err(problem) = heimdall_opaque::check_new_password(password.expose()) {
                return Ok(Ok(Some(error_frame(&problem))));
            }
            let (client, request) = match heimdall_opaque::register_start(password.expose()) {
                Ok(started) => started,
                Err(e) => return Ok(Ok(Some(error_frame(&opaque_problem(e))))),
            };
            let first = ClientMessage::SignupStart {
                username,
                request,
                protocol: PROTOCOL_VERSION,
                invite: invite.filter(|i| !i.trim().is_empty()),
                note,
                device,
                key_device,
            };
            send_on(link, send(first)).await?;
            let frame = match next(link).await {
                Ok(frame) => frame,
                Err(reason) => return Ok(Err(reason)),
            };
            let response = match &frame {
                Frame::Text(t) => match ServerMessage::from_json(t) {
                    Ok(ServerMessage::SignupChallenge { response }) => response,
                    _ => return Ok(Ok(Some(frame))),
                },
                Frame::Binary(_) => return Ok(Ok(Some(frame))),
            };
            let finished =
                tokio::task::spawn_blocking(move || client.finish(password.expose(), &response))
                    .await?;
            let record = match finished {
                Ok(record) => record,
                Err(e) => return Ok(Ok(Some(error_frame(&opaque_problem(e))))),
            };
            send_on(link, send(ClientMessage::SignupFinish { record })).await?;
            Ok(Ok(None))
        }
    }
}

/// One connection's session, from logging in on `route` to its end.
/// `resumed` when it carries on a session whose connection was lost.
#[allow(clippy::too_many_arguments)]
async fn session<M: Mic, S: Speaker>(
    login: Login,
    route: Route,
    resumed: bool,
    kept: &mut Kept,
    mic: &M,
    packets: &mut UnboundedReceiver<Vec<u8>>,
    speaker: &mut S,
    commands: &mut UnboundedReceiver<Command>,
    events: &mut (dyn FnMut(Event) + Send),
) -> anyhow::Result<End> {
    let Route { url, web, mut link } = route;
    tracing::debug!(key_store = ?login.key_store, username = %login.username, "opening keys");
    let key_store = login.key_store.clone();
    // The key store and the history are encrypted files (SQLCipher), with a
    // key kept apart from them. A build that links plain SQLite would keep
    // them in the clear, so it refuses instead.
    let store_key = match &key_store {
        Some(path) => {
            if !heimdall_e2ee::cipher_available().await {
                anyhow::bail!(
                    "This copy of Heimdall was built without file encryption (SQLCipher), so it will not keep keys on this computer."
                );
            }
            Some(crate::links::store_key(path).map_err(|e| {
                anyhow::anyhow!("Could not open this device's encryption keys: {e}")
            })?)
        }
        None => None,
    };
    let mut keys = match Device::open_with_key(key_store.as_deref(), store_key.as_deref()).await {
        Ok(keys) => keys,
        Err(e) if e.downcast_ref::<heimdall_e2ee::KeyStoreInUse>().is_some() => {
            anyhow::bail!(
                "This account is open in another Heimdall app on this computer. Close that one first"
            )
        }
        Err(e) => return Err(e.context("Could not open this device's encryption keys")),
    };
    tracing::info!(
        device = keys.id(),
        bound_to = keys.address(),
        has_secret = keys.secret().is_some(),
        "keys opened"
    );
    let echo = LocalKey::new()?;
    let (history, removal_key) = open_history(
        &mut keys,
        key_store.as_ref().map(|k| crate::history::path_for(k)),
        store_key.as_deref(),
    )
    .await?;
    // Room requests made before the challenge came.
    let mut room_queue: Vec<Frame> = Vec::new();
    // How our turn is going out, to lower its quality when the
    // connection cannot keep up.
    let mut health: Option<transport::TurnHealth> = None;

    // A device token is always asked for: to stay logged in with, or
    // else only to come back with after a lost connection ([`Kept`]). A
    // login with a device token gets no new one.
    let device = Some(
        login
            .remember_as
            .clone()
            .unwrap_or_else(|| format!("{} (until it closes)", crate::links::device_label())),
    );
    let key_device = Some(keys.id().to_string());
    let login_as = login.username.trim().to_string();
    let hello = Hello {
        username: login.username,
        device,
        key_device,
    };
    // The server's answer after the login's own steps, handled first.
    let mut pending = match login_steps(&mut link, hello, login.secret, commands, events).await? {
        Ok(answer) => answer,
        Err(end) => return Ok(end),
    };

    let mut s = Session {
        kept,
        resumed,
        restarting: None,
        leaving: false,
        turn_span: tracing::Span::none(),
        room_spans: HashMap::new(),
        url: url.clone(),
        quic: link.is_quic(),
        web,
        login_as,
        mic,
        speaker,
        events,
        me: String::new(),
        address: String::new(),
        domain: String::new(),
        talk: Talk::Idle,
        deafened: crate::audio_settings::get().deafened,
        vox_turn: false,
        clock_told: HashMap::new(),
        told_too_slow: false,
        invite_scripted: false,
        asked_at: None,
        stale_floor: 0,
        released_at: None,
        vox_asking: false,
        reopen_due: false,
        held: Vec::new(),
        seq: 0,
        talk_to: None,
        talk_target: None,
        selected: None,
        last_heard: None,
        talk_mode: TalkMode::Selected,
        talk_scripted: false,
        my_stream: None,
        streams: HashMap::new(),
        keys,
        echo,
        identity: None,
        devices: Vec::new(),
        challenge: None,
        link: None,
        linking: None,
        vault: Vault::default(),
        vault_version: 0,
        vault_loaded: false,
        edits: Vec::new(),
        saving: None,
        rooms: HashMap::new(),
        idle: false,
        push: None,
        push_on: false,
        watched: HashMap::new(),
        online: HashSet::new(),
        arriving: None,
        arrivals_due: None,
        arrivals_from: tokio::time::Instant::now(),
        directory: HashMap::new(),
        looked_up: HashMap::new(),
        adding: HashSet::new(),
        channel_asks: HashMap::new(),
        creating: HashMap::new(),
        creating_private: HashMap::new(),
        channel_setup: HashMap::new(),
        first_rules_told: HashMap::new(),
        device_list: None,
        list_sent: None,
        list_versions: HashMap::new(),
        list_warned: HashSet::new(),
        removals: Vec::new(),
        removals_told: HashSet::new(),
        renewed: HashMap::new(),
        renewed_unsaved: HashSet::new(),
        sent_since: HashMap::new(),
        renew_at: tokio::time::Instant::now() + Duration::from_secs(60),
        renew_spread: Duration::from_secs(
            u64::from(u32::from_be_bytes(
                RoomKey::random().to_bytes()[..4]
                    .try_into()
                    .expect("four bytes"),
            )) % (24 * 3600),
        ),
        moves: HashMap::new(),
        pending_rules: HashMap::new(),
        solo: None,
        inbox: Vec::new(),
        invites: Vec::new(),
        provisional: false,
        sent_vault: None,
        recovering: None,
        refreshing: HashSet::new(),
        recheck: HashMap::new(),
        wipe: false,
        motd_now: None,
        early: Vec::new(),
        turn: new_turn(),
        warn_at: None,
        echo_turn: new_turn(),
        echo_pending: false,
        seen_turns: HashMap::new(),
        end: None,
        history,
        removal_key,
        history_shown: 500,
        server_retention: Retention::NONE,
        server_channels: Vec::new(),
        nudges: HashMap::new(),
        replay: None,
        downloading: None,
        last_played: None,
        own_frames: Vec::new(),
        own_codec: crate::audio::Codec::Opus,
        auto_quality: crate::audio_settings::QualityChoice::AUTO_START,
        hushed: false,
        link_begin: false,
        link_judge: false,
        smooth_turns: 0,
        own_at: 0,
        own_started: Instant::now(),
        changing: None,
        profiles: HashMap::new(),
        spoke: HashMap::new(),
        local_pins: HashMap::new(),
        local_sort: None,
        sort_told: None,
        people_changed: false,
        group_accounts: HashMap::new(),
        strangers_told: HashMap::new(),
        profile_sent: None,
        own_shown: None,
        own_bot: None,
        bots: HashSet::new(),
        hidden_sent: false,
        say_listeners: true,
    };
    s.load_people().await?;
    // This device's settings, as the app gave them to an earlier
    // connection's session.
    for setting in s.kept.settings.clone() {
        s.command(setting).await?;
    }

    // However the session ends (the server closing it after a log out, a
    // broken connection, an error), a log out still deletes the keys.
    // Asked to quit while changes to the vault were on their way: they
    // are given until then to be saved, so a setting changed just before
    // quitting is not lost.
    let mut quit_by: Option<tokio::time::Instant> = None;
    let ended: anyhow::Result<End> = async {
    loop {
        let floor_deadline = s.floor_deadline();
        let warn_at = s.warn_at;
        let replay_at = s.replay_due();
        let renew_at = s.renew_at;
        let recheck_at = s.recheck.values().min().copied();
        let streams_quiet_at = s.streams.values().map(|i| i.heard + STREAM_SILENCE).min();
        let out = tokio::select! {
            _ = crate::audio::device_gone() => {
                s.device_gone();
                Vec::new()
            }

            _ = sleep_until(streams_quiet_at) => {
                s.end_quiet_streams();
                Vec::new()
            }

            _ = sleep_until(replay_at) => s.replay_tick(),

            _ = sleep_until(floor_deadline) => {
                s.floor_timeout()
            }

            _ = sleep_until(warn_at) => {
                s.warn_at = None;
                s.speaker.tone(Tone::TimeWarning);
                Vec::new()
            }

            _ = sleep_until(Some(renew_at)) => s.renew_keys().await?,

            _ = sleep_until(recheck_at) => s.recheck_due(),

            _ = sleep_until(s.arrivals_due) => {
                s.arrivals_counted();
                Vec::new()
            }

            _ = sleep_until(quit_by) => return Ok(End::Final(LOGGED_OUT.into())),

            msg = next_frame(&mut pending, &mut link) => {
                let msg = match msg {
                    Some(Ok(m)) => m,
                    // A server that said it is restarting closes the
                    // connection next, however that shows here.
                    _ if s.restarting.is_some() => {
                        return Ok(End::Restarting(s.restarting.unwrap_or_default()));
                    }
                    // We asked the server to end this login, and it has.
                    _ if s.wipe || s.leaving => return Ok(End::Final(SERVER_CLOSED.into())),
                    Some(Err(e)) => return Ok(End::Lost(format!("Connection lost: {e}"))),
                    None => return Ok(End::Lost(SERVER_CLOSED.into())),
                };
                match msg {
                    Frame::Text(t) => {
                        let Ok(event) = ServerMessage::from_json(&t) else {
                            s.say("Got a message from the server that this version does not understand.");
                            continue;
                        };
                        tracing::trace!(message = %kind(&event), "from the server");
                        if let ServerMessage::Error { message } = &event
                            && s.me.is_empty()
                        {
                            // Refused at login: for good, or for now.
                            return Ok(End::Refused(
                                refusal(message),
                                one_line(message, MAX_SERVER_TEXT),
                            ));
                        }
                        s.server_message(event).await?
                    }
                    Frame::Binary(bytes) => {
                        s.audio_in(&bytes);
                        Vec::new()
                    }
                }
            }

            packet = packets.recv() => {
                let Some(packet) = packet else {
                    return Ok(End::Final("The microphone stopped.".into()));
                };
                s.mic_packet(packet)
            }

            command = commands.recv(), if quit_by.is_none() => {
                match command {
                    None | Some(Command::Quit) if s.edits.is_empty() || !s.vault_loaded => {
                        return Ok(End::Final(LOGGED_OUT.into()));
                    }
                    None | Some(Command::Quit) => {
                        quit_by = Some(tokio::time::Instant::now() + QUIT_SAVING);
                        Vec::new()
                    }
                    // Coming back, and not logged in again yet: answered
                    // as while the connection was down.
                    Some(command) if s.resumed && s.me.is_empty() => {
                        if let Some(reason) =
                            offline_command(Some(command), s.kept, s.speaker, s.events)
                        {
                            return Ok(End::Final(reason));
                        }
                        Vec::new()
                    }
                    Some(command) => {
                        tracing::trace!(command = %kind(&command), "asked to");
                        s.kept.keep_setting(&command);
                        s.command(command).await?
                    }
                }
            }
        };
        s.save_people().await?;
        if s.challenge.is_some() {
            for m in room_queue.drain(..) {
                send_on(&mut link, m).await?;
            }
        }
        if std::mem::take(&mut s.link_begin) {
            health = Some(transport::TurnHealth::begin(&link));
        }
        for o in out {
            match o {
                Out::Account(m @ Frame::Binary(_)) => {
                    let at = Instant::now();
                    send_on(&mut link, m).await?;
                    if let Some(h) = &mut health {
                        h.sent(at.elapsed());
                    }
                }
                Out::Account(m) => send_on(&mut link, m).await?,
                Out::Room(m) if s.challenge.is_some() => send_on(&mut link, m).await?,
                Out::Room(m) => room_queue.push(m),
            }
        }
        if std::mem::take(&mut s.link_judge)
            && let Some(poor) = health.take().and_then(|h| h.poor(&link))
        {
            s.connection_judged(poor);
        }
        if let Some(reason) = s.end.take() {
            return Ok(End::Final(reason));
        }
        if quit_by.is_some() && s.edits.is_empty() {
            return Ok(End::Final(LOGGED_OUT.into()));
        }
    }
    }
    .await;

    // Whatever was on stops with the connection: our turn, and the turns
    // being heard.
    s.connection_gone();
    if let Some((_, at)) = &s.kept.told
        && at.elapsed() > TOLD_BEFORE_CLOSING
    {
        s.kept.told = None;
    }
    if matches!(&ended, Ok(End::Final(_))) && s.kept.session_only && !s.me.is_empty() && !s.wipe {
        // The session ends for good, and its login was only for coming
        // back with: the server is told to forget it.
        // The server answers by closing the connection, which is waited
        // for: closing it from here could overtake the message.
        let end = Frame::Text(ClientMessage::EndLogin.to_json());
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            if link.send(end).await.is_ok() {
                while let Some(Ok(_)) = link.recv().await {}
            }
        })
        .await;
        s.kept.token = None;
    }
    // Not waiting long on a server that has stopped answering.
    let _ = tokio::time::timeout(Duration::from_secs(3), link.close()).await;
    // The history file is closed before it may be deleted.
    if let Err(e) = s.history.close().await {
        tracing::warn!("closing the history: {e:#}");
    }
    if s.wipe {
        // Logged out for good: this install's keys and history go too.
        s.keys
            .destroy()
            .await
            .context("Deleting this device's encryption keys")?;
        if let Some(key_store) = &key_store {
            crate::history::destroy(key_store).context("Deleting this device's history")?;
            crate::links::forget_store_key(key_store);
        }
    }
    ended
}

/// Opens this device's history, next to its keys, sealed with a key of
/// its own that the key store keeps.
async fn open_history(
    keys: &mut Device,
    path: Option<PathBuf>,
    file_key: Option<&[u8; 32]>,
) -> anyhow::Result<(History, zeroize::Zeroizing<[u8; 32]>)> {
    use chacha20poly1305::KeyInit;
    let key = match keys
        .recall("history key")
        .await?
        .and_then(|k| heimdall_proto::from_b64(&k))
        .and_then(|k| <[u8; 32]>::try_from(k).ok())
    {
        Some(key) => zeroize::Zeroizing::new(key),
        None => {
            let key: [u8; 32] = chacha20poly1305::XChaCha20Poly1305::generate_key(
                &mut chacha20poly1305::aead::OsRng,
            )
            .into();
            keys.remember("history key", &heimdall_proto::to_b64(&key))
                .await?;
            zeroize::Zeroizing::new(key)
        }
    };
    let history = History::open(path, *key, file_key).await?;
    // Deletion tokens come from their own key, made from the history key.
    let removal = {
        use hmac::Mac;
        let mut mac = <hmac::Hmac<sha2::Sha256> as hmac::KeyInit>::new_from_slice(&*key)
            .expect("HMAC takes any key");
        mac.update(b"heimdall deletion tokens v1");
        zeroize::Zeroizing::new(<[u8; 32]>::from(mac.finalize().into_bytes()))
    };
    Ok((history, removal))
}

/// Eight digits as people read them: 1234 5678.
fn spaced(code: &str) -> String {
    let (a, b) = code.split_at(code.len() / 2);
    format!("{a} {b}")
}

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    /// The connection is gone, or going: our turn ends as if cut off, and
    /// the turns being heard end, so nothing is left half on. What was
    /// said so far is kept like any turn.
    fn connection_gone(&mut self) {
        if self.talk != Talk::Idle {
            self.mic.end_turn();
            self.emit_talking(false);
            self.turn_over();
        }
        let streams: Vec<u32> = self.streams.keys().copied().collect();
        for stream in streams {
            self.incoming_end(stream, Some("the connection was lost".into()));
        }
    }

    /// The log span for one talk turn, ours or one heard, under its
    /// room's span.
    fn new_turn_span(&mut self, source: Option<&Source>) -> tracing::Span {
        let id = crate::logs::span_id();
        match source {
            Some(Source::Room(room)) => {
                let room = self.room_span(room);
                tracing::debug_span!(parent: &room, "turn", id = %id)
            }
            _ => tracing::debug_span!("turn", id = %id),
        }
    }

    /// The log span for a room: a short random id, made the first time
    /// the room is seen, so its lines can be read together without the
    /// log naming it.
    fn room_span(&mut self, id: &str) -> tracing::Span {
        self.room_spans
            .entry(id.to_string())
            .or_insert_with(|| tracing::debug_span!("room", id = %crate::logs::span_id()))
            .clone()
    }

    fn say(&mut self, text: impl Into<String>) {
        let text = text.into();
        tracing::debug!("said: {text}");
        (self.events)(Event::Say(text));
    }

    fn emit(&mut self, event: Event) {
        (self.events)(event);
    }

    /// Those who added us and wait for an answer, oldest first.
    fn contact_requests(&self) -> Vec<ContactRequestInfo> {
        let mut waiting: Vec<ContactRequestInfo> = self
            .vault
            .contacts
            .iter()
            .filter(|c| !c.added)
            .map(|c| {
                let address = self.full_address(&c.name);
                ContactRequestInfo {
                    name: c.name.clone(),
                    display_name: self.display_name_of(&self.contact_address(&c.name)),
                    address,
                    since: c.since,
                }
            })
            .collect();
        waiting.sort_by_key(|r| r.since);
        waiting
    }

    /// Turns down a contact request: they stay out of the list, and are
    /// not told. Kept as a removed contact, so their keys are still
    /// checked if they come back.
    fn decline_contact(&mut self, who: &str) -> Vec<Out> {
        let address = self.contact_address(who.trim());
        let Some(name) = self
            .vault
            .contacts
            .iter()
            .find(|c| !c.added && self.contact_address(&c.name) == address)
            .map(|c| c.name.clone())
        else {
            self.say(format!("No contact request from {address}."));
            return Vec::new();
        };
        let shown = self.full_address(&address);
        self.say(format!(
            "Declined {shown}. They are not told, and stay out of your contacts."
        ));
        self.edit(move |v| v.remove_contact(&name))
    }

    fn contact(&self, name: &str) -> Option<&SavedContact> {
        self.vault
            .contacts
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(name.trim()))
    }

    fn contact_address(&self, name: &str) -> String {
        let (local, domain) = heimdall_proto::split_address(name);
        address_key(local, domain.unwrap_or(&self.domain))
    }

    /// Someone's full address as shown to people, name@domain, with the
    /// name spelled as the contact list or the directory has it.
    fn full_address(&self, address: &str) -> String {
        let address = self.contact_address(address);
        let spelled = self
            .vault
            .contacts
            .iter()
            .find(|c| self.contact_address(&c.name) == address)
            .map(|c| c.name.clone())
            .or_else(|| self.directory.get(&address).map(|l| l.name.clone()));
        match (spelled, heimdall_proto::split_address(&address).1) {
            (Some(spelled), Some(domain)) => {
                format!("{}@{domain}", heimdall_proto::split_address(&spelled).0)
            }
            _ => address,
        }
    }

    /// How to call someone: the display name they shared, their contact
    /// name, the directory's spelling, or the start of their address.
    /// Short, as it is said often; lists and requests show the full address.
    fn display(&self, address: &str) -> String {
        let address = self.contact_address(address);
        if let Some(name) = self.display_name_of(&address) {
            return name;
        }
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
        heimdall_proto::split_address(&address).0.to_string()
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
        let mut channels = Vec::new();
        for name in self.vault.channels.clone() {
            let id = self.channel_room(&name).id();
            let prefs = self.prefs(&Target::Channel(name.clone()));
            channels.push(ChannelInfo {
                online: self.online_in(&id),
                can_hear: self.hearing(&id).len() as u32,
                level: self.my_level(&name),
                private: self.is_private(&name),
                muted: prefs.muted,
                read_aloud: prefs.read_aloud,
                volume: prefs.volume,
                local_volume: self.local_volume(&Target::Channel(name.clone())),
                voice_muted: prefs.voice_muted,
                pinned: prefs.pinned,
                local_pinned: self.local_pin(&Target::Channel(name.clone())),
                name,
            });
        }
        let echo_prefs = self.prefs(&Target::Contact(ECHO.into()));
        let mut contacts = Vec::new();
        if !self.vault.echo_removed {
            contacts.push(ContactInfo {
                name: ECHO.into(),
                address: ECHO.into(),
                display_name: None,
                online: true,
                mutual: true,
                status: Status::default(),
                verified: false,
                can_hear: false,
                strangers: Vec::new(),
                muted: false,
                read_aloud: None,
                volume: None,
                local_volume: None,
                voice_muted: false,
                bot: false,
                pinned: echo_prefs.pinned,
                local_pinned: self.local_pin(&Target::Contact(ECHO.into())),
            });
        }
        for c in self.vault.contacts.clone().into_iter().filter(|c| c.added) {
            let address = self.contact_address(&c.name);
            let id = c.room_key().map(|k| k.id()).unwrap_or_default();
            let online = self.here(&id).contains(&address);
            let prefs = self.prefs(&Target::Contact(c.name.clone()));
            contacts.push(ContactInfo {
                name: c.name.clone(),
                address: self.full_address(&address),
                display_name: self.display_name_of(&address),
                bot: self.is_bot(&address),
                online,
                mutual: self.mutual(&c),
                status: if online {
                    Status {
                        availability: self.availability_of(&address),
                        message: self.status_message_of(&address),
                    }
                } else {
                    Status::default()
                },
                verified: c.verified,
                can_hear: self.hearing(&id).iter().any(|l| l.address == address),
                strangers: self.strangers(&id),
                muted: prefs.muted,
                read_aloud: prefs.read_aloud,
                volume: prefs.volume,
                local_volume: self.local_volume(&Target::Contact(c.name.clone())),
                voice_muted: prefs.voice_muted,
                pinned: prefs.pinned,
                local_pinned: self.local_pin(&Target::Contact(c.name.clone())),
            });
        }
        self.sort_lists(&mut channels, &mut contacts);
        self.emit(Event::Lists { channels, contacts });
        self.emit(Event::Invitations {
            waiting: self.invitations(),
            auto_join: self.vault.auto_join,
        });
        let requests = self.contact_requests();
        self.emit(Event::ContactRequests { waiting: requests });
    }

    /// On connecting: the contacts there are now come online in a rush,
    /// so they are counted once they have, rather than each said.
    fn await_arrivals(&mut self) {
        let contacts: HashSet<String> = self
            .vault
            .contacts
            .clone()
            .into_iter()
            .filter(|c| c.added)
            .map(|c| self.contact_address(&c.name))
            .collect();
        if contacts.is_empty() {
            return;
        }
        let now = tokio::time::Instant::now();
        self.arriving = Some(contacts);
        self.arrivals_from = now;
        self.arrivals_due = Some(now + ARRIVALS_FIRST);
    }

    /// One of those contacts came, or their conversation opened: wait a
    /// moment more for the rest.
    fn arrivals_continue(&mut self) {
        if self.arriving.is_some() {
            let latest = self.arrivals_from + ARRIVALS_AT_MOST;
            self.arrivals_due = Some((tokio::time::Instant::now() + ARRIVALS_SETTLE).min(latest));
        }
    }

    /// Says how many contacts are online, once they have come.
    fn arrivals_counted(&mut self) {
        self.arrivals_due = None;
        if self.arriving.take().is_none() {
            return;
        }
        // Echo, the test contact, is always online while it is listed.
        let echo = usize::from(!self.vault.echo_removed);
        self.say(online_count_text(self.online.len() + echo));
    }

    /// Says when contacts come online or go.
    fn presence_changed(&mut self) {
        let (mut came, mut went) = (false, false);
        for c in self.vault.contacts.clone().into_iter().filter(|c| c.added) {
            let address = self.contact_address(&c.name);
            let online = c
                .room_key()
                .is_some_and(|k| self.here(&k.id()).contains(&address));
            let who = self.display(&address);
            let arriving = self.arriving.as_ref().is_some_and(|a| a.contains(&address));
            if online && arriving {
                // Counted with the rest, once they have come.
                if self.online.insert(address.clone()) {
                    self.arrivals_continue();
                }
            } else if !online && arriving {
                self.online.remove(&address);
            } else if online && self.online.insert(address.clone()) {
                came = true;
                let status = Status {
                    availability: self.availability_of(&address),
                    message: self.status_message_of(&address),
                };
                if status.availability == Availability::Available && status.message.is_empty() {
                    self.say(format!("{who} is online."));
                } else {
                    self.say(format!("{who} is {}.", describe_status(&status)));
                }
            } else if !online && self.online.remove(&address) {
                went = true;
                self.say(format!("{who} is offline."));
            }
        }
        // One sound for all who came or went at once (on logging in, say).
        if came {
            self.speaker.tone(Tone::ContactOnline);
        }
        if went {
            self.speaker.tone(Tone::ContactOffline);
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
                self.say("Your saved lists were encrypted with keys this account no longer has, so they start empty.");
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
        if first {
            self.await_arrivals();
        }
        if overwrite {
            self.edits.push(Box::new(|_| {}));
        }
        // Hidden, if invisible, before any room is opened.
        let mut out: Vec<Out> = self.visibility().into_iter().collect();
        out.extend(self.save_vault());
        out.extend(self.vault_changed());
        if status_changed {
            let status = self.vault.status.clone();
            self.emit(Event::OwnStatus(status));
            out.extend(self.visibility());
            out.extend(self.announce_all(false));
        }
        if first {
            out.extend(self.process_inbox());
            out.extend(self.lookup_contacts());
            // The vault says how new the account's device list must be.
            out.extend(self.publish_device_list(false));
        }
        Ok(out)
    }

    /// The vault changed: follow its rooms and show its lists.
    fn vault_changed(&mut self) -> Vec<Out> {
        let mut out = self.sync_rooms();
        self.presence_changed();
        out.extend(self.profile_changed());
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
                    self.channel_room(name),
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
            self.room_gone(&id);
            if let Some(watch) = self.watch_id(&id) {
                self.watched.remove(&id);
                out.push(room(RoomRequest::Unwatch {
                    room: id.clone(),
                    watch,
                }));
            }
            out.push(room(RoomRequest::Leave { room: id }));
        }
        for (key, conversation, closable) in want {
            let id = key.id();
            if let Some(r) = self.rooms.get_mut(&id) {
                // A channel's spelling, or a contact's name, may change.
                r.conversation = conversation;
                continue;
            }
            self.rooms.insert(
                id.clone(),
                Room {
                    key,
                    conversation,
                    closable,
                    opened: false,
                    subs: HashMap::new(),
                    avail: HashMap::new(),
                    fetching: false,
                    failures: 0,
                    removals: 0,
                    announced: false,
                    secured: false,
                    warned: false,
                    clean: false,
                    talk_limit: 0,
                    channel: None,
                    retention: Retention::NONE,
                    last: 0,
                    caught_up: false,
                    welcome: Vec::new(),
                    resealed: None,
                    moved: None,
                },
            );
            out.extend(self.open_room(&id));
        }
        out
    }

    fn open_room(&self, id: &str) -> Option<Out> {
        let challenge = self.challenge.as_ref()?;
        let r = self.rooms.get(id)?;
        Some(room(RoomRequest::Open {
            room: id.to_string(),
            auth_key: r.key.auth_key(),
            proof: r.key.prove(challenge),
            watch: self.watch_id(id),
        }))
    }

    /// This device's push watch on room `id`: the same each time for the
    /// same push endpoint, so nothing needs keeping, and nobody else can
    /// guess it.
    fn watch_id(&self, id: &str) -> Option<String> {
        use sha2::{Digest, Sha256};
        let push = self.push.as_ref().filter(|_| self.push_on)?;
        let mut hash = Sha256::new();
        hash.update(b"heimdall push watch\0");
        hash.update(push.endpoint.as_bytes());
        hash.update(b"\0");
        hash.update(id.as_bytes());
        Some(hex::encode(&hash.finalize()[..16]))
    }

    /// Watches open room `id` for push, unless done in the last day.
    fn watch_room(&mut self, id: &str) -> Option<Out> {
        let watch = self.watch_id(id)?;
        let push = self.push.as_ref()?;
        if self
            .watched
            .get(id)
            .is_some_and(|at| at.elapsed() < std::time::Duration::from_secs(24 * 3600))
        {
            return None;
        }
        let out = room(RoomRequest::Watch {
            room: id.to_string(),
            watch,
            endpoint: push.endpoint.clone(),
            p256dh: push.p256dh.clone(),
            auth: push.auth.clone(),
        });
        self.watched
            .insert(id.to_string(), std::time::Instant::now());
        Some(out)
    }

    fn push_subscribe(&mut self, target: PushTarget) -> Vec<Out> {
        if self.push.as_ref() != Some(&target) {
            self.watched.clear();
        }
        self.push = Some(target);
        if !self.kept.in_now {
            // Sent once logged in.
            return Vec::new();
        }
        self.push_now()
    }

    /// Subscribes the inbox and watches the open rooms.
    fn push_now(&mut self) -> Vec<Out> {
        let Some(push) = self.push.clone().filter(|_| self.push_on) else {
            return Vec::new();
        };
        let mut out = vec![account(ClientMessage::PushSubscribe {
            endpoint: push.endpoint,
            p256dh: push.p256dh,
            auth: push.auth,
        })];
        let open: Vec<String> = self
            .rooms
            .iter()
            .filter(|(_, r)| r.opened)
            .map(|(id, _)| id.clone())
            .collect();
        out.extend(open.iter().filter_map(|id| self.watch_room(id)));
        out
    }

    fn push_unsubscribe(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        if self.kept.in_now && self.push_on && self.push.is_some() {
            out.push(account(ClientMessage::PushUnsubscribe));
            let open: Vec<String> = self
                .rooms
                .iter()
                .filter(|(_, r)| r.opened)
                .map(|(id, _)| id.clone())
                .collect();
            for id in open {
                if let Some(watch) = self.watch_id(&id) {
                    out.push(room(RoomRequest::Unwatch { room: id, watch }));
                }
            }
        }
        self.push = None;
        self.watched.clear();
        out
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
            my_devices: self.my_devices(),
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

    /// Takes members out of a room's group who should not be there. Once
    /// everyone in it checks out, what waited for that goes: telling the
    /// room we are here, the welcome message sealed again, and a move.
    fn tidy(&mut self, id: &str) -> Vec<Out> {
        let (mut out, clean) = self.tidy_room(id);
        let Some(r) = self.rooms.get_mut(id) else {
            return out;
        };
        let became = clean && !r.clean;
        let changed = r.clean != clean;
        if changed {
            tracing::debug!(room = %r.conversation_name(), clean, "room membership checked");
            r.clean = clean;
        }
        let greet = r.secured && !r.announced;
        if changed {
            // Who can hear follows whether talking is allowed.
            self.lists_changed();
        }
        if self.room_clean(id) {
            if greet {
                out.extend(self.announce(id, None, true));
            }
            if became {
                out.extend(self.check_welcome(id));
                out.extend(self.try_move(id));
            }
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
        match self.keys.tidy(&key, &|m| policy.belongs(m)) {
            Ok(Some(c)) => (vec![Self::commit_message(id, c)], false),
            Ok(None) => {
                let members = self.keys.members(id);
                let clean = !members.is_empty()
                    && members.iter().all(|m| policy.known(m) && policy.trusted(m));
                (Vec::new(), clean)
            }
            Err(e) => {
                self.group_failed(id, e);
                (Vec::new(), false)
            }
        }
    }

    /// Whether anything sealed for the room may go to it now (audio,
    /// text, notes, a channel's new key): everyone in it checks out,
    /// against the newest rules for a channel.
    /// Who would hear a turn started now: the listeners, once talking
    /// there is allowed. While the room is still being checked (after a
    /// key change, say) talking is refused, so nobody is listed as hearing.
    fn hearing(&mut self, id: &str) -> Vec<heimdall_e2ee::audience::Listener> {
        if self.keys.is_ready(id) && self.room_clean(id) {
            self.listeners(id)
        } else {
            Vec::new()
        }
    }

    fn room_clean(&self, id: &str) -> bool {
        self.rooms
            .get(id)
            .is_some_and(|r| r.clean && !r.channel.as_ref().is_some_and(|c| c.missing))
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
            self.arrivals_continue();
            // Joined, or joined again: the room is told once it is clean.
            if let Some(r) = self.rooms.get_mut(id) {
                r.announced = false;
            }
            self.emit(Event::Secured(conversation));
            self.lists_changed();
            out.extend(self.catch_up(id));
        }
        // Who joined or left, from the group itself.
        if ready {
            self.audience_changed(id, newly);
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
            let asked = self.looked_up.get(&address).map(|at| at.elapsed());
            match asked {
                // Asked a moment ago, perhaps just before their account
                // changed: nobody is taken out on old news. They are kept,
                // unheard, and looked up again shortly.
                Some(age) if age < RECHECK_AFTER => {
                    self.refreshing.insert(address.clone());
                    self.recheck
                        .insert(address, tokio::time::Instant::now() + (RECHECK_AFTER - age));
                }
                _ => {
                    if self.refreshing.insert(address.clone()) {
                        out.extend(self.lookup(&address, true));
                    }
                }
            }
        }
        // Who is in the group is checked before anything is sealed for
        // it: only then are we announced, is the welcome message sealed
        // again, and does a move waiting for a member to be out go.
        out.extend(self.tidy(id));
        if self.room_clean(id) {
            out.extend(self.check_welcome(id));
            out.extend(self.try_move(id));
            out.extend(self.set_up_channel(id));
        }
        // A move made by another admin can be read.
        out.extend(self.check_moved(id));
        out.extend(self.audit_removals());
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
        let _room = self.room_span(&id).entered();
        if !self.rooms.contains_key(&id) {
            return Vec::new();
        }
        match self.keys.accepted(&id, epoch) {
            Ok(()) => {
                // Every commit of ours renews this device's keys.
                self.renewed.insert(id.clone(), unix_now());
                self.renewed_unsaved.insert(id.clone());
                self.sent_since.remove(&id);
                self.in_sync(&id)
            }
            Err(_) => {
                self.keys.forget(&id);
                self.fetch(&id).into_iter().collect()
            }
        }
    }

    fn room_rejected(&mut self, id: String, reason: String) -> Vec<Out> {
        let _room = self.room_span(&id).entered();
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
        let _room = self.room_span(&id).entered();
        let Some(key) = self.rooms.get(&id).map(|r| r.key.clone()) else {
            return Vec::new();
        };
        let out = match self.keys.apply(&key, epoch, &commit) {
            Ok(Applied::Merged) => self.in_sync(&id),
            Ok(Applied::Stale) => Vec::new(),
            Ok(Applied::Removed)
                if self.rooms.get_mut(&id).is_some_and(|r| {
                    r.removals += 1;
                    r.removals > MAX_REMOVALS
                }) =>
            {
                self.group_failed(&id, "someone keeps taking this device out of the group");
                Vec::new()
            }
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
        let mut out = out;
        out.extend(self.audit_removals());
        out
    }

    /// Looks into members taken out of a group by another account's
    /// device. This device has followed the commit already, as every
    /// member does: a group whose members each decided for themselves
    /// which commits to take would split for good. What it checks is
    /// whether the removal was called for, from what every member can
    /// see: the one taken out no longer belongs (see [`Policy::belongs`]),
    /// or one of the channel's admins did it. If not, the user hears who
    /// did it; the one taken out joins again by itself.
    fn audit_removals(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        self.removals.extend(self.keys.take_removals());
        let waiting = std::mem::take(&mut self.removals);
        for removal in waiting {
            if !self.rooms.contains_key(&removal.room) {
                continue;
            }
            let target = removal.target.address.clone();
            // The directory's newest word on them first: they may have
            // dropped that device, or changed keys, a moment ago.
            let fresh = target == self.address
                || (self
                    .looked_up
                    .get(&target)
                    .is_some_and(|at| at.elapsed() < RECHECK_AFTER)
                    && self.directory.contains_key(&target)
                    && !self.refreshing.contains(&target));
            if !fresh {
                if self.refreshing.insert(target.clone()) {
                    out.extend(self.lookup(&target, true));
                }
                self.removals.push(removal);
                continue;
            }
            let called_for = !self.policy(&removal.room).belongs(&removal.target)
                || self
                    .admin_keys(&removal.room)
                    .contains(&removal.by.identity_key);
            if called_for {
                continue;
            }
            tracing::warn!(
                room = %self.room_name(&removal.room),
                by = %removal.by.address,
                target = %target,
                "a member was taken out of a group for no reason this device can see"
            );
            if self
                .removals_told
                .insert((removal.room.clone(), removal.by.address.clone()))
            {
                let name = self.room_name(&removal.room);
                let by = self.display(&removal.by.address);
                let who = if target == self.address {
                    "one of your devices".to_string()
                } else {
                    self.display(&target)
                };
                self.say(format!(
                    "{by} took {who} out of the encryption of {name}, though nothing says they should be out. They join again by themselves. If it keeps happening, an admin can ban {by}."
                ));
            }
        }
        // Not kept for ever if the directory never answers.
        let over = self.removals.len().saturating_sub(64);
        self.removals.drain(..over);
        out
    }

    /// Looks up again the accounts whose members were kept, unheard,
    /// because the directory had been asked about them only a moment
    /// before they showed keys or a device it did not list.
    fn recheck_due(&mut self) -> Vec<Out> {
        let now = tokio::time::Instant::now();
        let due: Vec<String> = self
            .recheck
            .iter()
            .filter(|(_, at)| **at <= now)
            .map(|(address, _)| address.clone())
            .collect();
        let mut out = Vec::new();
        for address in due {
            self.recheck.remove(&address);
            self.refreshing.insert(address.clone());
            out.extend(self.lookup(&address, true));
        }
        out
    }

    /// Renews this device's own keys in the rooms where they are due: an
    /// MLS commit that changes nothing but this device's keys, so that
    /// someone who copied its keys once cannot read what comes after.
    async fn renew_keys(&mut self) -> anyhow::Result<Vec<Out>> {
        self.renew_at = tokio::time::Instant::now() + RENEW_CHECK;
        let mut out = Vec::new();
        // Not in the middle of a turn: its frames are sealed for the epoch.
        if !matches!(self.talk, Talk::Idle) {
            return Ok(out);
        }
        // Commits of ours the server took since the last check renewed the
        // keys: kept, so a restart does not forget when.
        for id in std::mem::take(&mut self.renewed_unsaved) {
            if let Some(at) = self.renewed.get(&id) {
                self.keys
                    .remember(&format!("renewed {id}"), &at.to_string())
                    .await?;
            }
        }
        let ids: Vec<String> = self
            .rooms
            .iter()
            .filter(|(_, r)| r.secured && r.opened)
            .map(|(id, _)| id.clone())
            .collect();
        let now = unix_now();
        for id in ids {
            if !self.keys.is_ready(&id) || self.keys.is_waiting(&id) {
                continue;
            }
            let last = match self.renewed.get(&id) {
                Some(at) => *at,
                None => {
                    let name = format!("renewed {id}");
                    let kept = self
                        .keys
                        .recall(&name)
                        .await?
                        .and_then(|at| at.parse::<u64>().ok());
                    let at = match kept {
                        Some(at) => at,
                        None => {
                            // Joining made new keys: counted from now.
                            self.keys.remember(&name, &now.to_string()).await?;
                            now
                        }
                    };
                    self.renewed.insert(id.clone(), at);
                    at
                }
            };
            let sent = self.sent_since.get(&id).copied().unwrap_or(0);
            let age = Duration::from_secs(now.saturating_sub(last));
            if !renew_due(age, sent, self.renew_spread) {
                continue;
            }
            let Some(key) = self.rooms.get(&id).map(|r| r.key.clone()) else {
                continue;
            };
            match self.keys.update(&key) {
                Ok(Some(c)) => {
                    // Counted as renewed once the server takes the commit
                    // (see `room_accepted`); if another change came first,
                    // it is tried again at the next check.
                    tracing::info!(room = %self.room_name(&id), "renewing this device's keys");
                    out.push(Self::commit_message(&id, c));
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("renewing keys: {e:#}"),
            }
        }
        Ok(out)
    }

    /// Counts something sent to a room, towards renewing this device's
    /// keys there.
    fn count_sent(&mut self, id: &str) {
        let n = self.sent_since.entry(id.to_string()).or_default();
        *n = n.saturating_add(1);
        if *n >= RENEW_AFTER_SENDING {
            // Soon, but not in the middle of what is being sent.
            self.renew_at = self
                .renew_at
                .min(tokio::time::Instant::now() + Duration::from_secs(5));
        }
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
        let opened = match self.keys.decrypt(id, sealed) {
            Ok(opened) => opened,
            Err(e) => {
                tracing::debug!(room = id, error = %e, "a note that does not open");
                return None;
            }
        };
        let (plain, member) = (opened.payload, opened.sender?);
        let signed: SignedNote = serde_json::from_slice(&plain).ok()?;
        let signature = heimdall_proto::from_b64(&signed.signature)?;
        if !member.verify(id, signed.body.as_bytes(), &signature) {
            tracing::warn!("a note whose signature does not match its sender");
            return None;
        }
        let stamped: Stamped = serde_json::from_str(&signed.body).ok()?;
        if stamped.at.abs_diff(unix_now()) > NOTE_FRESH_SECONDS {
            tracing::warn!(at = stamped.at, "a stale note, perhaps replayed");
            self.note_off_clock(&member.address, stamped.at as i64 - unix_now() as i64);
            return None;
        }
        // Someone still in the group who should not be (banned, not the
        // contact, keys the directory does not know) is not heard or
        // listed, even while their removal is being refused.
        if !self.policy(id).trusted(&member) {
            tracing::warn!("a note from a member who should not be in the room");
            // If they turn out to belong, what they said was missed: once
            // everyone checks out, the room is asked who is there again.
            if let Some(r) = self.rooms.get_mut(id) {
                r.announced = false;
            }
            return None;
        }
        Some((stamped.note, member))
    }

    /// Tells a room, or one connection in it, that we are here. Not
    /// while someone in its group does not check out: the note says our
    /// status, and is sealed for everyone in the group. It goes once they
    /// are out (see [`Session::tidy`]).
    fn announce(&mut self, id: &str, to: Option<u32>, hello: bool) -> Option<Out> {
        if !self.keys.is_ready(id) {
            return None;
        }
        if !self.room_clean(id) {
            if let Some(r) = self.rooms.get_mut(id) {
                r.announced = false;
            }
            return None;
        }
        // Invisible: nothing says we are here. When that ends, the rooms
        // are greeted again.
        if self.invisible() {
            if let Some(r) = self.rooms.get_mut(id) {
                r.announced = false;
            }
            return None;
        }
        if to.is_none()
            && let Some(r) = self.rooms.get_mut(id)
        {
            r.announced = true;
        }
        let note = Note::Presence {
            availability: self.shown_availability(),
            hello,
            profile: self.own_share(),
        };
        let data = self.seal(id, &note)?;
        Some(room(RoomRequest::Post {
            room: id.to_string(),
            to,
            data,
        }))
    }

    /// How available this device says it is: the account's status, but
    /// away while idle if the account is available.
    fn shown_availability(&self) -> Availability {
        match self.vault.status.availability {
            Availability::Available if self.idle => Availability::Away,
            other => other,
        }
    }

    /// How available someone is, from what each of their connected
    /// devices said: busy on any wins, then available on any, so a phone
    /// in use is not hidden by an idle computer, and away only if every
    /// device is.
    fn availability_of(&self, address: &str) -> Availability {
        let rank = |a: Availability| match a {
            Availability::Busy => 3,
            Availability::Available | Availability::Invisible => 2,
            Availability::Away => 1,
        };
        self.rooms
            .values()
            .flat_map(|r| {
                r.subs.iter().filter_map(|(sub, who)| {
                    (who.as_deref() == Some(address))
                        .then(|| r.avail.get(sub).copied())
                        .flatten()
                })
            })
            .max_by_key(|a| rank(*a))
            .unwrap_or_default()
    }

    /// This device became idle, or is in use again: the others are told
    /// when that changes how available it shows.
    fn set_idle(&mut self, idle: bool) -> Vec<Out> {
        if self.idle == idle {
            return Vec::new();
        }
        let before = self.shown_availability();
        self.idle = idle;
        if self.shown_availability() == before {
            return Vec::new();
        }
        self.announce_all(false)
    }

    /// Tells the app something is worth a notification, unless we are
    /// busy.
    pub(super) fn notify(&mut self, title: &str, body: &str) {
        if self.vault.status.availability == Availability::Busy {
            return;
        }
        self.emit(Event::Notify {
            title: title.to_string(),
            body: body.to_string(),
        });
    }

    fn announce_all(&mut self, hello: bool) -> Vec<Out> {
        let ids: Vec<String> = self.rooms.keys().cloned().collect();
        ids.iter()
            .filter_map(|id| self.announce(id, None, hello))
            .collect()
    }

    fn posted(&mut self, id: String, from: u32, data: Vec<u8>) -> Vec<Out> {
        let _room = self.room_span(&id).entered();
        let Some((note, member)) = self.open_note(&id, &data) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Note::Presence {
            availability,
            hello,
            profile,
        } = note
        {
            let Some(r) = self.rooms.get_mut(&id) else {
                return out;
            };
            r.subs.insert(from, Some(member.address.clone()));
            // Nobody says they are invisible: they would not post.
            let availability = match availability {
                Availability::Invisible => Availability::Available,
                other => other,
            };
            r.avail.insert(from, availability);
            if let Some(share) = profile {
                out.extend(self.profile_shared(&member.address, share));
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

    /// Who sealed a note to talk, by name, if anyone we know.
    fn note_sender(&mut self, id: &str, note: &[u8]) -> Option<String> {
        self.talker(id, note)
            .map(|(m, _, _)| self.display(&m.address))
    }

    /// The member who sealed and signed a note to talk, and the turn it
    /// starts, if it checks out.
    fn talker(&mut self, id: &str, note: &[u8]) -> Option<(Member, Turn, crate::audio::Codec)> {
        let (Note::Talk { turn, codec }, member) = self.open_note(id, note)? else {
            return None;
        };
        let turn = heimdall_proto::from_b64(&turn)?.try_into().ok()?;
        Some((member, turn, codec))
    }

    // --- the directory, contacts and invitations --------------------------

    /// Asks the directory about an account, unless it was asked lately.
    fn lookup(&mut self, address: &str, force: bool) -> Option<Out> {
        let address = self.contact_address(address);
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
        device_list: Option<heimdall_proto::SignedDeviceList>,
        profile: Option<Vec<u8>>,
    ) -> Vec<Out> {
        let address = self.contact_address(&name);
        self.refreshing.remove(&address);
        self.looked_up.insert(address.clone(), Instant::now());
        let listing = Listing {
            name: name.clone(),
            identity: identity.filter(IdentityInfo::verify),
            devices,
        };
        let mut out = Vec::new();
        // Only certificates the account's key signed count, and only for
        // devices on the newest device list that key signed: the server
        // cannot keep a device the account took off.
        let key = listing.identity.as_ref().map(|i| i.identity_key.clone());
        let list = self.their_device_list(&address, key.as_deref(), device_list, &mut out);
        let devices = listing
            .devices
            .into_iter()
            .filter(|d| key.as_ref().is_some_and(|k| d.verify(k)) && d.address == address)
            .filter(|d| list.as_ref().is_some_and(|l| l.has(&d.device, &d.key)))
            .collect();
        self.directory
            .insert(address.clone(), Listing { devices, ..listing });
        if let (Some(key), Some(sealed)) = (&key, &profile) {
            self.profile_listed(&address, key, sealed);
        }

        if self.adding.remove(&address) {
            out.extend(self.finish_add(&address));
        }
        // Keys first: a contact's changed key is noticed, and held if they
        // were verified, before any invitation from them is looked at.
        if let Some(key) = key {
            out.extend(self.check_keys(&address, key));
        }
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.invites)
            .into_iter()
            .partition(|(_, i)| same_address(&i.from, &address));
        self.invites = rest;
        for (id, invite) in mine {
            out.extend(self.invitation(id, invite));
        }
        out.extend(self.tidy_all());
        out.extend(self.audit_removals());
        out
    }

    /// The devices of this account that are its own: on its signed device
    /// list and certified. Before the list is known, the certified ones.
    fn my_devices(&self) -> HashSet<String> {
        self.devices
            .iter()
            .filter(|d| {
                self.device_list
                    .as_ref()
                    .is_none_or(|l| l.has(&d.device, &d.key))
            })
            .map(|d| d.device.clone())
            .collect()
    }

    /// Checks another account's signed device list as the directory gave
    /// it: signed by their identity key, for their address, and not older
    /// than one seen before (this session, or for a contact on any of this
    /// account's devices). Gives the list to go by, or none: then none of
    /// their devices counts.
    fn their_device_list(
        &mut self,
        address: &str,
        key: Option<&[u8]>,
        list: Option<heimdall_proto::SignedDeviceList>,
        out: &mut Vec<Out>,
    ) -> Option<heimdall_proto::DeviceList> {
        let list = list
            .zip(key)
            .and_then(|(list, key)| list.open(key))
            .filter(|l| same_address(&l.address, address))?;
        let seen = self
            .list_versions
            .get(address)
            .copied()
            .into_iter()
            .chain(self.vault.device_lists.get(address).copied())
            .max()
            .unwrap_or(0);
        if list.version < seen {
            tracing::warn!(%address, version = list.version, seen, "a device list rolled back");
            if self.list_warned.insert(address.to_string()) {
                let who = self.display(address);
                self.say(format!(
                    "The server gave an older list of {who}'s devices than you have seen, perhaps to bring back a device they removed. Nothing goes to {who}'s devices until the newest list comes back."
                ));
            }
            return None;
        }
        self.list_versions.insert(address.to_string(), list.version);
        // A contact's is remembered for every device of this account.
        let contact = self
            .vault
            .contacts
            .iter()
            .any(|c| self.contact_address(&c.name) == address);
        if contact && self.vault.device_lists.get(address).copied().unwrap_or(0) < list.version {
            let (address, version) = (address.to_string(), list.version);
            out.extend(self.edit(move |v| {
                let at = v.device_lists.entry(address.clone()).or_default();
                *at = (*at).max(version);
            }));
        }
        Some(list)
    }

    /// The server said what this account's devices are. Its signed device
    /// list is taken if the account's key signed it and it is not older
    /// than one seen; then this device makes sure the list is right.
    fn own_devices(
        &mut self,
        devices: Vec<DeviceCert>,
        list: Option<heimdall_proto::SignedDeviceList>,
    ) -> Vec<Out> {
        self.devices = devices;
        let key = self.identity.as_ref().map(|i| i.identity_key.clone());
        let list = list
            .zip(key)
            .and_then(|(list, key)| list.open(&key))
            .filter(|l| same_address(&l.address, &self.address));
        let seen = self
            .device_list
            .as_ref()
            .map_or(0, |l| l.version)
            .max(self.own_list_version());
        match list {
            Some(list) if list.version >= seen => self.device_list = Some(list),
            Some(list) => {
                tracing::warn!(
                    version = list.version,
                    seen,
                    "the server gave an older list of this account's devices"
                );
            }
            None => {}
        }
        self.publish_device_list(false)
    }

    /// The newest version of this account's device list the vault knows.
    fn own_list_version(&self) -> u64 {
        self.vault
            .device_lists
            .get(&self.address)
            .copied()
            .unwrap_or(0)
    }

    /// Signs and sends this account's device list if it is not as it
    /// should be: the devices on the newest list that the server still
    /// has certificates for, and this one. A device another one logged
    /// out for good is not on the server's list any more, so it comes off
    /// here; with `leaving`, this device comes off too. Other devices are
    /// never added: each adds itself, so the server cannot bring one back.
    fn publish_device_list(&mut self, leaving: bool) -> Vec<Out> {
        let (Some(secret), Some(cert)) = (self.keys.secret().cloned(), self.keys.cert()) else {
            return Vec::new();
        };
        // The vault says how new a list must be; our certificate must be
        // with the server before the list names this device.
        if !self.vault_loaded || !self.devices.contains(&cert) {
            return Vec::new();
        }
        let seen = self.own_list_version();
        // A list older than one this account has seen is the server
        // handing an old one back: nothing is taken from it.
        let current = self.device_list.clone().filter(|l| l.version >= seen);
        let mut wanted: Vec<heimdall_proto::keys::DeviceEntry> = current
            .iter()
            .flat_map(|l| l.devices.iter().cloned())
            .filter(|d| {
                self.devices
                    .iter()
                    .any(|c| c.device == d.device && c.key == d.key)
            })
            .filter(|d| !(leaving && d.device == cert.device))
            .collect();
        if !leaving && !wanted.iter().any(|d| d.device == cert.device) {
            wanted.push(heimdall_proto::keys::DeviceEntry {
                device: cert.device.clone(),
                key: cert.key.clone(),
            });
        }
        let mut out = Vec::new();
        if let Some(current) = &current
            && current.devices == wanted
        {
            // As it should be. Remembered, so it cannot be rolled back.
            if current.version > seen {
                let (address, version) = (self.address.clone(), current.version);
                out.extend(self.edit(move |v| {
                    let at = v.device_lists.entry(address.clone()).or_default();
                    *at = (*at).max(version);
                }));
            }
            return out;
        }
        let version = current.as_ref().map_or(seen, |l| l.version.max(seen)) + 1;
        if self.list_sent == Some(version) && !leaving {
            return out;
        }
        self.list_sent = Some(version);
        tracing::info!(
            version,
            devices = wanted.len(),
            "signing this account's device list"
        );
        out.push(account(ClientMessage::SetDeviceList {
            list: secret.sign_device_list(&self.address, version, wanted),
        }));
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
        self.keys_changed(&name, c.verified);
        if c.verified {
            self.edit(move |v| {
                if let Some(c) = v.contacts.iter_mut().find(|c| c.name == name) {
                    c.new_key = Some(new_key.clone());
                }
            })
        } else {
            self.edit(move |v| {
                if let Some(c) = v.contacts.iter_mut().find(|c| c.name == name) {
                    c.key = new_key.clone();
                }
            })
        }
    }

    /// Tells the user someone's keys changed.
    fn keys_changed(&mut self, name: &str, verified: bool) {
        self.speaker.tone(Tone::KeysChanged);
        self.say(if verified {
            format!(
                "Warning: {name}'s keys changed since you verified them. Their audio is held until you accept the new keys. Compare safety words with {name} first, in person or by phone."
            )
        } else {
            format!(
                "{name}'s keys changed, perhaps because they set up the app again. Compare safety words with them if you want to be sure."
            )
        });
        self.emit(Event::KeysChanged {
            contact: name.to_string(),
            verified,
        });
    }

    /// What to save for someone becoming a contact whose published key is
    /// `key`: the key to trust, whether verified, and a new key waiting to
    /// be accepted. Keys trusted for them before, on the list or before
    /// they were taken off it, still count: other keys now are a key
    /// change, held until accepted if they were verified.
    fn trust_for(&mut self, name: &str, key: &str) -> (String, bool, Option<String>) {
        let before = self
            .contact(name)
            .map(|c| (c.key.clone(), c.verified))
            .or_else(|| {
                self.vault
                    .removed
                    .iter()
                    .find(|r| r.name.eq_ignore_ascii_case(name.trim()))
                    .map(|r| (r.key.clone(), r.verified))
            });
        match before {
            None => (key.to_string(), false, None),
            Some((old, verified)) if old == key => (old, verified, None),
            Some((old, true)) => {
                self.keys_changed(name, true);
                (old, true, Some(key.to_string()))
            }
            Some((_, false)) => {
                self.keys_changed(name, false);
                (key.to_string(), false, None)
            }
        }
    }

    fn add_contact(&mut self, name: &str) -> Vec<Out> {
        let (local, domain) = heimdall_proto::split_address(name.trim());
        let local = local.trim().to_string();
        if is_echo(&local) {
            if !self.vault.echo_removed {
                self.say(format!("{ECHO} is in your contacts already."));
                return Vec::new();
            }
            self.say(format!(
                "Added {ECHO}, the test contact, back: it plays back what you say."
            ));
            let out = self.edit(|v| v.echo_removed = false);
            self.lists_changed();
            return out;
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
                heimdall_proto::split_address(address).0
            ));
            return Vec::new();
        };
        let key = heimdall_proto::to_b64(&identity.identity_key);
        // They added us first: join the room they made. With new keys
        // waiting to be accepted, they stay out of it until then.
        if let Some(c) = self.contact(&name).cloned()
            && !c.added
            && (c.keys().contains(&identity.identity_key) || c.new_key.as_ref() == Some(&key))
        {
            let shown = self.full_address(address);
            self.say(format!("Added {shown}. You can talk to each other now."));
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
            self.vault.profile.share.as_ref(),
        ) {
            Ok(sealed) => sealed,
            Err(e) => {
                self.say(format!("Could not invite {name}: {e}."));
                return Vec::new();
            }
        };
        self.say(format!(
            "Added {}. You can talk once they accept your contact request.",
            self.full_address(address)
        ));
        let (key, verified, new_key) = self.trust_for(&name, &key);
        let saved = SavedContact {
            name: name.clone(),
            key,
            verified,
            new_key,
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
            v.forget_removed(&saved.name);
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
                    if heimdall_proto::split_address(&invite.from)
                        .1
                        .is_some_and(|d| d.eq_ignore_ascii_case(&self.domain)) =>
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
        let address = self.contact_address(&invite.from);
        let Some(listing) = self.directory.get(&address) else {
            return out;
        };
        let name = listing.name.clone();
        if listing.identity.as_ref().map(|i| &i.identity_key) != Some(&invite.identity.identity_key)
        {
            self.say(format!(
                "An invite from {name} did not match their published keys, so it was ignored."
            ));
            return out;
        }
        // Their profile key: it opens only a profile their identity key
        // signed, so taking it from the invitation is safe.
        if let Some(share) = invite.profile.clone() {
            out.extend(self.profile_shared(&address, share));
        }
        if invite.channel.is_some() {
            out.extend(self.channel_invitation(&name, &invite));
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
                self.speaker.tone(Tone::ContactRequest);
                {
                    let shown = self.full_address(&address);
                    self.say(contact_request_text(&shown));
                    self.notify("Contact request", &format!("{shown} wants to add you."));
                }
                // Someone removed before, back with other keys: the server
                // alone may be behind it.
                let (key, verified, new_key) = self.trust_for(&name, &key);
                let saved = SavedContact {
                    name: name.clone(),
                    key,
                    verified,
                    new_key,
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
                        v.forget_removed(&saved.name);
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
                    "An invite from {name} was signed with keys you have not accepted for them, so it was ignored."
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
                    self.speaker.tone(Tone::ContactRequest);
                    {
                        let shown = self.full_address(&address);
                        self.say(contact_request_text(&shown));
                        self.notify("Contact request", &format!("{shown} wants to add you."));
                    }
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
        let sealed = match &self.talk_to {
            Some(Source::Echo) => self.echo.encrypt(&self.turn, &payload),
            // Someone who should not be there turned up mid-turn: nothing
            // more goes out until they are taken out.
            Some(Source::Room(id)) if !self.room_clean(id) => return None,
            Some(Source::Room(id)) => {
                if self.own_frames.len() < messages::MAX_RECORDED {
                    self.own_frames.push((u64::from(self.seq), payload.clone()));
                }
                self.keys.encrypt_audio(id, &self.turn, &payload)
            }
            None => return None,
        };
        let frame = AudioUp {
            seq: self.seq,
            payload: sealed.ok()?,
        }
        .encode();
        self.seq += 1;
        Some(Out::Account(Frame::Binary(frame)))
    }

    /// The message that ends our turn.
    fn turn_end(&self) -> Option<Out> {
        self.talk_to.as_ref().map(Self::end_for)
    }

    /// The message that gives back the floor taken for `source`.
    fn end_for(source: &Source) -> Out {
        match source {
            Source::Echo => account(ClientMessage::EchoEnd),
            Source::Room(_) => room(RoomRequest::TalkEnd),
        }
    }

    /// Our turn is over: nothing of it is left but what the history keeps.
    fn turn_over(&mut self) {
        let _turn = self.turn_span.clone().entered();
        let frames = std::mem::take(&mut self.own_frames);
        if let Some(Source::Room(id)) = self.talk_to.clone() {
            let address = self.address.clone();
            let turn = self.turn;
            let millis = u32::try_from(self.own_started.elapsed().as_millis()).unwrap_or(u32::MAX);
            let codec = self.own_codec;
            self.keep_turn(&id, &address, (&turn, codec), self.own_at, millis, frames);
        }
        self.warn_at = None;
        self.talk = Talk::Idle;
        self.link_judge = true;
        self.speaker.duck(None);
        if std::mem::take(&mut self.hushed) {
            self.speaker.hush(false);
        }
        self.held.clear();
        self.talk_to = None;
        if self.reopen_due {
            self.device_gone();
        }
        self.talk_target = None;
        self.talk_scripted = false;
        self.my_stream = None;
    }

    /// Says whether our turn is on, where, and who asked for it.
    fn emit_talking(&mut self, on: bool) {
        self.emit(Event::Talking {
            on,
            to: self.talk_target.clone(),
            scripted: self.talk_scripted,
        });
    }

    /// Waiting for the server to give us the floor.
    fn awaiting_floor(&self) -> bool {
        matches!(
            self.talk,
            Talk::Requesting | Talk::Releasing { granted: false } | Talk::Flushed
        )
    }

    /// A room is gone from this device: our turn there ends, and so do
    /// turns we were hearing there.
    fn room_gone(&mut self, id: &str) {
        if self.talk_to == Some(Source::Room(id.to_string())) && self.talk != Talk::Idle {
            self.cut_off(Some("you are no longer in that conversation".into()));
        }
        let streams: Vec<u32> = self
            .streams
            .iter()
            .filter(|(_, i)| i.source == Source::Room(id.to_string()))
            .map(|(s, _)| *s)
            .collect();
        for stream in streams {
            if let Some(incoming) = self.streams.remove(&stream)
                && !incoming.ignored
            {
                tracing::debug!(stream, frames = incoming.frames, "turn ended with its room");
                self.speaker.voice_ended(stream);
            }
        }
    }

    /// Opens an incoming frame and plays it.
    fn audio_in(&mut self, bytes: &[u8]) {
        let Ok(frame) = AudioDown::decode(bytes) else {
            return;
        };
        let Some(incoming) = self.streams.get_mut(&frame.stream) else {
            // Over QUIC a turn's first frames can beat the message that
            // starts it: keep them a moment.
            self.early.retain(|(at, _)| at.elapsed() < EARLY_KEEP);
            if self.early.len() < MAX_EARLY {
                self.early.push((Instant::now(), bytes.to_vec()));
            }
            return;
        };
        incoming.heard = tokio::time::Instant::now();
        if incoming.held || incoming.ignored {
            return;
        }
        let opened = match &incoming.source {
            // Only this device can seal Echo's frames: their numbers can
            // stand.
            Source::Echo => self
                .echo
                .decrypt(&incoming.turn, &frame.payload)
                .map(|voice| (voice, frame.seq)),
            Source::Room(id) => match self.keys.decrypt_audio(id, &incoming.turn, &frame.payload) {
                // Only the talker the turn's note named is played: another
                // member cannot slip their audio into someone else's turn.
                Ok(o)
                    if o.sender.as_ref().is_some_and(|m| {
                        incoming
                            .talker
                            .as_ref()
                            .is_some_and(|(a, d)| *a == m.address && *d == m.device)
                    }) =>
                {
                    // In order by the sealed counter, which the server
                    // cannot change.
                    let base = *incoming.base.get_or_insert(o.counter);
                    let Some(seq) = o
                        .counter
                        .checked_sub(base)
                        .and_then(|d| u32::try_from(d).ok())
                    else {
                        return;
                    };
                    Ok((o.payload, seq))
                }
                Ok(_) => {
                    tracing::debug!(stream = frame.stream, "a frame from someone not talking");
                    return;
                }
                // Late or repeated: datagrams can come out of order.
                Err(heimdall_e2ee::OpenError::Replayed | heimdall_e2ee::OpenError::Own) => return,
                Err(heimdall_e2ee::OpenError::Failed(e)) => Err(e),
            },
        };
        let stream = frame.stream;
        match opened {
            Ok((voice, seq)) => {
                incoming.frames += 1;
                if incoming.source != Source::Echo
                    && incoming.recorded.len() < messages::MAX_RECORDED
                {
                    incoming.recorded.push((u64::from(seq), voice.clone()));
                }
                self.speaker.voice_frame(stream, seq, &voice)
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

    /// Says when this device's clock and the server's differ by enough
    /// that others may not believe what it sends, or it them: signed notes
    /// count only within [`NOTE_FRESH_SECONDS`] of the clock that opens
    /// them. The server's time is only compared, never used.
    fn compare_clocks(&mut self, server_now: i64) {
        let off = unix_now() as i64 - server_now;
        if off.unsigned_abs() <= CLOCK_SAY_SECONDS {
            return;
        }
        let way = if off > 0 { "ahead of" } else { "behind" };
        tracing::warn!(seconds = off, "this clock and the server's differ");
        self.emit(Event::Warning(format!(
            "This device's clock is {} {way} the server's. Set the right time: while clocks differ by over five minutes, others may not hear you, nor you them.",
            gap_words(off.unsigned_abs())
        )));
    }

    /// Something `address` signed was not believed for its time: says so,
    /// once in a while, instead of it being missed unsaid.
    fn note_off_clock(&mut self, address: &str, off: i64) {
        let now = Instant::now();
        if self
            .clock_told
            .get(address)
            .is_some_and(|t| now.duration_since(*t) < CLOCK_TOLD_EVERY)
        {
            return;
        }
        self.clock_told.insert(address.to_string(), now);
        let way = if off > 0 { "ahead of" } else { "behind" };
        let who = self.display(address);
        self.say(format!(
            "Something {who} sent was not played or shown: it was signed {} {way} this device's clock. One of your clocks is wrong, or it was sent again by someone else.",
            gap_words(off.unsigned_abs())
        ));
    }

    /// Turns hands-free on or off, and keeps it for next time.
    fn set_vox(&mut self, on: bool) {
        if !on && self.vox_turn {
            self.release();
        }
        set_vox(on, &mut |e| self.emit(e));
        self.say(vox_words(on));
    }

    /// With VOX on, you started speaking (a turn starts, as the talk key's
    /// would) or stopped (the turn VOX started ends). It starts none while
    /// a turn is on, or another's voice plays: the floor is theirs, and
    /// their voice from the speakers must not start one.
    fn voice_heard(&mut self, speaking: bool) -> Vec<Out> {
        if !speaking {
            if self.vox_turn {
                self.release();
            }
            return Vec::new();
        }
        if !crate::audio_settings::get().vox
            || !matches!(self.talk, Talk::Idle)
            || !self.streams.is_empty()
        {
            return Vec::new();
        }
        self.vox_asking = true;
        let out = self.talk(false);
        self.vox_asking = false;
        self.vox_turn = !matches!(self.talk, Talk::Idle);
        out
    }

    /// Deafens or undeafens this computer, and keeps it for next time.
    fn set_deafened(&mut self, on: bool) {
        self.deafened = on;
        if on {
            // Voices playing now stop too, not only the next turns.
            self.cut_streams(|_| true);
        }
        if let Err(e) = crate::audio_settings::update(|s| s.deafened = on) {
            tracing::warn!("keeping deafened: {e:#}");
        }
        self.emit(Event::Deafened(on));
        self.speaker
            .tone(if on { Tone::Deafened } else { Tone::Undeafened });
        self.say(if on {
            "Deafened: you hear no one until you turn it off. Who is talking is still announced."
        } else {
            "Not deafened: you hear everyone again."
        });
    }

    /// A microphone or speakers in use went away: what is chosen is
    /// opened again, or the system's default, now or once the turn on is
    /// over.
    fn device_gone(&mut self) {
        if self.talk != Talk::Idle {
            self.reopen_due = true;
            return;
        }
        self.reopen_due = false;
        let mic = match self.mic.reopen() {
            Ok(name) => format!("Microphone: {name}."),
            Err(e) => format!("No microphone, so you can listen but not talk: {e}."),
        };
        let speakers = match self.speaker.reopen() {
            Ok(name) => format!("Speakers: {name}."),
            Err(e) => format!("No speakers: {e}."),
        };
        self.say(format!("A sound device went away. {mic} {speakers}"));
    }

    /// Opens the microphone and speakers chosen, for every Heimdall app
    /// on this computer, and says which are in use.
    fn use_devices(&mut self, microphone: Option<String>, speakers: Option<String>) {
        if self.talk != Talk::Idle {
            self.say("Stop talking first, then choose the microphone and speakers again.");
            return;
        }
        if let Err(e) = crate::audio_settings::update(|s| {
            s.microphone = microphone.filter(|m| !m.is_empty());
            s.speakers = speakers.filter(|m| !m.is_empty());
        }) {
            tracing::warn!("keeping the audio devices: {e:#}");
        }
        let mic = match self.mic.reopen() {
            Ok(name) => format!("Microphone: {name}."),
            Err(e) => format!("No microphone, so you can listen but not talk: {e}."),
        };
        let speakers = match self.speaker.reopen() {
            Ok(name) => format!("Speakers: {name}."),
            Err(e) => format!("No speakers: {e}."),
        };
        self.say(format!("{mic} {speakers}"));
    }

    fn emit_talk_targets(&mut self) {
        self.emit(Event::TalkTargets {
            mode: self.talk_mode,
            selected: self.selected.clone(),
            last_heard: self.last_heard.clone(),
        });
    }

    /// Talks where the [`TalkMode`] says.
    fn talk(&mut self, scripted: bool) -> Vec<Out> {
        let to = match self.talk_mode {
            TalkMode::LastHeard => self.last_heard.clone().or_else(|| self.selected.clone()),
            TalkMode::Selected => self.selected.clone(),
        };
        match to {
            Some(to) => self.talk_start(to, scripted),
            None => {
                self.speaker.tone(Tone::Busy);
                self.say(NOTHING_SELECTED);
                Vec::new()
            }
        }
    }

    /// Talks to the conversation last heard from.
    fn talk_reply(&mut self, scripted: bool) -> Vec<Out> {
        match self.last_heard.clone() {
            Some(to) => self.talk_start(to, scripted),
            None => {
                self.speaker.tone(Tone::Busy);
                self.say(NO_ONE_HEARD);
                Vec::new()
            }
        }
    }

    /// Stops the turn on, or starts one as [`Command::Talk`] does.
    fn talk_toggle(&mut self, scripted: bool) -> Vec<Out> {
        if matches!(self.talk, Talk::Requesting | Talk::Talking) {
            self.release();
            Vec::new()
        } else {
            self.talk(scripted)
        }
    }

    /// Asks for the floor in `to`; `scripted` when a program connected
    /// through the control socket asked.
    fn talk_start(&mut self, to: Target, scripted: bool) -> Vec<Out> {
        // A turn of the talk key's; VOX marks its own after.
        self.vox_turn = false;
        // Not talking after all: says so, for the press that asked.
        let refuse = |s: &mut Self, why: String| {
            s.speaker.tone(Tone::Busy);
            s.emit(Event::Talking {
                on: false,
                to: Some(to.clone()),
                scripted,
            });
            s.say(why);
            Vec::new()
        };
        if matches!(self.talk, Talk::Requesting | Talk::Talking) {
            // The turn on now stays on, and the microphone with it: says
            // so, rather than that talking stopped, so it can be stopped.
            self.speaker.tone(Tone::Busy);
            self.emit_talking(true);
            let name = self
                .talk_target
                .as_ref()
                .map_or("a conversation", target_name)
                .to_string();
            self.say(format!("Already talking to {name}. Stop first."));
            return Vec::new();
        }
        if self.talk != Talk::Idle {
            // The last turn is still being sent.
            return refuse(
                self,
                "Still sending what you just said. Press again.".into(),
            );
        }
        // A new id for every turn: its audio opens only with it.
        let turn = new_turn();
        let quality = self.turn_quality(&to);
        let (source, request) = match &to {
            Target::Contact(c) if is_echo(c) && self.vault.echo_removed => {
                return refuse(self, ECHO_REMOVED.into());
            }
            Target::Contact(c) if is_echo(c) => {
                self.echo_turn = turn;
                self.echo_pending = true;
                (Source::Echo, account(ClientMessage::EchoStart))
            }
            _ => {
                let name = target_name(&to).to_string();
                let Some(id) = self.room_of(&to) else {
                    return refuse(self, format!("{name} is not in your lists."));
                };
                if let Target::Contact(_) = &to
                    && let Some(c) = self.contact(&name).cloned()
                {
                    if !self.mutual(&c) {
                        return refuse(
                            self,
                            format!("{name} has not accepted your contact request yet."),
                        );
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
                let newcomers = self.unverified_newcomers(&id, !self.vox_asking);
                if !newcomers.is_empty() {
                    let names: Vec<String> = newcomers
                        .iter()
                        .map(|a| format!("{} ({a})", self.display(a)))
                        .collect();
                    let (who, have) = if names.len() == 1 {
                        (names[0].clone(), "has")
                    } else {
                        (names.join(", "), "have")
                    };
                    let text = format!(
                        "Before you talk in {name}: {who} {have} joined since you last spoke there, and {} not verified. They will hear what you say. {}",
                        if names.len() == 1 { "is" } else { "are" },
                        if self.vox_asking {
                            "Voice activity does not start past this warning: press the push-to-talk key to talk anyway."
                        } else {
                            "Press talk again to talk anyway."
                        }
                    );
                    self.speaker.tone(Tone::Busy);
                    self.emit(Event::Talking {
                        on: false,
                        to: Some(to.clone()),
                        scripted,
                    });
                    self.emit(Event::Warning(text));
                    return Vec::new();
                }
                let note = Note::Talk {
                    turn: heimdall_proto::to_b64(&turn),
                    codec: crate::audio::codec_of(quality),
                };
                let Some(note) = self.seal(&id, &note) else {
                    return refuse(self, format!("Encryption for {name} is not ready."));
                };
                self.count_sent(&id);
                (
                    Source::Room(id.clone()),
                    room(RoomRequest::TalkStart {
                        admin: self.takeover(&id),
                        owner: Some(self.owner(&id, &heimdall_proto::to_b64(&turn))),
                        room: id,
                        note,
                    }),
                )
            }
        };
        self.turn_span = self.new_turn_span(self.talk_to.clone().as_ref());
        let _turn = self.turn_span.clone().entered();
        tracing::debug!(to = target_name(&to), "asking for the floor");
        self.own_frames.clear();
        self.own_at = unix_now();
        self.own_started = Instant::now();
        self.talk_to = Some(source);
        self.turn = turn;
        self.own_codec = crate::audio::codec_of(quality);
        self.mic.begin_turn(quality);
        self.link_begin = true;
        let settings = crate::audio_settings::get();
        if settings.duplex == crate::audio_settings::Duplex::Half {
            // Nothing else plays until the turn is over.
            self.speaker.duck(Some(0.0));
            self.speaker.hush(true);
            self.hushed = true;
        } else if settings.while_talking != crate::audio_settings::WhileTalking::Play {
            self.speaker.duck(Some(settings.while_talking.gain()));
        }
        self.talk = Talk::Requesting;
        self.asked_at = Some(tokio::time::Instant::now());
        self.seq = 0;
        self.talk_target = Some(to);
        self.talk_scripted = scripted;
        self.emit_talking(true);
        vec![request]
    }

    /// How our last turn went out, with automatic quality: on a
    /// connection that did not keep up, turns go one step lower, down to
    /// ultra low; after [`SMOOTH_TURNS_TO_RISE`] smooth ones, a step back
    /// up, to standard at most. Said when it changes.
    fn connection_judged(&mut self, poor: bool) {
        use crate::audio_settings::QualityChoice;
        if crate::audio_settings::get().quality != QualityChoice::Auto {
            self.auto_quality = QualityChoice::AUTO_START;
            self.smooth_turns = 0;
            return;
        }
        let words = |q: crate::audio::Quality| q.name().replace('-', " ");
        if poor {
            self.smooth_turns = 0;
            if let Some(lower) = self.auto_quality.lower() {
                self.auto_quality = lower;
                tracing::info!(quality = lower.name(), "connection poor: quality lowered");
                self.say(format!(
                    "Your connection could not keep up: your voice is now sent at {} quality.",
                    words(lower)
                ));
            }
        } else if self.auto_quality < QualityChoice::AUTO_START {
            self.smooth_turns += 1;
            if self.smooth_turns >= SMOOTH_TURNS_TO_RISE {
                self.smooth_turns = 0;
                let higher = self.auto_quality.higher().unwrap_or(self.auto_quality);
                self.auto_quality = higher;
                tracing::info!(quality = higher.name(), "connection better: quality raised");
                self.say(format!(
                    "Your connection is better: your voice is sent at {} quality again.",
                    words(higher)
                ));
            }
        }
    }

    /// The quality a turn to `to` is sent at: the one chosen, or with
    /// automatic quality where the connection has brought it, kept within
    /// a channel's rule.
    fn turn_quality(&self, to: &Target) -> crate::audio::Quality {
        let quality = crate::audio_settings::get()
            .quality
            .fixed()
            .unwrap_or(self.auto_quality);
        match self.room_of(to).and_then(|id| self.channel_rules(&id)) {
            Some(rules) => rules.voice_quality(quality),
            None => quality,
        }
    }

    /// Lets go of the floor. The end of the turn goes out once the encoder
    /// has flushed.
    fn release(&mut self) {
        self.vox_turn = false;
        let _turn = self.turn_span.clone().entered();
        let granted = match self.talk {
            Talk::Talking => true,
            Talk::Requesting => false,
            _ => return,
        };
        tracing::debug!(granted, frames = self.seq, "letting go");
        self.mic.end_turn();
        self.talk = Talk::Releasing { granted };
        self.released_at = Some(tokio::time::Instant::now());
        if granted {
            self.speaker.tone(Tone::OwnEnd);
        }
        self.emit_talking(false);
    }

    /// A frame from the encoder; returns what to send.
    fn mic_packet(&mut self, packet: Vec<u8>) -> Vec<Out> {
        if packet.is_empty() {
            // End of our turn: the last frame is out.
            match self.talk {
                Talk::Releasing { granted: true } => {
                    tracing::debug!(frames = self.seq, "turn over");
                    let end = self.turn_end();
                    self.turn_over();
                    return end.into_iter().collect();
                }
                // Still waiting for the floor; keep what was said.
                Talk::Releasing { granted: false } => self.talk = Talk::Flushed,
                // The end of a turn over already (cut short, or given up
                // on): what was held came before it, so is not this turn's.
                Talk::Requesting => self.held.clear(),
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

    fn granted(&mut self, stream: u32, source: Source) -> Vec<Out> {
        let _turn = self.turn_span.clone().entered();
        let mut out = Vec::new();
        if self.stale_floor > 0 {
            // The answer to a request given up on, already given back.
            self.stale_floor -= 1;
            tracing::debug!(stream, "grant for a request given up on");
            return out;
        }
        if self.talk == Talk::Idle || self.talk_to.as_ref() != Some(&source) {
            // A grant for a turn we gave up on: give that floor back.
            tracing::debug!(stream, "late grant; letting go");
            return vec![Self::end_for(&source)];
        }
        self.asked_at = None;
        self.my_stream = Some(stream);
        let was = std::mem::replace(&mut self.talk, Talk::Idle);
        tracing::debug!(stream, held = self.held.len(), state = ?was, "floor granted");
        self.talk = match was {
            Talk::Requesting => {
                self.speaker.tone(Tone::Granted);
                if let Source::Room(id) = &source {
                    self.spoke_in(id);
                    self.say_listeners(id);
                }
                self.warn_at = self
                    .turn_limit(&source)
                    .map(|limit| tokio::time::Instant::now() + limit.saturating_sub(TIME_WARNING));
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
            self.turn_over();
        }
        out
    }

    /// How long a turn may be where `source` is, when it is long enough to
    /// be worth a warning before the end.
    fn turn_limit(&self, source: &Source) -> Option<Duration> {
        let Source::Room(id) = source else {
            return None;
        };
        let seconds = self.rooms.get(id)?.talk_limit;
        let limit = Duration::from_secs(seconds.into());
        (limit > 2 * TIME_WARNING).then_some(limit)
    }

    /// When to give up waiting for the floor, if we are waiting.
    fn floor_deadline(&self) -> Option<tokio::time::Instant> {
        match self.talk {
            Talk::Requesting | Talk::Releasing { granted: false } | Talk::Flushed => {
                self.asked_at.map(|at| at + FLOOR_WAIT)
            }
            Talk::Releasing { granted: true } => self.released_at.map(|at| at + RELEASE_WAIT),
            _ => None,
        }
    }

    /// No answer came to our request for the floor: the floor is given
    /// back at once, so the server, which answers in order, ends what it
    /// may have granted before a new request comes.
    fn floor_timeout(&mut self) -> Vec<Out> {
        let _turn = self.turn_span.clone().entered();
        if self.talk == (Talk::Releasing { granted: true }) {
            // The encoder did not hand over its last frame: the turn
            // ends without it.
            tracing::warn!("the microphone did not finish; ending the turn");
            self.released_at = None;
            return self.mic_packet(Vec::new());
        }
        tracing::warn!(state = ?self.talk, "no answer to the request to talk");
        self.asked_at = None;
        // Its answer may still come; it is not the next turn's.
        self.stale_floor += 1;
        let back = self.talk_to.as_ref().map(Self::end_for);
        self.refused("The server did not answer. Try again.".into());
        back.into_iter().collect()
    }

    /// Our request to talk was turned down.
    fn refused(&mut self, why: String) {
        let _turn = self.turn_span.clone().entered();
        tracing::debug!(state = ?self.talk, "floor refused: {why}");
        match self.talk {
            Talk::Requesting => {
                self.mic.end_turn();
                // Said before the turn is cleared, so it says where.
                self.emit_talking(false);
                self.turn_over();
                self.speaker.tone(Tone::Busy);
            }
            Talk::Releasing { granted: false } | Talk::Flushed => {
                self.turn_over();
                self.speaker.tone(Tone::Busy);
            }
            _ => {}
        }
        self.say(why);
    }

    /// The server cut our turn short.
    fn cut_off(&mut self, reason: Option<String>) {
        let _turn = self.turn_span.clone().entered();
        self.mic.end_turn();
        if self.talk != Talk::Idle {
            self.speaker.tone(Tone::CutOff);
            self.emit_talking(false);
        }
        self.turn_over();
        self.say(format!(
            "Stopped talking: {}.",
            reason.unwrap_or_else(|| "ended by the server".into())
        ));
    }

    fn incoming_start(
        &mut self,
        stream: u32,
        from: String,
        source: Source,
        talker: Option<(String, String)>,
        (turn, codec): (Turn, crate::audio::Codec),
        held: bool,
    ) {
        let span = self.new_turn_span(Some(&source));
        let _turn = span.clone().entered();
        let heard = match &source {
            Source::Echo => Some(Target::Contact(heimdall_proto::ECHO.into())),
            Source::Room(id) => self.rooms.get(id).map(|r| r.conversation.clone()),
        };
        if heard.is_some() && heard != self.last_heard {
            self.last_heard = heard;
            self.emit_talk_targets();
        }
        self.streams.insert(
            stream,
            Incoming {
                from,
                source,
                talker,
                turn,
                codec,
                base: None,
                held,
                ignored: false,
                recorded: Vec::new(),
                at: unix_now(),
                started: Instant::now(),
                heard: tokio::time::Instant::now(),
                warned: false,
                span,
                frames: 0,
                failed: 0,
            },
        );
        tracing::debug!(stream, held, "incoming turn");
        self.speaker.voice_started(stream, codec);
        let gain = {
            let incoming = &self.streams[&stream];
            let heard = match &incoming.source {
                Source::Echo => None,
                Source::Room(id) => self.rooms.get(id).map(|r| r.conversation.clone()),
            };
            let talker = incoming
                .talker
                .as_ref()
                .map(|(address, _)| address.as_str());
            self.gain_for(heard.as_ref(), talker)
        };
        if gain != 1.0 {
            self.speaker.voice_gain(stream, gain);
        }
        self.speaker.tone(Tone::IncomingStart);
        let early = std::mem::take(&mut self.early);
        for (at, bytes) in early {
            let ours = AudioDown::decode(&bytes).is_ok_and(|f| f.stream == stream);
            if ours && at.elapsed() < EARLY_KEEP {
                self.audio_in(&bytes);
            } else if !ours {
                self.early.push((at, bytes));
            }
        }
    }

    /// A turn not to be heard: kept track of only so its audio is dropped
    /// as it comes, instead of waiting among the early audio.
    fn ignore_stream(
        &mut self,
        stream: u32,
        from: String,
        source: Source,
        talker: Option<(String, String)>,
    ) {
        self.streams.insert(
            stream,
            Incoming {
                from,
                source,
                talker,
                // Its audio is dropped unopened.
                turn: [0; TURN_LEN],
                codec: crate::audio::Codec::Opus,
                base: None,
                held: false,
                ignored: true,
                span: tracing::Span::none(),
                recorded: Vec::new(),
                at: unix_now(),
                started: Instant::now(),
                heard: tokio::time::Instant::now(),
                warned: false,
                frames: 0,
                failed: 0,
            },
        );
        self.early
            .retain(|(_, bytes)| AudioDown::decode(bytes).is_ok_and(|f| f.stream != stream));
    }

    /// Solo changed: turns under way from other conversations go quiet.
    /// Ones already silenced stay so until they end: their audio is gone.
    fn solo_changed(&mut self) {
        let Some(solo) = self.solo.clone() else {
            if self.streams.values().any(|i| i.ignored) {
                self.say("Anyone already talking stays silent until they stop.");
            }
            return;
        };
        let silence: Vec<u32> = self
            .streams
            .iter()
            .filter(|(_, i)| !i.ignored)
            .filter(|(_, i)| match &i.source {
                Source::Room(id) => self.rooms.get(id).is_none_or(|r| r.conversation != solo),
                Source::Echo => true,
            })
            .map(|(s, _)| *s)
            .collect();
        for stream in silence {
            if let Some(i) = self.streams.get_mut(&stream) {
                i.ignored = true;
                self.speaker.voice_ended(stream);
            }
        }
    }

    /// Stops the incoming turns `which` picks at once: from now on they
    /// are not heard, as if ignored from their start.
    fn cut_streams(&mut self, which: impl Fn(&Incoming) -> bool) {
        let cut: Vec<u32> = self
            .streams
            .iter_mut()
            .filter(|(_, i)| !i.ignored && which(i))
            .map(|(stream, i)| {
                i.ignored = true;
                *stream
            })
            .collect();
        for stream in cut {
            tracing::debug!(stream, "cut off while playing");
            self.speaker.voice_cut(stream);
        }
    }

    /// Ends the incoming turns no frame came for in [`STREAM_SILENCE`].
    fn end_quiet_streams(&mut self) {
        let now = tokio::time::Instant::now();
        let quiet: Vec<u32> = self
            .streams
            .iter()
            .filter(|(_, i)| i.heard + STREAM_SILENCE <= now)
            .map(|(stream, _)| *stream)
            .collect();
        for stream in quiet {
            tracing::warn!(stream, "an incoming turn went quiet without ending");
            self.incoming_end(stream, None);
        }
    }

    fn incoming_end(&mut self, stream: u32, reason: Option<String>) {
        let Some(incoming) = self.streams.remove(&stream) else {
            return;
        };
        if incoming.source == Source::Echo {
            // Its recording cannot be played again.
            self.echo_turn = new_turn();
        }
        if incoming.ignored {
            return;
        }
        let speaker_stream = stream;
        let _turn = incoming.span.clone().entered();
        tracing::debug!(
            stream,
            frames = incoming.frames,
            failed = incoming.failed,
            "incoming turn over"
        );
        self.speaker.voice_ended(speaker_stream);
        if let (Source::Room(id), Some((address, _))) = (&incoming.source, &incoming.talker) {
            let millis = u32::try_from(incoming.started.elapsed().as_millis()).unwrap_or(u32::MAX);
            self.keep_turn(
                id,
                address,
                (&incoming.turn, incoming.codec),
                incoming.at,
                millis,
                incoming.recorded,
            );
        }
        match reason {
            Some(why) => self.say(format!("{} stopped: {why}.", incoming.from)),
            None => self.say(format!("{} done.", incoming.from)),
        }
    }

    // --- linking ------------------------------------------------------------

    /// This device has the account secret: certify it, then get the vault.
    fn device_ready(&mut self) -> Vec<Out> {
        let mut out = Vec::new();
        if let Some(cert) = self.keys.cert()
            && !self.devices.contains(&cert)
        {
            out.push(account(ClientMessage::SetDevice { cert }));
        }
        out.push(account(ClientMessage::VaultGet));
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
        // Not through say: the code is not written to the log.
        tracing::debug!("said: the code to link this device");
        self.emit(Event::Say(format!(
            "This device is not linked to your account yet. On a device where you already use Heimdall, choose Link a device and type the code {}. Or start over with new keys, which unlinks your other devices.",
            spaced(&code)
        )));
        self.emit(Event::NeedsLink { code });
        out
    }

    async fn welcome(
        &mut self,
        name: String,
        domain: String,
        identity: Option<IdentityInfo>,
        devices: Vec<DeviceCert>,
        device_list: Option<heimdall_proto::SignedDeviceList>,
    ) -> anyhow::Result<Vec<Out>> {
        self.address = address_key(&name, &domain);
        self.keys
            .bind(&self.address)
            .await
            .context("This device's encryption keys")?;
        self.me = name;
        self.domain = domain.to_lowercase();
        self.devices = devices;
        // The lists come once the vault is in; by then the account's keys
        // are published, so others can add it.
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
                    device: None,
                    device_list: None,
                }));
                // Ready once the server answers with the devices.
                self.provisional = true;
            }
            (Some(published), Some(secret)) if secret.identity_info() == *published => {
                self.identity = identity;
                let devices = std::mem::take(&mut self.devices);
                out.extend(self.own_devices(devices, device_list));
                out.extend(self.device_ready());
            }
            (Some(_), had) => {
                tracing::info!(had_secret = had.is_some(), "this device needs linking");
                self.identity = identity;
                // No vault until linked: show Echo meanwhile.
                self.lists_changed();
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
            self.say("This device has to be linked before it can create a recovery key.");
            return Vec::new();
        };
        let words = heimdall_e2ee::recovery_key();
        let data = match secret.seal_for_recovery(&self.address, &words.join(" ")) {
            Ok(data) => data,
            Err(e) => {
                self.say(format!("Could not create a recovery key: {e}."));
                return Vec::new();
            }
        };
        tracing::info!("made a new recovery key");
        self.emit(Event::RecoveryKey {
            words: Hidden::new(words.join(" ")),
        });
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
        match AccountSecret::recover(&self.address, key.expose(), &data) {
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

    /// For new account keys: this device's certificate and the account's
    /// device list (this device alone: the others are logged out), signed
    /// with `secret`, to send with the keys for the server to keep
    /// together. A contact who looked the account up between the keys and
    /// the list would otherwise find none of its devices listed, and take
    /// them out of every group.
    fn new_keys_devices(
        &mut self,
        secret: &AccountSecret,
    ) -> (Option<DeviceCert>, Option<heimdall_proto::SignedDeviceList>) {
        let Some(cert) = self.keys.cert() else {
            return (None, None);
        };
        // Newer than any list contacts have seen, so none of them takes
        // it for an old one handed back.
        let version = self
            .device_list
            .as_ref()
            .map_or(0, |l| l.version)
            .max(self.own_list_version())
            + 1;
        self.list_sent = Some(version);
        let list = secret.sign_device_list(
            &self.address,
            version,
            vec![heimdall_proto::keys::DeviceEntry {
                device: cert.device.clone(),
                key: cert.key.clone(),
            }],
        );
        (Some(cert), Some(list))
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
        let (cert, device_list) = self.new_keys_devices(&secret);
        let mut out = vec![account(ClientMessage::SetIdentity {
            identity: info,
            replace: true,
            device: cert,
            device_list,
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
        let (cert, device_list) = self.new_keys_devices(&secret);
        let mut out = vec![account(ClientMessage::SetIdentity {
            identity: info,
            replace: true,
            device: cert,
            device_list,
        })];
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

    /// Why a login's welcome is not to be believed, if it is not: it must
    /// be for the account the login named. Otherwise a server could pass
    /// itself off as another account's, and have the app keep its login
    /// under that account, or send it that account's saved login next time.
    fn wrong_account(&self, name: &str, address: &str, domain: &str) -> Option<String> {
        let safe = one_line(address, MAX_SERVER_TEXT);
        if !same_address(address, &format!("{name}@{domain}")) {
            return Some(format!(
                "The server's reply was inconsistent: it named the account {safe} and {}. The session was ended.",
                one_line(&format!("{name}@{domain}"), MAX_SERVER_TEXT)
            ));
        }
        let ok = match heimdall_proto::split_address(&self.login_as) {
            // A token alone names no account.
            _ if self.login_as.is_empty() => true,
            (_, Some(_)) => same_address(&self.login_as, address),
            // A bare name: the server it was typed for has the domain.
            (local, None) => user_key(local) == user_key(name),
        };
        (!ok).then(|| {
            format!(
                "The server logged you in as {safe}, not as {}. The session was ended so nothing is kept for the wrong account.",
                self.login_as
            )
        })
    }

    async fn command(&mut self, command: Command) -> anyhow::Result<Vec<Out>> {
        Ok(match command {
            Command::TalkStart(to) => self.talk_start(to, false),
            Command::Scripted(inner) => match *inner {
                // The control socket lets only these through; checked here
                // too, whoever wraps a command.
                ref c if !crate::control::allowed(c) => {
                    self.say(crate::control::ONLY_WHERE_RUNNING);
                    Vec::new()
                }
                Command::TalkStart(to) => self.talk_start(to, true),
                Command::Talk => self.talk(true),
                Command::TalkToggle => self.talk_toggle(true),
                Command::TalkReply => self.talk_reply(true),
                other => {
                    let scripted_invite = matches!(&other, Command::Send(m) if asks_invite(m));
                    let out = Box::pin(self.command(other)).await?;
                    if scripted_invite {
                        self.invite_scripted = true;
                    }
                    out
                }
            },
            Command::Talk => self.talk(false),
            Command::TalkToggle => self.talk_toggle(false),
            Command::TalkReply => self.talk_reply(false),
            Command::Select(chosen) => {
                if self.selected != chosen {
                    // A change, as a radio's channel knob; not the first
                    // choice as the app starts.
                    if self.selected.is_some() && chosen.is_some() {
                        self.speaker.tone(Tone::ChannelChanged);
                    }
                    self.selected = chosen;
                    self.emit_talk_targets();
                }
                Vec::new()
            }
            Command::SetTalkMode(mode) => {
                if self.talk_mode != mode {
                    self.talk_mode = mode;
                    self.emit_talk_targets();
                }
                Vec::new()
            }
            Command::TalkStop => {
                self.release();
                Vec::new()
            }
            Command::AddChannel(name) | Command::CreateChannel(name) if self.has_channel(&name) => {
                self.say(format!("{} is already in your channels.", name.trim()));
                Vec::new()
            }
            Command::AddChannel(name) => {
                self.channel_asks.insert(name.clone(), false);
                vec![room(RoomRequest::ChannelFind { name })]
            }
            Command::CreatePrivateChannel(name) => self.create_private_channel(name, &[]),
            Command::InviteToChannel { channel, who } => self.invite_to_channel(&channel, &who),
            Command::AcceptInvitation(id) => self.answer_invitation(&id, true),
            Command::DeclineContact(who) => self.decline_contact(&who),
            Command::DeclineInvitation(id) => self.answer_invitation(&id, false),
            Command::SetAutoJoin(on) => self.set_auto_join(on),
            Command::JoinLink(text) => self.join_link(&text),
            Command::ChannelLink(channel) => {
                self.channel_link(&channel);
                Vec::new()
            }
            Command::CreateChannel(name) => self.create_channel(name, &[]),
            Command::NewChannel(new) => self.new_channel(new),
            Command::AddContact(name) => self.add_contact(&name),
            Command::Remove(Target::Channel(name)) => {
                let id = self.channel_id(&name);
                self.forget_history(&id);
                let private = self.is_private(&name);
                self.say(if private {
                    format!("Left {name}. To rejoin, you need a new invite.")
                } else {
                    format!("Left {name}.")
                });
                self.edit(move |v| {
                    channels::decline(v, &id);
                    channels::forget_channel(v, &name, &id);
                })
            }
            Command::Remove(Target::Contact(name)) => {
                if is_echo(&name) {
                    if self.vault.echo_removed {
                        self.say(ECHO_REMOVED);
                        return Ok(Vec::new());
                    }
                    self.say(format!(
                        "Removed {ECHO}, the test contact. Adding a contact named echo brings it back."
                    ));
                    let out = self.edit(|v| v.echo_removed = true);
                    self.lists_changed();
                    return Ok(out);
                }
                let mut out = Vec::new();
                if let Some(key) = self.contact(&name).and_then(SavedContact::room_key) {
                    let id = key.id();
                    self.forget_history(&id);
                    let opened = self.rooms.get(&id).is_some_and(|r| r.opened);
                    // The server only closes a room this connection opened.
                    let open = match (&self.challenge, opened) {
                        (_, true) => None,
                        (Some(challenge), false) => Some(room(RoomRequest::Open {
                            room: id.clone(),
                            auth_key: key.auth_key(),
                            proof: key.prove(challenge),
                            watch: None,
                        })),
                        (None, false) => None,
                    };
                    if opened || open.is_some() {
                        out.extend(open);
                        out.push(room(RoomRequest::Close { room: id }));
                    }
                }
                self.say(format!("Removed {name}."));
                let gone = name.clone();
                out.extend(self.edit(move |v| v.remove_contact(&name)));
                // They had our profile key: those who remain get a new one.
                out.extend(self.rotate_profile_key(&gone));
                out
            }
            Command::Moderate { channel, what } => self.moderate(&channel, what),
            Command::Nudge(to) => self.nudge(to),
            Command::SendMessage { to, text, reply_to } => {
                self.send_message(to, crate::emoji::expand(&text), reply_to)
            }
            Command::History(of) => {
                self.show_history(of);
                Vec::new()
            }
            Command::PlayMissed(of) => self.play_missed(of),
            Command::PlayItem { conversation, id } => self.play_item(conversation, id),
            Command::PlayAgain => self.play_again(),
            Command::Motd => {
                self.say_motd();
                Vec::new()
            }
            Command::StopPlaying => {
                self.stop_replay();
                Vec::new()
            }
            Command::MarkHeard {
                conversation,
                id,
                heard,
            } => {
                self.mark_heard(conversation, id, heard);
                Vec::new()
            }
            Command::DeleteItem {
                conversation,
                id,
                everywhere,
            } => self.delete_item(conversation, id, everywhere),
            Command::React {
                conversation,
                id,
                emoji,
                on,
            } => self.react(conversation, id, &crate::emoji::expand(&emoji), on),
            Command::ClearHistory(of) => {
                self.clear_history(of);
                Vec::new()
            }
            Command::SetRetention(of, retention) => self.set_retention(of, retention),
            Command::HistoryLimits(limits) => {
                self.history.set_limits(limits);
                Vec::new()
            }
            Command::Solo(target) => {
                match &target {
                    Some(t) => self.say(format!("Solo: only {} is heard.", target_name(t))),
                    None => self.say("Solo off: every conversation is heard."),
                }
                self.solo = target;
                self.solo_changed();
                Vec::new()
            }
            Command::Who(channel) => {
                let id = self.channel_room(&channel).id();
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
                let status = Status {
                    message: one_line(&status.message, MAX_STATUS_MESSAGE),
                    ..status
                };
                self.emit(Event::OwnStatus(status.clone()));
                if status.availability == Availability::Invisible {
                    self.say("You are invisible: your contacts see you as offline. The server still knows you are connected, and the members of your conversations can still see that you are in them and count you among those who can hear.");
                }
                // Hidden or shown first, then the profile's new version.
                let mut out = Vec::new();
                let mut edited = self.edit(move |v| {
                    let before = std::mem::replace(&mut v.status, status.clone());
                    people::status_bump(v, &before);
                });
                out.extend(self.visibility());
                out.append(&mut edited);
                out.extend(self.announce_all(false));
                out
            }
            Command::WhoCanHear(to) => {
                self.who_can_hear(&to);
                Vec::new()
            }
            Command::SetIdle(idle) => self.set_idle(idle),
            Command::PushSubscribe(target) => self.push_subscribe(target),
            Command::PushUnsubscribe => self.push_unsubscribe(),
            Command::SetDisplayName(name) => self.set_display_name(name),
            Command::AskBot(about) => self.ask_bot(about),
            Command::ChannelStaff(channel) => self.channel_staff(&channel),
            Command::ServerChannel(action, channel) => {
                let channel = channel.trim();
                let room = self
                    .server_channels
                    .iter()
                    .find(|c| {
                        c.room == channel
                            || c.name.as_deref().is_some_and(|n| {
                                heimdall_proto::channel_key(n)
                                    == heimdall_proto::channel_key(channel)
                            })
                    })
                    .map(|c| c.room.clone())
                    // A public channel's room comes from its name.
                    .unwrap_or_else(|| {
                        heimdall_e2ee::RoomKey::for_channel(channel, &self.domain).id()
                    });
                vec![account(ClientMessage::Admin(match action {
                    ServerChannelAction::Close => AdminRequest::CloseChannel { room },
                    ServerChannelAction::Remove(name) => {
                        AdminRequest::RemoveFromChannel { room, name }
                    }
                    ServerChannelAction::Allow(name) => AdminRequest::AllowInChannel { room, name },
                }))]
            }
            Command::Report {
                who,
                conversation,
                reason,
                quoted,
            } => {
                let reason = reason.trim().to_string();
                if reason.is_empty() {
                    self.say("Say why you are reporting them.");
                    return Ok(Vec::new());
                }
                let cut = |t: &str| {
                    t.chars()
                        .take(heimdall_proto::MAX_REPORT_TEXT)
                        .collect::<String>()
                };
                vec![account(ClientMessage::Report {
                    about: self.contact_address(&who),
                    room: conversation.and_then(|t| self.room_of(&t)),
                    reason: cut(&reason),
                    quoted: quoted.filter(|q| !q.trim().is_empty()).map(|q| cut(&q)),
                })]
            }
            Command::SayListeners(on) => {
                self.say_listeners = on;
                Vec::new()
            }
            Command::Log(level) => {
                crate::logs::set_level(level);
                Vec::new()
            }
            Command::SetMuted(to, muted) => self.set_prefs(to, move |p| p.muted = muted),
            Command::SetReadAloud(to, read) => self.set_prefs(to, move |p| p.read_aloud = read),
            Command::SetVoiceMuted(to, muted) => {
                if muted {
                    // Their turn playing now stops too.
                    let rooms: Vec<String> = self
                        .rooms
                        .iter()
                        .filter(|(_, r)| r.conversation == to)
                        .map(|(id, _)| id.clone())
                        .collect();
                    let address = match &to {
                        Target::Contact(name) => Some(self.contact_address(name)),
                        Target::Channel(_) => None,
                    };
                    self.cut_streams(|i| {
                        matches!(&i.source, Source::Room(id) if rooms.contains(id))
                            || i.talker
                                .as_ref()
                                .is_some_and(|(a, _)| address.as_deref() == Some(a.as_str()))
                    });
                }
                self.set_prefs(to, move |p| p.voice_muted = muted)
            }
            Command::SetPinned(to, pinned) => self.set_prefs(to, move |p| p.pinned = pinned),
            Command::SetLocalPinned(to, pinned) => {
                self.set_local_pin(to, pinned);
                Vec::new()
            }
            Command::SetSort(order) => {
                self.say(format!(
                    "Lists sorted {} on every device of your account{}.",
                    order.describe(),
                    match self.local_sort {
                        Some(here) => format!(", but here {}", here.describe()),
                        None => String::new(),
                    }
                ));
                let out = self.edit(move |v| v.sort = order);
                self.lists_changed();
                out
            }
            Command::SetLocalSort(order) => {
                self.local_sort = order;
                self.people_changed = true;
                self.say(match order {
                    Some(o) => format!("Lists sorted {} on this device.", o.describe()),
                    None => format!(
                        "Lists sorted as your account says: {}.",
                        self.vault.sort.describe()
                    ),
                });
                self.lists_changed();
                Vec::new()
            }
            Command::SetLocalVolume(to, percent) => {
                self.set_local_volume(to, percent.map(|p| p.min(heimdall_proto::MAX_VOLUME)));
                Vec::new()
            }
            Command::SetDeafened(on) => {
                self.set_deafened(on);
                Vec::new()
            }
            Command::SetVox(on) => {
                self.set_vox(on);
                Vec::new()
            }
            Command::VoiceHeard(speaking) => self.voice_heard(speaking),
            Command::MicTooSlow(turned_off) => {
                if !self.told_too_slow {
                    self.told_too_slow = true;
                    self.emit(Event::Warning(if turned_off {
                        "This device could not keep up with echo cancellation, automatic gain and noise suppression, so they were off until you stopped talking. Turn some off in the audio settings if it happens again.".into()
                    } else {
                        "This device cannot keep up with echo cancellation, automatic gain and noise suppression: your voice may lag. Turn some off in the audio settings.".into()
                    }));
                }
                Vec::new()
            }
            Command::UseDevices {
                microphone,
                speakers,
            } => {
                self.use_devices(microphone, speakers);
                Vec::new()
            }
            Command::SetVolume(to, percent) => {
                let percent = percent.min(heimdall_proto::MAX_VOLUME);
                if crate::audio_settings::get().sync_volumes {
                    self.set_prefs(to, move |p| p.volume = (percent != 100).then_some(percent))
                } else {
                    // Not synced: it stays on this computer.
                    self.set_local_volume(to, (percent != 100).then_some(percent));
                    Vec::new()
                }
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
                    words: words
                        .into_iter()
                        .map(|row| SafetyRow {
                            own: row.address == self.address,
                            address: row.address,
                            words: row.words.into_iter().map(str::to_string).collect(),
                        })
                        .collect(),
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
                let mut out = Vec::new();
                if asks_invite(&msg) {
                    // Asked for here; a script's is marked after this.
                    self.invite_scripted = false;
                }
                if msg == (ClientMessage::ForgetDevice { device: None }) {
                    self.wipe = true;
                    // Logged out for good: this device comes off the
                    // account's signed device list first.
                    out.extend(self.publish_device_list(true));
                }
                out.push(account(msg));
                out
            }
            Command::GiveBackLogin => {
                self.leaving = true;
                vec![account(ClientMessage::ForgetDevice { device: None })]
            }
            Command::SecondFactor(_) => {
                self.say("Nothing is waiting for a code: you are logged in already.");
                Vec::new()
            }
            Command::ChangePassword { current, new } => self.change_password(current, new),
            Command::Quit => Vec::new(),
        })
    }

    /// The first step of changing the password: an OPAQUE login with the
    /// current one and a registration of the new one, together. The
    /// server's answer comes as [`ServerMessage::PasswordChallenge`].
    fn change_password(&mut self, current: Hidden, new: Hidden) -> Vec<Out> {
        if let Err(problem) = heimdall_opaque::check_new_password(new.expose()) {
            self.say(capitalize_sentence(&problem));
            return Vec::new();
        }
        let started =
            heimdall_opaque::login_start(current.expose()).and_then(|(login, login_request)| {
                let (registration, registration_request) =
                    heimdall_opaque::register_start(new.expose())?;
                Ok((login, login_request, registration, registration_request))
            });
        let (login, login_request, registration, registration_request) = match started {
            Ok(started) => started,
            Err(e) => {
                self.say(capitalize_sentence(&opaque_problem(e)));
                return Vec::new();
            }
        };
        self.changing = Some(PasswordChange {
            login,
            registration,
            current,
            new,
        });
        vec![account(ClientMessage::ChangePasswordStart {
            login: login_request,
            registration: registration_request,
        })]
    }

    /// The last step of changing the password, from the server's answers:
    /// proves the current password and sends the new one's record.
    async fn finish_password_change(
        &mut self,
        login_response: Vec<u8>,
        registration_response: Vec<u8>,
    ) -> anyhow::Result<Vec<Out>> {
        let Some(change) = self.changing.take() else {
            tracing::warn!("a password change answer nobody asked for");
            return Ok(Vec::new());
        };
        // Argon2 runs twice: off the async threads.
        let finished = tokio::task::spawn_blocking(move || {
            let finalization = change
                .login
                .finish(change.current.expose(), &login_response)?;
            let record = change
                .registration
                .finish(change.new.expose(), &registration_response)?;
            Ok::<_, heimdall_opaque::Error>((finalization, record))
        })
        .await?;
        match finished {
            Ok((finalization, record)) => Ok(vec![account(ClientMessage::ChangePasswordFinish {
                login: finalization,
                record,
            })]),
            Err(heimdall_opaque::Error::WrongPassword) => {
                self.say("Current password is wrong. Your password was not changed.");
                Ok(Vec::new())
            }
            Err(e) => {
                self.say(capitalize_sentence(&opaque_problem(e)));
                Ok(Vec::new())
            }
        }
    }

    /// Handles a message from the server; returns what to send.
    async fn server_message(&mut self, event: ServerMessage) -> anyhow::Result<Vec<Out>> {
        let mut out = Vec::new();
        match event {
            ServerMessage::Welcome {
                name,
                address,
                domain,
                server,
                role,
                auto_join,
                device_token,
                push_key,
                identity,
                devices,
                device_list,
                motd,
                history,
                keep,
                now: server_now,
                server_name,
                ..
            } => {
                let server_name = server_name.map(|n| one_line(&n, MAX_SERVER_TEXT));
                if let Some(server_now) = server_now {
                    self.compare_clocks(server_now);
                }
                if let Some(why) = self.wrong_account(&name, &address, &domain) {
                    tracing::warn!("the server logged in another account than asked");
                    self.end = Some(why);
                    return Ok(out);
                }
                if self.resumed {
                    self.say(RECONNECTED);
                } else {
                    let server = match &server_name {
                        Some(named) => named.clone(),
                        None => one_line(&server, MAX_SERVER_TEXT),
                    };
                    self.say(format!(
                        "Logged in to {server} as {}.",
                        one_line(&address, MAX_SERVER_TEXT)
                    ));
                }
                self.push_on = push_key.is_some();
                self.emit(Event::PushKey(push_key));
                if self.push_on
                    && let Some(push) = self.push.clone()
                {
                    out.push(account(ClientMessage::PushSubscribe {
                        endpoint: push.endpoint,
                        p256dh: push.p256dh,
                        auth: push.auth,
                    }));
                }
                if let Some(token) = device_token {
                    let token = Hidden::new(token);
                    self.kept.token = Some(token.clone());
                    // Only a login the person asked to keep is handed to
                    // the app to save.
                    if !self.kept.session_only {
                        self.emit(Event::DeviceToken(token));
                    }
                } else if self.kept.token.is_some() && !self.resumed {
                    // Logged in with a saved login, which stays the
                    // app's to keep or give back.
                    self.kept.session_only = false;
                }
                self.kept.address = address.clone();
                self.kept.got_in = true;
                self.kept.in_now = true;
                self.kept.told = None;
                self.speaker.tone(Tone::Connected);
                self.emit(Event::Connected {
                    name: name.clone(),
                    address,
                    server: self.url.clone(),
                    role,
                    quic: self.quic,
                    web: self.web,
                    resumed: self.resumed,
                });
                self.emit(Event::ServerName(server_name));
                self.emit(Event::Deafened(self.deafened));
                self.emit(Event::Vox(crate::audio_settings::get().vox));
                self.server_history(history);
                self.motd(motd, true);
                self.emit(Event::Keep(keep));
                out.extend(
                    self.welcome(name, domain, identity, devices, device_list)
                        .await?,
                );
                self.missed_changed();
                out.extend(self.join_server_channels(auto_join));
            }
            ServerMessage::Announcement { at, text, .. } => self.announcement(at, text),
            ServerMessage::Motd { motd } => self.motd(motd, false),
            ServerMessage::Keep { keep } => self.emit(Event::Keep(keep)),
            ServerMessage::BotState { bot, pending } => self.bot_state(bot, pending),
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
            ServerMessage::Devices {
                devices,
                device_list,
            } => {
                out.extend(self.own_devices(devices, device_list));
                if std::mem::take(&mut self.provisional) {
                    out.extend(self.device_ready());
                    // A new account: a recovery key from the start.
                    out.extend(self.set_up_recovery());
                }
                out.extend(self.tidy_all());
            }
            ServerMessage::Recovery { data } => out.extend(self.recovered(data).await?),
            // Our save's answer brings what is newer; an older answer
            // landing between would lose the edits in flight.
            ServerMessage::Vault { .. } if self.saving.is_some() => {}
            ServerMessage::Vault { version, data }
            | ServerMessage::VaultConflict { version, data } => {
                out.extend(self.got_vault(version, data).await?);
            }
            // Our sealed profile is kept; nothing to tell.
            ServerMessage::ProfileSaved => {}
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
            ServerMessage::EchoGranted { stream } => out.extend(self.granted(stream, Source::Echo)),
            ServerMessage::EchoStarted { stream } => {
                // No announcement: speech here would talk over the start
                // of the playback. The incoming tone says it.
                // Only the playback of a recording we just made, once.
                if !std::mem::take(&mut self.echo_pending)
                    || (self.streams.len() >= MAX_INCOMING && !self.streams.contains_key(&stream))
                {
                    tracing::debug!(stream, "an Echo playback nobody asked for");
                    return Ok(out);
                }
                let turn = (self.echo_turn, self.own_codec);
                self.incoming_start(stream, ECHO.into(), Source::Echo, None, turn, false);
            }
            ServerMessage::EchoEnded { stream, reason } => {
                if self.my_stream == Some(stream) && self.talk_to == Some(Source::Echo) {
                    self.cut_off(reason);
                } else {
                    self.incoming_end(stream, reason);
                }
            }
            ServerMessage::ServerName { name } => {
                let name = name.map(|n| one_line(&n, MAX_SERVER_TEXT));
                self.say(match &name {
                    Some(name) => format!("The server is now called {name}."),
                    None => "The server no longer has a name.".into(),
                });
                self.emit(Event::ServerName(name));
            }
            ServerMessage::AdminState {
                pending,
                accounts,
                bots,
                mut settings,
                reports,
                blocked_names,
            } => {
                // Reports come from anyone, quoting anyone: each part on
                // one line, so none can pass as another line in a
                // terminal.
                let reports = reports
                    .into_iter()
                    .map(|r| heimdall_proto::Report {
                        from: one_line(&r.from, MAX_SERVER_TEXT),
                        about: one_line(&r.about, MAX_SERVER_TEXT),
                        channel: r.channel.map(|c| one_line(&c, MAX_SERVER_TEXT)),
                        reason: one_line(&r.reason, heimdall_proto::MAX_REPORT_TEXT),
                        quoted: r
                            .quoted
                            .map(|q| one_line(&q, heimdall_proto::MAX_REPORT_TEXT)),
                        ..r
                    })
                    .collect();
                let blocked_names = blocked_names
                    .into_iter()
                    .map(|n| one_line(&n, MAX_SERVER_TEXT))
                    .collect();
                settings.name = settings.name.map(|n| one_line(&n, MAX_SERVER_TEXT));
                let bots = bots
                    .into_iter()
                    .map(|b| PendingBot {
                        name: one_line(&b.name, MAX_SERVER_TEXT),
                        about: one_line(&b.about, MAX_SERVER_TEXT),
                        ..b
                    })
                    .collect();
                // Names and notes come from strangers signing up: each on
                // one line, so none can pass as another line in a terminal.
                let pending = pending
                    .into_iter()
                    .map(|p| PendingSignup {
                        name: one_line(&p.name, MAX_SERVER_TEXT),
                        note: one_line(&p.note, MAX_SERVER_TEXT),
                        ..p
                    })
                    .collect();
                let accounts = accounts
                    .into_iter()
                    .map(|a| AccountInfo {
                        name: one_line(&a.name, MAX_SERVER_TEXT),
                        ..a
                    })
                    .collect();
                self.emit(Event::Admin {
                    pending,
                    accounts,
                    bots,
                    settings,
                    reports,
                    blocked_names,
                });
            }
            ServerMessage::Notice { message } => {
                let message = one_line(&message, MAX_SERVER_TEXT);
                // A server that ends a login says why in a notice, then
                // closes the connection.
                self.kept.told = Some((message.clone(), std::time::Instant::now()));
                self.say(message);
            }
            ServerMessage::RestartPlanned { seconds, reason } => {
                self.say(restart_planned_text(seconds, reason.as_deref()));
            }
            ServerMessage::RestartCancelled => {
                self.say("The planned server restart is canceled.");
            }
            ServerMessage::Restarting { seconds } => {
                // The server closes the connection next; the session is
                // kept and comes back by itself ([`run`]).
                tracing::info!(seconds, "the server is restarting");
                self.restarting = Some(seconds);
            }
            ServerMessage::AdminChanged { role } => {
                self.say(match role {
                    Some(ServerRole::Owner) => "You now own the server.",
                    Some(ServerRole::Admin) => "You are now a server admin.",
                    Some(ServerRole::Moderator) => "You are now a server moderator.",
                    None => "You no longer have a server role.",
                });
                self.emit(Event::AdminChanged { role });
            }
            ServerMessage::Reported => {
                self.say("Reported. The server's moderators will look at it.");
            }
            ServerMessage::ServerChannels { channels } => {
                let channels: Vec<heimdall_proto::ServerChannel> = channels
                    .into_iter()
                    .map(|c| heimdall_proto::ServerChannel {
                        name: c.name.map(|n| one_line(&n, MAX_SERVER_TEXT)),
                        owners: c
                            .owners
                            .iter()
                            .map(|o| one_line(o, MAX_SERVER_TEXT))
                            .collect(),
                        removed: c
                            .removed
                            .iter()
                            .map(|o| one_line(o, MAX_SERVER_TEXT))
                            .collect(),
                        ..c
                    })
                    .collect();
                self.server_channels = channels.clone();
                self.emit(Event::ServerChannels(channels));
            }
            ServerMessage::Room { event } => out.extend(self.room_event(event)),
            ServerMessage::SignupPending { address } => {
                let address = one_line(&address, MAX_SERVER_TEXT);
                self.emit(Event::SignupPending {
                    address: address.clone(),
                });
                self.end = Some(format!(
                    "Your account {address} is created and is waiting for an admin to approve it. Log in once they have."
                ));
            }
            ServerMessage::PasswordChallenge {
                login,
                registration,
            } => out.extend(self.finish_password_change(login, registration).await?),
            ServerMessage::Security { event } => {
                if let SecurityEvent::BrowserApproved = &event {
                    self.say("The browser is logged in as you.");
                }
                self.emit(Event::Security(event));
            }
            // Steps of a login, which come before the session: not now.
            ServerMessage::LoginChallenge { .. }
            | ServerMessage::SignupChallenge { .. }
            | ServerMessage::SecondFactorNeeded { .. } => {
                tracing::warn!("a login step from the server after logging in; ignored");
            }
            ServerMessage::PasswordChanged { device_token } => {
                if let Some(token) = device_token {
                    let token = Hidden::new(token);
                    self.kept.token = Some(token.clone());
                    if !self.kept.session_only {
                        self.emit(Event::DeviceToken(token));
                    }
                }
                self.emit(Event::PasswordChanged);
                self.say("Password changed. Your other devices and browsers are logged out; log in on them with the new password.");
            }
            ServerMessage::LoginToken { token, seconds } => {
                let link = make_login_link(&self.kept.address, &self.url, &token);
                self.emit(Event::LoginLink {
                    link: link.into(),
                    seconds,
                });
            }
            ServerMessage::DeviceList { devices } => {
                let devices = devices
                    .into_iter()
                    .map(|d| DeviceInfo {
                        name: one_line(&d.name, MAX_SERVER_TEXT),
                        ..d
                    })
                    .collect();
                self.emit(Event::Devices(devices));
            }
            ServerMessage::InviteCreated { invite, code, link } => {
                let scripted = std::mem::take(&mut self.invite_scripted);
                self.emit(Event::InviteCreated {
                    invite: clean_invite(invite),
                    code: one_line(&code, MAX_SERVER_TEXT),
                    link: one_line(&link, MAX_SERVER_TEXT),
                    scripted,
                });
            }
            ServerMessage::Invites { invites } => {
                self.emit(Event::Invites(
                    invites.into_iter().map(clean_invite).collect(),
                ));
            }
            ServerMessage::Error { message } => {
                let message = one_line(&message, MAX_SERVER_TEXT);
                tracing::warn!("server error: {message}");
                // If the server closes the connection next and then
                // refuses the kept login, this is why.
                self.kept.told = Some((capitalize_sentence(&message), std::time::Instant::now()));
                // A request to talk to Echo is only ever turned down for
                // going over the server's message budget; any other error
                // is about something else, and the turn waits on.
                if self.talk_to == Some(Source::Echo)
                    && self.awaiting_floor()
                    && SLOW_DOWN.contains(&message.as_str())
                {
                    self.refused(message)
                } else {
                    self.say(message)
                }
            }
        }
        Ok(out)
    }

    /// Handles a room event; returns what to send.
    fn room_event(&mut self, event: RoomEvent) -> Vec<Out> {
        let mut out = Vec::new();
        match event {
            RoomEvent::Ready { challenge } => {
                if challenge.len() != 32 {
                    self.end = Some("Login failed: the server's reply was not valid.".into());
                    return out;
                }
                self.challenge = Some(challenge);
                out.extend(self.visibility());
                let ids: Vec<String> = self.rooms.keys().cloned().collect();
                out.extend(ids.iter().filter_map(|id| self.open_room(id)));
                out.extend(self.process_inbox());
                out.extend(self.lookup_contacts());
            }
            RoomEvent::DirectoryEntry {
                name,
                identity,
                devices,
                device_list,
                profile,
                bot,
            } => {
                let address = self.contact_address(&name);
                let changed = if bot {
                    self.bots.insert(address)
                } else {
                    self.bots.remove(&address)
                };
                if changed {
                    self.lists_changed();
                }
                out.extend(self.directory_entry(name, identity, devices, device_list, profile))
            }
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
                        let told = self
                            .first_rules_told
                            .remove(&heimdall_proto::channel_key(&name));
                        if created {
                            for line in told.into_iter().flatten() {
                                self.say(line);
                            }
                        }
                        out.extend(self.edit(move |v| {
                            if !v.channels.iter().any(|c| channels::same_channel(c, &name)) {
                                v.channels.push(name.clone());
                            }
                        }));
                    }
                    None if create => self.say(format!(
                        "There is a channel called {} already. Join it instead.",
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
                retention,
                last,
                ..
            } => {
                if let Some(r) = self.rooms.get_mut(&id) {
                    r.opened = true;
                    r.subs = others.into_iter().map(|s| (s, None)).collect();
                    r.avail.clear();
                    r.retention = retention;
                    r.last = last;
                    r.caught_up = false;
                    // Every copy kept comes again after this.
                    r.welcome.clear();
                }
                out.extend(self.channel_state(&id, channel, talk_limit));
                out.extend(self.fetch(&id));
                out.extend(self.catch_up(&id));
            }
            RoomEvent::Nudged { room: id, data, .. } => self.nudged(id, data),
            RoomEvent::Message {
                room: id,
                seq,
                data,
                ..
            } => self.message(id, seq, data),
            RoomEvent::History {
                room: id,
                messages,
                more,
            } => out.extend(self.history_page(id, messages, more)),
            RoomEvent::Missed {
                room: id,
                turns,
                more,
            } => out.extend(self.missed_turns(id, turns, more)),
            RoomEvent::Turn {
                room: id,
                seq,
                epoch,
                note,
                frames,
                ..
            } => out.extend(self.turn_fetched(id, seq, epoch, note, frames)),
            RoomEvent::TurnStored { room: id, turn } => self.turn_stored(id, turn),
            RoomEvent::Removed { room: id, seq } => self.removed(id, seq),
            RoomEvent::PrivateChannel { room: id } => {
                out.extend(self.private_channel_created(&id));
            }
            RoomEvent::Welcome {
                room: id,
                epoch,
                data,
            } => out.extend(self.welcome_copy(&id, epoch, data)),
            RoomEvent::RetentionChanged {
                room: id,
                retention,
            } => self.retention_changed(id, retention),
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
                    r.avail.remove(&sub);
                }
                self.presence_changed();
                out.extend(self.check_contact_of(&id));
            }
            RoomEvent::Closed { room: id } => {
                let Some(r) = self.rooms.remove(&id) else {
                    return out;
                };
                self.keys.forget(&id);
                self.room_gone(&id);
                if let Target::Channel(name) = &r.conversation {
                    self.say(format!("{name} was deleted."));
                    let (name, room) = (name.clone(), id.clone());
                    out.extend(self.edit(move |v| channels::forget_channel(v, &name, &room)));
                }
                if let Target::Contact(name) = r.conversation {
                    self.say(format!("{name} removed you as a contact."));
                    // On the server's word alone: the keys trusted for them
                    // are kept, so they cannot come back with others
                    // unnoticed.
                    let gone = name.clone();
                    out.extend(self.edit(move |v| v.remove_contact(&name)));
                    out.extend(self.rotate_profile_key(&gone));
                }
            }
            RoomEvent::State {
                room: id,
                epoch,
                commits,
                group_info,
            } => {
                // A room the channel moved away from, and this device was
                // never in its group: no joining it; the move is unreadable.
                // Nothing is deleted for it, signed or not.
                if self.rooms.get(&id).is_some_and(|r| r.moved.is_some())
                    && self.keys.epoch(&id).is_none()
                {
                    if let Some(r) = self.rooms.get_mut(&id) {
                        r.fetching = false;
                    }
                    out.extend(self.move_unreadable(&id));
                } else {
                    // The server keeps watches only for rooms it has.
                    if epoch.is_some() {
                        out.extend(self.watch_room(&id));
                    }
                    out.extend(self.room_state(id.clone(), epoch, commits, group_info));
                    out.extend(self.check_moved(&id));
                }
            }
            RoomEvent::Moved {
                room: id,
                new_room,
                version,
                signature,
                epoch,
                data,
            } => out.extend(self.moved(
                &id,
                channels::Moved {
                    new_room,
                    version,
                    signature,
                    epoch,
                    data,
                    checked: false,
                    told: false,
                },
            )),
            RoomEvent::Accepted { room: id, epoch } => {
                // Made just now, perhaps: watched once it is.
                out.extend(self.watch_room(&id));
                out.extend(self.room_accepted(id, epoch));
            }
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
            RoomEvent::TalkGranted { room: id, stream } => {
                out.extend(self.granted(stream, Source::Room(id)))
            }
            RoomEvent::Busy { room: id, note } => {
                if self.stale_floor > 0 {
                    // The answer to a request given up on.
                    self.stale_floor -= 1;
                    return out;
                }
                // Only an answer to our own request for this room counts.
                if self.talk_to != Some(Source::Room(id.clone())) || !self.awaiting_floor() {
                    tracing::debug!("a busy answer for a request we did not make");
                    return out;
                }
                // The talker's note was opened when their turn began, and
                // will not open twice; their name is known from then.
                let known = self.streams.values().find_map(|i| match &i.source {
                    Source::Room(r) if *r == id && !i.ignored => Some(i.from.clone()),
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
                // Only for a room this device has open, and only with a
                // note that a member sealed and signed: otherwise it is
                // nobody we can name, so not played.
                let Some(conversation) = self
                    .rooms
                    .get(&id)
                    .filter(|r| r.opened)
                    .map(|r| r.conversation.clone())
                else {
                    tracing::debug!(stream, "a turn in a room not open here");
                    return out;
                };
                let Some((talker, turn, codec)) = self.talker(&id, &note) else {
                    tracing::debug!(stream, "a turn whose note does not check out");
                    return out;
                };
                // A turn's note comes once: the same turn again is the
                // server playing it a second time.
                self.seen_turns
                    .retain(|_, at| at.elapsed().as_secs() <= 2 * NOTE_FRESH_SECONDS);
                if self.seen_turns.insert(turn, Instant::now()).is_some() {
                    tracing::warn!(stream, "a turn that was already played");
                    return out;
                }
                if self.streams.len() >= MAX_INCOMING && !self.streams.contains_key(&stream) {
                    tracing::debug!(stream, "too many turns at once");
                    return out;
                }
                let from = self.display(&talker.address);
                if self.voice_muted(&conversation, &talker.address) {
                    // Muted: not heard, not said.
                    tracing::debug!(%from, "not heard: voice muted");
                    let talker = Some((talker.address, talker.device));
                    self.ignore_stream(stream, from, Source::Room(id), talker);
                    return out;
                }
                if same_address(&talker.address, &self.address)
                    && !crate::audio_settings::get().hear_yourself
                {
                    // Yourself, from another device: said, not heard.
                    tracing::debug!("not heard: this account's other device");
                    let talker = Some((talker.address, talker.device));
                    self.ignore_stream(stream, from, Source::Room(id), talker);
                    self.say(match conversation {
                        Target::Channel(c) => {
                            format!("You are talking in {c} from another device.")
                        }
                        Target::Contact(c) => {
                            format!("You are talking to {c} from another device.")
                        }
                    });
                    return out;
                }
                let talker = Some((talker.address, talker.device));
                if self.deafened {
                    // Deafened: said, but not heard.
                    tracing::debug!(%from, "not heard: deafened");
                    self.ignore_stream(stream, from.clone(), Source::Room(id), talker);
                    self.say(match conversation {
                        Target::Channel(c) => {
                            format!("{from} talking in {c}, not heard: you are deafened.")
                        }
                        Target::Contact(_) => {
                            format!("{from} talking to you, not heard: you are deafened.")
                        }
                    });
                    return out;
                }
                if self.solo.as_ref().is_some_and(|solo| *solo != conversation) {
                    // Solo on another conversation: not heard, not said,
                    // and its audio dropped as it comes.
                    tracing::debug!(%from, "not heard: solo");
                    self.ignore_stream(stream, from, Source::Room(id), talker);
                    return out;
                }
                let held = match &conversation {
                    Target::Contact(name) => {
                        self.contact(name).is_some_and(|c| c.new_key.is_some())
                    }
                    Target::Channel(_) => false,
                };
                self.incoming_start(
                    stream,
                    from.clone(),
                    Source::Room(id),
                    talker,
                    (turn, codec),
                    held,
                );
                self.say(match conversation {
                    _ if held => format!("{from} is talking, but their audio is held until you accept their new keys."),
                    Target::Channel(c) => format!("{from} talking in {c}."),
                    Target::Contact(_) => format!("{from} talking to you."),
                });
            }
            RoomEvent::TalkEnded { stream, reason, .. } => {
                if self.my_stream == Some(stream)
                    && matches!(self.talk_to, Some(Source::Room(_)))
                    && reason.is_some()
                {
                    self.cut_off(reason);
                } else {
                    self.incoming_end(stream, reason);
                }
            }
            RoomEvent::Error {
                message,
                room: id,
                request,
            } => {
                let message = one_line(&message, MAX_SERVER_TEXT);
                tracing::warn!(?id, ?request, "room error: {message}");
                // A refusal of something this device did in the background,
                // such as moving a channel or sealing its welcome message
                // again, is dealt with there rather than said as it is.
                if let (Some(id), Some(request)) = (&id, &request)
                    && let Some(handled) = self.background_failed(id, request, &message)
                {
                    out.extend(handled);
                    return out;
                }
                if matches!(self.talk_to, Some(Source::Room(_))) && self.awaiting_floor() {
                    self.refused(message)
                } else {
                    self.say(message)
                }
            }
        }
        out
    }
}

/// A channel's voice quality rule, as said: "any quality", "low quality
/// only", or "low to standard quality".
pub fn describe_quality_range(range: Option<heimdall_proto::moderation::QualityRange>) -> String {
    let words = |q: crate::audio::Quality| q.name().replace('-', " ");
    match range {
        None => "any quality".into(),
        Some(r) if r.lowest >= r.highest => format!("{} quality only", words(r.lowest)),
        Some(r) => format!("{} to {} quality", words(r.lowest), words(r.highest)),
    }
}

/// How long history is kept, for the user.
pub fn describe_retention(r: &Retention) -> String {
    let part = |n: u32, unit: &str, count: u32, what: &str| -> String {
        if n == 0 || count == 0 {
            return format!("no {what}");
        }
        let time = if n == u32::MAX {
            "as long as the server allows".to_string()
        } else {
            format!("{n} {unit}{}", if n == 1 { "" } else { "s" })
        };
        if count == u32::MAX {
            format!("{what} for {time}")
        } else {
            format!("{what} for {time}, at most {count}")
        }
    };
    format!(
        "{}, and {}",
        part(r.text_days, "day", r.text_count, "messages"),
        part(r.voice_hours, "hour", r.voice_count, "voice messages")
    )
}

/// An error's text, ready to end with a full stop of our own.
fn sentence(text: &str) -> &str {
    text.trim_end_matches(['.', ' '])
}

/// A running engine on its own thread.
pub struct Handle {
    commands: UnboundedSender<Command>,
}

impl Handle {
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Another way to send commands, such as from the control socket. Unlike
    /// the handle, dropping it does not stop the engine.
    pub fn sender(&self) -> CommandSender {
        CommandSender(self.commands.clone())
    }
}

/// Sends commands to the engine; see [`Handle::sender`].
#[derive(Clone)]
pub struct CommandSender(UnboundedSender<Command>);

impl CommandSender {
    pub fn send(&self, command: Command) {
        let _ = self.0.send(command);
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
    let voice_tx = commands_tx.clone();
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
                        "No microphone, so you can listen but not talk: {}.",
                        sentence(&format!("{e:#}"))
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
                    notify(Event::Say(format!(
                        "No speakers: {}.",
                        sentence(&format!("{e:#}"))
                    )));
                    None
                }
            };
            let mic = OptionalMic {
                mic: std::cell::RefCell::new(mic),
                packets: packets_tx,
                voice: voice_tx,
            };
            if let Some(m) = &*mic.mic.borrow() {
                mic.hear(m);
            }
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
    mic: std::cell::RefCell<Option<crate::audio::Capture>>,
    packets: UnboundedSender<Vec<u8>>,
    /// Where VOX tells the engine you started or stopped speaking.
    voice: UnboundedSender<Command>,
}

impl OptionalMic {
    /// VOX tells the engine, through its commands.
    fn hear(&self, mic: &crate::audio::Capture) {
        let voice = self.voice.clone();
        mic.on_news(move |news| {
            let _ = voice.send(match news {
                crate::audio::MicNews::Speaking(on) => Command::VoiceHeard(on),
                crate::audio::MicNews::TooSlow { turned_off } => Command::MicTooSlow(turned_off),
            });
        });
    }
}

impl Mic for OptionalMic {
    fn begin_turn(&self, quality: crate::audio::Quality) {
        if let Some(m) = &*self.mic.borrow() {
            m.begin_turn(quality);
        }
    }
    fn reopen(&self) -> Result<String, String> {
        // The old one lets go of its device first.
        *self.mic.borrow_mut() = None;
        let mic = crate::audio::Capture::start(self.packets.clone())
            .map_err(|e| sentence(&format!("{e:#}")).to_string())?;
        let name = mic.device_name.clone();
        self.hear(&mic);
        *self.mic.borrow_mut() = Some(mic);
        Ok(name)
    }
    fn end_turn(&self) {
        match &*self.mic.borrow() {
            Some(m) => m.end_turn(),
            // Nothing to flush: finish the turn straight away.
            None => {
                let _ = self.packets.send(Vec::new());
            }
        }
    }
}

/// Speakers that may be missing, and can change while the app runs.
impl Speaker for Option<crate::audio::Speakers> {
    fn voice_started(&mut self, stream: u32, codec: crate::audio::Codec) {
        if let Some(s) = self {
            s.voice_started(stream, codec);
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
    fn voice_cut(&mut self, stream: u32) {
        if let Some(s) = self {
            s.voice_cut(stream);
        }
    }
    fn tone(&mut self, tone: Tone) {
        if let Some(s) = self {
            s.tone(tone);
        }
    }
    fn voice_gain(&mut self, stream: u32, gain: f32) {
        if let Some(s) = self {
            s.voice_gain(stream, gain);
        }
    }
    fn duck(&mut self, gain: Option<f32>) {
        if let Some(s) = self {
            s.duck(gain);
        }
    }
    fn hush(&mut self, on: bool) {
        if let Some(s) = self {
            s.hush(on);
        }
    }
    fn voice_speed(&mut self, stream: u32, speed: f32) {
        if let Some(s) = self {
            s.voice_speed(stream, speed);
        }
    }
    fn reopen(&mut self) -> Result<String, String> {
        // The old ones let go of their device first.
        *self = None;
        let speakers =
            crate::audio::Speakers::start().map_err(|e| sentence(&format!("{e:#}")).to_string())?;
        let name = speakers.device_name().to_string();
        *self = Some(speakers);
        Ok(name)
    }
}

#[cfg(test)]
mod tests {
    use super::{gap_words, server_url};

    #[test]
    fn a_gap_between_clocks_reads_in_words() {
        assert_eq!(gap_words(720), "12 minutes");
        assert_eq!(gap_words(3 * 86_400 + 4 * 3600 + 20), "3 days 4 hours");
        assert_eq!(gap_words(60), "1 minute");
        let words = |ms| crate::audio_settings::vox_hang_words(ms);
        assert_eq!(words(500), "0.5 seconds");
        assert_eq!(words(1000), "1 second");
        assert_eq!(words(1500), "1.5 seconds");
        assert_eq!(gap_words(1_800_000_000).split(' ').nth(1), Some("days"));
    }

    #[test]
    fn keys_are_renewed_by_age_or_by_use() {
        use super::{RENEW_AFTER_SENDING, RENEW_EVERY, renew_due};
        use std::time::Duration;
        let spread = Duration::from_secs(3600);
        assert!(!renew_due(Duration::ZERO, 0, spread));
        assert!(!renew_due(RENEW_EVERY, 0, spread), "not before its spread");
        assert!(renew_due(RENEW_EVERY + spread, 0, spread));
        assert!(!renew_due(Duration::ZERO, RENEW_AFTER_SENDING - 1, spread));
        assert!(renew_due(Duration::ZERO, RENEW_AFTER_SENDING, spread));
    }

    #[test]
    fn only_what_everyone_can_check_takes_a_member_out() {
        use super::{Member, Policy};
        use std::collections::{HashMap, HashSet};
        let member = |address: &str, device: &str, key: u8| Member {
            address: address.into(),
            device: device.into(),
            identity_key: vec![key; 32],
            device_key: vec![9; 32],
            leaf: 0,
        };
        let mut policy = Policy {
            me: "kim@example.org".into(),
            my_key: vec![1; 32],
            my_devices: HashSet::from(["laptop-0001".to_string()]),
            contact: None,
            pins: HashMap::new(),
            directory: HashMap::from([(
                "sam@example.org".to_string(),
                (
                    Some(vec![2; 32]),
                    HashSet::from(["phone-00001".to_string()]),
                ),
            )]),
            refreshing: HashSet::new(),
            rules: None,
        };
        let sam = member("sam@example.org", "phone-00001", 2);
        assert!(policy.belongs(&sam) && policy.trusted(&sam));
        // A device that is not on Sam's signed device list, or shows
        // another identity key than Sam publishes, does not belong.
        assert!(!policy.belongs(&member("sam@example.org", "tablet-0001", 2)));
        assert!(!policy.belongs(&member("sam@example.org", "phone-00001", 3)));
        // Nor does a device of ours that is off our own list.
        assert!(policy.belongs(&member("kim@example.org", "laptop-0001", 1)));
        assert!(!policy.belongs(&member("kim@example.org", "old-laptop1", 1)));
        // The key this account trusts for Sam is another one: only this
        // account knows that, so Sam stays in the group, but is not heard
        // and nothing is sent while Sam is in it.
        policy
            .pins
            .insert("sam@example.org".into(), vec![vec![7; 32]]);
        assert!(policy.belongs(&sam));
        assert!(!policy.trusted(&sam));
        // A ban is in the signed rules, which everyone sees.
        policy.pins.clear();
        policy.rules = Some(heimdall_proto::moderation::Policy {
            banned: vec!["Sam@example.org".into()],
            ..Default::default()
        });
        assert!(!policy.belongs(&sam) && !policy.trusted(&sam));
        // In a room for two contacts, nobody else belongs.
        policy.rules = None;
        policy.contact = Some("ana@example.org".into());
        assert!(!policy.belongs(&sam));
    }

    #[test]
    fn a_login_link_made_is_read_back() {
        use crate::engine::{make_login_link, parse_login_link};
        let link = make_login_link("Kim@example.org", "wss://ptt.example.org/ws", "a&b=c");
        let read = parse_login_link(&link).expect("read back");
        assert_eq!(read.address, "Kim@example.org");
        assert_eq!(read.server, "wss://ptt.example.org/ws");
        assert_eq!(read.token, "a&b=c");
    }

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
        // Unencrypted only to this computer.
        let with_server = |server: &str| {
            parse_login_link(&format!(
                "heimdall://login?address=a&server={}&token=b",
                percent_encoding::utf8_percent_encode(server, percent_encoding::NON_ALPHANUMERIC)
            ))
        };
        for local in [
            "ws://localhost:7373/ws",
            "ws://LOCALHOST/ws",
            "ws://127.0.0.1:7373/ws",
            "ws://[::1]:7373/ws",
        ] {
            assert!(with_server(local).is_some(), "{local}");
        }
        for remote in [
            "ws://ptt.example.org/ws",
            "ws://192.168.1.20:7373/ws",
            "ws://localhost.example.org/ws",
            "ws://127.0.0.1.example.org/ws",
            "ws://[::2]/ws",
            "http://127.0.0.1/ws",
            "ptt.example.org",
        ] {
            assert!(with_server(remote).is_none(), "{remote}");
        }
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
        // On this computer or the local network: a plain test server.
        assert_eq!(server_url("127.0.0.1"), "ws://127.0.0.1:7373/ws");
        assert_eq!(server_url("localhost:9000"), "ws://localhost:9000/ws");
        assert_eq!(server_url("heimdall.test"), "ws://heimdall.test:7373/ws");
        assert_eq!(server_url("ptt.localhost"), "ws://ptt.localhost:7373/ws");
        assert_eq!(server_url("192.168.1.20"), "ws://192.168.1.20:7373/ws");
        assert_eq!(server_url("10.0.0.5:8000"), "ws://10.0.0.5:8000/ws");
        // Port 80 typed is kept, not taken for none.
        assert_eq!(server_url("localhost:80"), "ws://localhost/ws");
        assert_eq!(server_url("ws://heimdall.test:80"), "ws://heimdall.test/ws");
        assert_eq!(server_url("ws://[::1]:80/ws"), "ws://[::1]/ws");
        // Anywhere else, TLS, on the standard port unless one is given.
        assert_eq!(server_url("example.org"), "wss://example.org/ws");
        assert_eq!(server_url("example.org:9000"), "wss://example.org:9000/ws");
        assert_eq!(server_url("203.0.113.7"), "wss://203.0.113.7/ws");
        assert_eq!(server_url("[2001:db8::1]"), "wss://[2001:db8::1]/ws");
        assert_eq!(
            server_url("chat.test.example.org"),
            "wss://chat.test.example.org/ws"
        );
        // A scheme typed is taken as it is.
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

    #[test]
    fn planned_restarts_are_said_plainly() {
        assert_eq!(
            crate::engine::restart_planned_text(300, Some("Updating")),
            "The server restarts in 5 minutes: Updating."
        );
        assert_eq!(
            crate::engine::restart_planned_text(60, Some("Back soon!")),
            "The server restarts in 1 minute: Back soon!"
        );
        assert_eq!(
            crate::engine::restart_planned_text(10, Some("  ")),
            "The server restarts in 10 seconds."
        );
    }

    #[test]
    fn local_hosts() {
        use super::is_local_host;
        for host in [
            "localhost",
            "LOCALHOST.",
            "a.localhost",
            "kim.test",
            "127.0.0.1",
            "172.16.4.1",
            "[::1]",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(is_local_host(host), "{host}");
        }
        for host in [
            "example.org",
            "198.51.100.7",
            "2001:db8::1",
            "test",
            "localhost.example.org",
        ] {
            assert!(!is_local_host(host), "{host}");
        }
    }

    #[test]
    fn printable_text() {
        use super::{one_line, printable};
        assert_eq!(printable("a\x1b[2Jb\r\nc\td\u{202e}e"), "a[2Jb\nc de");
        assert_eq!(printable("a\u{2028}b\u{2029}c\u{85}d"), "abcd");
        assert_eq!(one_line(" a\nb ", 2), "a ");
        assert_eq!(
            one_line("kim\nSam asks for an account", 500),
            "kim Sam asks for an account"
        );
    }

    /// Only what the server says of a bad password or a dead login throws
    /// a saved login away.
    #[test]
    fn refusals_at_login() {
        use super::{Refusal, refusal};
        for m in [
            "wrong username or password",
            "Wrong address or password.",
            "that login link or saved login is no longer valid; log in with your password",
            "this app was not given the right to talk; approve it again with talk ticked",
            "This app is not allowed to talk. Approve it again and allow talking.",
        ] {
            assert_eq!(refusal(m), Refusal::Invalid, "{m}");
        }
        for m in [
            "this account is disabled",
            "this account is waiting for an admin to approve it",
            "this server speaks protocol version 9, the client speaks 8; update the client",
            "This server uses protocol version 9 and your app uses 8. Update the app or the server.",
        ] {
            assert_eq!(refusal(m), Refusal::Blocked, "{m}");
        }
        for m in [
            "too many attempts; wait a minute and try again",
            "too many failed logins for this name; wait a quarter of an hour and try again",
            "this account already has 8 connections; close some first",
            "server error",
            "timed out waiting for login",
            "Login timed out. Try again.",
            "Too many attempts. Wait a minute and try again.",
            "the server is busy; try again in a moment",
            "this login was revoked or the account disabled while logging in",
            "something new",
        ] {
            assert_eq!(refusal(m), Refusal::ForNow, "{m}");
        }
    }
}
