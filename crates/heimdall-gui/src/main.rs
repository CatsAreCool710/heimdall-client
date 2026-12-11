//! Heimdall desktop client.
//!
//! Built with wxWidgets (through wxDragon), so every control is the
//! platform's own: Win32 on Windows, GTK on Linux, Cocoa on macOS. Screen
//! readers know these controls already. Events are also spoken through the
//! screen reader when one is running.

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::mpsc;
use std::time::Instant;

use heimdall_core::control;
use heimdall_core::engine::{
    self, Command, ContactRequestInfo, Event, Handle, InvitationInfo, Login, LoginLink, Moderate,
    Secret, describe_status, volume_words,
};
use heimdall_core::history::{HistoryItem, ItemKind, Original, Placed};
use heimdall_core::links;
use heimdall_core::logs;
use heimdall_core::sounds;
mod account;
#[cfg(any(windows, target_os = "linux"))]
mod autostart;
mod compose;
mod global_key;
mod new_channel;
mod notifications;
#[cfg(target_os = "linux")]
mod portal_key;
mod scripting;
mod server_settings;
mod settings;
mod speech;
mod talk_key;
#[cfg(any(windows, target_os = "linux"))]
mod tray;

use heimdall_proto::moderation::{QualityRange, VoiceQuality};
use heimdall_proto::{
    AccountInfo, AdminRequest, Availability, ChannelInfo, ClientMessage, ContactInfo, PendingBot,
    PendingSignup, Retention, Status, Target, is_echo,
};
use scripting::ControlChange;
use speech::Speech;
use wxdragon::ipc::{IPCClient, IPCConnection, IPCFormat, IPCServer};
use wxdragon::prelude::*;
use wxdragon::widgets::SimpleBook;

const ID_TALK: i32 = 1001;
const ID_ECHO: i32 = 1002;
const ID_NEW_CHANNEL: i32 = 1003;
const ID_ADD_CHANNEL: i32 = 1004;
const ID_ADD_CONTACT: i32 = 1005;
const ID_REMOVE: i32 = 1006;
const ID_WHO: i32 = 1007;
const ID_LOG_OUT: i32 = 1008;
const ID_QUIT: i32 = 1009;
const ID_SPEAK: i32 = 1010;
const ID_KEYS: i32 = 1011;
const ID_CLEAR: i32 = 1012;
const ID_ACCOUNT_PAGE: i32 = 1013;
const ID_AVAILABLE: i32 = 1014;
const ID_AWAY: i32 = 1015;
const ID_BUSY: i32 = 1016;
const ID_STATUS_MESSAGE: i32 = 1017;
const ID_ADMIN_SIGNUPS: i32 = 1018;
const ID_ADMIN_SETTINGS: i32 = 1019;
const ID_ADMIN_ACCOUNTS: i32 = 1020;
const ID_ADMIN_PAGE: i32 = 1021;
const ID_VERIFY: i32 = 1022;
const ID_LINK_DEVICE: i32 = 1023;
const ID_START_OVER: i32 = 1024;
const ID_CHANGE_KEYS: i32 = 1029;
const ID_RECOVERY: i32 = 1030;
const ID_SOLO: i32 = 1031;
const ID_CH_INFO: i32 = 1032;
const ID_CH_LIMIT: i32 = 1033;
const ID_CH_KICK: i32 = 1034;
const ID_CH_BAN: i32 = 1035;
const ID_CH_UNBAN: i32 = 1036;
const ID_CH_ADMIN: i32 = 1037;
const ID_CH_UNADMIN: i32 = 1038;
const ID_TALK_KEY: i32 = 1040;
const ID_MESSAGE: i32 = 1042;
const ID_NUDGE: i32 = 1043;
const ID_PLAY_MISSED: i32 = 1044;
const ID_PLAY_AGAIN: i32 = 1045;
const ID_STOP_PLAYING: i32 = 1046;
const ID_READ_UNREAD: i32 = 1047;
const ID_KEEP: i32 = 1048;
const ID_CLEAR_HISTORY: i32 = 1049;
const ID_CLEAR_ALL_HISTORY: i32 = 1050;
const ID_CH_KEEP: i32 = 1052;
const ID_CH_WELCOME: i32 = 1053;
const ID_ADMIN_ANNOUNCE: i32 = 1054;
const ID_ADMIN_MOTD: i32 = 1055;
const ID_H_PLAY: i32 = 1056;
const ID_H_REPLY: i32 = 1057;
const ID_H_COPY: i32 = 1058;
const ID_H_HEARD: i32 = 1059;
const ID_H_DELETE: i32 = 1060;
const ID_H_DELETE_ALL: i32 = 1061;
const ID_CH_INVITE: i32 = 1062;
const ID_CH_LINK: i32 = 1063;
const ID_CH_PRIVATE: i32 = 1064;
const ID_CH_PUBLIC: i32 = 1065;
const ID_INVITATIONS: i32 = 1066;
const ID_CHANGE_PASSWORD: i32 = 1069;
const ID_DEVICES: i32 = 1070;
const ID_SERVER_INVITE: i32 = 1071;
const ID_PASTE_LINK: i32 = 1072;
const ID_SECURITY: i32 = 1073;
const ID_LOG_FOLDER: i32 = 1028;
const ID_ACCOUNT: i32 = 1074;
const ID_SETTINGS: i32 = 1075;
const ID_INVISIBLE: i32 = 1076;
const ID_WHO_HEARS: i32 = 1077;
const ID_CONVERSATION_SWITCHES: i32 = 1078;
const ID_MUTE: i32 = 1079;
const ID_H_ORIGINAL: i32 = 1080;
const ID_MOTD: i32 = 1081;
const ID_REPORT: i32 = 1082;
const ID_ABOUT: i32 = 1083;
const ID_GLOBAL_KEY: i32 = 1084;
const ID_REPLY: i32 = 1086;
const ID_REPLY_MODE: i32 = 1087;
const ID_ADMIN_RESTART: i32 = 1088;
const ID_DEAFEN: i32 = 1089;
const ID_MUTE_VOICE: i32 = 1090;
const ID_PIN: i32 = 1091;
const ID_ADMIN_BOTS: i32 = 1092;
const ID_H_REACT: i32 = 1093;
const ID_AWAY_WHEN_IDLE: i32 = 1094;
const ID_ADMIN_ADMINS: i32 = 1096;
const ID_PHONE_LOGIN: i32 = 1097;
const ID_CH_QUALITY: i32 = 1098;
const ID_VOX: i32 = 1099;

/// How often the computer is asked how long it has been idle.
const IDLE_CHECK_MS: i32 = 15_000;

/// The reactions offered first, with what each means.
const REACTIONS: [(&str, &str); 8] = [
    ("👍", "thumbs up"),
    ("❤️", "heart"),
    ("😂", "laughing"),
    ("😮", "surprised"),
    ("😢", "sad"),
    ("🙏", "thank you"),
    ("👎", "thumbs down"),
    ("✅", "done"),
];

/// The space between controls, in device-independent pixels.
const GAP: i32 = 8;

/// The width of the login form's fields, in device-independent pixels.
const LOGIN_WIDTH: i32 = 380;

/// wxWidgets' default status bar style (`wxSTB_DEFAULT_STYLE`): a size
/// grip, tooltips for cut-off text, and an ellipsis where it is cut.
const STATUS_BAR_STYLE: i64 = 0x0001_0130;

/// Topic for messages from a second copy of the app, such as a login link
/// opened while this one runs.
const IPC_TOPIC: &str = "heimdall";
const IPC_SHOW: &str = "show";
/// Asks the running copy to close, as File, Quit does: `heimdall --quit`,
/// which the installer runs before it replaces the program.
const IPC_QUIT: &str = "quit";
const QUIT_ARGUMENT: &str = "--quit";

/// The keys help, after the line about the talk key.
const KEYS_HELP: &str = "Ctrl+T starts talking, and Ctrl+T again stops, from anywhere in the window.\n\
Ctrl+E selects Echo, the test contact that plays back what you say.\n\
Ctrl+N makes a new channel, public or invite-only. Ctrl+Shift+A adds an existing channel. Ctrl+K adds a contact. Ctrl+Shift+I invites a contact to the selected channel. Ctrl+Shift+J shows contact requests and invitations waiting.\n\
Ctrl+D removes the selected conversation. Ctrl+W says who is online in the selected channel. Ctrl+Shift+W lists who can hear the selected conversation, from its encryption, and whether each is verified. Ctrl+Shift+U mutes or unmutes its messages and nudges, and Conversations, Mute voice its voices; Ctrl+Shift+T pins it to the top of the list. Conversations, Conversation settings also sets how loud it plays, whether its messages are read out, and its pin and volume on this computer only. Ctrl+Shift+D deafens you: nobody's voice plays until you press it again. Ctrl+Shift+H turns hands-free on or off: your turn starts when you speak and ends once you stop. The Applications key or Shift+F10 on the conversation list opens its menu. Channels and contacts are on two tabs; Ctrl+Tab and Ctrl+Shift+Tab move between them, and the selected row of the tab shown is the one you talk to.\n\
Ctrl+Shift+V shows the safety words to compare with the selected contact, to verify them.\n\
Ctrl+M writes a message to the selected conversation. Ctrl+G nudges the selected contact, or the selected channel for its admins.\n\
Ctrl+P plays the missed turns of the selected conversation; Ctrl+Shift+P plays the last one again; Ctrl+Shift+X stops playing. Ctrl+Shift+R reads the newest unread message.\n\
The history list below the conversations shows what this computer kept of the selected one. Enter plays a turn or replies to a message, Escape stops playing, and the Applications key or Shift+F10 opens its menu. A reply says which message it answers, and reads as \"replying to\" with the start of that message; Ctrl+O on a reply goes to the message it answers. With a mouse, double-click an item for what Enter does, and right-click a list for its menu.\n\
Ctrl+Shift+L links a new device to your account, with the code it shows.\n\
Ctrl+Shift+K opens the Heimdall link on the clipboard: a channel link adds the channel, a login link logs in after asking, and an invitation is for creating a new account.\n\
Ctrl+1, Ctrl+2, Ctrl+3 and Ctrl+4 set your status to available, away, busy or invisible. Ctrl+Shift+M sets a status message.\n\
Ctrl+comma opens Settings, for this computer. File, Account holds your display name, status and security.\n\
Ctrl+Shift+S turns spoken announcements on or off. Ctrl+L logs out. Ctrl+Q quits.\n\
Talking stops by itself when the window loses focus, such as when you switch to another window or a dialog opens.\n\
The activity log below the buttons keeps everything that was announced.";

type Job = Box<dyn FnOnce(&mut App)>;

thread_local! {
    /// Handles queued engine events and links on the UI thread.
    static PUMP: RefCell<Option<Box<dyn FnMut()>>> = RefCell::new(None);
    /// The app, for work put off until it is no longer borrowed.
    static APP: RefCell<Weak<RefCell<App>>> = const { RefCell::new(Weak::new()) };
    /// That work, in order.
    static LATER: RefCell<Vec<Job>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` with the app now, or, if the app is borrowed (an event handler
/// called from inside another, such as losing focus when the app moves
/// it), as soon as it is free.
fn with_app(app: &Shared, f: impl FnOnce(&mut App) + 'static) {
    match app.try_borrow_mut() {
        Ok(mut a) => f(&mut a),
        Err(_) => later(f),
    }
}

/// Runs `f` with the app once it is no longer borrowed. `f` gets the app
/// borrowed: work that borrows it itself, such as [`action`] or a menu,
/// goes through [`account::soon`] instead.
fn later(f: impl FnOnce(&mut App) + 'static) {
    LATER.with(|l| l.borrow_mut().push(Box::new(f)));
    wxdragon::app::call_after(Box::new(run_later));
    wxdragon::app::wake_up_idle();
}

fn run_later() {
    let Some(app) = APP.with(|a| a.borrow().upgrade()) else {
        return;
    };
    let jobs = LATER.with(|l| std::mem::take(&mut *l.borrow_mut()));
    if jobs.is_empty() {
        return;
    }
    match app.try_borrow_mut() {
        Ok(mut a) => {
            for job in jobs {
                job(&mut a);
            }
        }
        Err(_) => {
            // Still busy: try again, ahead of anything queued meanwhile.
            LATER.with(|l| {
                let mut l = l.borrow_mut();
                let newer = std::mem::replace(&mut *l, jobs);
                l.extend(newer);
            });
            wxdragon::app::call_after(Box::new(run_later));
            wxdragon::app::wake_up_idle();
        }
    }
}

/// The text another copy of the app sent. Windows passes it as UTF-16
/// (wxIPC_UNICODETEXT), other systems as UTF-8; it may end in NULs.
fn ipc_text(data: &[u8], format: IPCFormat) -> String {
    let text = if format == IPCFormat::UnicodeText {
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes(*c))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(data).into_owned()
    };
    text.split('\0')
        .next()
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Runs the pump; queued from other threads with `call_after`.
///
/// A dialog the pump opens runs its own event loop, which can call the pump
/// again: that call does nothing, and the running pump picks up what came
/// in once the dialog closes, in order.
fn pump() {
    PUMP.with(|p| {
        if let Ok(mut p) = p.try_borrow_mut()
            && let Some(f) = p.as_mut()
        {
            f();
        }
    });
}

fn wake_pump() {
    wxdragon::app::call_after(Box::new(pump));
    wxdragon::app::wake_up_idle();
}

/// Where the window goes instead of closing or minimising.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct TraySettings {
    /// Closing the window (Alt+F4) hides it there; File, Quit quits.
    pub close: bool,
    /// Minimising hides it there.
    pub minimize: bool,
    /// Starting with a saved login starts there.
    pub start: bool,
}

/// The conversation tabs, in order.
const CHANNELS: usize = 0;
const CONTACTS: usize = 1;

/// One row of the conversation list.
#[derive(Clone, PartialEq)]
enum Item {
    Channel(ChannelInfo),
    Contact(ContactInfo),
}

impl Item {
    fn target(&self) -> Target {
        match self {
            Item::Channel(c) => Target::Channel(c.name.clone()),
            Item::Contact(c) => Target::Contact(c.name.clone()),
        }
    }

    fn name(&self) -> &str {
        match self {
            Item::Channel(c) => &c.name,
            Item::Contact(c) => &c.name,
        }
    }

    /// What the list shows and the screen reader reads.
    fn label(&self) -> String {
        match self {
            Item::Channel(c) => {
                let kind = if c.private {
                    "invite-only channel"
                } else {
                    "channel"
                };
                let muted = if c.muted { ", muted" } else { "" };
                format!(
                    "{}: {kind}, {}{muted}{}{}",
                    c.name,
                    engine::describe_audience(c.can_hear, c.online),
                    if c.voice_muted { ", voices muted" } else { "" },
                    volume_words(c.volume, c.local_volume)
                ) + heimdall_core::commands::pin_words(c.pinned, c.local_pinned)
            }
            Item::Contact(c) if is_echo(&c.name) => {
                format!("{}: test contact, plays back what you say", c.name)
            }
            Item::Contact(c) => {
                let state = if !c.mutual {
                    "has not added you back".to_string()
                } else if !c.online {
                    "offline".to_string()
                } else if c.status == Status::default() {
                    "online".to_string()
                } else {
                    format!("online, {}", describe_status(&c.status))
                };
                let verified = if c.verified { ", verified" } else { "" };
                let muted = if c.muted { ", muted" } else { "" };
                let strangers = if c.strangers.is_empty() {
                    ""
                } else {
                    ", someone else is in this conversation"
                };
                let address = if c.address.is_empty() {
                    &c.name
                } else {
                    &c.address
                };
                let name = match &c.display_name {
                    Some(shown) => format!("{shown} ({address})"),
                    None => address.clone(),
                };
                let name = if c.bot { format!("{name}, bot") } else { name };
                format!(
                    "{name}: contact, {state}{verified}{muted}{}{}{strangers}",
                    if c.voice_muted { ", voice muted" } else { "" },
                    volume_words(c.volume, c.local_volume)
                ) + heimdall_core::commands::pin_words(c.pinned, c.local_pinned)
            }
        }
    }
}

/// What admins see of the server.
#[derive(Default)]
struct AdminView {
    pending: Vec<PendingSignup>,
    accounts: Vec<AccountInfo>,
    bots: Vec<PendingBot>,
    /// The server's settings, once they have come.
    settings: Option<heimdall_proto::ServerSettings>,
}

#[derive(Clone, Copy)]
struct Widgets {
    frame: Frame,
    book: SimpleBook,
    server: TextCtrl,
    username: TextCtrl,
    password: TextCtrl,
    remember: CheckBox,
    login_button: Button,
    login_status: StaticText,
    /// The login page, laid out again when its status line changes.
    login_page: Panel,
    /// The Channels and Contacts lists' labels, which name the talk key.
    list_labels: [StaticText; 2],
    /// The Channels and Contacts tabs, and their lists.
    tabs: Notebook,
    lists: [ListBox; 2],
    /// What this computer kept of the selected conversation.
    history: ListBox,
    talk_button: Button,
    activity: TextCtrl,
}

struct App {
    w: Widgets,
    config: Config,
    speech: Speech,
    engine: Option<Handle>,
    /// Counts sessions: events carry the number of the one they are from.
    session: u64,
    events_tx: mpsc::Sender<(u64, Event)>,
    /// The rows of each tab: [`CHANNELS`] and [`CONTACTS`].
    items: [Vec<Item>; 2],
    /// In a talk turn, as far as the UI knows: set at once on a press,
    /// before the engine answers.
    talking: bool,
    /// In a talk turn, as the engine last said.
    engine_talking: bool,
    /// The engine's turn was started by a script through the control
    /// socket.
    talk_scripted: bool,
    /// Who the turn talks to, for the status bar.
    talk_to: Option<String>,
    /// Solo mode is on.
    solo: bool,
    /// The talk key is down.
    key_held: bool,
    /// The key held to talk (a wxWidgets key code).
    talk_key: i32,
    /// Hold to talk, or press to start and stop.
    talk_mode: talk_key::Mode,
    /// The talk key's taps and lock.
    latch: talk_key::Latch,
    /// Ends a quick tap's turn if no second tap locks it.
    tap_timer: Timer<Frame>,
    /// Asks every so often whether the computer is idle.
    idle_timer: Timer<Frame>,
    /// What the engine was last told: idle long enough to show as away.
    idle: bool,
    /// Our address while logged in.
    address: String,
    /// The WebSocket we are connected to, for the account web page.
    server_url: String,
    /// Whether the server has its web pages (account and admin pages).
    web: bool,
    admin: Option<AdminView>,
    /// The server's name as its owners set it, if they did.
    server_name: Option<String>,
    /// One of the server's owners: the Admin menu's Server items.
    owner: bool,
    /// A login link for a phone was asked for from the File menu.
    phone_login_asked: bool,
    /// The Channel menu has its admin commands.
    channel_admin: bool,
    /// The selected channel is invite-only: its admins can make it public.
    channel_private: bool,
    /// Invitations to channels waiting for an answer.
    invitations: Vec<InvitationInfo>,
    /// No voices play on this computer.
    deafened: bool,
    /// How the lists are ordered: the account's, and this computer's own.
    sort: heimdall_proto::SortOrder,
    sort_here: Option<heimdall_proto::SortOrder>,
    /// People who added us, waiting for an answer.
    contact_requests: Vec<ContactRequestInfo>,
    /// Invitations from verified contacts join at once.
    auto_join: bool,
    status: Status,
    /// A device token handed over at login, saved once the address is known.
    new_token: Option<engine::Hidden>,
    /// The connection is down and the engine is getting it back: talking
    /// is refused meanwhile, and the title and status bar say so.
    reconnecting: bool,
    /// The address whose saved login this session started with.
    saved_login: Option<String>,
    /// Verified contacts whose keys changed, until accepted.
    keys_changed: Vec<String>,
    /// This session was started by a login link.
    link_login: bool,
    /// The conversation whose history the history list shows, and its
    /// items.
    history_of: Option<Target>,
    history: Vec<HistoryItem>,
    /// Messages not yet seen, and turns waiting to be played, per
    /// conversation.
    unread: std::collections::HashMap<Target, u32>,
    missed: std::collections::HashMap<Target, u32>,
    /// The newest message not read out, to read on request.
    last_unread: Option<String>,
    /// The conversation heard alone, while solo is on.
    solo_on: Option<Target>,
    /// Incoming messages are read out, unless a conversation says
    /// otherwise.
    read_messages: bool,
    /// Show desktop notifications while the window is not in front.
    notifications: bool,
    /// The window is the one in front.
    active: bool,
    /// Say who can hear as a turn starts.
    say_listeners: bool,
    /// Talking goes to the conversation last heard from.
    reply_mode: bool,
    /// The conversation last heard from, as the engine says.
    last_heard: Option<Target>,
    /// How much this computer keeps of its history.
    history_limits: heimdall_core::history::Limits,
    /// Our display name, as the engine last said.
    display_name: String,
    /// Scripts and other programs may control the app through the control
    /// socket (an option).
    control_socket: bool,
    /// The session's control socket: it keeps what scripts need to know
    /// from the session's start, and serves it while the option is on.
    /// The engine's event callback publishes to it; each session has its
    /// own.
    control: control::Hub,
    /// Said that another Heimdall serves the control socket.
    control_busy_said: bool,
    /// The sign-up this session makes, until it is logged in.
    signup: Option<account::SignupForm>,
    /// A sign-up the server turned down, and why: the dialog opens again.
    signup_failed: Option<(account::SignupForm, String)>,
    /// A channel link to add once logged in.
    pending_link: Option<String>,
    /// Finding the server's login page for a browser login.
    browser_busy: bool,
    /// This session logged in through the browser without staying logged
    /// in: its login is given back when it ends.
    browser_temporary: bool,
    /// The Devices and Invite dialogs, while open.
    devices_view: Option<account::DevicesView>,
    invites_view: Option<account::InvitesView>,
    /// File, Quit (or another copy, or Setup, asking): closing the window
    /// then quits even when it would go to the notification area.
    quitting: bool,
    /// What the window does in the notification area (Windows only).
    tray_settings: TraySettings,
    /// The notification area icon, while there is one.
    #[cfg(any(windows, target_os = "linux"))]
    tray: Option<TaskBarIcon>,
    /// The window is hidden in the notification area.
    hidden: bool,
    /// The system's global keys; `None` where there are none, as under
    /// Wayland.
    global: Option<global_hotkey::GlobalHotKeyManager>,
    /// The global talk key registered, if one is chosen.
    global_key: Option<(global_hotkey::hotkey::HotKey, global_key::Chosen)>,
    /// Under Wayland: the desktop's global shortcuts portal, and its words
    /// for the key once set; and whether the person just asked for it, so
    /// the outcome is said.
    #[cfg(target_os = "linux")]
    portal: Option<portal_key::PortalKey>,
    portal_name: Option<String>,
    #[cfg(target_os = "linux")]
    portal_asked: bool,
    /// The global talk key is down.
    global_held: bool,
    /// The turn on was started by the global talk key: it goes on with
    /// the window in the background.
    talk_global: bool,
    /// The conversation last told to the engine as chosen, for talking
    /// from scripts, key bindings and the terminal clients; `None` before
    /// this engine was told anything.
    told_selected: Option<Option<Target>>,
}

type Shared = Rc<RefCell<App>>;

impl App {
    fn say(&mut self, text: &str) {
        self.w.activity.append_text(&format!("{text}\n"));
        self.speech.say(text);
    }

    /// Says `text` in answer to a key press or button in a dialog, even
    /// with spoken announcements off, as the talk key dialog does. `moved`
    /// when the focus was just moved: the screen reader announcing it cuts
    /// the text off, so it is said again after.
    fn answer(&mut self, text: &str, moved: bool) {
        let on = self.speech.enabled;
        self.speech.enabled = true;
        self.speech.say(text);
        if moved {
            self.speech.focus_moved();
        }
        self.speech.enabled = on;
    }

    /// Builds the menu bar for what this account may do now.
    fn refresh_menus(&mut self) {
        self.channel_admin = self.selected_channel_admin();
        self.channel_private = self.selected_channel_private();
        build_menus(
            &self.w.frame,
            Menus {
                speak: self.speech.enabled,
                reply_mode: self.reply_mode,
                admin: self.admin.is_some(),
                owner: self.owner,
                channel_admin: self.channel_admin,
                channel_private: self.channel_private,
                muted: self.selected_muted(),
                voice_muted: self.selected_voice_muted(),
                pinned: self.selected_pinned(),
                deafened: self.deafened,
                status: &self.status,
            },
        );
    }

    /// The selected conversation is pinned here.
    fn selected_pinned(&self) -> bool {
        match self.selected() {
            Some(Item::Channel(c)) => c.is_pinned(),
            Some(Item::Contact(c)) => c.is_pinned(),
            None => false,
        }
    }

    /// The selected conversation's voices are muted.
    fn selected_voice_muted(&self) -> bool {
        match self.selected() {
            Some(Item::Channel(c)) => c.voice_muted,
            Some(Item::Contact(c)) => c.voice_muted,
            None => false,
        }
    }

    /// The selected conversation is muted.
    fn selected_muted(&self) -> bool {
        match self.selected() {
            Some(Item::Channel(c)) => c.muted,
            Some(Item::Contact(c)) => c.muted,
            None => false,
        }
    }

    fn selected_channel_admin(&self) -> bool {
        self.logged_in() && matches!(self.selected(), Some(Item::Channel(c)) if c.admin)
    }

    fn selected_channel_private(&self) -> bool {
        self.logged_in() && matches!(self.selected(), Some(Item::Channel(c)) if c.private)
    }

    /// The selection moved, or the lists changed: the Channel menu offers
    /// admin commands only for a channel this device administers.
    fn selection_changed(&mut self) {
        if self.selected_channel_admin() != self.channel_admin
            || self.selected_channel_private() != self.channel_private
        {
            self.refresh_menus();
        }
        if let Some(bar) = self.w.frame.get_menu_bar() {
            bar.check_item(ID_MUTE, self.selected_muted());
            bar.check_item(ID_MUTE_VOICE, self.selected_voice_muted());
            bar.check_item(ID_PIN, self.selected_pinned());
        }
        if self.logged_in() {
            self.show_history_of_selection();
        }
        self.tell_selected();
    }

    /// Tells the engine the conversation selected now, if it changed:
    /// where `heimdall-cli talk` and other talk commands that name none go.
    fn tell_selected(&mut self) {
        if self.engine.is_none() {
            return;
        }
        let now = self.selected().map(Item::target);
        if self.told_selected.as_ref() != Some(&now) {
            self.told_selected = Some(now.clone());
            self.send(Command::Select(now));
        }
    }

    /// The window's title while logged in: the account, and the server's
    /// name if it has one.
    fn title(&self) -> String {
        match &self.server_name {
            Some(name) => format!("Heimdall - {} on {name}", self.address),
            None => format!("Heimdall - {}", self.address),
        }
    }

    fn logged_in(&self) -> bool {
        self.engine.is_some() && !self.address.is_empty()
    }

    /// The tab shown: [`CHANNELS`] or [`CONTACTS`].
    fn tab(&self) -> usize {
        match self.w.tabs.selection() {
            1 => CONTACTS,
            _ => CHANNELS,
        }
    }

    /// The list of the tab shown.
    fn list(&self) -> ListBox {
        self.w.lists[self.tab()]
    }

    fn selected(&self) -> Option<&Item> {
        self.list()
            .get_selection()
            .and_then(|i| self.items[self.tab()].get(i as usize))
    }

    /// Shows a tab, as switching to it would.
    fn show_tab(&mut self, tab: usize) {
        if self.tab() != tab {
            self.w.tabs.change_selection(tab);
            self.selection_changed();
        }
    }

    fn send(&self, command: Command) {
        if let Some(engine) = &self.engine {
            engine.send(command);
        }
    }

    fn send_msg(&self, msg: ClientMessage) {
        self.send(Command::Send(msg));
    }

    fn talk_start(&mut self) {
        if self.talking {
            return;
        }
        if self.engine.is_none() {
            self.say("Log in first.");
            return;
        }
        let Some(target) = self.talk_target() else {
            self.say("Pick a conversation first.");
            return;
        };
        self.talk_to_target(target);
    }

    /// Where the talk key talks: in reply mode, whoever talked last; else,
    /// or until someone talks, the selected conversation.
    fn talk_target(&self) -> Option<Target> {
        let last = self.last_heard.clone().filter(|_| self.reply_mode);
        last.or_else(|| self.selected().map(Item::target))
    }

    fn talk_mode_now(&self) -> engine::TalkMode {
        if self.reply_mode {
            engine::TalkMode::LastHeard
        } else {
            engine::TalkMode::Selected
        }
    }

    /// Reply: talk to whoever talked last.
    fn talk_reply(&mut self) {
        if self.talking {
            return;
        }
        if self.engine.is_none() {
            self.say("Log in first.");
            return;
        }
        match self.last_heard.clone() {
            Some(target) => self.talk_to_target(target),
            None => self.say(engine::NO_ONE_HEARD),
        }
    }

    fn set_reply_mode(&mut self, on: bool) {
        if self.reply_mode != on {
            self.reply_mode = on;
            self.keep_bool("reply_mode", on);
            self.send(Command::SetTalkMode(self.talk_mode_now()));
        }
        if let Some(bar) = self.w.frame.get_menu_bar() {
            bar.check_item(ID_REPLY_MODE, on);
        }
    }

    /// Selects a conversation a script chose, as if picked here.
    fn select_target(&mut self, target: &Target) {
        for tab in [CHANNELS, CONTACTS] {
            if let Some(i) = self.items[tab].iter().position(|i| i.target() == *target) {
                if self.tab() != tab {
                    self.w.tabs.change_selection(tab);
                }
                self.w.lists[tab].set_selection(i as u32, true);
                self.selection_changed();
                return;
            }
        }
    }

    fn talk_to_target(&mut self, target: Target) {
        self.talking = true;
        self.talk_to = Some(engine::target_name(&target).to_string());
        self.send(Command::TalkStart(target));
    }

    /// Whether any turn is on: one this app asked for, or one the engine
    /// says is on, such as a script's.
    fn any_talking(&self) -> bool {
        self.talking || self.engine_talking
    }

    /// Stops whatever turn is on.
    fn talk_stop(&mut self) {
        self.latch.reset();
        self.tap_timer.stop();
        self.talk_global = false;
        if self.any_talking() {
            self.talking = false;
            self.send(Command::TalkStop);
        }
    }

    /// Ends a turn the talk key started: the key was let go, or letting
    /// it go could no longer be seen.
    fn release_held(&mut self) {
        if self.key_held {
            self.key_held = false;
            self.latch_up();
        }
    }

    /// The talk key went down: start, stop or lock the turn.
    fn talk_key_down(&mut self) {
        self.key_held = true;
        self.latch_down(false);
    }

    /// A talk key, the app's or the global one, went down.
    fn latch_down(&mut self, global: bool) {
        let now = Instant::now();
        match self.latch.down(self.talk_mode, self.talking, now) {
            talk_key::Do::Start => {
                self.talk_start();
                self.talk_global = global && self.talking;
            }
            talk_key::Do::Stop => self.talk_stop(),
            talk_key::Do::Lock => {
                self.tap_timer.stop();
                let name = match (&self.global_key, global) {
                    (Some((_, chosen)), true) => chosen.name.clone(),
                    _ => talk_key_name(self.talk_key),
                };
                self.say(&format!("Talking stays on. Press {name} to stop."));
            }
            _ => {}
        }
    }

    /// A talk key, the app's or the global one, was let go.
    fn latch_up(&mut self) {
        match self.latch.up(self.talk_mode, Instant::now()) {
            talk_key::Do::Stop => self.talk_stop(),
            talk_key::Do::Wait => {
                self.tap_timer
                    .start(talk_key::DOUBLE_TAP.as_millis() as i32, true);
            }
            _ => {}
        }
    }

    /// The global talk key went down or up, wherever the focus is.
    fn global_key_event(&mut self, pressed: bool) {
        if pressed {
            if self.global_held {
                return;
            }
            if !self.logged_in() {
                self.say("Log in first; then the global talk key talks.");
                return;
            }
            self.global_held = true;
            self.latch_down(true);
        } else if self.global_held {
            self.global_held = false;
            self.latch_up();
        }
    }

    /// Puts the notification area icon there while a setting asks for it
    /// or the window is hidden, and takes it away otherwise.
    #[cfg(any(windows, target_os = "linux"))]
    fn tray_changed(&mut self) {
        let want = self.hidden || self.tray_settings != TraySettings::default();
        if want && self.tray.is_none() {
            self.tray = tray::make();
        } else if !want && let Some(icon) = self.tray.take() {
            icon.remove_icon();
            icon.destroy();
        }
    }

    /// Hides the window in the notification area, if there is one here.
    fn hide_to_tray(&mut self) {
        #[cfg(any(windows, target_os = "linux"))]
        {
            self.stop_talking_because("Heimdall went to the notification area.");
            self.hidden = true;
            self.tray_changed();
            if self.tray.is_none() {
                self.hidden = false;
                self.say("Heimdall could not put its icon in the notification area, so the window stays.");
                return;
            }
            self.w.frame.show(false);
            self.say("Heimdall is in the notification area. Start Heimdall again, or choose its icon there, to bring the window back.");
        }
    }

    fn set_tray_settings(&mut self, settings: TraySettings) {
        self.tray_settings = settings;
        self.config.write_bool("tray_close", settings.close);
        self.config.write_bool("tray_minimize", settings.minimize);
        self.config.write_bool("tray_start", settings.start);
        self.config.flush(false);
        #[cfg(any(windows, target_os = "linux"))]
        self.tray_changed();
    }

    /// Registers `chosen` as the global talk key, in place of any other,
    /// or none. Saved and said when `save`; on start, it is only said
    /// if it cannot be registered.
    fn set_global_key(&mut self, chosen: Option<global_key::Chosen>, save: bool) {
        self.global_held = false;
        let Some(manager) = &self.global else {
            if chosen.is_some() {
                self.say(global_key::UNAVAILABLE);
            }
            return;
        };
        if let Some((old, _)) = self.global_key.take() {
            let _ = manager.unregister(old);
        }
        let name = chosen.as_ref().map(|c| c.name.clone());
        if let Some(chosen) = chosen {
            let registered = chosen
                .hotkey
                .parse::<global_hotkey::hotkey::HotKey>()
                .map_err(|e| e.to_string())
                .and_then(|hotkey| {
                    manager
                        .register(hotkey)
                        .map(|()| hotkey)
                        .map_err(|e| e.to_string())
                });
            match registered {
                Ok(hotkey) => self.global_key = Some((hotkey, chosen)),
                Err(e) => {
                    tracing::warn!("global talk key {}: {e}", chosen.hotkey);
                    self.say(&format!(
                        "{} cannot be the global talk key: another app may be using it. Choose another in Settings, Talking.",
                        chosen.name
                    ));
                    return;
                }
            }
        }
        if save {
            let (hotkey, spoken) = self
                .global_key
                .as_ref()
                .map(|(_, c)| (c.hotkey.as_str(), c.name.as_str()))
                .unwrap_or(("", ""));
            self.config.write_string("global_talk_key", hotkey);
            self.config.write_string("global_talk_key_name", spoken);
            self.config.flush(false);
            self.say(&match name {
                Some(name) => {
                    format!("The global talk key is now {name}. Hold it to talk from any app.")
                }
                None => "There is no global talk key now.".to_string(),
            });
        }
    }

    /// The global talk key's name, if there is one.
    pub(crate) fn global_key_name(&self) -> Option<String> {
        if let Some(name) = &self.portal_name {
            return Some(if name.is_empty() {
                "set in your desktop".to_string()
            } else {
                name.clone()
            });
        }
        self.global_key.as_ref().map(|(_, c)| c.name.clone())
    }

    /// Under Wayland, binds the global talk key through the desktop, which
    /// asks for the key the first time. `asked`: the person chose to, so
    /// what comes of it is said.
    #[cfg(target_os = "linux")]
    fn start_portal(&mut self, asked: bool) {
        self.portal_asked = asked;
        self.portal = Some(portal_key::start(|note| {
            account::soon(move |app| with_app(app, move |a| a.portal_note(note)));
        }));
    }

    #[cfg(target_os = "linux")]
    fn portal_note(&mut self, note: portal_key::Note) {
        match note {
            portal_key::Note::Bound(name) => {
                self.portal_name = Some(name);
                self.config.write_bool("portal_talk_key", true);
                self.config.flush(false);
                if std::mem::take(&mut self.portal_asked) {
                    let name = self.global_key_name().unwrap_or_default();
                    self.say(&format!(
                        "The global talk key is {name}. Hold it to talk from any app."
                    ));
                }
            }
            portal_key::Note::Pressed(pressed) => self.global_key_event(pressed),
            portal_key::Note::Failed(why) => {
                self.portal = None;
                self.portal_name = None;
                self.global_held = false;
                if std::mem::take(&mut self.portal_asked) {
                    self.say(&format!(
                        "Your desktop did not give Heimdall a global key ({why}). Instead, bind keys in your desktop's keyboard settings to run heimdall-cli talk on when pressed and heimdall-cli talk off when let go."
                    ));
                }
            }
        }
    }

    /// Lets the global talk key go for a while, as when choosing another,
    /// so pressing it reaches the dialog. [`App::set_global_key`] takes
    /// it back.
    fn pause_global_key(&mut self) -> Option<global_key::Chosen> {
        let (hotkey, chosen) = self.global_key.take()?;
        if let Some(manager) = &self.global {
            let _ = manager.unregister(hotkey);
        }
        Some(chosen)
    }

    /// Tells the engine when this computer has been idle long enough to
    /// show as away, and when it is in use again. A computer that cannot
    /// say counts as in use.
    fn check_idle(&mut self) {
        let minutes = heimdall_core::audio_settings::get().away_minutes;
        let idle = minutes > 0
            && system_idle_time::get_idle_time()
                .is_ok_and(|t| t.as_secs() >= u64::from(minutes) * 60);
        if idle != self.idle {
            self.idle = idle;
            self.send(Command::SetIdle(idle));
        }
    }

    /// The wait after a quick tap ended with no second tap.
    fn tap_over(&mut self) {
        if self.latch.wait_over() == talk_key::Do::Stop {
            self.talk_stop();
        }
    }

    fn set_talk_mode(&mut self, mode: talk_key::Mode) {
        self.talk_mode = mode;
        self.config.write_string("talk_mode", mode.saved());
        self.config.flush(false);
    }

    /// Ends any turn, held or started with Ctrl+T, and says why, so the
    /// microphone is never left on unnoticed. A turn a script started
    /// through the control socket is left to it: it was announced, and
    /// Ctrl+T still stops it.
    fn stop_talking_because(&mut self, why: &str) {
        self.key_held = false;
        // The global talk key's turn is meant for when Heimdall is in the
        // background: the keyboard and focus leaving do not end it.
        if self.talk_global {
            return;
        }
        self.latch.reset();
        self.tap_timer.stop();
        if self.any_talking() && !self.talk_scripted {
            self.talk_stop();
            self.say(&format!("Stopped talking: {why}"));
        }
    }

    fn show_talking(&mut self) {
        self.w
            .talk_button
            .set_label(if self.talking { "Stop talking" } else { "Talk" });
        if !self.talking {
            self.talk_to = None;
        }
        self.show_state();
    }

    /// The status bar: whether and as whom we are logged in, with our
    /// status, then whether we are talking and to whom, and deafened. All of it is also
    /// announced as it changes; the bar shows it at a glance, and screen
    /// readers read it on request (NVDA+End).
    fn show_state(&self) {
        let connection = if self.engine.is_none() {
            "Not logged in".to_string()
        } else if self.address.is_empty() {
            "Connecting...".to_string()
        } else if self.reconnecting {
            format!("Not connected. Reconnecting as {}", self.address)
        } else {
            format!(
                "Logged in as {}, {}",
                self.address,
                describe_status(&self.status)
            )
        };
        self.w.frame.set_status_text(&connection, 0);
        let talking = match (&self.talk_to, self.talking) {
            (_, false) => String::new(),
            (Some(name), true) => format!("Talking to {name}"),
            (None, true) => "Talking".to_string(),
        };
        let talking = match (self.deafened, talking.is_empty()) {
            (false, _) => talking,
            (true, true) => "Deafened".to_string(),
            (true, false) => format!("{talking}; deafened"),
        };
        self.w.frame.set_status_text(&talking, 1);
    }

    /// The line under the login button, wrapped to the form's width so
    /// long reasons are not cut off.
    fn set_login_status(&self, text: &str) {
        let status = self.w.login_status;
        status.set_label(text);
        status.wrap(status.from_dip_int(LOGIN_WIDTH));
        self.w.login_page.layout();
    }

    fn status_line(&mut self, text: &str) {
        self.set_login_status(text);
        self.speech.say(text);
    }

    /// Logs in with what is typed on the login page.
    fn login(&mut self) {
        let server = self.w.server.get_value().trim().to_string();
        let username = self.w.username.get_value().trim().to_string();
        let password = self.w.password.get_value();
        if username.is_empty() || password.is_empty() {
            self.status_line("Fill in your address and password.");
            return;
        }
        if !username.contains('@') {
            self.status_line("Type your full address, such as name@example.org.");
            return;
        }
        self.config.write_string("server", &server);
        self.config.write_string("username", &username);
        let remember = self.w.remember.is_checked();
        self.config.write_bool("remember", remember);
        self.config.flush(false);
        self.saved_login = None;
        self.link_login = false;
        self.start(Login {
            server,
            username,
            secret: Secret::Password(password.into()),
            remember_as: remember.then(links::device_label),
            key_store: None,
            keep_trying: false,
        });
    }

    /// Logs in with the login saved for the last address, if there is one.
    fn login_saved(&mut self) -> bool {
        let username = self.w.username.get_value().trim().to_string();
        if username.is_empty() || !self.config.read_bool("remember", true) {
            return false;
        }
        let Some(token) = links::saved_token(&username) else {
            return false;
        };
        // Connect where this address last got in, so a server found by
        // discovery does not need finding again.
        let server = self.config.read_string("connected_server", "");
        let server_of = self.config.read_string("connected_address", "");
        let server = if server.is_empty() || !server_of.eq_ignore_ascii_case(&username) {
            self.w.server.get_value().trim().to_string()
        } else {
            server
        };
        self.saved_login = Some(username.clone());
        self.link_login = false;
        self.start(Login {
            server,
            username,
            secret: Secret::Token(token),
            remember_as: None,
            key_store: None,
            keep_trying: false,
        });
        true
    }

    /// Logs in with a link from the account web page, once the user has
    /// said yes to it. Nothing is saved unless the login works.
    fn login_link(&mut self, link: LoginLink) {
        self.w.username.set_value(&link.address);
        let remember = self.w.remember.is_checked();
        self.saved_login = None;
        self.link_login = true;
        self.say(&format!("Logging in as {} from a link.", link.address));
        self.start(Login {
            server: link.server,
            username: link.address,
            secret: Secret::Token(link.token),
            remember_as: remember.then(links::device_label),
            key_store: None,
            keep_trying: false,
        });
    }

    fn start(&mut self, mut login: Login) {
        // Encryption keys live per account, next to the app's settings.
        login.key_store = links::key_store(&login.username);
        self.w.login_button.enable(false);
        self.set_login_status("Connecting...");
        let tx = self.events_tx.clone();
        self.session += 1;
        let session = self.session;
        self.stop_control();
        self.control = control::Hub::new();
        let control = self.control.clone();
        let handle = engine::start(login, move |event| {
            // Scripts get every event, as it happens, from this thread;
            // the hub keeps the state for serving later too.
            control.publish(&event);
            let _ = tx.send((session, event));
            wake_pump();
        });
        // This computer's settings the engine uses.
        handle.send(Command::SayListeners(self.say_listeners));
        handle.send(Command::SetTalkMode(self.talk_mode_now()));
        handle.send(Command::HistoryLimits(self.history_limits));
        self.engine = Some(handle);
        self.show_state();
        self.update_control();
    }

    /// Serves the control socket, or stops, for whether an engine runs and
    /// the option is on.
    fn update_control(&mut self) {
        let serving = self.control.serving();
        match scripting::control_change(self.control_socket, self.engine.is_some(), serving) {
            Some(ControlChange::Serve) => {
                let Some(engine) = &self.engine else { return };
                let sender = engine.sender();
                match self.control.serve(move |command| sender.send(command)) {
                    Ok(()) => {
                        // Not where: the pipe name has the user's id in it.
                        tracing::info!("serving the control socket");
                    }
                    Err(e) => {
                        tracing::warn!("control socket: {e}");
                        if !self.control_busy_said {
                            self.control_busy_said = true;
                            self.say(&scripting::control_problem(&e));
                        }
                    }
                }
            }
            Some(ControlChange::Stop) => {
                // A turn a script started cannot be ended by it any more.
                if self.engine.is_some() && self.engine_talking && self.talk_scripted {
                    self.talk_stop();
                    self.say("Stopped the turn a script started, as scripts can no longer control Heimdall.");
                }
                self.stop_control();
            }
            None => {}
        }
    }

    /// Stops serving the control socket. Connected scripts get the events
    /// so far, then the connection closes. That waits for them, so it is
    /// done off this thread, which runs the window.
    fn stop_control(&mut self) {
        self.control.stop_in_background();
    }

    /// Logs out for good on this computer: the saved login is revoked.
    fn log_out(&mut self) {
        if self.engine.is_none() {
            self.say("You are not logged in.");
            return;
        }
        if self.logged_in() && links::saved_token(&self.address).is_some() {
            self.send_msg(ClientMessage::ForgetDevice { device: None });
            links::forget_token(&self.address);
        }
        self.give_back_browser_login();
        // Dropping the engine closes the connection; its Closed event
        // returns to the login page.
        self.engine = None;
    }

    /// A browser login not to be remembered is given back as the session
    /// ends, so it does not stay usable on the server.
    fn give_back_browser_login(&mut self) {
        if std::mem::take(&mut self.browser_temporary) {
            self.send(Command::GiveBackLogin);
        }
    }

    /// Handles an engine event. Returns it back if it needs a dialog,
    /// which is shown once the app is no longer borrowed.
    fn handle(&mut self, event: Event) -> Option<Event> {
        // A new session starts with nothing chosen: told again with the
        // lists. A resumed one kept it.
        if matches!(event, Event::Connected { resumed: false, .. }) {
            self.told_selected = None;
            // A new session starts in use: told again at the next check.
            self.idle = false;
        }
        match event {
            Event::TalkTargets {
                mode,
                selected,
                last_heard,
            } => {
                self.last_heard = last_heard;
                // A script may change these: the app follows.
                let reply = mode == engine::TalkMode::LastHeard;
                if reply != self.reply_mode {
                    self.set_reply_mode(reply);
                    self.say(if reply {
                        "Reply mode on: talking goes to whoever talked last."
                    } else {
                        "Reply mode off: talking goes to the selected conversation."
                    });
                }
                if self.told_selected.as_ref() != Some(&selected) {
                    self.told_selected = Some(selected.clone());
                    if let Some(target) = &selected {
                        self.select_target(target);
                    }
                }
            }
            // A new token while logged in comes with a changed password.
            // It replaces the saved one, if this computer stays logged in;
            // a session not remembered keeps nothing.
            Event::DeviceToken(token) if self.logged_in() => {
                if links::saved_token(&self.address).is_some()
                    && let Err(e) = links::save_token(&self.address, &token)
                {
                    self.say(&format!("Could not save the login on this computer: {e}"));
                }
            }
            Event::DeviceToken(token) => self.new_token = Some(token),
            // Back after a lost connection: the session carried on, so
            // nothing is set up anew and the focus stays where it is. The
            // engine has said "Reconnected."
            Event::Connected {
                admin,
                owner,
                web,
                resumed: true,
                ..
            } => {
                self.reconnecting = false;
                self.web = web;
                if admin != self.admin.is_some() || owner != self.owner {
                    if admin != self.admin.is_some() {
                        self.admin = admin.then(AdminView::default);
                    }
                    self.owner = owner;
                    self.refresh_menus();
                }
                self.w.frame.set_title(&self.title());
                self.show_state();
            }
            Event::Reconnecting => {
                self.reconnecting = true;
                // Whatever turn was on ended with the connection.
                self.key_held = false;
                self.engine_talking = false;
                self.talk_scripted = false;
                self.talking = false;
                self.show_talking();
                if self.logged_in() {
                    self.w
                        .frame
                        .set_title(&format!("{} (not connected, reconnecting)", self.title()));
                }
            }
            Event::Connected {
                address,
                server,
                admin,
                owner,
                web,
                ..
            } => {
                self.owner = owner;
                self.reconnecting = false;
                self.address = address;
                self.server_url = server;
                self.web = web;
                // A talk key chosen on the login page was let go there,
                // where nothing listens for it.
                self.key_held = false;
                let mut saved = false;
                if let Some(token) = self.new_token.take() {
                    match links::save_token(&self.address, &token) {
                        Ok(()) => saved = true,
                        Err(e) => {
                            self.say(&format!("Could not save the login on this computer: {e}"))
                        }
                    }
                }
                // A link's login changes what this computer remembers only
                // when it is the one remembered from now on.
                if !self.link_login || saved {
                    self.config.write_string("username", &self.address);
                    self.config
                        .write_string("connected_server", &self.server_url);
                    self.config.write_string("connected_address", &self.address);
                    self.config.flush(false);
                }
                self.admin = admin.then(AdminView::default);
                self.status = Status::default();
                self.refresh_menus();
                self.w.frame.set_title(&self.title());
                self.w.password.set_value("");
                self.set_login_status("");
                self.show_state();
                self.w.book.set_selection(1);
                self.list().set_focus();
                if self.signup.take().is_some() {
                    let text = format!(
                        "Your account {} is made, and you are logged in.",
                        self.address
                    );
                    self.say(&text);
                }
                if admin {
                    self.say("You are an admin of this server: see the Admin menu.");
                }
                if let Some(link) = self.pending_link.take() {
                    self.send(Command::JoinLink(link));
                }
                self.speech.focus_moved();
            }
            Event::LoginRefused(refusal) => {
                // A saved login that no longer works is of no use; one
                // turned down for now (too many attempts, a server error)
                // is kept.
                // After a lost connection too: the login kept on this
                // computer was ended meanwhile, such as by a changed
                // password.
                let address = self
                    .saved_login
                    .take()
                    .or_else(|| self.logged_in().then(|| self.address.clone()));
                if refusal == engine::Refusal::Invalid
                    && let Some(address) = address
                {
                    links::forget_token(&address);
                }
            }
            Event::OwnStatus(status) => {
                self.status = status;
                self.show_state();
                check_status(&self.w.frame, &self.status);
                let text = format!("Your status: {}.", describe_status(&self.status));
                self.say(&text);
            }
            Event::OwnProfile { display_name } => self.display_name = display_name,
            // Set by programs that use the engine, not here.
            Event::OwnBot { .. } => {}
            Event::Audience {
                conversation,
                hearers,
                online,
                strangers,
            } => account::soon(move |app| {
                settings::audience_dialog(app, conversation, hearers, online, strangers)
            }),
            Event::Warning(text) => account::soon(move |app| settings::warning_box(app, &text)),
            // For phones: the desktop does not use push.
            Event::PushKey(_) => {}
            Event::Notify { title, body } => {
                if self.notifications && !self.active {
                    notifications::show(&title, &body);
                }
            }
            Event::Admin {
                pending,
                accounts,
                bots,
                settings,
            } => {
                self.admin = Some(AdminView {
                    pending,
                    accounts,
                    bots,
                    settings: Some(settings),
                });
            }
            Event::ServerName(name) => {
                self.server_name = name;
                if self.logged_in() && !self.reconnecting {
                    self.w.frame.set_title(&self.title());
                }
            }
            Event::Lists { channels, contacts } => {
                self.set_lists(channels, contacts);
                self.selection_changed();
            }
            Event::AdminChanged { admin, owner } => {
                if admin != self.admin.is_some() || owner != self.owner {
                    if admin != self.admin.is_some() {
                        self.admin = admin.then(AdminView::default);
                    }
                    self.owner = owner;
                    self.refresh_menus();
                }
            }
            Event::Say(text) => self.say(&text),
            Event::Invitations { waiting, auto_join } => {
                self.invitations = waiting;
                self.auto_join = auto_join;
            }
            Event::ContactRequests { waiting } => self.contact_requests = waiting,
            Event::Deafened(on) => {
                self.deafened = on;
                if let Some(bar) = self.w.frame.get_menu_bar() {
                    bar.check_item(ID_DEAFEN, on);
                }
                self.show_state();
            }
            Event::Vox(on) => {
                if let Some(bar) = self.w.frame.get_menu_bar() {
                    bar.check_item(ID_VOX, on);
                }
            }
            Event::Sort { account, here } => {
                self.sort = account;
                self.sort_here = here;
            }
            Event::ChannelLink {
                channel,
                link,
                private,
            } => {
                Clipboard::get().set_text(&link);
                self.say(&if private {
                    format!(
                        "Copied a link to {channel}. Anyone with it can join, until the channel moves to a new key."
                    )
                } else {
                    format!("Copied a link to {channel}.")
                });
            }
            Event::Talking { on, to, scripted } => {
                // Follows the engine, so a turn a script starts or stops
                // shows here too, with where it talks.
                if let Some(news) =
                    scripting::talking_news(self.engine_talking, on, to.as_ref(), scripted)
                {
                    self.say(&news);
                }
                self.engine_talking = on;
                self.talk_scripted = on && scripted;
                self.talking = on;
                if let Some(to) = &to {
                    self.talk_to = Some(engine::target_name(to).to_string());
                }
                self.show_talking();
            }
            // Every conversation is encrypted; nothing worth saying aloud.
            Event::Secured(_) => {}
            // The engine has said what to do; the menus have the commands.
            event @ (Event::NeedsLink { .. } | Event::RecoveryKey { .. }) => return Some(event),
            Event::Linked | Event::LinkRequested => {}
            Event::KeysChanged { contact, verified } => {
                if verified && !self.keys_changed.contains(&contact) {
                    self.keys_changed.push(contact);
                }
            }
            event @ Event::SafetyWords { .. } => return Some(event),
            Event::Item {
                conversation,
                item,
                live,
            } => {
                if live && !item.own {
                    self.message_came(&conversation, &item);
                }
                self.history_item(&conversation, item);
            }
            Event::History {
                conversation,
                items,
            } => {
                if self.history_of.as_ref() == Some(&conversation) {
                    self.w.history.clear();
                    for item in &items {
                        self.w.history.append(&item.line());
                    }
                    self.history = items;
                    // The newest is where the list opens.
                    if !self.history.is_empty() {
                        self.w
                            .history
                            .set_selection(self.history.len() as u32 - 1, true);
                    }
                }
            }
            Event::ItemRemoved { conversation, id } => {
                if self.history_of.as_ref() == Some(&conversation)
                    && let Some(i) = self.history.iter().position(|i| i.id == id)
                {
                    self.history.remove(i);
                    self.w.history.delete(i as u32);
                }
            }
            Event::Missed(counts) => {
                self.missed = counts.into_iter().collect();
                self.relabel();
            }
            Event::Nudged { .. } | Event::Announcement { .. } => {
                // Flashes the taskbar button when the window is not in
                // front; the engine has said who and what.
                self.w.frame.request_user_attention(UserAttentionFlag::Info);
            }
            Event::Retention {
                conversation,
                retention,
            } => {
                let text = format!(
                    "The server now keeps {} of {}.",
                    engine::describe_retention(&retention),
                    engine::target_name(&conversation)
                );
                self.say(&text);
            }
            Event::Motd(_) | Event::Keep(_) => {}
            Event::SignupPending { address } => {
                // Closed follows, saying the account waits for an admin.
                self.signup = None;
                self.w.username.set_value(&address);
                self.config.write_string("username", &address);
                self.config.flush(false);
            }
            // The engine says so; the new login came as DeviceToken.
            Event::PasswordChanged => {}
            Event::SecondFactorNeeded { totp, problem } => {
                // A dialog, so not while this event is handled.
                account::soon(move |app| account::second_factor_dialog(app, totp, problem));
            }
            Event::Security(event) => account::soon(move |app| account::security_came(app, event)),
            Event::Devices(devices) => self.devices_came(devices),
            Event::InviteCreated { invite, code, link } => self.invite_created(invite, code, link),
            // Shown only when asked for here, not when a script asked.
            Event::LoginLink { link, seconds } => {
                if std::mem::take(&mut self.phone_login_asked) {
                    account::soon(move |app| account::phone_login_dialog(app, link, seconds));
                }
            }
            Event::Invites(invites) => self.invites_came(invites),
            Event::Closed(reason) => {
                let failed_signup = self.signup.take();
                self.reset_session();
                if let Some(form) = failed_signup {
                    // The create-account dialog opens again, and says why.
                    self.set_login_status(&reason);
                    self.signup_failed = Some((form, reason));
                    return Some(Event::Closed(String::new()));
                }
                self.status_line(&reason);
                self.w.password.set_focus();
                // The screen reader announcing the password field cuts off
                // why the session ended; say it again after.
                self.speech.focus_moved();
            }
        }
        None
    }

    /// Ends the session, if there is one, and goes back to the login page.
    fn reset_session(&mut self) {
        self.give_back_browser_login();
        self.engine = None;
        self.reconnecting = false;
        self.w.frame.set_title("Heimdall");
        self.update_control();
        self.engine_talking = false;
        self.talk_scripted = false;
        self.address.clear();
        self.admin = None;
        self.new_token = None;
        self.talking = false;
        self.solo = false;
        self.key_held = false;
        self.link_login = false;
        self.keys_changed.clear();
        self.history_of = None;
        self.history.clear();
        self.w.history.clear();
        self.unread.clear();
        self.missed.clear();
        self.last_unread = None;
        self.solo_on = None;
        self.show_talking();
        for (items, list) in self.items.iter_mut().zip(self.w.lists) {
            items.clear();
            list.clear();
        }
        self.status = Status::default();
        self.display_name.clear();
        self.refresh_menus();
        self.w.frame.set_title("Heimdall");
        self.w.book.set_selection(0);
        self.w.login_button.enable(true);
    }

    /// A row's label, with what waits in the conversation.
    fn row_label(&self, item: &Item) -> String {
        let mut label = item.label();
        let target = item.target();
        if let Some(n) = self.unread.get(&target).filter(|n| **n > 0) {
            label.push_str(&format!(", {n} unread"));
        }
        if let Some(n) = self.missed.get(&target).filter(|n| **n > 0) {
            label.push_str(&format!(", {n} missed"));
        }
        label
    }

    /// Updates the rows whose counts changed.
    fn relabel(&self) {
        for (items, list) in self.items.iter().zip(self.w.lists) {
            for (i, item) in items.iter().enumerate() {
                let label = self.row_label(item);
                if list.get_string(i as u32).as_deref() != Some(label.as_str()) {
                    list.set_string(i as u32, &label);
                }
            }
        }
    }

    /// The history list shows the selected conversation.
    fn show_history_of_selection(&mut self) {
        let target = self.selected().map(Item::target);
        if target == self.history_of {
            return;
        }
        self.history_of = target.clone();
        self.history.clear();
        self.w.history.clear();
        if let Some(target) = target {
            if self.unread.remove(&target).is_some() {
                self.relabel();
            }
            self.send(Command::History(target));
        }
    }

    /// An item came or changed in a conversation's history.
    fn history_item(&mut self, conversation: &Target, item: HistoryItem) {
        if self.history_of.as_ref() != Some(conversation) {
            return;
        }
        let line = item.line();
        match heimdall_core::history::place(&mut self.history, item) {
            Placed::Changed(i) => self.w.history.set_string(i as u32, &line),
            Placed::Added => self.w.history.append(&line),
            Placed::Outside => {}
        }
    }

    fn selected_history(&self) -> Option<HistoryItem> {
        let i = self.w.history.get_selection()? as usize;
        self.history.get(i).cloned()
    }

    /// Selects the message the selected history item answers, if the list
    /// has it; says what is known of it otherwise.
    fn go_to_original(&mut self) {
        let Some(item) = self.selected_history() else {
            self.say("Select an item in the history list first.");
            return;
        };
        let found = match item.reply.as_ref().map(|r| &r.original) {
            Some(Original::Known { id, .. }) => self.history.iter().position(|i| i.id == *id),
            _ => None,
        };
        match found {
            Some(at) => {
                // The selection moving is what a screen reader reads, and
                // what shows on screen.
                self.w.history.set_selection(at as u32, true);
                self.w.history.ensure_visible(at as i32);
                self.w.history.set_focus();
            }
            None => {
                let text = match item.reply.as_ref().map(|r| &r.original) {
                    None => "This item does not answer another.".to_string(),
                    Some(Original::Deleted) => "The message it answers was deleted.".into(),
                    Some(Original::Unknown) => {
                        "The message it answers is not on this computer.".into()
                    }
                    Some(Original::Known { name, excerpt, .. }) => format!(
                        "It answers a message from {name} that is no longer in the list: \"{excerpt}\""
                    ),
                };
                self.say(&text);
            }
        }
    }

    /// A message came: read out, unless solo is on for another
    /// conversation or reading is off; counted unread unless it is the
    /// conversation in view.
    fn message_came(&mut self, conversation: &Target, item: &HistoryItem) {
        let Some(line) = item.announcement(engine::target_name(conversation)) else {
            return;
        };
        let in_view = self.history_of.as_ref() == Some(conversation);
        if !in_view {
            *self.unread.entry(conversation.clone()).or_default() += 1;
            self.relabel();
        }
        let quiet = self
            .solo_on
            .as_ref()
            .is_some_and(|solo| solo != conversation);
        if quiet || !self.reads_aloud(conversation) {
            self.w.activity.append_text(&format!("{line}\n"));
            self.last_unread = Some(line);
        } else {
            self.say(&line);
        }
    }

    fn set_lists(&mut self, channels: Vec<ChannelInfo>, contacts: Vec<ContactInfo>) {
        self.fill_lists(channels, contacts);
        self.tell_selected();
    }

    fn fill_lists(&mut self, channels: Vec<ChannelInfo>, contacts: Vec<ContactInfo>) {
        let keep = self.selected().map(Item::target);
        let first = self.items.iter().all(Vec::is_empty);
        self.fill(CHANNELS, channels.into_iter().map(Item::Channel).collect());
        self.fill(CONTACTS, contacts.into_iter().map(Item::Contact).collect());
        // First fill: Contacts, with Echo, if there are no channels yet.
        if first && self.items[CHANNELS].is_empty() {
            self.show_tab(CONTACTS);
        }
        let Some(keep) = keep else {
            return;
        };
        if self.selected().map(Item::target).as_ref() != Some(&keep) {
            // What was selected is gone. Selecting another row instead
            // could send the next talk somewhere unexpected, such as a
            // whole channel, so nothing is selected.
            let list = self.list();
            if let Some(current) = list.get_selection() {
                list.set_selection(current, false);
            }
            self.say("The conversation you had selected is gone from your lists. Pick another.");
        }
    }

    /// Sets one tab's rows, keeping its selection where it can.
    fn fill(&mut self, tab: usize, items: Vec<Item>) {
        let list = self.w.lists[tab];
        let keep = list
            .get_selection()
            .and_then(|i| self.items[tab].get(i as usize))
            .map(Item::target);
        let labels: Vec<String> = items.iter().map(|i| self.row_label(i)).collect();
        self.items[tab] = items;
        // Change rows in place where possible so the screen reader is not
        // thrown back to the top of the list on every update.
        let count = list.get_count() as usize;
        for (i, label) in labels.iter().enumerate() {
            if i < count {
                if list.get_string(i as u32).as_deref() != Some(label.as_str()) {
                    list.set_string(i as u32, label);
                }
            } else {
                list.append(label);
            }
        }
        for i in (labels.len()..count).rev() {
            list.delete(i as u32);
        }
        let found = keep
            .as_ref()
            .and_then(|t| self.items[tab].iter().position(|i| i.target() == *t));
        match found {
            Some(index) => {
                if list.get_selection() != Some(index as u32) {
                    list.set_selection(index as u32, true);
                }
            }
            // First fill: start at the top.
            None if keep.is_none() && !self.items[tab].is_empty() => {
                list.set_selection(0, true);
            }
            None => {}
        }
    }

    fn select_echo(&mut self) {
        if let Some(i) = self.items[CONTACTS]
            .iter()
            .position(|i| matches!(i, Item::Contact(c) if is_echo(&c.name)))
        {
            self.show_tab(CONTACTS);
            let list = self.w.lists[CONTACTS];
            list.set_selection(i as u32, true);
            self.selection_changed();
            list.set_focus();
            self.speech.focus_moved();
        } else {
            self.say("Echo, the test contact, is not in your contacts. Adding a contact named echo brings it back.");
        }
    }

    fn set_availability(&self, availability: Availability) {
        let status = Status {
            availability,
            message: self.status.message.clone(),
        };
        self.send(Command::SetStatus(status));
    }

    // --- this computer's settings, from Settings or their shortcuts --------

    fn keep_bool(&mut self, key: &str, on: bool) {
        self.config.write_bool(key, on);
        self.config.flush(false);
    }

    fn set_speak(&mut self, on: bool) {
        self.speech.enabled = on;
        self.keep_bool("speak", on);
        if let Some(bar) = self.w.frame.get_menu_bar() {
            bar.check_item(ID_SPEAK, on);
        }
        // Say it even when turning speech off, so the change is heard.
        let text = if on {
            "Spoken announcements on."
        } else {
            "Spoken announcements off."
        };
        self.w.activity.append_text(&format!("{text}\n"));
        self.speech.enabled = true;
        self.speech.say(text);
        self.speech.enabled = on;
    }

    fn set_notifications(&mut self, on: bool) {
        self.notifications = on;
        self.keep_bool("notifications", on);
    }

    fn set_read_messages(&mut self, on: bool) {
        self.read_messages = on;
        self.keep_bool("read_messages", on);
        self.say(if on {
            "Messages are read out."
        } else {
            "Messages are not read out; Ctrl+Shift+R reads the newest."
        });
    }

    /// This computer's settings for a diagnostic report: none that say
    /// who the person is or whom they talk to.
    fn report_settings(&self) -> Vec<(String, String)> {
        let on = |on: bool| if on { "on" } else { "off" }.to_string();
        vec![
            ("log".into(), logs::level().name().into()),
            ("speak".into(), on(self.speech.enabled)),
            ("read-messages".into(), on(self.read_messages)),
            ("say-listeners".into(), on(self.say_listeners)),
            (
                "sounds".into(),
                sounds::current().unwrap_or_else(|| "built-in".into()),
            ),
            (
                "history-messages".into(),
                self.history_limits.texts.to_string(),
            ),
            (
                "history-turns".into(),
                self.history_limits.turns.to_string(),
            ),
            (
                "history-megabytes".into(),
                (self.history_limits.total_bytes >> 20).to_string(),
            ),
            ("control-socket".into(), on(self.control_socket)),
            ("talk-key".into(), self.talk_key.to_string()),
            (
                "remember-login".into(),
                on(self.config.read_bool("remember", true)),
            ),
            ("portable".into(), on(links::portable_dir().is_some())),
            (
                "connection".into(),
                if self.engine.is_none() {
                    "not logged in"
                } else if self.reconnecting {
                    "reconnecting"
                } else if self.address.is_empty() {
                    "connecting"
                } else {
                    "logged in"
                }
                .into(),
            ),
        ]
    }

    fn set_say_listeners(&mut self, on: bool) {
        self.say_listeners = on;
        self.keep_bool("say_listeners", on);
        self.send(Command::SayListeners(on));
        self.say(if on {
            "Who can hear is said as you start talking."
        } else {
            "Who can hear is not said as you start talking."
        });
    }

    fn set_history_limits(&mut self, limits: heimdall_core::history::Limits) {
        self.history_limits = limits;
        self.config
            .write_long("history_messages", i64::from(limits.texts));
        self.config
            .write_long("history_turns", i64::from(limits.turns));
        self.config
            .write_long("history_megabytes", (limits.total_bytes >> 20) as i64);
        self.config.flush(false);
        self.send(Command::HistoryLimits(limits));
        self.say(&format!(
            "This computer keeps at most {} messages and {} voice turns per conversation, and {} megabytes in all.",
            limits.texts,
            limits.turns,
            limits.total_bytes >> 20
        ));
    }

    fn set_control_socket(&mut self, on: bool) {
        self.control_socket = on;
        self.keep_bool("control_socket", on);
        // Asked for again: say again if it cannot be served.
        self.control_busy_said = false;
        self.update_control();
        self.say(if on {
            "Scripts and other programs can control Heimdall while you are logged in."
        } else {
            "Scripts and other programs cannot control Heimdall."
        });
    }

    fn set_log_level(&mut self, level: logs::Level) {
        logs::set_level(level);
        self.config.write_string("log_level", level.name());
        self.config.flush(false);
        self.say(match level {
            logs::Level::Off => "Diagnostic log off.",
            logs::Level::Normal => "Diagnostic log normal.",
            logs::Level::Detailed => {
                "Detailed diagnostic log on. It names your conversations, so share it only with someone you trust."
            }
            logs::Level::Everything => {
                "Logging everything, until Heimdall next starts. The log grows fast and names your conversations, so share it only with someone you trust."
            }
        });
    }

    /// Opens a page of the server's web site in the browser.
    fn open_web(&mut self, page: &str) {
        let Some(account) = engine::account_page(&self.server_url) else {
            self.say("Log in first.");
            return;
        };
        if !self.web {
            self.say("This server has no web pages. Manage your account from File, Account here: password, security, devices and invitations; admins use the Admin menu.");
            return;
        }
        let url = account.trim_end_matches("/account").to_string() + page;
        if let Err(e) = webbrowser::open(&url) {
            self.say(&format!("Could not open the browser: {e}"));
        }
    }
}

/// Asks for a line of text. Returns `None` if cancelled.
fn ask_with(parent: &Frame, question: &str, title: &str, value: &str) -> Option<String> {
    let dialog = TextEntryDialog::builder(parent, question, title)
        .with_default_value(value)
        .build();
    if dialog.show_modal() != ID_OK {
        return None;
    }
    dialog.get_value().map(|v| v.trim().to_string())
}

/// Asks for a line of text. Returns `None` if cancelled or empty.
fn ask(parent: &Frame, question: &str, title: &str) -> Option<String> {
    ask_with(parent, question, title, "").filter(|v| !v.is_empty())
}

fn confirm(parent: &dyn WxWidget, question: &str, title: &str) -> bool {
    let dialog = MessageDialog::builder(parent, question, title)
        .with_style(
            MessageDialogStyle::YesNo
                | MessageDialogStyle::IconQuestion
                | MessageDialogStyle::NoDefault,
        )
        .build();
    dialog.show_modal() == ID_YES
}

/// Lets the user pick one of `choices`. Returns its index.
fn choose(
    parent: &Frame,
    question: &str,
    title: &str,
    choices: &[String],
    selected: usize,
) -> Option<usize> {
    let refs: Vec<&str> = choices.iter().map(String::as_str).collect();
    let dialog = SingleChoiceDialog::builder(parent, question, title, &refs).build();
    dialog.set_selection(selected as i32);
    if dialog.show_modal() != ID_OK {
        return None;
    }
    usize::try_from(dialog.get_selection()).ok()
}

/// Admin menu commands. Each shows dialogs, then sends one request; the
/// server answers with the new state and a line saying what happened.
fn admin_action(app: &Shared, id: i32) {
    let frame = app.borrow().w.frame;
    let Some((settings, pending, accounts, bots, me)) = app.borrow().admin.as_ref().map(|a| {
        let name = app
            .borrow()
            .address
            .split('@')
            .next()
            .unwrap_or_default()
            .to_string();
        (
            a.settings.clone(),
            a.pending.clone(),
            a.accounts.clone(),
            a.bots.clone(),
            name,
        )
    }) else {
        return;
    };
    match id {
        ID_ADMIN_SIGNUPS => {
            if pending.is_empty() {
                app.borrow_mut().say("No sign-ups are waiting.");
                return;
            }
            let rows: Vec<String> = pending
                .iter()
                .map(|p| {
                    if p.note.is_empty() {
                        p.name.clone()
                    } else {
                        format!("{}: {}", p.name, p.note)
                    }
                })
                .collect();
            let Some(i) = choose(
                &frame,
                "Sign-ups waiting for approval:",
                "Sign-up requests",
                &rows,
                0,
            ) else {
                return;
            };
            let name = pending[i].name.clone();
            let actions = [format!("Approve {name}"), format!("Turn {name} away")];
            match choose(
                &frame,
                &format!("What to do with {name}'s request?"),
                "Sign-up request",
                &actions,
                0,
            ) {
                Some(0) => app
                    .borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::Approve { name })),
                Some(1)
                    if confirm(
                        &frame,
                        &format!("Turn {name} away? Their request is deleted."),
                        "Turn away",
                    ) =>
                {
                    app.borrow()
                        .send_msg(ClientMessage::Admin(AdminRequest::Reject { name }));
                }
                _ => {}
            }
        }
        ID_ADMIN_BOTS => {
            if bots.is_empty() {
                app.borrow_mut().say("No bots are waiting for approval.");
                return;
            }
            let rows: Vec<String> = bots
                .iter()
                .map(|b| format!("{}: {}", b.name, b.about))
                .collect();
            let Some(i) = choose(
                &frame,
                "Accounts asking to be marked as bots, with what each says it does:",
                "Bot requests",
                &rows,
                0,
            ) else {
                return;
            };
            let name = bots[i].name.clone();
            let actions = [
                format!("Approve {name} as a bot"),
                format!("Turn {name} down"),
            ];
            match choose(
                &frame,
                &format!(
                    "{name} says: {}\n\nWhat to do with this request?",
                    bots[i].about
                ),
                "Bot request",
                &actions,
                0,
            ) {
                Some(0) => app
                    .borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::ApproveBot { name })),
                Some(1) => app
                    .borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::RejectBot { name })),
                _ => {}
            }
        }
        ID_ADMIN_SETTINGS => {
            let Some(now) = settings else {
                app.borrow_mut()
                    .say("The server's settings have not come yet. Try again in a moment.");
                return;
            };
            if let Some(change) = server_settings::ask(&frame, &now) {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::SetSettings { change }));
            }
        }
        ID_ADMIN_ACCOUNTS => {
            let rows: Vec<String> = accounts
                .iter()
                .map(|a| {
                    let mut row = a.name.clone();
                    if a.owner {
                        row += ", owner";
                    } else if a.admin {
                        row += ", admin";
                    }
                    if a.bot {
                        row += ", bot";
                    }
                    if a.disabled {
                        row += ", disabled";
                    }
                    row
                })
                .collect();
            let Some(i) = choose(&frame, "Accounts on this server:", "Accounts", &rows, 0) else {
                return;
            };
            let account = &accounts[i];
            let name = account.name.clone();
            if account.bot
                && confirm(
                    &frame,
                    &format!("{name} is marked as a bot. Take the mark off?"),
                    "Bot",
                )
            {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::RejectBot { name }));
                return;
            }
            if name.eq_ignore_ascii_case(&me) {
                app.borrow_mut().say("You cannot disable your own account.");
            } else if account.owner && !account.disabled {
                app.borrow_mut().say(&format!(
                    "{name} owns the server: an owner is disabled only on the server itself."
                ));
            } else if account.disabled {
                if confirm(
                    &frame,
                    &format!("Enable {name}, so they can log in again?"),
                    "Enable account",
                ) {
                    app.borrow()
                        .send_msg(ClientMessage::Admin(AdminRequest::Enable { name }));
                }
            } else if confirm(
                &frame,
                &format!("Disable {name}? They are logged out on every device at once."),
                "Disable account",
            ) {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::Disable { name }));
            }
        }
        ID_ADMIN_ADMINS => {
            // Owners stay admins; their ownership is changed on the server.
            let others: Vec<&AccountInfo> = accounts
                .iter()
                .filter(|a| !a.owner && !a.bot && !a.name.eq_ignore_ascii_case(&me))
                .collect();
            if others.is_empty() {
                app.borrow_mut()
                    .say("There are no other accounts to make admins.");
                return;
            }
            let rows: Vec<String> = others
                .iter()
                .map(|a| {
                    if a.admin {
                        format!("{}, admin", a.name)
                    } else {
                        a.name.clone()
                    }
                })
                .collect();
            let Some(i) = choose(
                &frame,
                "Admins approve sign-ups and manage accounts. Choose an account:",
                "Admins",
                &rows,
                0,
            ) else {
                return;
            };
            let account = others[i];
            let name = account.name.clone();
            let (question, title) = if account.admin {
                (format!("Take {name}'s admin rights?"), "Remove admin")
            } else {
                (
                    format!(
                        "Make {name} an admin? They can then approve sign-ups and disable accounts."
                    ),
                    "Make admin",
                )
            };
            if confirm(&frame, &question, title) {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::SetAdmin {
                        name,
                        admin: !account.admin,
                    }));
            }
        }
        ID_ADMIN_PAGE => app.borrow_mut().open_web("/admin"),
        _ => {}
    }
}

/// Menu commands and buttons. Dialogs are shown without holding the app
/// borrowed, so engine events can still be handled while one is open.
fn action(app: &Shared, id: i32) {
    let frame = app.borrow().w.frame;
    match id {
        ID_TALK => {
            let mut a = app.borrow_mut();
            // Stops whatever is on, even a turn a script started.
            if a.any_talking() {
                a.talk_stop();
            } else {
                a.talk_start();
            }
        }
        ID_ECHO => app.borrow_mut().select_echo(),
        ID_REPLY => {
            let mut a = app.borrow_mut();
            if a.any_talking() {
                a.talk_stop();
            } else {
                a.talk_reply();
            }
        }
        ID_REPLY_MODE => {
            let mut a = app.borrow_mut();
            let on = !a.reply_mode;
            a.set_reply_mode(on);
            a.say(if on {
                "Reply mode on: talking goes to whoever talked last."
            } else {
                "Reply mode off: talking goes to the selected conversation."
            });
        }
        ID_NEW_CHANNEL => {
            let contacts: Vec<String> = app.borrow().items[CONTACTS]
                .iter()
                .filter_map(|i| match i {
                    Item::Contact(c) if !is_echo(&c.name) => Some(c.name.clone()),
                    _ => None,
                })
                .collect();
            if let Some(new) = new_channel::ask(&frame, &contacts) {
                app.borrow().send(Command::NewChannel(new));
            }
        }
        ID_CH_INVITE => {
            let selected = app.borrow().selected().cloned();
            let Some(Item::Channel(c)) = selected else {
                app.borrow_mut().say("Select a channel first.");
                return;
            };
            let question = format!(
                "Who to invite to {}? A contact's name, or name@server.",
                c.name
            );
            if let Some(who) = ask(&frame, &question, "Invite") {
                app.borrow().send(Command::InviteToChannel {
                    channel: c.name,
                    who,
                });
            }
        }
        ID_ADD_CHANNEL => {
            let question = "Name of the channel to add, or a link to it:";
            if let Some(text) = ask(&frame, question, "Add channel") {
                if account::pasted_link(&text) {
                    account::open_link(app, &text, false);
                } else if text.trim().to_lowercase().starts_with("heimdall:") {
                    app.borrow().send(Command::JoinLink(text));
                } else {
                    app.borrow().send(Command::AddChannel(text));
                }
            }
        }
        ID_INVITATIONS => {
            let (requests, waiting) = {
                let app = app.borrow();
                (app.contact_requests.clone(), app.invitations.clone())
            };
            if requests.is_empty() && waiting.is_empty() {
                app.borrow_mut()
                    .say("No invitations or contact requests waiting.");
                return;
            }
            let mut labels: Vec<String> = requests
                .iter()
                .map(|r| format!("{}: wants to add you as a contact", r.who()))
                .collect();
            labels.extend(waiting.iter().map(|i| {
                let kind = if i.private {
                    "the invite-only channel "
                } else {
                    ""
                };
                let stranger = if i.contact {
                    ""
                } else {
                    ", not in your contacts"
                };
                format!("{}{stranger}: {kind}{}", i.from, i.channel)
            }));
            let Some(n) = choose(&frame, "Waiting for an answer:", "Invitations", &labels, 0)
            else {
                return;
            };
            if let Some(request) = requests.get(n) {
                let answers = ["Accept".to_string(), "Decline".to_string()];
                let question = format!(
                    "Add {} as a contact? Declining does not tell them.",
                    request.address
                );
                match choose(&frame, &question, "Contact request", &answers, 0) {
                    Some(0) => app
                        .borrow()
                        .send(Command::AddContact(request.address.clone())),
                    Some(_) => app
                        .borrow()
                        .send(Command::DeclineContact(request.address.clone())),
                    None => {}
                }
                return;
            }
            let Some(invitation) = waiting.get(n - requests.len()) else {
                return;
            };
            let answers = ["Join".to_string(), "Decline".to_string()];
            let question = format!("Join {}?", invitation.channel);
            match choose(&frame, &question, "Invitation", &answers, 0) {
                Some(0) => app
                    .borrow()
                    .send(Command::AcceptInvitation(invitation.id.clone())),
                Some(_) => app
                    .borrow()
                    .send(Command::DeclineInvitation(invitation.id.clone())),
                None => {}
            }
        }
        ID_CH_LINK => {
            let selected = app.borrow().selected().cloned();
            match selected {
                Some(Item::Channel(c)) => app.borrow().send(Command::ChannelLink(c.name)),
                _ => app.borrow_mut().say("Select a channel first."),
            }
        }
        ID_ADD_CONTACT => {
            if let Some(name) = ask(
                &frame,
                "Name or address of the person to add, as in kim or kim@example.org:",
                "Add contact",
            ) {
                if account::pasted_link(&name) {
                    account::open_link(app, &name, false);
                } else {
                    app.borrow().send(Command::AddContact(name));
                }
            }
        }
        ID_REMOVE => {
            let selected = app.borrow().selected().cloned();
            match selected {
                None => app.borrow_mut().say("Nothing is selected."),
                Some(item) => {
                    let name = item.name().to_string();
                    let question = match &item {
                        Item::Contact(c) if is_echo(&c.name) => format!(
                            "Remove {name}, the test contact? Adding a contact named echo brings it back."
                        ),
                        Item::Channel(_) => format!("Remove {name} from your list?"),
                        Item::Contact(_) => format!(
                            "Remove {name} from your contacts? Your conversation with them is closed for both of you."
                        ),
                    };
                    if confirm(&frame, &question, "Remove") {
                        app.borrow().send(Command::Remove(item.target()));
                    }
                }
            }
        }
        ID_WHO => {
            let selected = app.borrow().selected().cloned();
            match selected {
                Some(Item::Channel(c)) => app.borrow().send(Command::Who(c.name)),
                Some(Item::Contact(c)) => {
                    let text = Item::Contact(c).label();
                    app.borrow_mut().say(&text);
                }
                None => app.borrow_mut().say("Nothing is selected."),
            }
        }
        ID_CLEAR => app.borrow().w.activity.clear(),
        ID_SOLO => {
            let selected = app.borrow().selected().map(Item::target);
            let mut a = app.borrow_mut();
            let target = if a.solo { None } else { selected };
            if !a.solo && target.is_none() {
                a.say("Select a conversation first.");
                return;
            }
            a.solo = target.is_some();
            a.solo_on = target.clone();
            if let Some(bar) = frame.get_menu_bar() {
                bar.check_item(ID_SOLO, a.solo);
            }
            a.send(Command::Solo(target));
        }
        ID_CH_INFO | ID_CH_LIMIT | ID_CH_KICK | ID_CH_BAN | ID_CH_UNBAN | ID_CH_ADMIN
        | ID_CH_UNADMIN | ID_CH_KEEP | ID_CH_QUALITY | ID_CH_WELCOME | ID_CH_PRIVATE
        | ID_CH_PUBLIC => channel_command(app, &frame, id),
        ID_AVAILABLE => app.borrow().set_availability(Availability::Available),
        ID_AWAY => app.borrow().set_availability(Availability::Away),
        ID_BUSY => app.borrow().set_availability(Availability::Busy),
        ID_AWAY_WHEN_IDLE => {
            use heimdall_core::audio_settings::{AWAY_MINUTES, away_words};
            let now = heimdall_core::audio_settings::get().away_minutes;
            let rows: Vec<String> = AWAY_MINUTES.iter().map(|m| away_words(*m)).collect();
            let at = AWAY_MINUTES.iter().position(|m| *m == now).unwrap_or(2);
            if let Some(i) = choose(
                &frame,
                "Show as away when nobody has used this computer for how long? Only while your status is available; your other devices in use still show you available.",
                "Away when idle",
                &rows,
                at,
            ) {
                let minutes = AWAY_MINUTES[i];
                if let Err(e) = heimdall_core::audio_settings::update(|s| s.away_minutes = minutes)
                {
                    app.borrow_mut().say(&format!("Could not save that: {e:#}"));
                }
                with_app(app, App::check_idle);
            }
        }
        ID_STATUS_MESSAGE => {
            let (current, logged_in) = {
                let a = app.borrow();
                (a.status.clone(), a.logged_in())
            };
            if !logged_in {
                return;
            }
            let question = "Status message, shown to your contacts. Leave it empty for none:";
            if let Some(message) = ask_with(&frame, question, "Status message", &current.message) {
                let status = Status {
                    availability: current.availability,
                    message,
                };
                app.borrow().send(Command::SetStatus(status));
            }
        }
        ID_ACCOUNT_PAGE => app.borrow_mut().open_web("/account"),
        ID_VERIFY => {
            let selected = app.borrow().selected().cloned();
            match selected {
                Some(Item::Contact(c)) if !is_echo(&c.name) => {
                    app.borrow().send(Command::SafetyWords(c.name))
                }
                _ => app.borrow_mut().say("Select a contact to verify."),
            }
        }
        ID_LINK_DEVICE => {
            if !app.borrow().logged_in() {
                return;
            }
            let question = "On the new device, log in to your account. It shows an 8-digit code. Type that code here:";
            if let Some(code) = ask(&frame, question, "Link a device") {
                app.borrow().send(Command::LinkDevice(code));
            }
        }
        ID_START_OVER => {
            if !app.borrow().logged_in() {
                return;
            }
            let question = "Start over with new keys? Use this only if you have no other device to link this one with. \
Your other devices are unlinked, your contacts see that your keys changed, and your saved lists start empty.";
            if confirm(&frame, question, "Start over") {
                app.borrow().send(Command::StartOver);
            }
        }
        ID_RECOVERY => {
            if !app.borrow().logged_in() {
                return;
            }
            let question = "Make a new recovery key? The words you have now stop working.";
            if confirm(&frame, question, "Recovery key") {
                app.borrow().send(Command::SetUpRecovery);
            }
        }
        ID_CHANGE_KEYS => {
            if !app.borrow().logged_in() {
                return;
            }
            let question = "Change your account's keys? Do this if a device was lost or stolen. Every other device and browser is logged out and has to be linked again. Your contacts see that your keys changed, and contacts who verified you will need to verify again. Your lists are kept.";
            if confirm(&frame, question, "Change keys") {
                app.borrow().send(Command::ChangeKeys);
            }
        }
        ID_LOG_OUT => {
            // Logging out of a computer that stays logged in deletes its
            // keys and history for the account: never on one key press.
            let wipes = {
                let a = app.borrow();
                a.logged_in() && links::saved_token(&a.address).is_some()
            };
            if !wipes
                || confirm(
                    &frame,
                    "Log out for good? This computer's encryption keys and history for the account are deleted too, so using the account here again needs another of your devices or your recovery key. To keep them, choose No and close the window instead.",
                    "Log out",
                )
            {
                app.borrow_mut().log_out();
            }
        }
        ID_CHANGE_PASSWORD => account::change_password_dialog(app),
        ID_DEVICES => account::devices_dialog(app),
        ID_PHONE_LOGIN => account::phone_login(app),
        ID_SECURITY => account::security_dialog(app),
        ID_SERVER_INVITE => account::invite_dialog(app),
        ID_PASTE_LINK => account::paste_link(app),
        ID_QUIT => {
            app.borrow_mut().quitting = true;
            frame.close(false);
        }
        ID_GLOBAL_KEY => choose_global_key(app),
        ID_REPORT => save_report(app),
        ID_LOG_FOLDER => match logs::dir() {
            Some(dir) => {
                let _ = std::fs::create_dir_all(&dir);
                if webbrowser::open(&dir.to_string_lossy()).is_err() {
                    app.borrow_mut()
                        .say(&format!("The logs are in {}.", dir.display()));
                }
            }
            None => app
                .borrow_mut()
                .say("There is no log folder on this computer."),
        },
        ID_SPEAK => {
            let mut a = app.borrow_mut();
            let on = !a.speech.enabled;
            a.set_speak(on);
        }
        ID_ACCOUNT => settings::account_dialog(app),
        ID_SETTINGS => settings::settings_dialog(app),
        ID_CONVERSATION_SWITCHES => settings::conversation_dialog(app),
        ID_DEAFEN => {
            let deafened = app.borrow().deafened;
            app.borrow().send(Command::SetDeafened(!deafened));
        }
        ID_VOX => settings::set_vox(app, !heimdall_core::audio_settings::get().vox),
        ID_PIN => {
            let selected = app.borrow().selected().cloned();
            let Some(item) = selected else {
                app.borrow_mut().say("Select a conversation first.");
                return;
            };
            let (pinned, local) = match &item {
                Item::Channel(c) => (c.is_pinned(), c.local_pinned),
                Item::Contact(c) => (c.is_pinned(), c.local_pinned),
            };
            // This computer's own pin changes if it has one; otherwise the
            // account's.
            let command = if local.is_some() {
                Command::SetLocalPinned(item.target(), Some(!pinned))
            } else {
                Command::SetPinned(item.target(), !pinned)
            };
            app.borrow().send(command);
        }
        ID_MUTE_VOICE => {
            let selected = app.borrow().selected().map(Item::target);
            let Some(target) = selected else {
                app.borrow_mut().say("Select a conversation first.");
                return;
            };
            let muted = app.borrow().selected_voice_muted();
            app.borrow().send(Command::SetVoiceMuted(target, !muted));
        }
        ID_WHO_HEARS | ID_MUTE => {
            let selected = app.borrow().selected().map(Item::target);
            let Some(target) = selected else {
                app.borrow_mut().say("Select a conversation first.");
                return;
            };
            if id == ID_WHO_HEARS {
                app.borrow().send(Command::WhoCanHear(target));
            } else {
                let muted = app.borrow().selected_muted();
                app.borrow().send(Command::SetMuted(target, !muted));
            }
        }
        ID_INVISIBLE => app.borrow().set_availability(Availability::Invisible),
        ID_MESSAGE | ID_H_REPLY => {
            // A reply answers the item selected in the history list, in
            // the conversation that list shows.
            let (selected, replying) = {
                let a = app.borrow();
                match (id == ID_H_REPLY).then(|| a.selected_history()).flatten() {
                    Some(item) => (a.history_of.clone(), Some(item)),
                    None => (a.selected().map(Item::target), None),
                }
            };
            let Some(to) = selected else {
                app.borrow_mut().say("Select a conversation first.");
                return;
            };
            let question = match &replying {
                Some(item) => format!(
                    "Reply to {}, \"{}\":",
                    if item.own {
                        "yourself"
                    } else {
                        item.name.as_str()
                    },
                    item.excerpt()
                ),
                None => format!("Message to {}:", engine::target_name(&to)),
            };
            let title = if replying.is_some() {
                "Reply"
            } else {
                "Message"
            };
            if let Some(text) = compose::message(&frame, &question, title) {
                app.borrow().send(Command::SendMessage {
                    to,
                    text,
                    reply_to: replying.map(|item| item.id),
                });
            }
        }
        ID_H_ORIGINAL => app.borrow_mut().go_to_original(),
        ID_MOTD => {
            let mut a = app.borrow_mut();
            if a.logged_in() {
                a.send(Command::Motd);
            } else {
                a.say("Log in first.");
            }
        }
        ID_NUDGE | ID_PLAY_MISSED | ID_KEEP | ID_CLEAR_HISTORY => {
            let selected = app.borrow().selected().map(Item::target);
            let Some(target) = selected else {
                app.borrow_mut().say("Select a conversation first.");
                return;
            };
            match id {
                ID_NUDGE => app.borrow().send(Command::Nudge(target)),
                ID_PLAY_MISSED => app.borrow().send(Command::PlayMissed(target)),
                ID_KEEP => {
                    if let Target::Channel(_) = target {
                        app.borrow_mut().say(
                            "A channel's admins decide how long it is kept: see the Channel menu.",
                        );
                    } else if let Some(r) = retention_dialog(&frame, engine::target_name(&target)) {
                        app.borrow().send(Command::SetRetention(target, r));
                    }
                }
                _ => {
                    let question = format!(
                        "Delete the history of {} from this computer? What the server still keeps can be fetched again.",
                        engine::target_name(&target)
                    );
                    if confirm(&frame, &question, "Clear history") {
                        app.borrow().send(Command::ClearHistory(Some(target)));
                    }
                }
            }
        }
        ID_PLAY_AGAIN => app.borrow().send(Command::PlayAgain),
        ID_STOP_PLAYING => app.borrow().send(Command::StopPlaying),
        ID_READ_UNREAD => {
            let mut a = app.borrow_mut();
            match a.last_unread.take() {
                Some(line) => a.say(&line),
                None => a.say("No unread messages."),
            }
        }
        ID_CLEAR_ALL_HISTORY => {
            if confirm(
                &frame,
                "Delete the history of every conversation from this computer?",
                "Clear all history",
            ) {
                app.borrow().send(Command::ClearHistory(None));
            }
        }
        ID_H_PLAY | ID_H_COPY | ID_H_HEARD | ID_H_REACT | ID_H_DELETE | ID_H_DELETE_ALL => {
            history_command(app, &frame, id)
        }
        ID_TALK_KEY => choose_talk_key(app),
        ID_ABOUT => {
            MessageDialog::builder(&frame, &about_text(), "About Heimdall")
                .with_style(MessageDialogStyle::OK)
                .build()
                .show_modal();
        }
        ID_KEYS => {
            let help = format!(
                "Hold {}, to talk to the selected conversation, and let go to stop. File, Settings, Talking changes it, and sets a global talk key that works from any app.\n{KEYS_HELP}",
                talk_key_name(app.borrow().talk_key)
            );
            MessageDialog::builder(&frame, &help, "Keys")
                .with_style(MessageDialogStyle::OK)
                .build()
                .show_modal();
        }
        ID_ADMIN_SIGNUPS | ID_ADMIN_SETTINGS | ID_ADMIN_ACCOUNTS | ID_ADMIN_BOTS
        | ID_ADMIN_PAGE | ID_ADMIN_ADMINS => admin_action(app, id),
        ID_ADMIN_ANNOUNCE => {
            if let Some(text) = ask(
                &frame,
                "Announcement to everyone on the server:",
                "Announcement",
            ) {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::Announce { text }));
            }
        }
        ID_ADMIN_RESTART => {
            let question = "Restart the server in how long? For example 5m, 1h30m or 90s. \
                Type off to call off a planned restart:";
            let Some(wait) = ask_with(&frame, question, "Plan a restart", "5m") else {
                return;
            };
            let wait = wait.trim();
            let request = if matches!(wait.to_lowercase().as_str(), "off" | "cancel") {
                AdminRequest::CancelRestart
            } else if let Some(seconds) = heimdall_core::commands::wait_seconds(wait) {
                let Some(reason) = ask_with(
                    &frame,
                    "Why, told to everyone (optional, not end-to-end encrypted):",
                    "Plan a restart",
                    "",
                ) else {
                    return;
                };
                let reason = reason.trim();
                AdminRequest::PlanRestart {
                    seconds,
                    reason: (!reason.is_empty()).then(|| reason.to_string()),
                }
            } else {
                app.borrow_mut().say(&format!(
                    "{wait} is not a wait: try 5m, 1h30m or 90s, or off."
                ));
                return;
            };
            app.borrow().send_msg(ClientMessage::Admin(request));
        }
        ID_ADMIN_MOTD => {
            let question =
                "Message of the day, shown to everyone as they log in. Leave it empty for none:";
            if let Some(text) = ask_with(&frame, question, "Message of the day", "") {
                let motd = (!text.is_empty()).then_some(text);
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::SetMotd { motd }));
            }
        }
        _ => {}
    }
}

/// A Channel menu command for the selected channel.
fn channel_command(app: &Shared, frame: &Frame, id: i32) {
    let selected = app.borrow().selected().cloned();
    let Some(Item::Channel(c)) = selected else {
        app.borrow_mut().say("Select a channel first.");
        return;
    };
    let channel = c.name;
    let person = |question: &str, title: &str| ask(frame, question, title);
    let what = match id {
        ID_CH_INFO => Some(Moderate::Show),
        ID_CH_LIMIT => ask(
            frame,
            &format!("Longest turn in {channel}, in seconds. 0 uses the server's limit."),
            "Longest turn",
        )
        .and_then(|t| match t.trim().parse::<u32>() {
            Ok(n) => Some(Moderate::TalkLimit(n)),
            Err(_) => {
                app.borrow_mut().say("That is not a number of seconds.");
                None
            }
        }),
        ID_CH_KICK => person(
            &format!("Who to put out of {channel}? Their name, or name@server."),
            "Kick",
        )
        .map(Moderate::Kick),
        ID_CH_BAN => person(
            &format!("Who to ban from {channel}? Their name, or name@server."),
            "Ban",
        )
        .map(Moderate::Ban),
        ID_CH_UNBAN => {
            person(&format!("Who to let back into {channel}?"), "Unban").map(Moderate::Unban)
        }
        ID_CH_ADMIN => person(
            &format!("Who to make an admin of {channel}? Their name, or name@server."),
            "Make admin",
        )
        .map(Moderate::MakeAdmin),
        ID_CH_UNADMIN => person(
            &format!("Whose admin rights in {channel} to take?"),
            "Remove admin",
        )
        .map(Moderate::RemoveAdmin),
        ID_CH_KEEP => retention_dialog(frame, &channel).map(Moderate::History),
        ID_CH_QUALITY => quality_dialog(frame, &channel).map(Moderate::Quality),
        ID_CH_WELCOME => ask_with(
            frame,
            &format!("What people joining {channel} are told. Leave it empty for nothing:"),
            "Welcome message",
            "",
        )
        .map(Moderate::Welcome),
        ID_CH_PRIVATE => confirm(
            frame,
            &format!(
                "Make {channel} invite-only? Its members move to a new key, the server forgets its name, and others can join only by invitation or link."
            ),
            "Make invite-only",
        )
        .then_some(Moderate::MakePrivate),
        ID_CH_PUBLIC => confirm(
            frame,
            &format!(
                "Make {channel} public? The server learns its name, and anyone on it can find and join the channel."
            ),
            "Make public",
        )
        .then_some(Moderate::MakePublic),
        _ => None,
    };
    if let Some(what) = what {
        app.borrow().send(Command::Moderate { channel, what });
    }
}

/// How long the server keeps a conversation's messages and voice.
/// The choices for how long the server keeps history, shortest first.
fn retention_presets() -> [(&'static str, Retention); 5] {
    [
        ("Keep nothing", Retention::NONE),
        (
            "A day of messages, an hour of voice",
            Retention {
                text_days: 1,
                voice_hours: 1,
                ..Retention::ANY
            },
        ),
        (
            "A week of messages, a day of voice",
            Retention {
                text_days: 7,
                voice_hours: 24,
                ..Retention::ANY
            },
        ),
        (
            "A month of messages, a day of voice",
            Retention {
                text_days: 30,
                voice_hours: 24,
                ..Retention::ANY
            },
        ),
        ("As long as the server allows", Retention::ANY),
    ]
}

/// A channel's voice quality rule: any, or the lowest and then the
/// highest allowed. `None` when cancelled.
fn quality_dialog(frame: &Frame, name: &str) -> Option<Option<QualityRange>> {
    let words = |q: &VoiceQuality| heimdall_core::audio_settings::quality_words(*q).to_string();
    let mut choices = vec!["Any quality: each member's own choice".to_string()];
    choices.extend(VoiceQuality::ALL.iter().map(words));
    let lowest = choose(
        frame,
        &format!("The lowest quality members send at in {name}. Members' apps keep to it."),
        "Voice quality",
        &choices,
        0,
    )?;
    let lowest = match lowest.checked_sub(1) {
        None => return Some(None),
        Some(i) => VoiceQuality::ALL[i],
    };
    let higher: Vec<VoiceQuality> = VoiceQuality::ALL
        .into_iter()
        .filter(|q| *q >= lowest)
        .collect();
    let names: Vec<String> = higher.iter().map(words).collect();
    let highest = choose(
        frame,
        &format!("The highest quality members send at in {name}."),
        "Voice quality",
        &names,
        names.len() - 1,
    )?;
    Some(Some(QualityRange {
        lowest,
        highest: higher[highest],
    }))
}

fn retention_dialog(frame: &Frame, name: &str) -> Option<Retention> {
    let presets = retention_presets();
    let choices: Vec<String> = presets.iter().map(|(l, _)| l.to_string()).collect();
    let question = format!(
        "How long the server keeps {name}'s messages and voice for those who miss them. For a contact, the shorter of your two choices counts."
    );
    choose(frame, &question, "Keep history", &choices, 2).map(|i| presets[i].1)
}

/// A command from the history list's menu, for its selected item.
fn history_command(app: &Shared, frame: &Frame, id: i32) {
    let (item, conversation) = {
        let a = app.borrow();
        (a.selected_history(), a.history_of.clone())
    };
    let (Some(item), Some(conversation)) = (item, conversation) else {
        app.borrow_mut()
            .say("Select an item in the history list first.");
        return;
    };
    match id {
        ID_H_PLAY => match item.kind {
            ItemKind::Voice { .. } => app.borrow().send(Command::PlayItem {
                conversation,
                id: item.id,
            }),
            ItemKind::Text { .. } => action(app, ID_H_REPLY),
        },
        ID_H_REACT => {
            let mine = |emoji: &str| item.reactions.iter().any(|r| r.own && r.emoji == emoji);
            let mut rows: Vec<String> = REACTIONS
                .iter()
                .map(|(emoji, meaning)| {
                    if mine(emoji) {
                        format!("{emoji} {meaning}, yours: take it back")
                    } else {
                        format!("{emoji} {meaning}")
                    }
                })
                .collect();
            rows.push("Find another emoji...".into());
            let Some(i) = choose(frame, "React with:", "React", &rows, 0) else {
                return;
            };
            let emoji = match REACTIONS.get(i) {
                Some((emoji, _)) => emoji.to_string(),
                None => match compose::pick(frame) {
                    Some(text) => text,
                    None => return,
                },
            };
            let on = !mine(&emoji);
            app.borrow().send(Command::React {
                conversation,
                id: item.id,
                emoji,
                on,
            });
        }
        ID_H_COPY => {
            let text = match &item.kind {
                ItemKind::Text { text } => text.clone(),
                ItemKind::Voice { .. } => item.line(),
            };
            Clipboard::get().set_text(&text);
            app.borrow_mut().say("Copied.");
        }
        ID_H_HEARD => {
            if let ItemKind::Voice { heard, .. } = item.kind {
                app.borrow().send(Command::MarkHeard {
                    conversation,
                    id: item.id,
                    heard: !heard,
                });
            }
        }
        ID_H_DELETE => app.borrow().send(Command::DeleteItem {
            conversation,
            id: item.id,
            everywhere: false,
        }),
        ID_H_DELETE_ALL
            if confirm(
                frame,
                "Delete this for everyone? The server deletes it, and others' devices stop showing it.",
                "Delete for everyone",
            ) =>
        {
            app.borrow().send(Command::DeleteItem {
                conversation,
                id: item.id,
                everywhere: true,
            });
        }
        _ => {}
    }
}

/// The selected conversation's menu.
fn conversation_menu(app: &Shared) {
    let (frame, item) = {
        let a = app.borrow();
        (a.w.frame, a.selected().cloned())
    };
    let Some(item) = item else {
        return;
    };
    let (muted, voice_muted, pinned) = match &item {
        Item::Channel(c) => (c.muted, c.voice_muted, c.is_pinned()),
        Item::Contact(c) => (c.muted, c.voice_muted, c.is_pinned()),
    };
    let mut menu = Menu::builder()
        .append_item(ID_TALK, "&Talk\tCtrl+T", "Talk to this conversation")
        .append_item(
            ID_MESSAGE,
            "Write a &message...\tCtrl+M",
            "Send a text message",
        )
        .append_item(
            ID_PLAY_MISSED,
            "&Play missed turns\tCtrl+P",
            "Play what you missed",
        )
        .append_separator()
        .append_item(
            ID_WHO_HEARS,
            "Who can &hear\tCtrl+Shift+W",
            "Everyone who can hear this conversation, verified or not",
        )
        .append_item(
            ID_MUTE,
            if muted {
                "Unmut&e\tCtrl+Shift+U"
            } else {
                "Mut&e\tCtrl+Shift+U"
            },
            if matches!(item, Item::Contact(_)) {
                "Their messages and nudges make no sound and are not spoken"
            } else {
                "Its messages and nudges make no sound and are not spoken"
            },
        )
        .append_item(
            ID_MUTE_VOICE,
            match (&item, voice_muted) {
                (_, true) => "Unmute v&oice",
                (Item::Contact(_), false) => "Mute their v&oice",
                (Item::Channel(_), false) => "Mute its v&oices",
            },
            "Their voice does not play, here or in channels; a channel's voices do not play there",
        )
        .append_item(
            ID_PIN,
            if pinned {
                "U&npin\tCtrl+Shift+T"
            } else {
                "Pi&n to the top\tCtrl+Shift+T"
            },
            "Keep it at the top of the list",
        )
        .append_item(
            ID_CONVERSATION_SWITCHES,
            "Conversation settin&gs...",
            "Its pin, mute, voice, volume, and whether its messages are read out, on every device or this one",
        );
    if let Item::Contact(c) = &item
        && !is_echo(&c.name)
    {
        menu = menu.append_item(
            ID_VERIFY,
            "&Verify...\tCtrl+Shift+V",
            "Compare safety words",
        );
    }
    menu = menu.append_separator().append_item(
        ID_REMOVE,
        "&Remove...\tCtrl+D",
        "Remove it from your list",
    );
    let mut menu = menu.build();
    frame.popup_menu(&mut menu, None);
}

/// The history list's menu, for the item selected in it.
fn history_menu(app: &Shared) {
    let (frame, item, admin) = {
        let a = app.borrow();
        (a.w.frame, a.selected_history(), a.channel_admin)
    };
    let Some(item) = item else {
        return;
    };
    let mut menu = Menu::builder();
    match &item.kind {
        ItemKind::Voice { heard, .. } => {
            menu = menu
                .append_item(ID_H_PLAY, "&Play\tEnter", "Play this turn")
                .append_item(ID_STOP_PLAYING, "&Stop playing\tEscape", "Stop playing")
                .append_item(
                    ID_H_REPLY,
                    "Reply in te&xt",
                    "Write a message that answers this turn",
                )
                .append_item(
                    ID_H_HEARD,
                    if *heard {
                        "Mark &unheard"
                    } else {
                        "Mark &heard"
                    },
                    "Whether it counts as missed",
                );
        }
        ItemKind::Text { .. } => {
            menu = menu
                .append_item(
                    ID_H_REPLY,
                    "&Reply\tEnter",
                    "Write a message that answers this one",
                )
                .append_item(ID_H_COPY, "&Copy text", "Copy the message");
        }
    }
    if item.reply.is_some() {
        menu = menu.append_item(
            ID_H_ORIGINAL,
            "Go to the &original\tCtrl+O",
            "Select the message this one answers",
        );
    }
    menu = menu
        .append_item(
            ID_H_REACT,
            "Re&act...",
            "React with an emoji, or take your reaction back",
        )
        .append_item(ID_TALK, "Reply by &talking", "Talk to this conversation")
        .append_separator()
        .append_item(
            ID_H_DELETE,
            "&Delete from this computer",
            "Only this computer forgets it",
        );
    if item.seq > 0 && (item.own || admin) {
        menu = menu.append_item(
            ID_H_DELETE_ALL,
            "Delete for &everyone...",
            "The server deletes it too",
        );
    }
    menu = menu.append_item(
        ID_CLEAR_HISTORY,
        "C&lear this conversation's history...",
        "Delete everything this computer kept of it",
    );
    let mut menu = menu.build();
    frame.popup_menu(&mut menu, None);
}

/// This device has no account keys yet: link it, restore them with the
/// recovery key, or start over.
fn needs_link_dialog(app: &Shared, code: &str) {
    let frame = app.borrow().w.frame;
    let (a, b) = code.split_at(code.len() / 2);
    // A message box, so screen readers read all of it when it opens; text
    // spoken by the app could be cut off by the focus moving.
    let text = format!(
        "This device is not linked to your account yet, so it cannot join conversations. Echo works meanwhile.

To link it from a device where you already use Heimdall, choose File, Link a device there, and type {a} {b}. Then choose Cancel here.

Or restore your account's keys with your recovery key, or start over with new keys."
    );
    let dialog = MessageDialog::builder(&frame, &text, "Link this device")
        .with_style(
            MessageDialogStyle::YesNo
                | MessageDialogStyle::Cancel
                | MessageDialogStyle::CancelDefault
                | MessageDialogStyle::IconInformation,
        )
        .build();
    dialog.set_yes_no_labels("&Restore with recovery key", "&Start over");
    match dialog.show_modal() {
        ID_YES => {
            let Some(key) = ask(
                &frame,
                "Type your recovery key: the twelve words, in order, with spaces between them.",
                "Restore with recovery key",
            ) else {
                return;
            };
            app.borrow().send(Command::Recover(key.into()));
        }
        ID_NO => {
            let question = "Start over with new keys? Your other devices are unlinked, your contacts see that your keys changed, and your saved lists start empty. If you have your recovery key, restore with it instead.";
            if confirm(&frame, question, "Start over") {
                app.borrow().send(Command::StartOver);
            }
        }
        _ => {}
    }
}

/// Help, Save a diagnostic report: asks where, then writes the zip there.
/// Nothing is sent anywhere.
fn save_report(app: &Shared) {
    let frame = app.borrow().w.frame;
    let dialog = FileDialog::builder(&frame)
        .with_message("Save a diagnostic report")
        .with_default_file("heimdall-report.zip")
        .with_wildcard("Zip files (*.zip)|*.zip")
        .with_style(FileDialogStyle::Save | FileDialogStyle::OverwritePrompt)
        .build();
    if dialog.show_modal() != ID_OK {
        return;
    }
    let Some(path) = dialog.get_path() else {
        return;
    };
    let settings = app.borrow().report_settings();
    let said =
        match heimdall_core::report::write(std::path::Path::new(&path), "Heimdall", &settings) {
            Ok(said) => said,
            Err(e) => format!("Could not save the diagnostic report: {e:#}."),
        };
    app.borrow_mut().say(&said);
}

/// Shown once at the start after a crash: says so, with a button that
/// opens the folder the crash report is in.
fn crash_dialog(app: &Shared) {
    let frame = app.borrow().w.frame;
    app.borrow_mut().say(heimdall_core::crash::NOTICE);
    let dialog = Dialog::builder(&frame, "Heimdall closed unexpectedly").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let gap = dialog.from_dip_int(GAP);
    let text = StaticText::builder(&dialog)
        .with_label(&format!(
            "{} It holds no keys, passwords, messages or addresses, and nothing was sent anywhere. If you report the problem, attach the newest file whose name starts with crash, or use Help, Save a diagnostic report.",
            heimdall_core::crash::NOTICE
        ))
        .build();
    text.wrap(dialog.from_dip_int(420));
    sizer.add(&text, 0, SizerFlag::Expand | SizerFlag::All, gap);
    let row = BoxSizer::builder(Orientation::Horizontal).build();
    let open = Button::builder(&dialog)
        .with_label("&Open the log folder")
        .build();
    row.add(&open, 0, SizerFlag::All, gap / 2);
    let close = Button::builder(&dialog)
        .with_id(ID_CANCEL)
        .with_label("Close")
        .build();
    row.add(&close, 0, SizerFlag::All, gap / 2);
    sizer.add_sizer(&row, 0, SizerFlag::All, gap / 2);
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();
    {
        let app = app.clone();
        open.on_click(move |_| action(&app, ID_LOG_FOLDER));
    }
    close.set_default();
    close.set_focus();
    dialog.show_modal();
    dialog.destroy();
}

/// Shows the safety words to compare with a contact and asks whether
/// they match. A verified contact whose keys changed gets the new keys
/// accepted if they do.
fn safety_words_dialog(app: &Shared, contact: &str, words: &[heimdall_core::engine::SafetyRow]) {
    let frame = app.borrow().w.frame;
    let changed = app.borrow().keys_changed.iter().any(|c| c == contact);
    // Two rows, one for each account, the same and in the same order on
    // both sides.
    let rows: Vec<String> = words.iter().map(|row| row.line()).collect();
    app.borrow_mut().say(&format!(
        "Safety words with {contact}, in two rows. {}.",
        rows.join(". ")
    ));
    let words = rows.join("\n\n");
    let question = if changed {
        format!(
            "{contact}'s keys changed. Read both rows of words to {contact}, in person or by phone, and have them read theirs. You both see the same two rows, in the same order:\n\n{words}\n\nDo they match? Yes accepts the new keys and marks {contact} verified."
        )
    } else {
        format!(
            "Read both rows of words to {contact}, in person or by phone, and have them read theirs. You both see the same two rows, in the same order:\n\n{words}\n\nDo they match? Yes marks {contact} verified."
        )
    };
    let matched = confirm(&frame, &question, &format!("Verify {contact}"));
    let a = app.borrow();
    if matched {
        if changed {
            a.send(Command::AcceptKeys(contact.to_string()));
        }
        a.send(Command::SetVerified(contact.to_string(), true));
        drop(a);
        app.borrow_mut().keys_changed.retain(|c| c != contact);
    } else {
        a.send(Command::SetVerified(contact.to_string(), false));
        drop(a);
        app.borrow_mut().say(&format!(
            "The words did not match, so {contact} is not verified. If you expected them to match, someone may be in between."
        ));
    }
}

fn talk_key_name(code: i32) -> String {
    talk_key::check(code).unwrap_or_else(|_| "the talk key".into())
}

/// A conversation list's label: what is in it, and the talk key. The
/// screen reader reads it as the list's name.
fn list_label_text(tab: usize, code: i32) -> String {
    let what = if tab == CHANNELS {
        "Channels"
    } else {
        "Contacts"
    };
    format!("{what} (hold {} to talk)", talk_key_name(code))
}

/// Asks for a new talk key: the next key pressed, unless it is one the
/// screen reader or moving around needs. Escape cancels.
/// Listens for the global talk key, and registers the one saved, if any.
fn start_global_keys(app: &Shared) {
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    // Under Wayland, the desktop's portal, if a key was set through it.
    #[cfg(target_os = "linux")]
    if portal_key::wayland() {
        let mut a = app.borrow_mut();
        if a.config.read_bool("portal_talk_key", false) {
            a.start_portal(false);
        }
        return;
    }
    match GlobalHotKeyManager::new() {
        Ok(manager) => {
            GlobalHotKeyEvent::set_event_handler(Some(|event: GlobalHotKeyEvent| {
                let pressed = event.state == HotKeyState::Pressed;
                account::soon(move |app| with_app(app, move |a| a.global_key_event(pressed)));
            }));
            app.borrow_mut().global = Some(manager);
        }
        Err(e) => tracing::info!("no global keys here: {e}"),
    }
    let mut a = app.borrow_mut();
    let hotkey = a.config.read_string("global_talk_key", "");
    let name = a.config.read_string("global_talk_key_name", "");
    if !hotkey.is_empty() {
        a.set_global_key(Some(global_key::Chosen { hotkey, name }), false);
    }
}

/// Settings, Talking, Global talk key: the next key pressed with Control,
/// Alt or Windows (or F13 to F24, Pause or Scroll Lock alone), or Clear
/// for none.
fn choose_global_key(app: &Shared) {
    #[cfg(target_os = "linux")]
    if portal_key::wayland() {
        return choose_portal_key(app);
    }
    let (frame, current) = {
        let mut a = app.borrow_mut();
        // Let go while choosing, so pressing it again reaches the dialog.
        (a.w.frame, a.pause_global_key())
    };
    let now = match &current {
        Some(c) => format!("The global talk key is {}.", c.name),
        None => "There is no global talk key.".to_string(),
    };
    let dialog = Dialog::builder(&frame, "Global talk key").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let prompt = StaticText::builder(&dialog)
        .with_label(&format!(
            "{now} It talks from any app, even with Heimdall in the background. Press the key you want to hold, with Control, Alt or both, as in Control+Alt+T; or F13 to F24, Pause or Scroll Lock alone. Escape keeps it as it is."
        ))
        .build();
    let prompt_width = dialog.from_dip_int(360);
    prompt.wrap(prompt_width);
    let border = dialog.from_dip_int(12);
    sizer.add(&prompt, 0, SizerFlag::Expand | SizerFlag::All, border);
    let row = BoxSizer::builder(Orientation::Horizontal).build();
    // No underlined letters: Alt with a letter is a key to choose here.
    let clear = Button::builder(&dialog).with_label("No global key").build();
    let cancel = Button::builder(&dialog)
        .with_id(ID_CANCEL)
        .with_label("Cancel")
        .build();
    row.add(&clear, 0, SizerFlag::All, border / 2);
    row.add(&cancel, 0, SizerFlag::All, border / 2);
    sizer.add_sizer(&row, 0, SizerFlag::AlignRight | SizerFlag::All, border / 2);
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();

    // Some(None) is "no global key".
    let chosen = Rc::new(RefCell::new(None::<Option<global_key::Chosen>>));
    {
        let chosen = chosen.clone();
        clear.on_click(move |_| {
            *chosen.borrow_mut() = Some(None);
            dialog.end_modal(ID_OK);
        });
    }
    {
        let chosen = chosen.clone();
        let app = app.clone();
        dialog.on_char_hook(move |event| {
            let WindowEventData::Keyboard(key) = &event else {
                event.skip(true);
                return;
            };
            let Some(code) = key.get_key_code() else {
                event.skip(true);
                return;
            };
            let mods = global_key::Mods {
                ctrl: key.control_down(),
                alt: key.alt_down(),
                shift: key.shift_down(),
                win: false,
            };
            let plain = !mods.ctrl && !mods.alt;
            // Keys that work the dialog, and modifiers on their way to a
            // combination, pass.
            if talk_key::is_modifier(code)
                || (plain
                    && matches!(
                        code,
                        WXK_ESCAPE | WXK_TAB | WXK_SPACE | WXK_RETURN | WXK_NUMPAD_ENTER
                    ))
                || (mods.alt && !mods.ctrl && code == WXK_F4)
            {
                event.skip(true);
                return;
            }
            match global_key::choose(code, mods) {
                Ok(c) => {
                    *chosen.borrow_mut() = Some(Some(c));
                    dialog.end_modal(ID_OK);
                }
                Err(reason) => {
                    prompt.set_label(&format!("{reason} Press another, or Escape."));
                    prompt.wrap(prompt_width);
                    dialog.fit();
                    with_app(&app, move |a| a.answer(reason, false));
                }
            }
        });
    }
    cancel.set_focus();
    dialog.show_modal();
    dialog.destroy();
    let picked = chosen.borrow_mut().take();
    let mut a = app.borrow_mut();
    match picked {
        Some(new) => a.set_global_key(new, true),
        // Cancelled: the one there was, back.
        None => a.set_global_key(current, false),
    }
}

/// Settings, Talking, Global talk key under Wayland: the desktop sets
/// the key, so this asks it to, or takes the key away.
#[cfg(target_os = "linux")]
fn choose_portal_key(app: &Shared) {
    let (frame, now) = {
        let a = app.borrow();
        (a.w.frame, a.global_key_name())
    };
    let now = match &now {
        Some(name) => format!("The global talk key is {name}."),
        None => "There is no global talk key.".to_string(),
    };
    let dialog = Dialog::builder(&frame, "Global talk key").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let prompt = StaticText::builder(&dialog)
        .with_label(&format!(
            "{now} It talks from any app, even with Heimdall in the background. Under Wayland your desktop sets it: Set in the desktop asks it for the key, in a window of its own. If your desktop cannot, bind keys in its keyboard settings to run heimdall-cli talk on when pressed and heimdall-cli talk off when let go."
        ))
        .build();
    prompt.wrap(dialog.from_dip_int(360));
    let border = dialog.from_dip_int(12);
    sizer.add(&prompt, 0, SizerFlag::Expand | SizerFlag::All, border);
    let row = BoxSizer::builder(Orientation::Horizontal).build();
    let set = Button::builder(&dialog)
        .with_label("&Set in the desktop...")
        .build();
    let clear = Button::builder(&dialog)
        .with_label("&No global key")
        .build();
    let cancel = Button::builder(&dialog)
        .with_id(ID_CANCEL)
        .with_label("Cancel")
        .build();
    for b in [&set, &clear, &cancel] {
        row.add(b, 0, SizerFlag::All, border / 2);
    }
    sizer.add_sizer(&row, 0, SizerFlag::AlignRight | SizerFlag::All, border / 2);
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();
    let picked = Rc::new(RefCell::new(None::<bool>));
    {
        let picked = picked.clone();
        set.on_click(move |_| {
            *picked.borrow_mut() = Some(true);
            dialog.end_modal(ID_OK);
        });
    }
    {
        let picked = picked.clone();
        clear.on_click(move |_| {
            *picked.borrow_mut() = Some(false);
            dialog.end_modal(ID_OK);
        });
    }
    set.set_focus();
    dialog.show_modal();
    dialog.destroy();
    let picked = picked.borrow_mut().take();
    let mut a = app.borrow_mut();
    match picked {
        Some(true) if a.portal.is_some() && a.portal_name.is_some() => {
            a.portal_asked = true;
            if let Some(portal) = &a.portal {
                portal.configure();
            }
        }
        Some(true) => a.start_portal(true),
        Some(false) => {
            a.portal = None;
            a.portal_name = None;
            a.global_held = false;
            a.config.write_bool("portal_talk_key", false);
            a.config.flush(false);
            a.say("There is no global talk key now.");
        }
        None => {}
    }
}

fn choose_talk_key(app: &Shared) {
    let (frame, current) = {
        let a = app.borrow();
        (a.w.frame, a.talk_key)
    };
    let dialog = Dialog::builder(&frame, "Talk key").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let prompt = StaticText::builder(&dialog)
        .with_label(&format!(
            "The talk key is {}. Press the key you want to hold to talk instead, or Escape to keep it.",
            talk_key_name(current)
        ))
        .build();
    // Wrapped, so a long reason makes the dialog taller, not wider than
    // the screen.
    let prompt_width = dialog.from_dip_int(360);
    prompt.wrap(prompt_width);
    let border = dialog.from_dip_int(12);
    sizer.add(&prompt, 0, SizerFlag::Expand | SizerFlag::All, border);
    let cancel = Button::builder(&dialog)
        .with_id(ID_CANCEL)
        .with_label("Cancel")
        .build();
    sizer.add(
        &cancel,
        0,
        SizerFlag::AlignRight | SizerFlag::Left | SizerFlag::Right | SizerFlag::Bottom,
        border,
    );
    dialog.set_sizer_and_fit(sizer, true);
    dialog.centre();

    let chosen = Rc::new(std::cell::Cell::new(None));
    {
        let chosen = chosen.clone();
        let app = app.clone();
        dialog.on_char_hook(move |event| {
            let WindowEventData::Keyboard(key) = &event else {
                event.skip(true);
                return;
            };
            let Some(code) = key.get_key_code() else {
                event.skip(true);
                return;
            };
            let plain = !key.control_down() && !key.alt_down();
            // Keys that work the dialog: Escape, Tab, Alt+F4, and Space or
            // Enter on Cancel. A modifier alone, such as Control to quiet
            // the screen reader, is let through without a word.
            if code == WXK_ESCAPE
                || code == WXK_TAB
                || talk_key::is_modifier(code)
                || (key.alt_down() && code == WXK_F4)
                || (plain && matches!(code, WXK_SPACE | WXK_RETURN | WXK_NUMPAD_ENTER))
            {
                event.skip(true);
                return;
            }
            let result = talk_key::check(code).and_then(|name| {
                if key.control_down() || key.alt_down() {
                    Err("Control and Alt combinations cannot be the talk key. Press one key.")
                } else {
                    Ok(name)
                }
            });
            match result {
                Ok(_) => {
                    chosen.set(Some(code));
                    dialog.end_modal(ID_OK);
                }
                Err(reason) => {
                    prompt.set_label(&format!(
                        "{reason} Press another key, or Escape to keep it."
                    ));
                    prompt.wrap(prompt_width);
                    dialog.fit();
                    // Said even with announcements off: it answers a key press.
                    with_app(&app, move |a| {
                        let on = a.speech.enabled;
                        a.speech.enabled = true;
                        a.speech.say(reason);
                        a.speech.enabled = on;
                    });
                }
            }
        });
    }
    dialog.show_modal();
    dialog.destroy();

    let Some(code) = chosen.get() else {
        return;
    };
    let mut a = app.borrow_mut();
    a.talk_key = code;
    // The key is still down: its repeats must not start a turn. Its
    // release is only seen on the conversation page; Connected clears it
    // for a key chosen on the login page.
    a.key_held = a.logged_in();
    a.config.write_long("talk_key", code as i64);
    a.config.flush(false);
    for (tab, label) in a.w.list_labels.iter().enumerate() {
        label.set_label(&list_label_text(tab, code));
    }
    let name = talk_key_name(code);
    a.say(&format!("The talk key is now {name}."));
}

/// The history limits kept in the settings, or the usual ones.
fn saved_limits(config: &Config) -> heimdall_core::history::Limits {
    let usual = heimdall_core::history::Limits::default();
    let read = |key: &str, usual: u64| {
        u64::try_from(config.read_long(key, usual as i64))
            .ok()
            .filter(|n| *n > 0)
            .unwrap_or(usual)
    };
    heimdall_core::history::Limits {
        texts: read("history_messages", u64::from(usual.texts)) as u32,
        turns: read("history_turns", u64::from(usual.turns)) as u32,
        total_bytes: read("history_megabytes", usual.total_bytes >> 20) << 20,
    }
}

/// What the menu bar is built for: the options checked, and what this
/// account may do.
struct Menus<'a> {
    speak: bool,
    /// Talking goes to whoever talked last.
    reply_mode: bool,
    /// A server admin: the Admin menu.
    admin: bool,
    /// One of the server's owners: the Admin menu's Server items.
    owner: bool,
    /// The selected channel is one this device administers.
    channel_admin: bool,
    /// The selected channel is invite-only.
    channel_private: bool,
    /// The selected conversation is muted.
    muted: bool,
    /// The selected conversation's voices are muted.
    voice_muted: bool,
    /// The selected conversation is pinned here.
    pinned: bool,
    /// No voices play.
    deafened: bool,
    status: &'a Status,
}

/// Builds the menu bar. The Admin menu is only there for admins.
/// The menu bar. Admin items are there only for what this account may do:
/// the Admin menu for server admins, and the Channel menu's admin commands
/// when the selected channel is one this device administers.
fn build_menus(frame: &Frame, menus: Menus<'_>) {
    let Menus {
        speak,
        reply_mode,
        admin,
        owner,
        channel_admin,
        channel_private,
        muted,
        voice_muted,
        pinned,
        deafened,
        status,
    } = menus;
    let file = Menu::builder()
        .append_item(
            ID_ACCOUNT,
            "&Account...",
            "Your display name and status, invitations, password, security and devices: on every device",
        )
        .append_item(
            ID_SETTINGS,
            "&Settings...\tCtrl+,",
            "Talk key, speech, sounds, history, scripting and the log: on this computer",
        )
        .append_check_item(
            ID_SPEAK,
            "Spea&k announcements\tCtrl+Shift+S",
            "Speak events through the screen reader",
        )
        .append_separator()
        .append_item(
            ID_PASTE_LINK,
            "&Paste a link\tCtrl+Shift+K",
            "Open the Heimdall link on the clipboard: a channel, a login or an invitation",
        )
        .append_item(
            ID_PHONE_LOGIN,
            "Log in on a p&hone...",
            "A QR code your phone scans to log in as you",
        )
        .append_item(
            ID_LINK_DEVICE,
            "Link a &device...\tCtrl+Shift+L",
            "Give a new device your account's keys, with the code it shows",
        )
        .append_separator()
        .append_item(
            ID_LOG_OUT,
            "&Log out\tCtrl+L",
            "Log out, and stop staying logged in on this computer",
        )
        .append_item(ID_QUIT, "&Quit\tCtrl+Q", "Close Heimdall")
        .build();
    let talk = Menu::builder()
        .append_item(
            ID_TALK,
            "&Talk or stop talking\tCtrl+T",
            "Talk to the selected conversation, or whoever talked last in reply mode",
        )
        .append_item(
            ID_REPLY,
            "&Reply: talk to whoever talked last\tCtrl+R",
            "Talk to the conversation you last heard",
        )
        .append_check_item(
            ID_REPLY_MODE,
            "Reply &mode: the talk key talks to whoever talked last",
            "Talking goes to the conversation you last heard, or the selected one until someone talks",
        )
        .append_item(
            ID_ECHO,
            "Select &Echo test\tCtrl+E",
            "Select the Echo test contact",
        )
        .append_check_item(
            ID_SOLO,
            "&Solo: hear only the selected conversation\tCtrl+Shift+O",
            "Hear only the selected conversation; again to hear them all",
        )
        .append_check_item(
            ID_DEAFEN,
            "&Deafen: hear nobody\tCtrl+Shift+D",
            "No voices play, from anyone, until you turn it off; turns are still said",
        )
        .append_check_item(
            ID_VOX,
            "&Hands-free: talk when I speak\tCtrl+Shift+H",
            "VOX: your turn starts when you speak and ends once you stop",
        )
        .append_separator()
        .append_item(
            ID_MESSAGE,
            "Write a &message...\tCtrl+M",
            "Send a text message to the selected conversation",
        )
        .append_item(
            ID_NUDGE,
            "&Nudge\tCtrl+G",
            "Get the selected contact's attention, or a channel's for its admins",
        )
        .append_item(
            ID_PLAY_MISSED,
            "&Play missed turns\tCtrl+P",
            "Play what you missed in the selected conversation",
        )
        .append_item(
            ID_PLAY_AGAIN,
            "Play the last turn &again\tCtrl+Shift+P",
            "Play the last turn played again",
        )
        .append_item(
            ID_STOP_PLAYING,
            "Stop pla&ying\tCtrl+Shift+X",
            "Stop playing a turn",
        )
        .append_item(
            ID_READ_UNREAD,
            "&Read the newest unread message\tCtrl+Shift+R",
            "Read out the newest message not read out",
        )
        .build();
    let mut channel = Menu::builder().append_item(
        ID_CH_INFO,
        "Channel &info\tCtrl+I",
        "Admins, rules and bans of the selected channel",
    );
    channel = channel
        .append_item(
            ID_CH_INVITE,
            "Invite some&one...\tCtrl+Shift+I",
            "Invite a contact to the selected channel; they choose whether to join",
        )
        .append_item(
            ID_CH_LINK,
            "Copy invite &link",
            "Copy a link to the selected channel, to share",
        );
    if channel_admin {
        channel = channel
            .append_separator()
            .append_item(
                ID_CH_LIMIT,
                "Longest &turn...",
                "Admins: how long a turn may last in the selected channel",
            )
            .append_item(
                ID_CH_KICK,
                "&Kick someone...",
                "Admins: put someone out of the selected channel; they can come back",
            )
            .append_item(
                ID_CH_BAN,
                "&Ban someone...",
                "Admins: put someone out of the selected channel and keep them out",
            )
            .append_item(
                ID_CH_UNBAN,
                "&Unban someone...",
                "Admins: let someone back in",
            )
            .append_item(
                ID_CH_ADMIN,
                "Make someone an &admin...",
                "Admins: give someone admin rights in the selected channel",
            )
            .append_item(
                ID_CH_UNADMIN,
                "&Remove an admin...",
                "Admins: take someone's admin rights in the selected channel",
            )
            .append_item(
                ID_CH_KEEP,
                "How long &history is kept...",
                "Admins: how long the server keeps messages and voice",
            )
            .append_item(
                ID_CH_QUALITY,
                "Voice &quality...",
                "Admins: the lowest and highest quality members send voice at",
            )
            .append_item(
                ID_CH_WELCOME,
                "&Welcome message...",
                "Admins: what people joining are told",
            );
        channel = if channel_private {
            channel.append_item(
                ID_CH_PUBLIC,
                "Make &public...",
                "Admins: anyone can add the channel by its name; the server learns it",
            )
        } else {
            channel.append_item(
                ID_CH_PRIVATE,
                "Make in&vite-only...",
                "Admins: only those invited can join; members move to a new key",
            )
        };
    }
    let channel = channel.build();
    let lists = Menu::builder()
        .append_item(ID_NEW_CHANNEL, "&New channel...\tCtrl+N", "Make a channel")
        .append_item(
            ID_ADD_CHANNEL,
            "&Add channel...\tCtrl+Shift+A",
            "Add an existing channel to your list",
        )
        .append_item(
            ID_ADD_CONTACT,
            "Add &contact...\tCtrl+K",
            "Add a person to your contacts",
        )
        .append_item(
            ID_INVITATIONS,
            "&Invitations...\tCtrl+Shift+J",
            "Answer contact requests and invitations to channels",
        )
        .append_item(
            ID_REMOVE,
            "&Remove selected...\tCtrl+D",
            "Remove the selected conversation from your list",
        )
        .append_item(
            ID_VERIFY,
            "&Verify contact...\tCtrl+Shift+V",
            "Compare safety words with the selected contact",
        )
        .append_item(
            ID_KEEP,
            "How long the server &keeps history...",
            "How long the server keeps the selected contact's messages and voice",
        )
        .append_item(
            ID_CLEAR_HISTORY,
            "Clear &history...",
            "Delete what this computer kept of the selected conversation",
        )
        .append_separator()
        .append_item(
            ID_WHO,
            "&Who is online\tCtrl+W",
            "Who is online in the selected channel",
        )
        .append_item(
            ID_WHO_HEARS,
            "Who can h&ear\tCtrl+Shift+W",
            "Everyone who can hear the selected conversation, from its encryption, verified or not",
        )
        .append_check_item(
            ID_MUTE,
            "&Mute\tCtrl+Shift+U",
            "The selected conversation's messages and nudges make no sound and are not spoken",
        )
        .append_check_item(
            ID_MUTE_VOICE,
            "Mute v&oice",
            "The selected conversation's voices do not play: a contact's nowhere, a channel's there",
        )
        .append_check_item(
            ID_PIN,
            "Pi&n to the top\tCtrl+Shift+T",
            "Keep the selected conversation at the top of the list",
        )
        .append_item(
            ID_CONVERSATION_SWITCHES,
            "Conversation settin&gs...",
            "The selected conversation's pin, mute, voice, volume, and whether its messages are read out, on every device or this one",
        )
        .append_item(ID_CLEAR, "C&lear activity log", "Empty the activity log")
        .build();
    let status_menu = Menu::builder()
        .append_check_item(
            ID_AVAILABLE,
            "&Available\tCtrl+1",
            "Show your contacts you are available",
        )
        .append_check_item(ID_AWAY, "A&way\tCtrl+2", "Show your contacts you are away")
        .append_check_item(
            ID_BUSY,
            "&Busy, do not disturb\tCtrl+3",
            "Show your contacts you are busy",
        )
        .append_check_item(
            ID_INVISIBLE,
            "&Invisible\tCtrl+4",
            settings::INVISIBLE_HIDES,
        )
        .append_separator()
        .append_item(
            ID_AWAY_WHEN_IDLE,
            "Away when &idle...",
            "Show as away when nobody has used this computer for a while",
        )
        .append_item(
            ID_STATUS_MESSAGE,
            "Status &message...\tCtrl+Shift+M",
            "A short message for your contacts",
        )
        .build();
    let help = Menu::builder()
        .append_item(ID_KEYS, "&Keys\tF1", "List the keys")
        .append_item(
            ID_MOTD,
            "&Message of the day",
            "Say the server's message of the day again",
        )
        .append_separator()
        .append_item(
            ID_REPORT,
            "Save a diagnostic &report...",
            "Save the version, settings and recent logs to a file you choose, to attach to a bug report. Nothing is sent anywhere",
        )
        .append_item(
            ID_LOG_FOLDER,
            "Open the log &folder",
            "The folder with the diagnostic log and crash reports",
        )
        .append_separator()
        .append_item(
            ID_ABOUT,
            "&About Heimdall",
            "Which version and build of Heimdall this is",
        )
        .build();
    let mut bar = MenuBar::builder()
        .append(file, "&File")
        .append(talk, "&Talk")
        .append(lists, "&Conversations")
        .append(channel, "Cha&nnel")
        .append(status_menu, "&Status");
    if admin {
        // Accounts, then what everyone is told, then (for owners) the
        // server itself, then the web page.
        let mut admin_menu = Menu::builder()
            .append_item(
                ID_ADMIN_SIGNUPS,
                "Sign-up &requests...",
                "Approve or turn away people asking for an account",
            )
            .append_item(
                ID_ADMIN_BOTS,
                "&Bot requests...",
                "Read what each bot does, and approve it or turn it down",
            )
            .append_item(
                ID_ADMIN_ACCOUNTS,
                "&Accounts...",
                "Disable or enable accounts",
            )
            .append_item(
                ID_SERVER_INVITE,
                "&Invite someone to this server...",
                "A link that lets someone sign up, even when sign-ups are closed",
            )
            .append_separator()
            .append_item(
                ID_ADMIN_ANNOUNCE,
                "Send an a&nnouncement...",
                "A message to everyone on the server",
            )
            .append_item(
                ID_ADMIN_MOTD,
                "&Message of the day...",
                "Shown to everyone when they next log in, and again when it changes",
            );
        if owner {
            admin_menu = admin_menu
                .append_separator()
                .append_item(
                    ID_ADMIN_SETTINGS,
                    "&Server settings...",
                    "The server's name, who may sign up, the longest turn, history kept, invitations and announcements",
                )
                .append_item(
                    ID_ADMIN_ADMINS,
                    "A&dmins...",
                    "Make accounts admins, or take their admin rights",
                )
                .append_item(
                    ID_ADMIN_RESTART,
                    "Plan a res&tart...",
                    "Restart the server later, telling everyone now and as it comes closer",
                );
        }
        let admin_menu = admin_menu
            .append_separator()
            .append_item(
                ID_ADMIN_PAGE,
                "Open the admin &page",
                "The admin page, in the browser",
            )
            .build();
        bar = bar.append(admin_menu, "A&dmin");
    }
    let bar = bar.append(help, "&Help").build();
    frame.set_menu_bar(bar);
    if let Some(bar) = frame.get_menu_bar() {
        bar.check_item(ID_SPEAK, speak);
        bar.check_item(ID_MUTE, muted);
        bar.check_item(ID_MUTE_VOICE, voice_muted);
        bar.check_item(ID_PIN, pinned);
        bar.check_item(ID_DEAFEN, deafened);
        bar.check_item(ID_VOX, heimdall_core::audio_settings::get().vox);
        bar.check_item(ID_REPLY_MODE, reply_mode);
    }
    check_status(frame, status);
}

fn check_status(frame: &Frame, status: &Status) {
    if let Some(bar) = frame.get_menu_bar() {
        bar.check_item(ID_AVAILABLE, status.availability == Availability::Available);
        bar.check_item(ID_AWAY, status.availability == Availability::Away);
        bar.check_item(ID_BUSY, status.availability == Availability::Busy);
        bar.check_item(ID_INVISIBLE, status.availability == Availability::Invisible);
    }
}

/// Stops talking when the talk key is let go on `control`, or when focus
/// leaves it while the key is held (tabbing away, switching windows), so
/// the microphone is never left on.
///
/// These events can come from inside another handler that has the app
/// borrowed, as when it moves the focus; the stop then waits until the
/// app is free, but is never lost.
fn release_talk_on<W: WindowEvents>(control: &W, app: &Shared) {
    let up = app.clone();
    control.on_key_up(move |event| {
        if let WindowEventData::Keyboard(key) = &event
            && let Some(code) = key.get_key_code()
        {
            match up.try_borrow().map(|a| a.talk_key) {
                Ok(talk_key) if talk_key == code => {
                    with_app(&up, App::release_held);
                    return;
                }
                Ok(_) => {}
                Err(_) => later(move |a| {
                    if a.talk_key == code {
                        a.release_held();
                    }
                }),
            }
        }
        event.skip(true);
    });
    let lost = app.clone();
    control.on_kill_focus(move |event| {
        with_app(&lost, App::release_held);
        event.skip(true);
    });
}

/// Adds a label and then its control, so screen readers pair them.
fn labelled<W: WxWidget>(
    panel: &Panel,
    sizer: &BoxSizer,
    label: &str,
    make: impl FnOnce(&Panel) -> W,
    grow: i32,
) -> W {
    let gap = panel.from_dip_int(GAP);
    let text = StaticText::builder(panel).with_label(label).build();
    sizer.add(
        &text,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let control = make(panel);
    sizer.add(&control, grow, SizerFlag::Expand | SizerFlag::All, gap);
    control
}

/// The app's settings: `settings.ini` in its data folder, with keys and
/// logs (beside the program for a portable copy).
fn settings() -> Config {
    let Some(dir) = links::data_dir() else {
        return Config::new("Heimdall", None, None, None, ConfigStyle::empty());
    };
    let _ = links::create_private_dir(&dir);
    let file = dir.join("settings.ini");
    // Earlier versions kept them in wxWidgets' default place.
    if links::portable_dir().is_none() && !file.exists() {
        let old = if cfg!(windows) {
            std::env::var_os("APPDATA").map(|d| std::path::PathBuf::from(d).join("Heimdall.ini"))
        } else {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".Heimdall"))
        };
        if let Some(old) = old.filter(|o| o.is_file()) {
            let _ = std::fs::rename(old, &file);
        }
    }
    Config::new(
        "Heimdall",
        None,
        Some(&file.to_string_lossy()),
        None,
        ConfigStyle::USE_LOCAL_FILE,
    )
}

/// A `heimdall:` link from the command line, as when the system opens one
/// from the web or a mail: a login link, an invitation or a channel link.
fn link_argument() -> Option<String> {
    link_in_args(std::env::args().skip(1))
}

/// The first argument that is a `heimdall:` link, in any case.
fn link_in_args(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.find(|a| {
        a.trim_start()
            .get(..9)
            .is_some_and(|scheme| scheme.eq_ignore_ascii_case("heimdall:"))
    })
}

/// Help, About Heimdall: the version, and the build for bug reports.
fn about_text() -> String {
    format!(
        "Heimdall {}\n\nPush-to-talk, end-to-end encrypted.\n\nBuild: {}\n\nA bug report should name this build; Help, Save a diagnostic report includes it.",
        heimdall_core::VERSION,
        heimdall_core::BUILD_INFO,
    )
}

/// What `heimdall -V` or `heimdall --version` prints, as the terminal
/// clients do: the version, or the build in full. `None` for anything else.
fn version_argument(mut args: impl Iterator<Item = String>) -> Option<String> {
    args.find_map(|a| match a.trim() {
        "-V" => Some(format!("heimdall {}", heimdall_core::VERSION)),
        "--version" => Some(format!("heimdall {}", heimdall_core::BUILD_INFO)),
        _ => None,
    })
}

/// Whether the app was started only to close the copy already running.
fn wants_quit(mut args: impl Iterator<Item = String>) -> bool {
    args.any(|a| a.trim().eq_ignore_ascii_case(QUIT_ARGUMENT))
}

/// Stops a close that may be stopped, saying whether it was. Windows
/// shutting down cannot be.
fn veto_close(event: &WindowEventData) -> bool {
    let can = match event {
        WindowEventData::General(e) => e.can_veto(),
        WindowEventData::Session(e) => e.can_veto(),
        _ => false,
    };
    if can {
        match event {
            WindowEventData::General(e) => e.veto(),
            WindowEventData::Session(e) => e.veto(),
            _ => {}
        }
    }
    can
}

/// Brings the window back: from the notification area, minimised, or
/// behind other windows.
pub(crate) fn show_window(app: &Shared) {
    let frame = app.borrow().w.frame;
    if frame.is_iconized() {
        frame.iconize(false);
    }
    frame.show(true);
    frame.raise();
    with_app(app, |a| {
        if a.hidden {
            a.hidden = false;
            #[cfg(any(windows, target_os = "linux"))]
            a.tray_changed();
        }
    });
}

/// Handles a message from another copy of the app, or a link the app was
/// started with: any Heimdall link, or a request to come to the front.
fn incoming(app: &Shared, text: &str) {
    let frame = app.borrow().w.frame;
    if text == IPC_QUIT {
        // As File, Quit: a talk turn ends with the session, and the
        // saved login is kept.
        app.borrow_mut().quitting = true;
        frame.close(false);
        return;
    }
    show_window(app);
    if text == IPC_SHOW || text.is_empty() {
        return;
    }
    account::open_link(app, text, true);
}

/// Logs in with a login link, once the user says yes knowing whose it is
/// and where it goes; ends any session first.
fn confirm_login_link(app: &Shared, link: LoginLink) {
    let frame = app.borrow().w.frame;
    let host = match links::link_server_host(&link.server, &link.address) {
        Ok(host) => host,
        Err(why) => {
            app.borrow_mut()
                .say(&format!("Did not use the login link. {why}"));
            return;
        }
    };
    let (busy, current, remember, saved_server) = {
        let a = app.borrow();
        let saved_server = a
            .config
            .read_string("connected_address", "")
            .eq_ignore_ascii_case(&link.address)
            .then(|| a.config.read_string("connected_server", ""))
            .and_then(|s| links::link_server_host(&s, &link.address).ok());
        (
            a.engine.is_some(),
            a.address.clone(),
            a.w.remember.is_checked(),
            saved_server,
        )
    };
    // Any web page can open a link: never log in from one, or switch
    // accounts, without the user saying yes, knowing where it goes.
    let mut question = format!(
        "Log in as {} on the server at {host}, from a login link?\n\n\
Say yes only if you just asked for this link on your own account page.",
        link.address
    );
    if busy {
        let who = if current.is_empty() {
            "the login in progress".to_string()
        } else {
            current
        };
        question += &format!("\n\nThis ends {who}.");
    }
    if remember && links::saved_token(&link.address).is_some() {
        question += &format!(
            "\n\nThis computer already stays logged in as {}{}. Logging in from the link replaces that.",
            link.address,
            match saved_server {
                Some(s) if s != host => format!(", on the server at {s}"),
                _ => String::new(),
            }
        );
    }
    if !confirm(&frame, &question, "Login link") {
        app.borrow_mut().say("Did not use the login link.");
        return;
    }
    let mut a = app.borrow_mut();
    // The old session's Closed event is dropped as stale, so clear up
    // after it here.
    if a.engine.is_some() {
        a.reset_session();
    }
    a.w.username.set_focus();
    a.login_link(link);
}

fn main() {
    // Printed for scripts and bug reports, without opening a window.
    if let Some(version) = version_argument(std::env::args().skip(1)) {
        println!("{version}");
        return;
    }
    SystemOptions::set_option_by_int("msw.no-manifest-check", 1);
    let _ = wxdragon::main(|_| {
        // One copy per user. A second copy (say, opened by a link)
        // hands its link to the first and quits.
        let mut checker = SingleInstanceChecker::new(&links::instance_name(), None);
        let quit = wants_quit(std::env::args().skip(1));
        if let Some(checker) = &checker
            && checker.is_another_running()
        {
            let message = if quit {
                IPC_QUIT.to_string()
            } else {
                link_argument().unwrap_or_else(|| IPC_SHOW.to_string())
            };
            if let Some(conn) =
                IPCClient::new().make_connection("localhost", &links::ipc_service(), IPC_TOPIC)
            {
                conn.execute_string(&message);
            }
            std::process::exit(0);
        }
        // Asked to close the running copy, and none runs: nothing to do,
        // and certainly not to start one.
        if quit {
            std::process::exit(0);
        }
        // A login link or an invitation works like a password: this copy
        // would run on with it on its command line, for any program
        // listing processes to read. It starts another without it, and
        // hands it over as a second copy does.
        if let Some(link) = link_argument().filter(|l| links::holds_secret_link(l))
            && let Ok(exe) = std::env::current_exe()
        {
            // Let go of, so the new copy is the first.
            drop(checker.take());
            if std::process::Command::new(exe).spawn().is_ok() {
                for _ in 0..300 {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                    if let Some(conn) = IPCClient::new().make_connection(
                        "localhost",
                        &links::ipc_service(),
                        IPC_TOPIC,
                    ) {
                        conn.execute_string(&link);
                        break;
                    }
                }
                std::process::exit(0);
            }
            checker = SingleInstanceChecker::new(&links::instance_name(), None);
        }
        if let Some(checker) = checker {
            Box::leak(Box::new(checker));
        }
        // Make heimdall:// links (logins, invitations, channels) open this
        // app. Harmless if it fails.
        let _ = links::register_scheme();
        notifications::register();

        let config = settings();
        // Logging everything is for one session: normal again now.
        let level = logs::Level::from_name(&config.read_string("log_level", "normal"));
        if level != level.at_start() {
            config.write_string("log_level", level.at_start().name());
            config.flush(false);
        }
        logs::init(level.at_start());
        heimdall_core::crash::install("Heimdall");
        // A crash report newer than the last one told of: said once the
        // window is up.
        let crashed = heimdall_core::crash::unseen();
        let speak = config.read_bool("speak", Speech::screen_reader_running());
        let sound_problems = sounds::restore();
        let talk_key = talk_key::from_saved(config.read_long("talk_key", talk_key::DEFAULT as i64));

        let frame = Frame::builder().with_title("Heimdall").build();
        // Sizes are in device-independent pixels, so the window keeps its
        // proportions at any display scaling.
        // Never bigger than the screen, as at 200% on a small display.
        let mut size = frame.from_dip(Size::new(880, 680));
        let mut min = frame.from_dip(Size::new(480, 520));
        if let Some(area) = Display::from_window(&frame).map(|d| d.client_area()) {
            size.width = size.width.min(area.width);
            size.height = size.height.min(area.height);
            min.width = min.width.min(area.width);
            min.height = min.height.min(area.height);
        }
        frame.set_size(size);
        frame.set_min_size(min);
        wxdragon::app::set_top_window(&frame);
        let status_bar = frame.create_status_bar(2, STATUS_BAR_STYLE, ID_ANY as i32, "status");
        status_bar.set_status_widths(&[-3, -2]);
        frame.set_status_text("Not logged in", 0);
        let read_messages = config.read_bool("read_messages", true);
        let notifications = config.read_bool("notifications", true);
        let say_listeners = config.read_bool("say_listeners", true);
        let reply_mode = config.read_bool("reply_mode", false);
        let tray_settings = TraySettings {
            close: config.read_bool("tray_close", false),
            minimize: config.read_bool("tray_minimize", false),
            start: config.read_bool("tray_start", false),
        };
        let talk_mode = talk_key::Mode::from_saved(&config.read_string("talk_mode", ""));
        let tap_timer = Timer::new(&frame);
        let idle_timer = Timer::new(&frame);
        let history_limits = saved_limits(&config);
        let control_socket = config.read_bool("control_socket", true);
        build_menus(
            &frame,
            Menus {
                speak,
                reply_mode,
                admin: false,
                owner: false,
                channel_admin: false,
                channel_private: false,
                muted: false,
                voice_muted: false,
                pinned: false,
                deafened: heimdall_core::audio_settings::get().deafened,
                status: &Status::default(),
            },
        );

        let book = SimpleBook::builder(&frame).build();
        let gap = frame.from_dip_int(GAP);

        // Login page: a form of comfortable width, centred. Controls are
        // made in reading order, each label just before its control, so
        // screen readers pair them and Tab follows the same order.
        let login_page = Panel::builder(&book).build();
        let ls = BoxSizer::builder(Orientation::Vertical).build();
        let heading = StaticText::builder(&login_page)
            .with_label("Log in to Heimdall")
            .build();
        if let Some(mut font) = heading.get_font() {
            font.make_bold();
            font.set_point_size(font.get_point_size() * 3 / 2);
            heading.set_font(&font);
        }
        ls.add(&heading, 0, SizerFlag::All, gap);
        let field_width = frame.from_dip(Size::new(LOGIN_WIDTH, -1));
        let username = labelled(
            &login_page,
            &ls,
            "&Address, like kim@example.org",
            |p| TextCtrl::builder(p).with_size(field_width).build(),
            0,
        );
        username.set_value(&config.read_string("username", ""));
        let password = labelled(
            &login_page,
            &ls,
            "&Password",
            |p| {
                TextCtrl::builder(p)
                    .with_size(field_width)
                    .with_style(TextCtrlStyle::Password | TextCtrlStyle::ProcessEnter)
                    .build()
            },
            0,
        );
        let server = labelled(
            &login_page,
            &ls,
            "Ser&ver, only if it cannot be found from your address",
            |p| TextCtrl::builder(p).with_size(field_width).build(),
            0,
        );
        server.set_value(&config.read_string("server", ""));
        let remember = CheckBox::builder(&login_page)
            .with_label("Stay logged in on this compute&r")
            .build();
        remember.set_value(config.read_bool("remember", true));
        ls.add(&remember, 0, SizerFlag::All, gap);
        let login_button = Button::builder(&login_page).with_label("&Log in").build();
        login_button.set_default();
        let browser_button = Button::builder(&login_page)
            .with_label("Log in with your &browser...")
            .build();
        let login_row = BoxSizer::builder(Orientation::Horizontal).build();
        login_row.add(&login_button, 0, SizerFlag::Right, gap);
        login_row.add(&browser_button, 0, SizerFlag::empty(), 0);
        ls.add_sizer(&login_row, 0, SizerFlag::All, gap);
        let signup_button = Button::builder(&login_page)
            .with_label("Create a ne&w account...")
            .build();
        ls.add(&signup_button, 0, SizerFlag::All, gap);
        let login_status = StaticText::builder(&login_page).with_label("").build();
        ls.add(&login_status, 0, SizerFlag::Expand | SizerFlag::All, gap);
        // Centred across, and a little above the middle down.
        let across = BoxSizer::builder(Orientation::Horizontal).build();
        across.add_stretch_spacer(1);
        across.add_sizer(&ls, 0, SizerFlag::Expand | SizerFlag::All, gap);
        across.add_stretch_spacer(1);
        let down = BoxSizer::builder(Orientation::Vertical).build();
        down.add_stretch_spacer(1);
        down.add_sizer(&across, 0, SizerFlag::Expand, 0);
        down.add_stretch_spacer(2);
        login_page.set_sizer(down, true);

        // Conversation page: conversations beside the history of the one
        // selected, the buttons, then the activity log. Made in that order
        // too, so Tab goes list, history, buttons, log, as before.
        let main_page = Panel::builder(&book).build();
        let ms = BoxSizer::builder(Orientation::Vertical).build();
        let lists = BoxSizer::builder(Orientation::Horizontal).build();
        let left = BoxSizer::builder(Orientation::Vertical).build();
        let list_label = StaticText::builder(&main_page)
            .with_label("Con&versations")
            .build();
        left.add(
            &list_label,
            0,
            SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
            gap,
        );
        // A tab for channels and one for contacts; Ctrl+Tab moves
        // between them.
        let tabs = Notebook::builder(&main_page).build();
        let pages = [CHANNELS, CONTACTS].map(|tab| {
            let panel = Panel::builder(&tabs).build();
            let sizer = BoxSizer::builder(Orientation::Vertical).build();
            // Made just before its list, so the screen reader names the
            // list with it.
            let label = StaticText::builder(&panel)
                .with_label(&list_label_text(tab, talk_key))
                .build();
            sizer.add(
                &label,
                0,
                SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
                gap / 2,
            );
            let list = ListBox::builder(&panel).build();
            sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::Top, gap / 2);
            // What each tab's own buttons do, under its list. They wrap
            // onto another row when the window is narrow.
            let row = WrapSizer::builder(Orientation::Horizontal).build();
            let defs: &[(&str, i32)] = if tab == CHANNELS {
                &[
                    ("New channel...", ID_NEW_CHANNEL),
                    ("Add channel...", ID_ADD_CHANNEL),
                    ("Invite someone...", ID_CH_INVITE),
                    ("Remove channel", ID_REMOVE),
                ]
            } else {
                &[
                    ("Add contact...", ID_ADD_CONTACT),
                    ("Invitations...", ID_INVITATIONS),
                    ("Who is online", ID_WHO),
                    ("Remove contact", ID_REMOVE),
                ]
            };
            let buttons: Vec<(Button, i32)> = defs
                .iter()
                .map(|&(label, id)| {
                    let b = Button::builder(&panel).with_label(label).build();
                    row.add(&b, 0, SizerFlag::All, gap / 2);
                    (b, id)
                })
                .collect();
            sizer.add_sizer(&row, 0, SizerFlag::Expand, 0);
            panel.set_sizer(sizer, true);
            let name = if tab == CHANNELS {
                "Channels"
            } else {
                "Contacts"
            };
            tabs.add_page(&panel, name, tab == CHANNELS, None);
            (label, list, buttons)
        });
        let [
            (channels_label, channels_list, channel_buttons),
            (contacts_label, contacts_list, contact_buttons),
        ] = pages;
        let list_labels = [channels_label, contacts_label];
        let conversation_lists = [channels_list, contacts_list];
        left.add(&tabs, 1, SizerFlag::Expand | SizerFlag::All, gap);
        let right = BoxSizer::builder(Orientation::Vertical).build();
        let history = labelled(
            &main_page,
            &right,
            "Histor&y of the selected conversation",
            |p| ListBox::builder(p).build(),
            1,
        );
        // What to do in the selected conversation, under its history.
        // They wrap onto a second row when the window is narrow or the
        // text is large, instead of being cut off.
        let buttons = WrapSizer::builder(Orientation::Horizontal).build();
        let button = |label: &str, id: i32| {
            let b = Button::builder(&main_page).with_label(label).build();
            buttons.add(&b, 0, SizerFlag::All, gap / 2);
            (b, id)
        };
        let talk_button = button("Talk", ID_TALK);
        // Talk is the main thing to do here: bold, and set apart.
        if let Some(mut font) = talk_button.0.get_font() {
            font.make_bold();
            talk_button.0.set_font(&font);
        }
        buttons.add_spacer(gap);
        let mut others = vec![
            button("Message...", ID_MESSAGE),
            button("Nudge", ID_NUDGE),
            button("Conversation settings...", ID_CONVERSATION_SWITCHES),
        ];
        others.extend(channel_buttons);
        others.extend(contact_buttons);
        right.add_sizer(
            &buttons,
            0,
            SizerFlag::Expand | SizerFlag::Left | SizerFlag::Right,
            gap / 2,
        );
        lists.add_sizer(&left, 2, SizerFlag::Expand, 0);
        lists.add_sizer(&right, 3, SizerFlag::Expand, 0);
        ms.add_sizer(&lists, 3, SizerFlag::Expand | SizerFlag::Top, gap / 2);
        let activity = labelled(
            &main_page,
            &ms,
            "&Activity",
            |p| {
                TextCtrl::builder(p)
                    .with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly)
                    .build()
            },
            1,
        );
        main_page.set_sizer(ms, true);

        book.add_page(&login_page, "Log in", true, None);
        book.add_page(&main_page, "Conversations", false, None);

        let (events_tx, events_rx) = mpsc::channel();
        let w = Widgets {
            frame,
            book,
            server,
            username,
            password,
            remember,
            login_button,
            login_status,
            login_page,
            list_labels,
            tabs,
            lists: conversation_lists,
            history,
            talk_button: talk_button.0,
            activity,
        };
        let app: Shared = Rc::new(RefCell::new(App {
            w,
            config,
            speech: Speech::new(speak),
            engine: None,
            session: 0,
            events_tx,
            items: [Vec::new(), Vec::new()],
            talking: false,
            engine_talking: false,
            talk_scripted: false,
            talk_to: None,
            solo: false,
            key_held: false,
            talk_key,
            talk_mode,
            latch: talk_key::Latch::default(),
            tap_timer,
            idle_timer,
            idle: false,
            address: String::new(),
            server_url: String::new(),
            web: true,
            admin: None,
            server_name: None,
            owner: false,
            phone_login_asked: false,
            channel_admin: false,
            channel_private: false,
            invitations: Vec::new(),
            deafened: heimdall_core::audio_settings::get().deafened,
            sort: heimdall_proto::SortOrder::default(),
            sort_here: None,
            contact_requests: Vec::new(),
            auto_join: false,
            status: Status::default(),
            new_token: None,
            reconnecting: false,
            saved_login: None,
            keys_changed: Vec::new(),
            link_login: false,
            history_of: None,
            history: Vec::new(),
            unread: std::collections::HashMap::new(),
            missed: std::collections::HashMap::new(),
            last_unread: None,
            solo_on: None,
            read_messages,
            notifications,
            active: true,
            say_listeners,
            reply_mode,
            last_heard: None,
            history_limits,
            display_name: String::new(),
            control_socket,
            control: control::Hub::new(),
            control_busy_said: false,
            signup: None,
            signup_failed: None,
            pending_link: None,
            browser_busy: false,
            browser_temporary: false,
            devices_view: None,
            invites_view: None,
            quitting: false,
            tray_settings,
            #[cfg(any(windows, target_os = "linux"))]
            tray: None,
            hidden: false,
            global: None,
            global_key: None,
            global_held: false,
            talk_global: false,
            told_selected: None,
            #[cfg(target_os = "linux")]
            portal: None,
            portal_name: None,
            #[cfg(target_os = "linux")]
            portal_asked: false,
        }));
        APP.with(|a| *a.borrow_mut() = Rc::downgrade(&app));
        start_global_keys(&app);
        #[cfg(any(windows, target_os = "linux"))]
        app.borrow_mut().tray_changed();
        // Minimising goes to the notification area, with that setting on.
        {
            let app = app.clone();
            frame.on_size(move |event| {
                if frame.is_iconized() {
                    with_app(&app, |a| {
                        if a.tray_settings.minimize && !a.hidden {
                            a.hide_to_tray();
                        }
                    });
                }
                event.skip(true);
            });
        }
        {
            let app = app.clone();
            app.clone()
                .borrow()
                .tap_timer
                .on_tick(move |_| with_app(&app, App::tap_over));
        }
        {
            let app = app.clone();
            let a = app.clone();
            let a = a.borrow();
            a.idle_timer
                .on_tick(move |_| with_app(&app, App::check_idle));
            a.idle_timer.start(IDLE_CHECK_MS, false);
        }
        for problem in sound_problems {
            app.borrow_mut().say(&problem);
        }

        // Engine events and links from other copies, on the UI thread.
        let (links_tx, links_rx) = mpsc::channel::<String>();
        {
            let app = app.clone();
            PUMP.with(|p| {
                *p.borrow_mut() = Some(Box::new(move || {
                    while let Ok((session, event)) = events_rx.try_recv() {
                        if session != app.borrow().session {
                            continue;
                        }
                        let dialog = app.borrow_mut().handle(event);
                        match dialog {
                            Some(Event::SafetyWords { contact, words }) => {
                                safety_words_dialog(&app, &contact, &words)
                            }
                            Some(Event::NeedsLink { code }) => needs_link_dialog(&app, &code),
                            Some(Event::RecoveryKey { words }) => {
                                account::recovery_key_dialog(&app, &words)
                            }
                            Some(Event::Closed(_)) => account::signup_again(&app),
                            _ => {}
                        }
                    }
                    while let Ok(text) = links_rx.try_recv() {
                        incoming(&app, &text);
                    }
                }))
            });
        }

        // A link the app was started with goes through the pump too, so
        // its question is asked once the window is up.
        let start_link = links_tx.clone();

        // Listen for other copies of the app.
        let service = links::ipc_service();
        if !cfg!(windows) {
            // A socket left over from a crash would block the new one.
            let _ = std::fs::remove_file(&service);
        }
        let ipc = IPCServer::new(move |topic| {
            if topic != IPC_TOPIC {
                return None;
            }
            let tx = links_tx.clone();
            Some(
                IPCConnection::builder()
                    .on_execute(move |_topic, data, format| {
                        let _ = tx.send(ipc_text(data, format));
                        wake_pump();
                        true
                    })
                    .build(),
            )
        });
        if ipc.create(&service) {
            Box::leak(Box::new(ipc));
        }

        // The Channel menu follows the selection: admin commands only for
        // a channel this device administers.
        for list in conversation_lists {
            let changed = app.clone();
            list.on_selection_changed(move |_| {
                if let Ok(mut a) = changed.try_borrow_mut() {
                    a.selection_changed();
                }
            });
            list.on_mouse_right_up(|_| account::soon(conversation_menu));
            release_talk_on(&list, &app);
        }
        // Another tab is another selected conversation: its history and
        // menus follow.
        {
            let app = app.clone();
            tabs.on_page_changed(move |_| with_app(&app, App::selection_changed));
        }
        release_talk_on(&tabs, &app);

        // The mouse does what the keys do: a double-click in the history
        // list is Enter, and a right-click on either list opens the menu
        // of what is selected in it (the list box cannot say which row
        // is under the pointer, so the click itself selects nothing).
        history.on_item_double_clicked(|_| account::soon(|app| action(app, ID_H_PLAY)));
        history.on_mouse_right_up(|_| account::soon(history_menu));

        // Logging in.
        let on_login = {
            let app = app.clone();
            move || app.borrow_mut().login()
        };
        {
            let go = on_login.clone();
            login_button.on_click(move |_| go());
        }
        password.on_text_enter(move |_| on_login());
        {
            let app = app.clone();
            browser_button.on_click(move |_| account::browser_login(&app));
        }
        {
            let app = app.clone();
            signup_button.on_click(move |_| {
                let server = app.borrow().w.server.get_value().trim().to_string();
                let form = account::SignupForm {
                    server,
                    ..account::SignupForm::default()
                };
                account::signup_dialog(&app, form, None);
            });
        }
        // A link pasted where the address goes is opened, not kept in the
        // box: a login link asks to log in, an invitation opens Create an
        // account, a channel link is added once logged in.
        username.on_text_changed(move |_| {
            let text = username.get_value();
            if account::pasted_link(&text) {
                username.change_value("");
                account::soon(move |app| account::open_link(app, &text, false));
            }
        });

        // Menus and buttons.
        {
            let app = app.clone();
            frame.on_menu(move |event| action(&app, event.get_id()));
        }
        for (b, id) in std::iter::once(talk_button).chain(others.iter().cloned()) {
            let app = app.clone();
            b.on_click(move |_| action(&app, id));
        }

        // Hold the talk key (backtick unless changed) anywhere on the
        // conversation page to talk. Key presses reach the frame's char
        // hook first, whatever has focus.
        {
            let app = app.clone();
            frame.on_char_hook(move |event| {
                let WindowEventData::Keyboard(key) = &event else {
                    event.skip(true);
                    return;
                };
                let code = key.get_key_code();
                let Ok(mut a) = app.try_borrow_mut() else {
                    event.skip(true);
                    return;
                };
                // Alt and F10 hand the keyboard to the menu bar, which
                // keeps the talk key's release from us.
                if a.key_held && matches!(code, Some(WXK_ALT | WXK_MENU | WXK_F10)) {
                    a.stop_talking_because("the menu bar took the keyboard.");
                }
                if code == Some(a.talk_key)
                    && !key.control_down()
                    && !key.alt_down()
                    && a.logged_in()
                {
                    if !a.key_held {
                        a.talk_key_down();
                    }
                    return; // swallow key repeat while held
                }
                // The conversation list's menu: the Applications key or
                // Shift+F10.
                if a.w.lists.iter().any(|l| l.has_focus())
                    && (code == Some(WXK_WINDOWS_MENU)
                        || (code == Some(WXK_F10) && key.shift_down()))
                {
                    drop(a);
                    account::soon(conversation_menu);
                    return;
                }
                // The history list's own keys: Enter plays or replies,
                // Escape stops, the Applications key or Shift+F10 opens
                // its menu.
                if a.w.history.has_focus() {
                    let menu_key = code == Some(WXK_WINDOWS_MENU)
                        || (code == Some(WXK_F10) && key.shift_down());
                    if menu_key || code == Some(WXK_RETURN) {
                        drop(a);
                        account::soon(move |app| {
                            if menu_key {
                                history_menu(app)
                            } else {
                                action(app, ID_H_PLAY)
                            }
                        });
                        return;
                    }
                    if code == Some(WXK_ESCAPE) {
                        a.send(Command::StopPlaying);
                        return;
                    }
                    // Control+O: to the message a reply answers.
                    if code == Some('O' as i32)
                        && key.control_down()
                        && !key.shift_down()
                        && !key.alt_down()
                    {
                        a.go_to_original();
                        return;
                    }
                }
                drop(a);
                event.skip(true);
            });
        }
        // The microphone never stays on behind the user's back: switching
        // to another window, minimising, or a dialog opening ends any
        // turn, Ctrl+T's too. Opening a menu ends a held one, since the
        // menu keeps the key's release from us.
        {
            let app = app.clone();
            frame.on_activate(move |event| {
                if let WindowEventData::Activate(data) = &event {
                    let active = data.is_active();
                    with_app(&app, move |a| {
                        a.active = active;
                        if !active {
                            a.stop_talking_because("the window lost focus.");
                        }
                    });
                }
                event.skip(true);
            });
        }
        {
            let app = app.clone();
            frame.on_menu_opened(move |event| {
                with_app(&app, |a| {
                    if a.key_held {
                        a.stop_talking_because("the menu opened.");
                    }
                });
                event.skip(true);
            });
        }
        // Key releases only go to the focused control, so every control on
        // the page listens for them.
        release_talk_on(&history, &app);
        release_talk_on(&activity, &app);
        release_talk_on(&main_page, &app);
        release_talk_on(&book, &app);
        release_talk_on(&frame, &app);
        for (b, _) in std::iter::once(talk_button).chain(others.iter().cloned()) {
            release_talk_on(&b, &app);
        }

        {
            let app = app.clone();
            frame.on_close(move |event| {
                // Closing keeps a saved login; only Log out forgets it.
                {
                    let mut a = app.borrow_mut();
                    // Alt+F4 or the close button, with that setting on:
                    // to the notification area instead. File, Quit, and
                    // Windows shutting down, still quit.
                    if cfg!(any(windows, target_os = "linux"))
                        && !a.quitting
                        && a.tray_settings.close
                        && veto_close(&event)
                    {
                        // Vetoed.
                        a.hide_to_tray();
                        return;
                    }
                    a.give_back_browser_login();
                    a.engine = None;
                    a.global = None;
                    // The icon would keep the app running.
                    #[cfg(any(windows, target_os = "linux"))]
                    if let Some(icon) = a.tray.take() {
                        icon.remove_icon();
                        icon.destroy();
                    }
                }
                PUMP.with(|p| {
                    if let Ok(mut p) = p.try_borrow_mut() {
                        p.take();
                    }
                });
                event.skip(true);
            });
        }

        let fs = BoxSizer::builder(Orientation::Vertical).build();
        fs.add(&book, 1, SizerFlag::Expand, 0);
        frame.set_sizer(fs, true);
        frame.centre();
        frame.show(true);

        // Log in by itself where possible: a link we were opened with,
        // once the user says yes to it, or the login saved last time.
        let link = link_argument();
        if link.is_some() || !app.borrow_mut().login_saved() {
            if username.get_value().is_empty() {
                username.set_focus();
            } else {
                password.set_focus();
            }
        } else if app.borrow().tray_settings.start {
            // Logging in by itself, with nothing to ask: out of the way.
            app.borrow_mut().hide_to_tray();
        }
        if let Some(link) = link {
            let _ = start_link.send(link);
            wake_pump();
        }
        if crashed.is_some() {
            // Once the window is up and the pump runs.
            account::soon(crash_dialog);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16(text: &str) -> Vec<u8> {
        text.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    fn ipc_text_from_windows_is_utf16() {
        let link = "heimdall://login?address=kim%40example.org&token=abc";
        let mut data = utf16(link);
        data.extend([0, 0]);
        assert_eq!(ipc_text(&data, IPCFormat::UnicodeText), link);
        assert_eq!(ipc_text(&utf16("show"), IPCFormat::UnicodeText), "show");
        assert_eq!(
            ipc_text(&utf16("Bjørn ✓"), IPCFormat::UnicodeText),
            "Bjørn ✓"
        );
        // An odd last byte is dropped, not a panic.
        assert_eq!(ipc_text(&[b's', 0, b'h'], IPCFormat::UnicodeText), "s");
    }

    #[test]
    fn the_installer_can_ask_the_running_copy_to_close() {
        let version = |list: &[&str]| version_argument(list.iter().map(|a| a.to_string()));
        assert_eq!(
            version(&["-V"]),
            Some(format!("heimdall {}", heimdall_core::VERSION))
        );
        assert!(version(&["--version"]).unwrap().contains(", commit "));
        assert_eq!(version(&["heimdall://x"]), None);
        let args = |list: &[&str]| wants_quit(list.iter().map(|a| a.to_string()));
        assert!(args(&["--quit"]));
        assert!(args(&["--QUIT "]));
        assert!(!args(&[]));
        assert!(!args(&["heimdall://channel/heimdall.test/quit"]));
    }

    #[test]
    fn every_kind_of_link_is_taken_from_the_command_line() {
        let args = |list: &[&str]| link_in_args(list.iter().map(|a| a.to_string()));
        for link in [
            "heimdall://login?address=kim%40heimdall.test&token=abc",
            "heimdall://invite?domain=heimdall.test&code=abcdefghijklmnop",
            "heimdall://channel/heimdall.test/Book%20club",
            "HEIMDALL://channel/heimdall.test/x",
        ] {
            assert_eq!(args(&["--flag", link]).as_deref(), Some(link));
        }
        assert_eq!(args(&[]), None);
        assert_eq!(args(&["--flag", "https://example.org"]), None);
    }

    #[test]
    fn ipc_text_elsewhere_is_utf8() {
        assert_eq!(ipc_text(b"show\0", IPCFormat::Utf8Text), "show");
        assert_eq!(ipc_text(b" show \0\0junk", IPCFormat::Text), "show");
        assert_eq!(ipc_text("Bjørn".as_bytes(), IPCFormat::Utf8Text), "Bjørn");
        assert_eq!(ipc_text(&[], IPCFormat::UnicodeText), "");
    }
}
