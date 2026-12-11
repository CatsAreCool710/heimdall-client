//! What the terminal UI shows, and how keys and the engine's events change
//! it. Nothing here touches the terminal, the engine or the disk: keys and
//! events go in, and [`Action`]s come out for the program to carry out. So
//! it can be tested anywhere.

use std::collections::HashSet;
use std::time::Instant;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use heimdall_core::commands::{self, Context, Input, Item};
use heimdall_core::control;
use heimdall_core::engine::{
    self, Command, ContactRequestInfo, Event, InvitationInfo, LoginLink, Refusal, TalkMode,
    describe_status, printable,
};
use heimdall_core::history::{HistoryItem, ItemKind};
use heimdall_core::links::{self, HeimdallLink};
use heimdall_core::logs::Level;
use heimdall_core::talk_latch::{Do, Latch, Mode};
use heimdall_proto::{AdminRequest, ClientMessage, DeviceInfo, Status, Target, is_echo};

/// Lines kept in the activity log.
pub const LOG_KEPT: usize = 2000;
/// Typed commands kept for Up and Down on the command line.
const TYPED_KEPT: usize = 100;

/// Said when working the Heimdall running elsewhere, for what only that
/// program does.
const ONLY_WHERE_RUNNING: &str = "This works the Heimdall already running on this computer. Linking devices, new keys, recovery, changing the password and logging out other devices are done there. For Heimdall running in the background, stop it (systemctl --user stop heimdall.socket heimdall.service), then start heimdall-tui again.";
/// How far Page Up and Page Down move in a list.
pub const PAGE: usize = 10;

/// The keys, for the help pane. The commands follow them.
pub const KEYS: &str = "\
Keys: Tab and Shift+Tab move between the conversation list, the history, the activity log and the command line.
In a list, the Up and Down arrows, Home, End, Page Up and Page Down move. In the conversation list, a letter moves to the next conversation starting with it.
Enter on a conversation chooses it: talking goes there, and its history is shown.
Enter on a voice turn in the history plays it; on a message, it starts a reply to that message on the command line (history reply and its number; type your answer after it). Control+O on a reply goes to the message it answers.
F1 talks to the chosen conversation. In a terminal that says when a key is let go (kitty, foot, WezTerm, Ghostty, Alacritty), hold it to talk and let go to stop; tap it twice quickly to keep talking, and press again to stop. In other terminals, and with Control+T, press to start and again to stop.
F2 goes to the command line. Up and Down there bring back commands typed before. Enter on an empty command line starts or stops talking, as F1 does.
Escape stops playback, or closes this help or the settings. F12 shows or hides this help. F9 shows or hides the settings: Up and Down move, and Enter on one puts settings set and its name on the command line, to type its new value.
F8 deafens you, so nobody's voice plays, and again hears everyone.
F7 turns hands-free on or off: your turn starts when you speak and ends once you stop.
F10, Control+Q or Control+C quits.
The status line at the top says whether you are connected, your status, whether you are talking, and invitations waiting.";

/// Which part of the screen keys go to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    History,
    Log,
    Command,
    Help,
    Settings,
}

impl Focus {
    /// Tab's order.
    const ORDER: [Focus; 4] = [Focus::List, Focus::History, Focus::Log, Focus::Command];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    Login,
    Main,
}

/// A line of text being typed, and where the cursor is in it, in
/// characters.
#[derive(Debug, Default, Clone)]
pub struct Field {
    pub text: String,
    pub cursor: usize,
}

impl Field {
    fn byte(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(i, _)| i)
    }

    fn len(&self) -> usize {
        self.text.chars().count()
    }

    /// The text before the cursor, to place the cursor after it.
    pub fn before_cursor(&self) -> &str {
        &self.text[..self.byte(self.cursor)]
    }

    pub fn set(&mut self, text: &str) {
        self.text = text.to_string();
        self.cursor = self.len();
    }

    fn take(&mut self) -> String {
        self.cursor = 0;
        std::mem::take(&mut self.text)
    }

    fn insert(&mut self, text: &str) {
        let at = self.byte(self.cursor);
        self.text.insert_str(at, text);
        self.cursor += text.chars().count();
    }

    /// Keys that edit a line. True if the key was one of them.
    fn edit(&mut self, key: &KeyEvent) -> bool {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Char('u') if ctrl => {
                self.text.clear();
                self.cursor = 0;
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = self.len(),
            KeyCode::Char(c) if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.insert(c.encode_utf8(&mut [0; 4]));
            }
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Delete if self.cursor < self.len() => {
                let at = self.byte(self.cursor);
                self.text.remove(at);
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(self.len()),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = self.len(),
            KeyCode::Backspace | KeyCode::Delete => {}
            _ => return false,
        }
        true
    }
}

/// Where a list's selection is, and its first row shown (kept between
/// draws, so the list does not jump about).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Pane {
    pub selected: usize,
    pub top: usize,
}

impl Pane {
    /// Moves the selection by a key. True if the key was one of them.
    fn navigate(&mut self, key: &KeyEvent, len: usize) -> bool {
        let last = len.saturating_sub(1);
        self.selected = match key.code {
            KeyCode::Up => self.selected.saturating_sub(1),
            KeyCode::Down => self.selected + 1,
            KeyCode::PageUp => self.selected.saturating_sub(PAGE),
            KeyCode::PageDown => self.selected + PAGE,
            KeyCode::Home => 0,
            KeyCode::End => last,
            _ => return false,
        }
        .min(last);
        true
    }

    fn at_end(&self, len: usize) -> bool {
        len == 0 || self.selected + 1 >= len
    }
}

/// What the login screen is for.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LoginMode {
    #[default]
    LogIn,
    /// Making a new account.
    SignUp,
    /// Logging in on the server's web page, from any device, with a code
    /// shown here: waiting for the approval.
    Browser,
}

/// A line of the login screen.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum LoginField {
    #[default]
    Address,
    Password,
    /// The password again, signing up.
    Again,
    /// An invitation's code or link, signing up.
    Invite,
    /// For the admins who approve new accounts.
    Note,
}

impl LoginField {
    /// What the line says before what is typed.
    pub fn label(self) -> &'static str {
        match self {
            LoginField::Address => "Address: ",
            LoginField::Password => "Password: ",
            LoginField::Again => "Password again: ",
            LoginField::Invite => "Invitation, if you have one: ",
            LoginField::Note => "Note for the admins, if you like: ",
        }
    }

    /// Shown as stars.
    pub fn hidden(self) -> bool {
        matches!(
            self,
            LoginField::Password | LoginField::Again | LoginField::Invite
        )
    }
}

/// The login screen.
#[derive(Debug, Default)]
pub struct LoginForm {
    pub mode: LoginMode,
    /// The line typing goes to.
    pub field: LoginField,
    pub address: Field,
    pub password: Field,
    pub again: Field,
    pub invite: Field,
    pub note: Field,
    /// From an invitation link: the domain a bare name is on, and the
    /// server to connect to, if it said.
    pub domain: Option<String>,
    pub server: Option<String>,
    /// A login link pasted at the address, used if Enter is pressed.
    pub link: Option<LoginLink>,
    /// A channel from a link pasted here, added once logged in.
    pub join_after: Option<String>,
    /// Why we are here, or what to do.
    pub message: Vec<String>,
}

impl LoginForm {
    /// The lines there are to type in, top to bottom.
    pub fn fields(&self) -> &'static [LoginField] {
        match self.mode {
            LoginMode::LogIn => &[LoginField::Address, LoginField::Password],
            LoginMode::SignUp => &[
                LoginField::Address,
                LoginField::Password,
                LoginField::Again,
                LoginField::Invite,
                LoginField::Note,
            ],
            LoginMode::Browser => &[LoginField::Address],
        }
    }

    pub fn text(&self, field: LoginField) -> &Field {
        match field {
            LoginField::Address => &self.address,
            LoginField::Password => &self.password,
            LoginField::Again => &self.again,
            LoginField::Invite => &self.invite,
            LoginField::Note => &self.note,
        }
    }

    fn text_mut(&mut self, field: LoginField) -> &mut Field {
        match field {
            LoginField::Address => &mut self.address,
            LoginField::Password => &mut self.password,
            LoginField::Again => &mut self.again,
            LoginField::Invite => &mut self.invite,
            LoginField::Note => &mut self.note,
        }
    }

    /// Whether a line shows as stars: a hidden one, or the address while
    /// it holds a login link or an invitation.
    pub fn shown_hidden(&self, field: LoginField) -> bool {
        field.hidden() || links::holds_secret_link(&self.text(field).text)
    }

    /// Moves to the next line, or back, round the ends.
    fn step(&mut self, forward: bool) {
        let fields = self.fields();
        let at = fields.iter().position(|f| *f == self.field).unwrap_or(0);
        let next = if forward {
            (at + 1) % fields.len()
        } else {
            (at + fields.len() - 1) % fields.len()
        };
        self.field = fields[next];
    }

    /// Typing goes to the password: the address is there to log in with.
    pub fn on_password(&self) -> bool {
        self.field == LoginField::Password
    }

    /// Back to logging in with a password, on the address or the password.
    pub fn log_in_mode(&mut self) {
        self.mode = LoginMode::LogIn;
        self.field = if self.address.text.contains('@') {
            LoginField::Password
        } else {
            LoginField::Address
        };
    }

    /// What a sign-up made of: forgotten once in, or on leaving it.
    fn forget_signup(&mut self) {
        for field in [&mut self.again, &mut self.invite, &mut self.note] {
            field.take();
        }
        self.domain = None;
        self.server = None;
    }
}

/// Said on the login screen when a sign-up starts.
const SIGNUP_HELP: &str = "Signing up for a new account. Type the address to make, the password twice, and if you have one, the invitation's code or link. Enter goes on to the next line; on the last, it signs up.";

/// Answers typed on the command line that are not shown, one after
/// another.
pub enum Hidden {
    /// account password: the current one, then the new one twice.
    OldPassword,
    NewPassword {
        old: String,
    },
    NewAgain {
        old: String,
        new: String,
    },
    /// account paste.
    Link,
    /// A login asks for a second-factor code.
    SecondFactor,
}

impl std::fmt::Debug for Hidden {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Never what was typed.
        f.write_str(match self {
            Hidden::OldPassword => "OldPassword",
            Hidden::NewPassword { .. } => "NewPassword",
            Hidden::NewAgain { .. } => "NewAgain",
            Hidden::Link => "Link",
            Hidden::SecondFactor => "SecondFactor",
        })
    }
}

/// A question waiting for the user to type yes, or a hidden answer.
#[derive(Debug)]
pub enum Pending {
    Command(Box<Command>),
    Logout,
    Hidden(Hidden),
}

/// What to do with a link given to account paste: add a channel, or say
/// what the link is for.
#[derive(Debug, PartialEq)]
pub enum Pasted {
    Join(String),
    Say(String),
}

/// The address for a new account: as typed, or a bare name on the domain
/// of the invitation. Says what is wrong otherwise.
pub fn complete_address(text: &str, domain: Option<&str>) -> Result<String, String> {
    let text = text.trim();
    let address = match domain {
        Some(domain) if !text.is_empty() && !text.contains('@') => format!("{text}@{domain}"),
        _ => text.to_string(),
    };
    let good = !address.contains(|c: char| c.is_whitespace() || c == ':' || c == '/')
        && address.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && !domain.is_empty() && !domain.contains('@')
        });
    if !good {
        return Err(match domain {
            Some(domain) => {
                format!("Type a name for your new account, or a full address ending in @{domain}.")
            }
            None => "Type the address to make, such as name@example.org.".to_string(),
        });
    }
    if let Some(domain) = domain
        && address
            .rsplit_once('@')
            .is_some_and(|(_, d)| !d.eq_ignore_ascii_case(domain))
    {
        return Err(format!(
            "The invitation is for {domain}, so the address must end in @{domain}."
        ));
    }
    Ok(address)
}

pub fn pasted(text: &str) -> Pasted {
    let Some(link) = links::parse_link(text) else {
        return Pasted::Say("That is not a Heimdall link this version can read.".into());
    };
    let what = link.describe();
    match link {
        HeimdallLink::Channel(c) => Pasted::Join(c.to_string()),
        HeimdallLink::Login(_) => Pasted::Say(format!(
            "That is {what}. To log in with it, type account logout, which forgets this computer's login and keys for the account used now, then paste it at the address on the login screen."
        )),
        HeimdallLink::Invite(_) => Pasted::Say(format!(
            "That is {what}. It is for someone new to sign up: give it to them, to open in the Heimdall app or to paste on heimdall-tui's sign-up screen."
        )),
    }
}

/// What the program is to do, for a key or a line typed.
#[derive(Debug)]
pub enum Action {
    /// To the engine, or the program running it.
    Engine(Command),
    /// Log in. Without a password: with the saved login if there is one,
    /// else ask for the password.
    Login {
        address: String,
        password: Option<String>,
    },
    /// Log in with a login link pasted.
    LoginLink(LoginLink),
    /// A quick tap of F1 was let go: call [`Model::tap_over`] after
    /// the double-tap wait, in case a second tap keeps talking on.
    TapWait,
    /// Make an account, then log in.
    Signup {
        address: String,
        password: String,
        invite: Option<String>,
        note: String,
        /// Where to connect, from an invitation link.
        server: Option<String>,
    },
    /// Start logging in on the server's web page.
    BrowserStart {
        address: String,
    },
    /// Logging in through the web page is left.
    BrowserCancel,
    /// Connect again after the session ended.
    Relogin,
    /// Log out for good: ask first if this computer keeps a login.
    AskLogout,
    /// Log out for good, as the user said yes.
    Logout,
    Log(Level),
    /// Save a diagnostic report to this file (`settings report FILE`).
    Report(String),
    /// The sounds command, with what followed it.
    Sounds(String),
    /// Keep this computer's settings.
    KeepSettings(heimdall_core::settings::Values),
    Quit,
}

/// Everything on the screen, and the session's state behind it.
pub struct Model {
    pub screen: Screen,
    pub login: LoginForm,
    pub focus: Focus,
    /// Where focus goes back to when help closes.
    before_help: Focus,
    /// No colours or bold: only characters.
    pub plain: bool,

    pub items: Vec<Item>,
    pub list: Pane,
    /// The conversation F1 talks to.
    pub current: Option<Target>,
    /// The conversation whose history is shown, and its items.
    pub history_of: Option<Target>,
    pub history: Vec<HistoryItem>,
    pub history_pane: Pane,
    /// The message Enter in the history started a reply to: its number in
    /// the list then, and its id, so the reply still answers it if the
    /// list changed before the reply was sent.
    reply_mark: Option<(usize, i64)>,
    pub log: Vec<String>,
    pub log_pane: Pane,
    pub help_pane: Pane,
    pub settings_pane: Pane,
    /// What the settings are: this computer's from where they are kept,
    /// the account's as the engine last said.
    pub settings: heimdall_core::settings::Values,
    pub input: Field,
    typed: Vec<String>,
    /// Which typed command Up brought back.
    recall: Option<usize>,
    pub pending: Option<Pending>,

    /// Turns waiting to be played, per conversation.
    pub missed: Vec<(Target, u32)>,
    /// Talking, as far as this program knows: set at once on a press.
    pub talking: bool,
    /// Talking, as the engine last said, and where.
    pub engine_talking: bool,
    pub talk_to: Option<Target>,
    /// Talking as the engine last told it, for `talk status`.
    pub talk: commands::TalkState,
    /// The terminal says when a key is let go (the kitty keyboard
    /// protocol): F1 is held to talk, and a double tap keeps talking.
    pub releases: bool,
    latch: Latch,
    pub connected: bool,
    /// The connection is down and the engine is getting it back. Still
    /// `connected`: commands go to the engine, which says so.
    pub reconnecting: bool,
    /// Got in during this session: a later close is a disconnect, not a
    /// failed login.
    pub ever_connected: bool,
    /// Working another program's engine through the control socket.
    pub attached: bool,
    pub address: String,
    pub own_status: Option<Status>,
    pub admin: bool,
    pub invitations: Vec<InvitationInfo>,
    /// People who added us, waiting for an answer.
    pub contact_requests: Vec<ContactRequestInfo>,
    /// No voices play on this computer.
    pub deafened: bool,
    /// Hands-free (VOX) is on.
    pub vox: bool,
    pub auto_join: bool,
    /// The login was turned down.
    pub refused: bool,
    /// Leaving, or logged out: no hint to log in again.
    pub quitting: bool,
    show_admin: bool,
    pending_seen: HashSet<String>,
    lists_seen: bool,
    /// The account's devices, as last listed: for account forget-device N.
    pub devices: Vec<DeviceInfo>,
    /// Show the devices, or the server invitations, when they come: they
    /// were asked for here.
    show_devices: bool,
    show_invites: bool,
    /// The account just signed up for waits for an admin's approval.
    signup_pending: bool,
}

impl Model {
    pub fn new(plain: bool) -> Model {
        Model {
            screen: Screen::Login,
            login: LoginForm::default(),
            focus: Focus::List,
            before_help: Focus::List,
            plain,
            items: Vec::new(),
            list: Pane::default(),
            current: None,
            history_of: None,
            history: Vec::new(),
            history_pane: Pane::default(),
            reply_mark: None,
            log: Vec::new(),
            log_pane: Pane::default(),
            help_pane: Pane::default(),
            settings_pane: Pane::default(),
            settings: heimdall_core::settings::Values::default(),
            input: Field::default(),
            typed: Vec::new(),
            recall: None,
            pending: None,
            missed: Vec::new(),
            talking: false,
            engine_talking: false,
            talk_to: None,
            talk: commands::TalkState::default(),
            releases: false,
            latch: Latch::default(),
            connected: false,
            reconnecting: false,
            ever_connected: false,
            attached: false,
            address: String::new(),
            own_status: None,
            admin: false,
            invitations: Vec::new(),
            contact_requests: Vec::new(),
            deafened: false,
            vox: false,
            auto_join: false,
            refused: false,
            quitting: false,
            show_admin: false,
            pending_seen: HashSet::new(),
            lists_seen: false,
            devices: Vec::new(),
            show_devices: false,
            show_invites: false,
            signup_pending: false,
        }
    }

    /// A new session starts, on the main screen: what the last one knew
    /// goes, the activity log stays.
    pub fn new_session(&mut self, attached: bool) {
        let log = std::mem::take(&mut self.log);
        let typed = std::mem::take(&mut self.typed);
        let login = std::mem::take(&mut self.login);
        *self = Model {
            log,
            typed,
            login,
            attached,
            screen: Screen::Main,
            ..Model::new(self.plain)
        };
        self.log_pane.selected = self.log.len().saturating_sub(1);
        // Passwords are not kept once used; a sign-up turned down keeps
        // the rest, to try again.
        self.login.password.take();
        self.login.again.take();
        self.login.link = None;
        self.login.message.clear();
    }

    /// Back to the login screen, saying why.
    pub fn show_login(&mut self, message: &str) {
        self.screen = Screen::Login;
        self.connected = false;
        self.talking = false;
        self.login.message = printable(message).lines().map(str::to_string).collect();
        if self.login.mode == LoginMode::SignUp {
            self.login.field = LoginField::Address;
        } else {
            self.login.log_in_mode();
        }
    }

    /// The address has no saved login: ask for the password.
    pub fn need_password(&mut self, address: &str) {
        self.screen = Screen::Login;
        self.login.address.set(address);
        self.login.log_in_mode();
        self.login.field = LoginField::Password;
        self.login.message = vec![format!(
            "Type the password for {} and press Enter.",
            printable(address)
        )];
    }

    /// Adds to the activity log. Text from the server or other people may
    /// hold control characters that would move the cursor or recolour the
    /// terminal: they are taken out.
    pub fn say(&mut self, text: impl AsRef<str>) {
        let follow = self.log_pane.at_end(self.log.len());
        for line in printable(text.as_ref()).lines() {
            self.log.push(line.to_string());
        }
        if self.log.len() > LOG_KEPT {
            let gone = self.log.len() - LOG_KEPT;
            self.log.drain(..gone);
            self.log_pane.selected = self.log_pane.selected.saturating_sub(gone);
            self.log_pane.top = self.log_pane.top.saturating_sub(gone);
        }
        if follow {
            self.log_pane.selected = self.log.len().saturating_sub(1);
        }
    }

    /// The help pane's paragraphs: the keys, then the commands this user
    /// may use.
    pub fn help_lines(&self) -> Vec<String> {
        let channel_admin = self
            .items
            .iter()
            .any(|i| matches!(i, Item::Channel(c) if c.admin));
        KEYS.lines()
            .map(str::to_string)
            .chain(
                commands::help(self.admin, channel_admin)
                    .lines()
                    .map(|l| l.trim().to_string()),
            )
            .collect()
    }

    /// The settings pane's rows: each setting, its value, whose it is
    /// and what it does.
    pub fn settings_lines(&self) -> Vec<String> {
        self.settings.list().lines().map(printable).collect()
    }

    fn toggle_settings(&mut self) {
        if self.focus == Focus::Settings {
            self.focus = self.before_help;
        } else {
            if self.focus != Focus::Help {
                self.before_help = self.focus;
            }
            self.focus = Focus::Settings;
        }
    }

    /// Enter on a setting: its `settings set` line, to finish typing.
    fn settings_enter(&mut self) {
        let Some(setting) = heimdall_core::settings::SETTINGS.get(self.settings_pane.selected)
        else {
            return;
        };
        self.input.set(&format!("settings set {} ", setting.name));
        self.focus = Focus::Command;
    }

    /// A `settings` line.
    fn settings_ask(&mut self, ask: heimdall_core::settings::Ask) -> Vec<Action> {
        use heimdall_core::settings::{Ask, Change};
        match ask {
            Ask::List => {
                if self.focus != Focus::Settings {
                    self.toggle_settings();
                }
                Vec::new()
            }
            Ask::Get(name) => {
                match self.settings.get(&name) {
                    Ok(value) => self.say(format!("{} = {value}.", name.trim().to_lowercase())),
                    Err(e) => self.say(e),
                }
                Vec::new()
            }
            Ask::Set(name, value) => match self.settings.set(&name, &value) {
                Err(e) => {
                    self.say(e);
                    Vec::new()
                }
                Ok(Change::Engine(command)) => self.engine_command(command),
                Ok(Change::Local(command)) => {
                    let shown = self.settings.get(&name).unwrap_or_default();
                    self.say(format!("{} = {shown}.", name.trim().to_lowercase()));
                    let mut out = vec![Action::KeepSettings(self.settings.clone())];
                    if let Some(command) = command
                        && self.connected
                    {
                        out.push(Action::Engine(command));
                    }
                    out
                }
                Ok(Change::Sounds(pack)) => vec![Action::Sounds(pack)],
                Ok(Change::Log(level)) => vec![Action::Log(level)],
            },
            Ask::Report(file) => vec![Action::Report(file)],
        }
    }

    /// Whether a live message in `conversation` is shown in the log: not
    /// when it is muted or set not to be read aloud.
    fn shows_live(&self, conversation: &Target) -> bool {
        self.items
            .iter()
            .find(|i| &i.target() == conversation)
            .is_none_or(|i| match i {
                Item::Channel(c) => !c.muted && c.read_aloud != Some(false),
                Item::Contact(c) => !c.muted && c.read_aloud != Some(false),
            })
    }

    /// A row of the conversation list.
    pub fn item_label(&self, item: &Item) -> String {
        let target = item.target();
        let mut label = printable(&item.label());
        if let Some((_, n)) = self.missed.iter().find(|(t, _)| *t == target) {
            label.push_str(&format!(", {n} missed"));
        }
        if self.current.as_ref() == Some(&target) {
            label.push_str(", chosen");
        }
        label
    }

    /// The status line.
    pub fn status_line(&self) -> String {
        let mut parts = Vec::new();
        parts.push(match (self.connected, self.attached) {
            (_, _) if self.reconnecting => {
                let address = if self.address.is_empty() {
                    self.login.address.text.trim()
                } else {
                    &self.address
                };
                format!("Not connected, reconnecting as {}", printable(address))
            }
            (true, _) => format!("Connected as {}", printable(&self.address)),
            (false, true) => "Not connected, attached to another Heimdall".to_string(),
            (false, false) => "Not connected".to_string(),
        });
        if let Some(status) = &self.own_status {
            parts.push(format!("status {}", printable(&describe_status(status))));
        }
        // Where the turn goes, once the engine says; else the choice.
        let to = if self.talking {
            self.talk_to.as_ref().or(self.current.as_ref())
        } else {
            self.current.as_ref()
        }
        .map(|t| printable(engine::target_name(t)));
        parts.push(match (self.talking, &to) {
            (true, Some(to)) => format!("talking to {to}"),
            (true, None) => "talking".to_string(),
            (false, Some(to)) => format!("not talking, {to} chosen"),
            (false, None) => "not talking, no conversation chosen".to_string(),
        });
        match self.invitations.len() {
            0 => {}
            1 => parts.push("1 invitation waiting".to_string()),
            n => parts.push(format!("{n} invitations waiting")),
        }
        if self.vox {
            parts.push("hands-free".to_string());
        }
        if self.deafened {
            parts.push("deafened".to_string());
        }
        match self.contact_requests.len() {
            0 => {}
            1 => parts.push("1 contact request".to_string()),
            n => parts.push(format!("{n} contact requests")),
        }
        let missed: u32 = self.missed.iter().map(|(_, n)| n).sum();
        match missed {
            0 => {}
            1 => parts.push("1 missed turn".to_string()),
            n => parts.push(format!("{n} missed turns")),
        }
        parts.join(". ") + "."
    }

    /// The prompt before the command line.
    pub fn prompt(&self) -> &'static str {
        match &self.pending {
            Some(Pending::Hidden(Hidden::OldPassword)) => "Current password, not shown: ",
            Some(Pending::Hidden(Hidden::NewPassword { .. })) => "New password, not shown: ",
            Some(Pending::Hidden(Hidden::NewAgain { .. })) => "New password again: ",
            Some(Pending::Hidden(Hidden::Link)) => "Paste the link, not shown: ",
            Some(Pending::Hidden(Hidden::SecondFactor)) => "Code, not shown: ",
            Some(_) => "Type yes to go ahead: ",
            None => "Command: ",
        }
    }

    /// Whether the command line shows as stars: a hidden answer is being
    /// typed, or the line holds a login link or an invitation.
    pub fn hides_input(&self) -> bool {
        matches!(self.pending, Some(Pending::Hidden(_)))
            || links::holds_secret_link(&self.input.text)
    }

    // --- keys ---------------------------------------------------------------

    pub fn key(&mut self, key: KeyEvent) -> Vec<Action> {
        if key.code == KeyCode::F(1) && self.releases && self.screen == Screen::Main {
            return match key.kind {
                KeyEventKind::Press => self.f1_down(),
                KeyEventKind::Release => self.f1_up(),
                KeyEventKind::Repeat => Vec::new(),
            };
        }
        if key.kind == KeyEventKind::Release {
            return Vec::new();
        }
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if key.code == KeyCode::F(10) || (ctrl && matches!(key.code, KeyCode::Char('q' | 'c'))) {
            return vec![Action::Quit];
        }
        match self.screen {
            Screen::Login => self.login_key(key),
            Screen::Main => self.main_key(key),
        }
    }

    fn login_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let back = key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
        match key.code {
            KeyCode::Tab | KeyCode::BackTab => self.login.step(!back),
            KeyCode::Down => self.login.step(true),
            KeyCode::Up => self.login.step(false),
            KeyCode::Enter => return self.login_enter(),
            KeyCode::F(2) if self.login.mode == LoginMode::SignUp => {
                self.login.forget_signup();
                self.login.log_in_mode();
                self.login.message = vec!["Logging in to an account you have.".into()];
            }
            KeyCode::F(2) => {
                let leaving_browser = self.login.mode == LoginMode::Browser;
                self.login.mode = LoginMode::SignUp;
                self.login.field = LoginField::Address;
                self.login.link = None;
                self.login.message = vec![SIGNUP_HELP.into()];
                if leaving_browser {
                    return vec![Action::BrowserCancel];
                }
            }
            KeyCode::F(3) => return self.browser_start(),
            KeyCode::Esc if self.login.link.is_some() => {
                self.login.link = None;
                self.login.message = vec!["Left as it was.".into()];
            }
            KeyCode::Esc if self.login.mode != LoginMode::LogIn => {
                let leaving_browser = self.login.mode == LoginMode::Browser;
                self.login.forget_signup();
                self.login.log_in_mode();
                self.login.message = vec!["Logging in with your password.".into()];
                if leaving_browser {
                    return vec![Action::BrowserCancel];
                }
            }
            _ => {
                let field = self.login.field;
                self.login.text_mut(field).edit(&key);
            }
        }
        Vec::new()
    }

    /// F3: log in on the server's web page, as the address typed.
    fn browser_start(&mut self) -> Vec<Action> {
        let address = self.login.address.text.trim().to_string();
        if !address.contains('@') || links::holds_secret_link(&address) {
            self.login.field = LoginField::Address;
            self.login.message = vec![
                "Type your full address, such as name@example.org, then press F3 to log in with your browser.".into(),
            ];
            return Vec::new();
        }
        self.login.forget_signup();
        self.login.link = None;
        self.login.mode = LoginMode::Browser;
        self.login.field = LoginField::Address;
        self.login.message = vec![format!(
            "Finding the server for {}, to log in with your browser...",
            printable(&address)
        )];
        vec![Action::BrowserStart { address }]
    }

    /// The server is ready for the login to be approved: where, and the
    /// code to type there.
    pub fn browser_ready(&mut self, url: &str, code: &str, minutes: u64, opened: bool) {
        if self.login.mode != LoginMode::Browser {
            return;
        }
        let address = printable(self.login.address.text.trim());
        self.login.message = vec![
            if opened {
                "Your browser should open at the page to approve the login. If it does not, open this address in a browser, on this or any other device, such as a phone:".to_string()
            } else {
                "Open this address in a browser, on this or any other device, such as a phone:"
                    .to_string()
            },
            printable(url),
            format!(
                "Log in there as {address}, with your password or a passkey, and type this code: {}",
                printable(code)
            ),
            format!(
                "The code works for {minutes} minutes. Waiting for the approval; Escape gives up."
            ),
        ];
    }

    /// Logging in through the web page did not work: back to the
    /// password, saying why.
    pub fn browser_failed(&mut self, why: &str) {
        self.login.log_in_mode();
        self.login.message = vec![
            printable(why),
            "Press F3 to try again, or log in with your password.".into(),
        ];
    }

    /// A link typed or pasted at the address: what it is for is done.
    fn link_at_address(&mut self, text: &str) {
        self.login.link = None;
        match links::parse_link(text) {
            Some(HeimdallLink::Login(l)) => match links::link_server_host(&l.server, &l.address) {
                // As in the desktop app: never a link that would send its
                // token in the clear to another computer.
                Err(why) => self.login.message = vec![printable(&why)],
                Ok(_) => {
                    let what = HeimdallLink::Login(l.clone()).describe();
                    self.login.forget_signup();
                    self.login.mode = LoginMode::LogIn;
                    self.login.field = LoginField::Address;
                    self.login.address.set(&l.address);
                    self.login.link = Some(l);
                    self.login.message = vec![format!(
                        "That is {}. Press Enter to log in with it, or Escape to leave it.",
                        printable(&what)
                    )];
                }
            },
            Some(HeimdallLink::Invite(i)) => {
                let domain = i.domain.clone();
                // An address on another server is no use with it.
                if self
                    .login
                    .address
                    .text
                    .rsplit_once('@')
                    .is_some_and(|(_, d)| !d.trim().eq_ignore_ascii_case(&domain))
                {
                    self.login.address.set("");
                }
                self.login.mode = LoginMode::SignUp;
                self.login.field = LoginField::Address;
                self.login.invite.set(&i.code);
                self.login.server = i.server.clone();
                self.login.message = vec![
                    format!(
                        "That is an invitation to sign up on {}: it is filled in.",
                        printable(&domain)
                    ),
                    format!(
                        "Type a name for your new account, or a full address ending in @{}. {SIGNUP_HELP}",
                        printable(&domain)
                    ),
                ];
                self.login.domain = Some(domain);
            }
            Some(link @ HeimdallLink::Channel(_)) => {
                let what = link.describe();
                if let HeimdallLink::Channel(c) = link {
                    self.login.join_after = Some(c.to_string());
                }
                self.login.message = vec![format!(
                    "That is {}. It is added once you are logged in. Type your address to log in.",
                    printable(&what)
                )];
            }
            None => {
                self.login.message =
                    vec!["That is not a Heimdall link this version can read.".into()]
            }
        }
    }

    fn login_enter(&mut self) -> Vec<Action> {
        match self.login.mode {
            LoginMode::LogIn => {}
            LoginMode::SignUp => return self.signup_enter(),
            LoginMode::Browser => {
                self.login.message.push(
                    "Still waiting for the approval on the web page. Escape gives up.".into(),
                );
                return Vec::new();
            }
        }
        if let Some(link) = self.login.link.take() {
            return vec![Action::LoginLink(link)];
        }
        let address = self.login.address.text.trim().to_string();
        if address.to_lowercase().contains("heimdall:") {
            self.login.address.take();
            self.link_at_address(&address);
            return Vec::new();
        }
        if !address.contains('@') {
            self.login.field = LoginField::Address;
            self.login.message = vec![
                "Type your full address, such as name@example.org, or paste a Heimdall link."
                    .into(),
            ];
            return Vec::new();
        }
        if !self.login.on_password() {
            return vec![Action::Login {
                address,
                password: None,
            }];
        }
        let password = self.login.password.take();
        if password.is_empty() {
            self.login.message =
                vec!["Type your password, or press Shift+Tab to change the address.".into()];
            return Vec::new();
        }
        vec![Action::Login {
            address,
            password: Some(password),
        }]
    }

    /// Enter while signing up: on to the next line, or, on the last, the
    /// sign-up, once everything it needs is there.
    fn signup_enter(&mut self) -> Vec<Action> {
        let form = &mut self.login;
        if form.field == LoginField::Address
            && form.address.text.to_lowercase().contains("heimdall:")
        {
            let text = form.address.take();
            self.link_at_address(&text);
            return Vec::new();
        }
        if form.field != LoginField::Note {
            form.step(true);
            return Vec::new();
        }
        let problem = |form: &mut LoginForm, field, text: &str| {
            form.field = field;
            form.message = vec![text.to_string()];
            Vec::new()
        };
        // An invitation link may say the server and domain too.
        let invite = form.invite.text.trim().to_string();
        let invite = if invite.is_empty() {
            None
        } else {
            match links::invite_code(&invite) {
                Some((code, link)) => {
                    if let Some(link) = link {
                        form.domain = Some(link.domain);
                        form.server = link.server;
                    }
                    Some(code)
                }
                None => {
                    return problem(
                        form,
                        LoginField::Invite,
                        "That is not an invitation code or link. Type it again, or leave it empty.",
                    );
                }
            }
        };
        let address = match complete_address(&form.address.text, form.domain.as_deref()) {
            Ok(address) => address,
            Err(why) => return problem(form, LoginField::Address, &why),
        };
        if form.password.text.is_empty() {
            return problem(
                form,
                LoginField::Password,
                "Type a password for the new account.",
            );
        }
        if form.password.text != form.again.text {
            form.password.take();
            form.again.take();
            return problem(
                form,
                LoginField::Password,
                "The two passwords differ. Type the password, then the same again.",
            );
        }
        form.address.set(&address);
        form.again.take();
        form.message = vec![format!("Signing up as {}...", printable(&address))];
        vec![Action::Signup {
            address,
            password: form.password.take(),
            invite,
            note: form.note.text.trim().to_string(),
            server: form.server.clone(),
        }]
    }

    fn main_key(&mut self, key: KeyEvent) -> Vec<Action> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::F(1) => return self.toggle(),
            KeyCode::Char('t') if ctrl => return self.toggle(),
            KeyCode::F(2) => {
                self.focus = Focus::Command;
                return Vec::new();
            }
            KeyCode::F(12) => {
                self.toggle_help();
                return Vec::new();
            }
            KeyCode::F(9) => {
                self.toggle_settings();
                return Vec::new();
            }
            KeyCode::F(8) => return self.engine_command(Command::SetDeafened(!self.deafened)),
            KeyCode::F(7) => return self.engine_command(Command::SetVox(!self.vox)),
            KeyCode::Esc => return self.escape(),
            KeyCode::Tab | KeyCode::BackTab => {
                let back =
                    key.code == KeyCode::BackTab || key.modifiers.contains(KeyModifiers::SHIFT);
                self.cycle(back);
                return Vec::new();
            }
            _ => {}
        }
        match self.focus {
            Focus::List => self.list_key(key),
            Focus::History => self.history_key(key),
            Focus::Log => {
                if !self.log_pane.navigate(&key, self.log.len()) {
                    self.type_into_command(&key);
                }
                Vec::new()
            }
            Focus::Help => {
                let len = self.help_lines().len();
                self.help_pane.navigate(&key, len);
                Vec::new()
            }
            Focus::Settings => {
                if key.code == KeyCode::Enter {
                    self.settings_enter();
                } else {
                    let len = self.settings_lines().len();
                    self.settings_pane.navigate(&key, len);
                }
                Vec::new()
            }
            Focus::Command => self.command_key(key),
        }
    }

    fn cycle(&mut self, back: bool) {
        if matches!(self.focus, Focus::Help | Focus::Settings) {
            self.focus = self.before_help;
        }
        let order = Focus::ORDER;
        let at = order.iter().position(|f| *f == self.focus).unwrap_or(0);
        let next = if back {
            (at + order.len() - 1) % order.len()
        } else {
            (at + 1) % order.len()
        };
        self.focus = order[next];
    }

    fn toggle_help(&mut self) {
        if self.focus == Focus::Help {
            self.focus = self.before_help;
        } else {
            if self.focus != Focus::Settings {
                self.before_help = self.focus;
            }
            self.help_pane = Pane::default();
            self.focus = Focus::Help;
        }
    }

    fn escape(&mut self) -> Vec<Action> {
        if matches!(self.focus, Focus::Help | Focus::Settings) {
            self.focus = self.before_help;
            return Vec::new();
        }
        if let Some(pending) = self.pending.take() {
            self.input.take();
            if matches!(pending, Pending::Hidden(Hidden::SecondFactor)) {
                // Giving up the code gives up the login.
                return vec![Action::Engine(Command::Quit)];
            }
            self.say("Left as it was.");
            return Vec::new();
        }
        if self.connected {
            vec![Action::Engine(Command::StopPlaying)]
        } else {
            Vec::new()
        }
    }

    /// A letter typed where there is no text to type into starts a command.
    fn type_into_command(&mut self, key: &KeyEvent) {
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if let KeyCode::Char(_) = key.code
            && plain
        {
            self.focus = Focus::Command;
            self.input.edit(key);
        }
    }

    fn list_key(&mut self, key: KeyEvent) -> Vec<Action> {
        if self.list.navigate(&key, self.items.len()) {
            return Vec::new();
        }
        match key.code {
            KeyCode::Enter => match self.items.get(self.list.selected) {
                Some(item) => {
                    let target = item.target();
                    self.choose(target)
                }
                None => {
                    self.say("No conversations yet.");
                    Vec::new()
                }
            },
            KeyCode::Char(c)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                // The next conversation starting with the letter, after the
                // selected one, round to the top.
                let n = self.items.len();
                let c = c.to_lowercase().to_string();
                if let Some(i) = (1..=n)
                    .map(|k| (self.list.selected + k) % n)
                    .find(|&i| self.items[i].name().to_lowercase().starts_with(&c))
                {
                    self.list.selected = i;
                }
                Vec::new()
            }
            _ => Vec::new(),
        }
    }

    fn history_key(&mut self, key: KeyEvent) -> Vec<Action> {
        if self.history_pane.navigate(&key, self.history.len()) {
            return Vec::new();
        }
        // Control+O goes to the message the selected one answers.
        if key.code == KeyCode::Char('o') && key.modifiers.contains(KeyModifiers::CONTROL) {
            self.go_to_original(self.history_pane.selected);
            return Vec::new();
        }
        if key.code != KeyCode::Enter {
            self.type_into_command(&key);
            return Vec::new();
        }
        let (Some(item), Some(conversation)) = (
            self.history.get(self.history_pane.selected),
            self.history_of.clone(),
        ) else {
            return Vec::new();
        };
        match item.kind {
            ItemKind::Voice { .. } => vec![Action::Engine(Command::PlayItem {
                conversation,
                id: item.id,
            })],
            ItemKind::Text { .. } => {
                // A reply that names this message: the command line gets
                // history reply and its number, to type the answer after.
                let n = self.history_pane.selected + 1;
                self.reply_mark = Some((n, item.id));
                self.input.set(&format!("history reply {n} "));
                self.focus = Focus::Command;
                Vec::new()
            }
        }
    }

    /// Goes to the message that item `at` of the history answers, if it
    /// is in the list; says what is known of it otherwise.
    fn go_to_original(&mut self, at: usize) {
        let Some(item) = self.history.get(at) else {
            return;
        };
        let original = match item.reply.as_ref().map(|r| &r.original) {
            Some(heimdall_core::history::Original::Known { id, .. }) => {
                self.history.iter().position(|i| i.id == *id)
            }
            _ => None,
        };
        match original {
            Some(found) => {
                self.history_pane.selected = found;
                self.focus = Focus::History;
            }
            None => {
                let text = commands::original_line(item, &self.history);
                self.say(text);
            }
        }
    }

    /// `history reply N TEXT`: answers item N of the history shown.
    fn reply(&mut self, item: commands::Pick, text: String) -> Vec<Action> {
        // Started with Enter on a message: that message, wherever it is
        // in the list by now.
        let marked = match (item, self.reply_mark.take()) {
            (commands::Pick::Number(n), Some((m, id))) if n == m => Some(id),
            _ => None,
        };
        let found = match marked {
            Some(id) => Ok(id),
            None => item.of(&self.history).map(|i| i.id),
        };
        match (self.history_of.clone(), found) {
            (Some(to), Ok(id)) => self.engine_command(Command::SendMessage {
                to,
                text,
                reply_to: Some(id),
            }),
            (_, Err(e)) => {
                self.say(e);
                Vec::new()
            }
            (None, _) => {
                self.say("Choose a conversation first, so its history is shown.");
                Vec::new()
            }
        }
    }

    fn command_key(&mut self, key: KeyEvent) -> Vec<Action> {
        match key.code {
            KeyCode::Enter => {
                let line = self.input.take();
                self.recall = None;
                self.submit(&line)
            }
            KeyCode::Up | KeyCode::Down if !self.typed.is_empty() => {
                let last = self.typed.len() - 1;
                self.recall = match (key.code, self.recall) {
                    (KeyCode::Up, None) => Some(last),
                    (KeyCode::Up, Some(i)) => Some(i.saturating_sub(1)),
                    (_, Some(i)) if i < last => Some(i + 1),
                    _ => None,
                };
                match self.recall {
                    Some(i) => self.input.set(&self.typed[i].clone()),
                    None => self.input.set(""),
                }
                Vec::new()
            }
            _ => {
                self.input.edit(&key);
                Vec::new()
            }
        }
    }

    /// Text pasted in: to the line being typed, on one line.
    pub fn paste(&mut self, text: &str) {
        let text: String = printable(text).replace(['\n', '\r'], " ");
        match self.screen {
            // A link pasted at the address does what it is for.
            Screen::Login
                if self.login.field == LoginField::Address
                    && text.to_lowercase().contains("heimdall:") =>
            {
                self.link_at_address(&text)
            }
            Screen::Login => {
                let field = self.login.field;
                self.login.text_mut(field).insert(&text)
            }
            Screen::Main => {
                self.focus = Focus::Command;
                self.input.insert(&text);
            }
        }
    }

    // --- commands -------------------------------------------------------------

    /// F1: start or stop talking.
    pub fn toggle(&mut self) -> Vec<Action> {
        self.latch.reset();
        if !self.connected {
            self.say("Not connected. Type account login.");
            return Vec::new();
        }
        if self.talking {
            return self.stop_now();
        }
        self.start_now()
    }

    /// Stopped here at once, so a quick second press is not lost while
    /// the engine's event is on its way.
    fn stop_now(&mut self) -> Vec<Action> {
        self.talking = false;
        vec![Action::Engine(Command::TalkStop)]
    }

    /// F1 pressed, where the terminal says when it is let go.
    fn f1_down(&mut self) -> Vec<Action> {
        if !self.connected {
            self.say("Not connected. Type account login.");
            return Vec::new();
        }
        match self.latch.down(Mode::Hold, self.talking, Instant::now()) {
            Do::Start => self.start_now(),
            Do::Stop => self.stop_now(),
            Do::Lock => {
                self.say("Talking stays on. F1 stops.");
                Vec::new()
            }
            Do::Wait | Do::Nothing => Vec::new(),
        }
    }

    /// F1 let go.
    fn f1_up(&mut self) -> Vec<Action> {
        match self.latch.up(Mode::Hold, Instant::now()) {
            Do::Stop => self.stop_now(),
            Do::Wait => vec![Action::TapWait],
            _ => Vec::new(),
        }
    }

    /// The wait for a second tap is over.
    pub fn tap_over(&mut self) -> Vec<Action> {
        match self.latch.wait_over() {
            Do::Stop if self.talking => self.stop_now(),
            _ => Vec::new(),
        }
    }

    /// Starts talking: to the chosen conversation, or in reply mode to
    /// whoever talked last.
    fn start_now(&mut self) -> Vec<Action> {
        let to = match self.talk.mode {
            TalkMode::LastHeard => self.talk.last_heard.clone().or(self.current.clone()),
            TalkMode::Selected => self.current.clone(),
        };
        match to {
            Some(target) => {
                self.talking = true;
                vec![Action::Engine(Command::TalkStart(target))]
            }
            None => {
                self.say("Choose a conversation first: Enter on one in the list, or type go and its name.");
                Vec::new()
            }
        }
    }

    /// Talking goes to a conversation, and its history is shown.
    pub fn choose(&mut self, target: Target) -> Vec<Action> {
        self.say(format!("Talking goes to {}.", engine::target_name(&target)));
        if let Some(i) = self.items.iter().position(|i| i.target() == target) {
            self.list.selected = i;
        }
        self.current = Some(target.clone());
        if self.history_of.as_ref() != Some(&target) {
            self.history_of = Some(target.clone());
            self.history.clear();
            self.history_pane = Pane::default();
        }
        if self.connected {
            vec![Action::Engine(Command::History(target))]
        } else {
            Vec::new()
        }
    }

    /// A line typed on the command line.
    pub fn submit(&mut self, line: &str) -> Vec<Action> {
        if let Some(pending) = self.pending.take() {
            if let Pending::Hidden(hidden) = pending {
                return self.hidden_answer(hidden, line);
            }
            if !line.trim().eq_ignore_ascii_case("yes") {
                self.say("Left as it was.");
                return Vec::new();
            }
            return match pending {
                Pending::Command(command) => {
                    self.note_asked(&command);
                    vec![Action::Engine(*command)]
                }
                Pending::Logout => vec![Action::Logout],
                Pending::Hidden(_) => Vec::new(),
            };
        }
        // A login link or invitation typed or pasted here: not kept for Up
        // to bring back, and taken as account paste takes it.
        if links::holds_secret_link(line) {
            return self.open_pasted(line);
        }
        let input = commands::parse(
            line,
            &Context {
                items: &self.items,
                current: self.current.as_ref(),
            },
        );
        // Recovery words are a secret: not kept for Up to bring back.
        let secret = matches!(input, Input::Engine(Command::Recover(_)));
        let trimmed = line.trim();
        if !secret && !trimmed.is_empty() && self.typed.last().map(String::as_str) != Some(trimmed)
        {
            self.typed.push(trimmed.to_string());
            if self.typed.len() > TYPED_KEPT {
                self.typed.remove(0);
            }
        }
        self.input_action(input)
    }

    /// A hidden answer typed: on to the next question, or done.
    fn hidden_answer(&mut self, hidden: Hidden, line: &str) -> Vec<Action> {
        if matches!(hidden, Hidden::SecondFactor) {
            if line.trim().is_empty() {
                self.pending = Some(Pending::Hidden(Hidden::SecondFactor));
                self.say("Type the code, or press Escape to give up logging in.");
                return Vec::new();
            }
            // Not connected yet: straight to the engine, which waits for it.
            return vec![Action::Engine(Command::SecondFactor(line.trim().into()))];
        }
        if line.trim().is_empty() {
            self.say("Left as it was.");
            return Vec::new();
        }
        let ask = |m: &mut Model, next: Hidden| {
            m.pending = Some(Pending::Hidden(next));
            m.focus = Focus::Command;
            Vec::new()
        };
        match hidden {
            Hidden::OldPassword => ask(self, Hidden::NewPassword { old: line.into() }),
            Hidden::NewPassword { old } => ask(
                self,
                Hidden::NewAgain {
                    old,
                    new: line.into(),
                },
            ),
            Hidden::NewAgain { new, .. } if new != line => {
                self.say("The new passwords differ. Left as it was.");
                Vec::new()
            }
            Hidden::NewAgain { old, new } => {
                if let Err(problem) = heimdall_core::check_new_password(&new) {
                    self.say(format!("{}. Left as it was.", printable(&problem)));
                    return Vec::new();
                }
                self.say("Changing the password...");
                self.engine_command(Command::ChangePassword {
                    current: old.into(),
                    new: new.into(),
                })
            }
            Hidden::Link => self.open_pasted(line),
            Hidden::SecondFactor => Vec::new(),
        }
    }

    /// A link given to account paste, or typed or pasted on the command
    /// line.
    fn open_pasted(&mut self, text: &str) -> Vec<Action> {
        match pasted(text) {
            Pasted::Join(link) => self.engine_command(Command::JoinLink(link)),
            Pasted::Say(text) => {
                self.say(text);
                Vec::new()
            }
        }
    }

    /// Asks for hidden answers on the command line.
    fn ask_hidden(&mut self, first: Hidden, what: &str) {
        self.say(format!(
            "{what} on the command line; it is not shown. Escape leaves it as it was."
        ));
        self.pending = Some(Pending::Hidden(first));
        self.focus = Focus::Command;
    }

    /// Notes what a command sent from here will answer, so the answer is
    /// shown here.
    fn note_asked(&mut self, command: &Command) {
        match command {
            Command::Send(
                ClientMessage::ListDevices | ClientMessage::ForgetDevice { device: Some(_) },
            ) => self.show_devices = true,
            Command::Send(ClientMessage::Invite { .. }) => self.show_invites = true,
            _ => {}
        }
    }

    fn input_action(&mut self, input: Input) -> Vec<Action> {
        match input {
            Input::Toggle => return self.toggle(),
            Input::Stop => {
                self.talking = false;
                return vec![Action::Engine(Command::TalkStop)];
            }
            Input::Go(target) => return self.choose(target),
            Input::TalkStatus => {
                let text = self.talk.describe(self.connected);
                for line in text.lines() {
                    self.say(line);
                }
            }
            Input::TalkTo(target) => {
                let mut actions = self.choose(target.clone());
                if self.connected {
                    self.talking = true;
                    actions.push(Action::Engine(Command::TalkStart(target)));
                } else {
                    self.say("Not connected. Type account login.");
                }
                return actions;
            }
            Input::List => {
                if self.items.is_empty() {
                    self.say("No conversations yet.");
                } else {
                    let lines: Vec<String> = self
                        .items
                        .iter()
                        .enumerate()
                        .map(|(i, item)| format!("{}. {}", i + 1, self.item_label(item)))
                        .collect();
                    for line in lines {
                        self.say(line);
                    }
                    self.focus = Focus::List;
                }
            }
            Input::Help => {
                if self.focus != Focus::Help {
                    self.toggle_help();
                }
            }
            Input::Sounds(arg) => return vec![Action::Sounds(arg)],
            Input::Settings(ask) => return self.settings_ask(ask),
            Input::Reply { item, text } => return self.reply(item, text),
            Input::React { item, emoji } => {
                match commands::reaction(self.history_of.clone(), item.of(&self.history), &emoji) {
                    Ok(command) => return self.engine_command(command),
                    Err(e) => self.say(e),
                }
            }
            Input::Original(item) => match item.of(&self.history).map(|i| i.id) {
                Ok(id) => {
                    if let Some(at) = self.history.iter().position(|i| i.id == id) {
                        self.go_to_original(at);
                    }
                }
                Err(e) => self.say(e),
            },
            Input::Invitations(arg) => {
                match commands::invitations(&arg, &self.invitations, self.auto_join) {
                    Ok(command) => return self.engine_command(command),
                    Err(text) => self.say(text),
                }
            }
            Input::Audio(arg) => match commands::audio(&arg, self.deafened) {
                Ok(command) => return self.engine_command(command),
                Err(text) => self.say(text),
            },
            Input::ContactRequests(arg) => {
                match commands::contact_requests(&arg, &self.contact_requests) {
                    Ok(command) => return self.engine_command(command),
                    Err(text) => self.say(text),
                }
            }
            Input::Say(text) => self.say(text),
            Input::Missed => {
                if self.missed.is_empty() {
                    self.say("No missed turns.");
                }
                let lines: Vec<String> = self
                    .missed
                    .iter()
                    .map(|(target, n)| {
                        format!(
                            "{}: {n} missed turn{}.",
                            engine::target_name(target),
                            if *n == 1 { "" } else { "s" }
                        )
                    })
                    .collect();
                for line in lines {
                    self.say(line);
                }
            }
            Input::Engine(command) | Input::Confirm(command, _)
                if self.attached && !control::allowed(&command) =>
            {
                self.say(ONLY_WHERE_RUNNING)
            }
            // Answers a login that is not through yet.
            Input::Engine(Command::SecondFactor(code)) => {
                return vec![Action::Engine(Command::SecondFactor(code))];
            }
            Input::Engine(command) => return self.engine_command(command),
            Input::ChangePassword | Input::ForgetDevice(_) if self.attached => {
                self.say(ONLY_WHERE_RUNNING)
            }
            Input::ChangePassword | Input::ForgetDevice(_) if !self.connected => {
                self.say("Not connected. Type account login.")
            }
            Input::ChangePassword => self.ask_hidden(
                Hidden::OldPassword,
                "Type your current password, then the new one twice,",
            ),
            Input::ForgetDevice(n) => match commands::forget_device(n, &self.devices) {
                Ok((command, question)) => {
                    self.say(format!("{question} Type yes to go ahead."));
                    self.pending = Some(Pending::Command(Box::new(command)));
                    self.focus = Focus::Command;
                }
                Err(text) => self.say(text),
            },
            Input::PasteLink => self.ask_hidden(Hidden::Link, "Paste the link"),
            Input::Confirm(command, question) => {
                self.say(format!("{question} Type yes to go ahead."));
                self.pending = Some(Pending::Command(Box::new(command)));
                self.focus = Focus::Command;
            }
            Input::AdminShow if !self.connected => self.say("Not connected. Type account login."),
            Input::AdminShow => {
                self.show_admin = true;
                return vec![Action::Engine(Command::Send(ClientMessage::Admin(
                    AdminRequest::State,
                )))];
            }
            Input::Log(level) => return vec![Action::Log(level)],
            Input::Logout if self.attached => self.say(
                "This terminal works the Heimdall program already running on this computer, which keeps the login. Log out there; for Heimdall running in the background, stop it (systemctl --user stop heimdall.socket heimdall.service), then start heimdall-tui again.",
            ),
            Input::Logout => return vec![Action::AskLogout],
            Input::Login if self.connected => self.say("Already logged in."),
            Input::Login => return vec![Action::Relogin],
            Input::Quit => return vec![Action::Quit],
        }
        Vec::new()
    }

    fn engine_command(&mut self, command: Command) -> Vec<Action> {
        if self.connected {
            self.note_asked(&command);
            vec![Action::Engine(command)]
        } else {
            self.say("Not connected. Type account login.");
            Vec::new()
        }
    }

    /// Asks before logging out for good.
    pub fn ask_logout(&mut self) {
        self.say("Log out for good? This computer's encryption keys for the account are deleted too, so using it here again needs another of your devices or your recovery key. Type yes to go ahead.");
        self.pending = Some(Pending::Logout);
        self.focus = Focus::Command;
    }

    // --- the engine's events ----------------------------------------------------

    pub fn event(&mut self, event: Event) {
        self.talk.event(&event);
        // Another program, or a script, chose a conversation: talking
        // here goes there too.
        if let Event::TalkTargets {
            selected: Some(t), ..
        } = &event
            && self.current.as_ref() != Some(t)
            && let Some(i) = self.items.iter().position(|i| &i.target() == t)
        {
            self.list.selected = i;
            self.current = Some(t.clone());
            self.say(format!("Talking goes to {}.", engine::target_name(t)));
        }
        match event {
            Event::DeviceToken(_) | Event::Secured(_) | Event::Linked | Event::TalkTargets { .. } => {}
            // The connection is down; the engine has said so, and gets it
            // back by itself. The status line shows it meanwhile.
            Event::Reconnecting => {
                self.reconnecting = true;
                self.talking = false;
                self.engine_talking = false;
            }
            // Back: the engine has said "Reconnected."; the session
            // carried on, so nothing is said or set up again.
            Event::Connected {
                admin,
                resumed: true,
                ..
            } => {
                self.reconnecting = false;
                self.connected = true;
                self.admin = admin;
            }
            Event::Connected { address, admin, .. } => {
                self.connected = true;
                self.reconnecting = false;
                self.ever_connected = true;
                self.refused = false;
                self.admin = admin;
                self.address = address;
                // In: what a sign-up or browser login needed goes.
                self.login.forget_signup();
                self.login.log_in_mode();
                self.say(format!(
                    "Connected as {}. F1 talks to the chosen conversation; F12 shows the keys and commands.",
                    self.address
                ));
                if admin {
                    self.say("You are an admin of this server: type admin.");
                }
            }
            Event::OwnStatus(status) => {
                self.say(format!("Your status: {}.", describe_status(&status)));
                self.settings.status = status.clone();
                self.own_status = Some(status);
            }
            Event::OwnProfile { display_name } => self.settings.display_name = display_name,
            // Set by programs that use the engine, not here.
            Event::OwnBot { .. } => {}
            // Said as it comes already; a terminal has no notifications.
            Event::Notify { .. } => {}
            // For phones: the desktop and terminals do not use push.
            // The engine says it when it changes.
            Event::PushKey(_) | Event::ServerName(_) => {}
            // Only the desktop and phone apps ask for one, to show as a QR code.
            Event::LoginLink { .. } => {}
            Event::Audience {
                conversation,
                hearers,
                online,
                strangers,
            } => self.say(commands::audience_lines(
                &conversation,
                &hearers,
                online,
                &strangers,
            )),
            Event::Warning(text) => self.say(format!("Warning: {text}")),
            Event::AdminChanged { admin, .. } => {
                self.admin = admin;
                if admin {
                    self.say("Type admin for server administration.");
                }
            }
            Event::Admin {
                pending,
                accounts,
                bots,
                settings,
            } => {
                let show = std::mem::take(&mut self.show_admin);
                for p in &pending {
                    if self.pending_seen.insert(p.name.clone()) && !show {
                        let note = if p.note.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", p.note)
                        };
                        self.say(format!(
                            "{} asks for an account{note}. Type server approve {} or server reject {}.",
                            p.name, p.name, p.name
                        ));
                    }
                }
                for b in &bots {
                    if self.pending_seen.insert(format!("bot {}", b.name)) && !show {
                        self.say(heimdall_core::commands::bot_request_line(b));
                    }
                }
                if show {
                    for line in heimdall_core::commands::settings_lines(&settings) {
                        self.say(line);
                    }
                    if pending.is_empty() {
                        self.say("Nobody is waiting for an account.");
                    }
                    for p in &pending {
                        let note = if p.note.is_empty() {
                            String::new()
                        } else {
                            format!(", saying: {}", p.note)
                        };
                        self.say(format!("Waiting: {}{note}.", p.name));
                    }
                    for b in &bots {
                        self.say(heimdall_core::commands::bot_request_line(b));
                    }
                    self.say(heimdall_core::commands::accounts_line(&accounts));
                }
            }
            Event::Lists { channels, contacts } => self.lists(channels, contacts),
            Event::Say(text) => self.say(text),
            Event::Invitations { waiting, auto_join } => {
                self.invitations = waiting;
                self.auto_join = auto_join;
                self.settings.auto_join = auto_join;
            }
            Event::ContactRequests { waiting } => self.contact_requests = waiting,
            Event::Deafened(on) => self.deafened = on,
            Event::Vox(on) => self.vox = on,
            Event::Sort { account, here } => {
                self.settings.sort = account;
                self.settings.sort_here = here;
            }
            Event::ChannelLink {
                channel,
                link,
                private,
            } => self.say(if private {
                format!(
                    "Link to {channel}: {link} Anyone with it can join, until the channel moves to a new key."
                )
            } else {
                format!("Link to {channel}: {link}")
            }),
            Event::Item {
                conversation,
                item,
                live,
            } => {
                if live
                    && !item.own
                    && self.shows_live(&conversation)
                    && let Some(text) = item.announcement(engine::target_name(&conversation))
                {
                    self.say(text);
                }
                if self.history_of.as_ref() == Some(&conversation) {
                    let follow = self.history_pane.at_end(self.history.len());
                    heimdall_core::history::place(&mut self.history, item);
                    if follow {
                        self.history_pane.selected = self.history.len().saturating_sub(1);
                    }
                }
            }
            Event::History {
                conversation,
                items,
            } => {
                if self.current.as_ref() != Some(&conversation) {
                    self.say(format!(
                        "The history of {} is shown.",
                        engine::target_name(&conversation)
                    ));
                }
                if items.is_empty() {
                    self.say(format!(
                        "Nothing kept of {} on this computer.",
                        engine::target_name(&conversation)
                    ));
                }
                self.history_pane = Pane {
                    selected: items.len().saturating_sub(1),
                    top: 0,
                };
                self.history = items;
                self.history_of = Some(conversation);
            }
            Event::ItemRemoved { conversation, id } => {
                if self.history_of.as_ref() == Some(&conversation) {
                    self.history.retain(|i| i.id != id);
                    let last = self.history.len().saturating_sub(1);
                    self.history_pane.selected = self.history_pane.selected.min(last);
                }
            }
            Event::Missed(counts) => self.missed = counts,
            Event::Retention {
                conversation,
                retention,
            } => self.say(format!(
                "The server now keeps {} of {}.",
                engine::describe_retention(&retention),
                engine::target_name(&conversation)
            )),
            // The engine says these itself.
            Event::Nudged { .. } | Event::Announcement { .. } | Event::Motd(_) | Event::Keep(_) => {}
            Event::Talking { on, to, scripted } => {
                if !on {
                    self.latch.reset();
                }
                let was = std::mem::replace(&mut self.engine_talking, on);
                // Our own key press already set it off; otherwise the
                // engine ended the turn and says why itself.
                let by_us = !on && !self.talking;
                self.talking = on;
                // Working another Heimdall, every turn comes through the
                // socket: only the one running Heimdall tells a script's
                // turns from its own.
                let script = scripted && !self.attached;
                let name = to
                    .as_ref()
                    .map_or("a conversation", engine::target_name)
                    .to_string();
                self.talk_to = to.filter(|_| on);
                match (was, on) {
                    (false, true) if script => {
                        self.say(format!("A script started talking to {name}."))
                    }
                    (false, true) => self.say(format!("Talking to {name}.")),
                    (true, false) if by_us || script => self.say("Stopped talking."),
                    _ => {}
                }
            }
            Event::NeedsLink { .. } => self.say(
                "Here, type account startover to start over with new keys, or account recover followed by your twelve recovery words.",
            ),
            Event::RecoveryKey { words } => {
                self.say("Your recovery key. Write these twelve words down and keep them private; they get your account back without another device:");
                self.say(words.expose());
            }
            Event::LinkRequested if self.attached => self.say(
                "A new device wants to be linked. Link it in the program running Heimdall, with the code the new device shows.",
            ),
            Event::LinkRequested => self.say(
                "A new device wants to be linked. Type account link followed by the code it shows.",
            ),
            Event::SafetyWords { contact, words } => {
                self.say(format!("Safety words with {contact}, in two rows."));
                for row in &words {
                    self.say(format!("{}.", row.line()));
                }
                self.say(format!(
                    "Compare both rows with {contact}, who sees the same two rows in the same order. If they match, type contact verify {contact}."
                ));
            }
            Event::KeysChanged { contact, verified } => {
                if verified {
                    self.say(format!(
                        "{contact}'s audio is held until you type contact accept {contact}, best after comparing safety words again with contact words {contact}."
                    ));
                }
            }
            // The engine says it, and the program keeps the new login.
            Event::PasswordChanged => {}
            Event::SecondFactorNeeded { totp, problem } => {
                if let Some(problem) = problem {
                    self.say(problem);
                }
                self.say(if totp {
                    "Your account asks for a second factor. Type the 6-digit code from your authenticator app, or a backup code, and press Enter. Escape gives up logging in."
                } else {
                    "Your account asks for a second factor. Type a backup code and press Enter, or press Escape and log in with your browser (F3) to use a passkey."
                });
                self.pending = Some(Pending::Hidden(Hidden::SecondFactor));
                self.focus = Focus::Command;
            }
            Event::Security(event) => self.say(commands::security_lines(&event)),
            Event::SignupPending { .. } => {
                // The account is made: next, logging in once approved.
                self.signup_pending = true;
                self.login.forget_signup();
                self.login.log_in_mode();
            }
            Event::Devices(devices) => {
                let others = devices.iter().any(|d| !d.this_device);
                let text = commands::device_lines(&devices);
                self.devices = devices;
                if std::mem::take(&mut self.show_devices) {
                    self.say(text);
                    if others {
                        self.say("To log one out, type account forget-device and its number.");
                    }
                }
            }
            Event::InviteCreated { invite, code, link } => {
                if std::mem::take(&mut self.show_invites) {
                    self.say(commands::invite_made(&invite, &code, &link));
                }
            }
            Event::Invites(invites) => {
                if std::mem::take(&mut self.show_invites) {
                    self.say(commands::invite_lines(&invites));
                }
            }
            // Only a password or login that is no good any more sends
            // back to the password; others are kept, to try again.
            Event::LoginRefused(refusal) => self.refused = refusal == Refusal::Invalid,
            Event::Closed(reason) => self.closed(&reason),
        }
    }

    fn lists(
        &mut self,
        channels: Vec<heimdall_proto::ChannelInfo>,
        contacts: Vec<heimdall_proto::ContactInfo>,
    ) {
        let selected = self.items.get(self.list.selected).map(Item::target);
        self.items = channels
            .into_iter()
            .map(Item::Channel)
            .chain(contacts.into_iter().map(Item::Contact))
            .collect();
        // The selection stays on the same conversation, if it is still there.
        self.list.selected = selected
            .and_then(|t| self.items.iter().position(|i| i.target() == t))
            .unwrap_or(self.list.selected)
            .min(self.items.len().saturating_sub(1));
        let first = !std::mem::replace(&mut self.lists_seen, true);
        match &self.current {
            Some(t) if !self.items.iter().any(|i| &i.target() == t) => {
                self.current = None;
                self.say(
                    "The conversation you had chosen is gone from your lists. Choose another.",
                );
            }
            None if first => {
                // Start on Echo, so F1 can be tried at once.
                if let Some(echo) = self
                    .items
                    .iter()
                    .position(|i| matches!(i, Item::Contact(c) if is_echo(&c.name)))
                {
                    self.list.selected = echo;
                    self.current = Some(self.items[echo].target());
                }
            }
            _ => {}
        }
    }

    fn closed(&mut self, reason: &str) {
        let was_connected = self.connected;
        self.connected = false;
        self.reconnecting = false;
        self.talking = false;
        if self.quitting {
            return;
        }
        if !self.attached && !self.ever_connected && self.screen == Screen::Main {
            // The login did not get in: back to the login screen.
            let mut message = reason.to_string();
            if self.login.mode == LoginMode::SignUp {
                message.push_str("\nChange what is needed and press Enter on the last line to try again, or F2 to log in instead.");
            } else if self.refused && !self.signup_pending {
                message.push_str("\nCheck the password and try again.");
            }
            self.say(reason);
            self.show_login(&message);
            return;
        }
        self.say(reason);
        self.say(if self.refused {
            "Type account login to try again with your password, or press F10 to quit."
        } else if self.attached && !was_connected {
            "Type account login to log in here, or press F10 to quit."
        } else {
            "Type account login to connect again, or press F10 to quit."
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heimdall_proto::{Availability, ChannelInfo, ContactInfo};

    fn echo() -> Target {
        Target::Contact("Echo".into())
    }

    fn talking(on: bool, to: Option<Target>) -> Event {
        Event::Talking {
            on,
            to,
            scripted: false,
        }
    }

    /// Working another Heimdall, what only that program does is not sent,
    /// and the user is told where to do it.
    #[test]
    fn account_commands_wait_for_the_program_running_heimdall() {
        let mut m = connected();
        m.attached = true;
        for line in [
            "account link 12345678",
            "account recover one two three",
            "account changekeys",
        ] {
            let a = m.submit(line);
            assert!(a.is_empty(), "{line}: {a:?}");
            assert_eq!(m.log.last().unwrap(), ONLY_WHERE_RUNNING);
        }
        // Everyday commands still go.
        let a = m.submit("history");
        assert!(
            matches!(&a[..], [Action::Engine(Command::History(_))]),
            "{a:?}"
        );
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn ctrl(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL)
    }

    fn type_text(m: &mut Model, text: &str) -> Vec<Action> {
        let mut actions = Vec::new();
        for c in text.chars() {
            actions.extend(m.key(key(KeyCode::Char(c))));
        }
        actions
    }

    fn lists() -> Event {
        Event::Lists {
            channels: vec![ChannelInfo {
                name: "Lobby".into(),
                online: 2,
                admin: false,
                private: false,
                ..Default::default()
            }],
            contacts: vec![
                ContactInfo {
                    name: "Echo".into(),
                    online: true,
                    mutual: true,
                    status: Status::default(),
                    verified: false,
                    ..Default::default()
                },
                ContactInfo {
                    name: "sam@example.org".into(),
                    online: true,
                    mutual: true,
                    status: Status {
                        availability: Availability::Away,
                        message: String::new(),
                    },
                    verified: true,
                    ..Default::default()
                },
            ],
        }
    }

    fn connected() -> Model {
        let mut m = Model::new(false);
        m.new_session(false);
        m.event(Event::Connected {
            name: "kim".into(),
            address: "kim@example.org".into(),
            server: "wss://heimdall.example.org/ws".into(),
            admin: false,
            owner: false,
            quic: true,
            web: true,
            resumed: false,
        });
        m.event(lists());
        m
    }

    fn text_item(id: i64, text: &str) -> HistoryItem {
        HistoryItem {
            id,
            room: "room".into(),
            seq: 0,
            uid: format!("u{id}"),
            at: 0,
            from: "sam@example.org".into(),
            name: "Sam".into(),
            own: false,
            kind: ItemKind::Text { text: text.into() },
            reply: None,
            reactions: Vec::new(),
        }
    }

    #[test]
    fn lists_start_on_echo_with_the_same_labels() {
        let m = connected();
        assert_eq!(m.items.len(), 3);
        assert_eq!(m.current, Some(Target::Contact("Echo".into())));
        assert_eq!(m.list.selected, 1);
        assert_eq!(
            m.item_label(&m.items[1]),
            format!("{}, chosen", m.items[1].label())
        );
        assert_eq!(m.item_label(&m.items[0]), m.items[0].label());
    }

    #[test]
    fn f1_toggles_talking_to_the_chosen_conversation() {
        let mut m = connected();
        let a = m.key(key(KeyCode::F(1)));
        assert!(
            matches!(&a[..], [Action::Engine(Command::TalkStart(Target::Contact(c)))] if c == "Echo")
        );
        assert!(m.talking);
        m.event(talking(true, Some(echo())));
        assert_eq!(m.log.last().unwrap(), "Talking to Echo.");
        let a = m.key(ctrl('t'));
        assert!(matches!(&a[..], [Action::Engine(Command::TalkStop)]));
        assert!(!m.talking);
        // The engine's word that it stopped says nothing more.
        let before = m.log.len();
        m.event(talking(false, Some(echo())));
        assert_eq!(m.log.len(), before + 1);
        assert_eq!(m.log.last().unwrap(), "Stopped talking.");
    }

    #[test]
    fn talking_needs_a_connection() {
        let mut m = Model::new(false);
        m.new_session(false);
        assert!(m.key(key(KeyCode::F(1))).is_empty());
        assert_eq!(m.log.last().unwrap(), "Not connected. Type account login.");
    }

    #[test]
    fn tab_cycles_focus_and_enter_chooses() {
        let mut m = connected();
        assert_eq!(m.focus, Focus::List);
        m.key(key(KeyCode::Tab));
        assert_eq!(m.focus, Focus::History);
        m.key(key(KeyCode::BackTab));
        m.key(key(KeyCode::BackTab));
        assert_eq!(m.focus, Focus::Command);
        m.key(key(KeyCode::Tab));
        assert_eq!(m.focus, Focus::List);
        m.key(key(KeyCode::Home));
        let a = m.key(key(KeyCode::Enter));
        assert!(
            matches!(&a[..], [Action::Engine(Command::History(Target::Channel(c)))] if c == "Lobby")
        );
        assert_eq!(m.current, Some(Target::Channel("Lobby".into())));
        assert_eq!(m.log.last().unwrap(), "Talking goes to Lobby.");
        // A letter moves to the next conversation starting with it.
        m.key(key(KeyCode::Char('s')));
        assert_eq!(m.list.selected, 2);
        m.key(key(KeyCode::End));
        m.key(key(KeyCode::Down));
        assert_eq!(m.list.selected, 2);
    }

    #[test]
    fn typed_commands_go_through_the_shared_parser() {
        let mut m = connected();
        m.key(key(KeyCode::F(2)));
        type_text(&mut m, "msg hello there");
        let a = m.key(key(KeyCode::Enter));
        assert!(
            matches!(&a[..], [Action::Engine(Command::SendMessage { to: Target::Contact(c), text, .. })] if c == "Echo" && text == "hello there")
        );
        assert!(m.input.text.is_empty());
        // Up brings it back.
        m.key(key(KeyCode::Up));
        assert_eq!(m.input.text, "msg hello there");
        m.key(key(KeyCode::Down));
        assert_eq!(m.input.text, "");
        type_text(&mut m, "go lob");
        m.key(key(KeyCode::Enter));
        assert_eq!(m.current, Some(Target::Channel("Lobby".into())));
        type_text(&mut m, "talk sam");
        let a = m.key(key(KeyCode::Enter));
        assert!(
            matches!(&a[..], [Action::Engine(Command::History(_)), Action::Engine(Command::TalkStart(Target::Contact(c)))] if c == "sam@example.org")
        );
        assert!(m.talking);
        type_text(&mut m, "quit");
        assert!(matches!(&m.key(key(KeyCode::Enter))[..], [Action::Quit]));
    }

    #[test]
    fn enter_on_an_empty_command_line_toggles_talking() {
        let mut m = connected();
        m.focus = Focus::Command;
        let a = m.key(key(KeyCode::Enter));
        assert!(matches!(&a[..], [Action::Engine(Command::TalkStart(_))]));
    }

    #[test]
    fn confirmations_wait_for_yes() {
        let mut m = connected();
        m.focus = Focus::Command;
        type_text(&mut m, "history clear all");
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert_eq!(m.prompt(), "Type yes to go ahead: ");
        type_text(&mut m, "yes");
        let a = m.key(key(KeyCode::Enter));
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::ClearHistory(None))]
        ));

        type_text(&mut m, "history clear all");
        m.key(key(KeyCode::Enter));
        type_text(&mut m, "no");
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert_eq!(m.log.last().unwrap(), "Left as it was.");
        // Escape cancels too.
        type_text(&mut m, "history clear all");
        m.key(key(KeyCode::Enter));
        assert!(m.key(key(KeyCode::Esc)).is_empty());
        assert!(m.pending.is_none());
    }

    #[test]
    fn escape_stops_playback_and_quit_keys_quit() {
        let mut m = connected();
        assert!(matches!(
            &m.key(key(KeyCode::Esc))[..],
            [Action::Engine(Command::StopPlaying)]
        ));
        assert!(matches!(&m.key(key(KeyCode::F(10)))[..], [Action::Quit]));
        assert!(matches!(&m.key(ctrl('q'))[..], [Action::Quit]));
    }

    #[test]
    fn f7_turns_hands_free_on_and_off() {
        let mut m = connected();
        let a = m.key(key(KeyCode::F(7)));
        assert!(
            matches!(&a[..], [Action::Engine(Command::SetVox(true))]),
            "{a:?}"
        );
        m.event(Event::Vox(true));
        assert!(m.status_line().contains("hands-free"));
        let a = m.key(key(KeyCode::F(7)));
        assert!(
            matches!(&a[..], [Action::Engine(Command::SetVox(false))]),
            "{a:?}"
        );
    }

    #[test]
    fn f8_deafens_and_undeafens() {
        let mut m = connected();
        let a = m.key(key(KeyCode::F(8)));
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::SetDeafened(true))]
        ));
        m.event(Event::Deafened(true));
        assert!(m.status_line().contains("deafened"));
        let a = m.key(key(KeyCode::F(8)));
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::SetDeafened(false))]
        ));
    }

    #[test]
    fn contact_requests_show_and_are_answered() {
        let mut m = connected();
        m.event(Event::ContactRequests {
            waiting: vec![ContactRequestInfo {
                name: "Sam".into(),
                address: "Sam@example.org".into(),
                display_name: None,
                since: 1,
            }],
        });
        assert!(m.status_line().contains("1 contact request"));
        m.focus = Focus::Command;
        type_text(&mut m, "contact requests");
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert!(
            m.log
                .iter()
                .any(|l| l == "1: Sam@example.org wants to add you as a contact.")
        );
        type_text(&mut m, "contact requests accept 1");
        let a = m.key(key(KeyCode::Enter));
        assert!(
            matches!(&a[..], [Action::Engine(Command::AddContact(who))] if who == "Sam@example.org")
        );
        type_text(&mut m, "ct requests decline 1");
        let a = m.key(key(KeyCode::Enter));
        assert!(
            matches!(&a[..], [Action::Engine(Command::DeclineContact(who))] if who == "Sam@example.org")
        );
    }

    #[test]
    fn invitations_show_and_are_answered() {
        let mut m = connected();
        m.event(Event::Invitations {
            waiting: vec![InvitationInfo {
                id: "inv1".into(),
                from: "sam@example.org".into(),
                channel: "Garden".into(),
                private: true,
                contact: true,
                verified: false,
            }],
            auto_join: false,
        });
        assert!(m.status_line().contains("1 invitation waiting"));
        m.focus = Focus::Command;
        type_text(&mut m, "channel invitations");
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert!(
            m.log
                .iter()
                .any(|l| l == "1: sam@example.org invites you to the invite-only channel Garden.")
        );
        type_text(&mut m, "ch invitations join 1");
        let a = m.key(key(KeyCode::Enter));
        assert!(matches!(&a[..], [Action::Engine(Command::AcceptInvitation(id))] if id == "inv1"));
    }

    #[test]
    fn history_fills_and_enter_plays_or_replies() {
        let mut m = connected();
        m.event(Event::History {
            conversation: Target::Contact("Echo".into()),
            items: vec![
                text_item(1, "hi"),
                HistoryItem {
                    kind: ItemKind::Voice {
                        millis: 1500,
                        heard: false,
                        downloaded: true,
                    },
                    ..text_item(2, "")
                },
            ],
        });
        assert_eq!(m.history_pane.selected, 1);
        m.focus = Focus::History;
        let a = m.key(key(KeyCode::Enter));
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::PlayItem { id: 2, .. })]
        ));
        m.key(key(KeyCode::Up));
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert_eq!(m.focus, Focus::Command);
        assert_eq!(m.input.text, "history reply 1 ");

        // A live message from someone else goes to the log and the history.
        m.event(Event::Item {
            conversation: Target::Contact("Echo".into()),
            item: text_item(3, "on my way"),
            live: true,
        });
        assert_eq!(m.history.len(), 3);
        assert_eq!(m.log.last().unwrap(), "Sam in Echo: on my way");
        m.event(Event::ItemRemoved {
            conversation: Target::Contact("Echo".into()),
            id: 3,
        });
        assert_eq!(m.history.len(), 2);
    }

    /// A message that answers item `to`, as the engine gives it.
    fn answer(id: i64, text: &str, original: heimdall_core::history::Original) -> HistoryItem {
        HistoryItem {
            reply: Some(heimdall_core::history::Reply {
                uid: "uid".into(),
                original,
            }),
            ..text_item(id, text)
        }
    }

    fn known(id: i64, excerpt: &str) -> heimdall_core::history::Original {
        heimdall_core::history::Original::Known {
            id,
            from: "sam@example.org".into(),
            name: "Sam".into(),
            own: false,
            excerpt: excerpt.into(),
        }
    }

    #[test]
    fn replies_name_the_message_and_control_o_goes_to_it() {
        use heimdall_core::history::Original;
        let echo = Target::Contact("Echo".into());
        let mut m = connected();
        m.event(Event::History {
            conversation: echo.clone(),
            items: vec![
                text_item(11, "where are you"),
                text_item(12, "hello"),
                answer(13, "on my way", known(11, "where are you")),
                answer(14, "what", Original::Deleted),
                answer(15, "which", Original::Unknown),
            ],
        });
        m.focus = Focus::History;

        // Enter on a message starts a reply that names it.
        m.history_pane.selected = 1;
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert_eq!(m.input.text, "history reply 2 ");
        // The list changes before the answer is sent: it still answers
        // the message Enter was pressed on.
        m.event(Event::ItemRemoved {
            conversation: echo.clone(),
            id: 11,
        });
        let a = m.submit("history reply 2 hi there");
        assert!(
            matches!(&a[..], [Action::Engine(Command::SendMessage { to, text, reply_to: Some(12) })] if *to == echo && text == "hi there"),
            "{a:?}"
        );
        // Typed by number, it counts in the list as shown now.
        let a = m.submit("history reply 2 sure");
        assert!(
            matches!(
                &a[..],
                [Action::Engine(Command::SendMessage {
                    reply_to: Some(13),
                    ..
                })]
            ),
            "{a:?}"
        );
        let a = m.submit("history reply last ok");
        assert!(
            matches!(
                &a[..],
                [Action::Engine(Command::SendMessage {
                    reply_to: Some(15),
                    ..
                })]
            ),
            "{a:?}"
        );
        assert!(m.submit("history reply 9 no").is_empty());
        assert_eq!(m.log.last().unwrap(), "The history shown has items 1 to 4.");
        // A plain message answers nothing.
        let a = m.submit("msg echo: plain");
        assert!(
            matches!(
                &a[..],
                [Action::Engine(Command::SendMessage { reply_to: None, .. })]
            ),
            "{a:?}"
        );

        // Control+O on a reply goes to what it answers, when it is in the
        // list; otherwise it says what is known of it.
        m.event(Event::History {
            conversation: echo.clone(),
            items: vec![
                text_item(11, "where are you"),
                answer(13, "on my way", known(11, "where are you")),
                answer(14, "what", Original::Deleted),
                answer(15, "which", Original::Unknown),
                answer(16, "old", known(3, "from long ago")),
            ],
        });
        let control_o = KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL);
        m.input.set("");
        m.focus = Focus::History;
        m.history_pane.selected = 1;
        assert!(m.key(control_o).is_empty());
        assert_eq!(m.history_pane.selected, 0);
        assert_eq!(m.focus, Focus::History);
        assert!(m.input.text.is_empty());
        for (at, said) in [
            (0, "That item does not answer another."),
            (2, "The message it answers was deleted."),
            (3, "The message it answers is not on this computer."),
            (
                4,
                "It answers a message from Sam that is not in the history shown: \"from long ago\"",
            ),
        ] {
            m.history_pane.selected = at;
            m.key(control_o);
            assert_eq!(m.history_pane.selected, at);
            assert_eq!(m.log.last().unwrap(), said);
        }
        // The same from the command line, by number.
        m.submit("history original 2");
        assert_eq!(m.history_pane.selected, 0);
        assert_eq!(m.focus, Focus::History);
        // The list reads the reply with its lead-in.
        assert!(
            m.history[1]
                .line()
                .ends_with(", replying to Sam, \"where are you\": on my way")
        );
        // And so does a reply as it comes.
        m.event(Event::Item {
            conversation: echo,
            item: answer(17, "nearly there", known(11, "where are you")),
            live: true,
        });
        assert_eq!(
            m.log.last().unwrap(),
            "Sam in Echo, replying to Sam, \"where are you\": nearly there"
        );
    }

    #[test]
    fn the_log_follows_new_lines_unless_moved_up() {
        let mut m = connected();
        let n = m.log.len();
        m.event(Event::Say("one".into()));
        assert_eq!(m.log_pane.selected, n);
        m.focus = Focus::Log;
        m.key(key(KeyCode::Up));
        m.event(Event::Say("two\nthree".into()));
        assert_eq!(m.log_pane.selected, n - 1);
        assert_eq!(m.log.last().unwrap(), "three");
        // Control characters from elsewhere are taken out.
        m.event(Event::Say("bad\u{1b}[2Jtext".into()));
        assert_eq!(m.log.last().unwrap(), "bad[2Jtext");
    }

    #[test]
    fn a_failed_login_goes_back_to_the_login_screen() {
        let mut m = Model::new(false);
        m.login.address.set("kim@example.org");
        m.new_session(false);
        m.event(Event::LoginRefused(Refusal::Invalid));
        m.event(Event::Closed("Wrong password.".into()));
        assert_eq!(m.screen, Screen::Login);
        assert!(m.login.on_password());
        assert_eq!(m.login.message[0], "Wrong password.");
    }

    #[test]
    fn a_disconnect_offers_to_log_in_again() {
        let mut m = connected();
        m.event(Event::Closed("The server went away.".into()));
        assert_eq!(m.screen, Screen::Main);
        assert!(!m.connected);
        assert_eq!(
            m.log.last().unwrap(),
            "Type account login to connect again, or press F10 to quit."
        );
        m.focus = Focus::Command;
        type_text(&mut m, "account login");
        assert!(matches!(&m.key(key(KeyCode::Enter))[..], [Action::Relogin]));
    }

    #[test]
    fn the_login_form_asks_for_what_it_needs() {
        let mut m = Model::new(false);
        type_text(&mut m, "kim");
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert!(m.login.message[0].contains("full address"));
        type_text(&mut m, "@example.org");
        let a = m.key(key(KeyCode::Enter));
        assert!(
            matches!(&a[..], [Action::Login { address, password: None }] if address == "kim@example.org")
        );
        m.need_password("kim@example.org");
        type_text(&mut m, "secret");
        let a = m.key(key(KeyCode::Enter));
        assert!(matches!(&a[..], [Action::Login { password: Some(p), .. }] if p == "secret"));
        assert!(m.login.password.text.is_empty());
    }

    #[test]
    fn logging_out_when_attached_is_left_to_the_other_program() {
        let mut m = Model::new(false);
        m.new_session(true);
        m.focus = Focus::Command;
        type_text(&mut m, "account logout");
        assert!(m.key(key(KeyCode::Enter)).is_empty());
        assert!(m.log.last().unwrap().contains("Log out there"));
    }

    #[test]
    fn the_status_line_says_where_things_stand() {
        let mut m = connected();
        assert_eq!(
            m.status_line(),
            "Connected as kim@example.org. not talking, Echo chosen."
        );
        m.event(Event::OwnStatus(Status {
            availability: Availability::Busy,
            message: String::new(),
        }));
        m.event(talking(true, Some(echo())));
        m.event(Event::Missed(vec![(Target::Channel("Lobby".into()), 2)]));
        assert_eq!(
            m.status_line(),
            "Connected as kim@example.org. status busy. talking to Echo. 2 missed turns."
        );
        // A turn elsewhere, such as a script's: where it really goes.
        m.event(talking(false, Some(echo())));
        m.event(Event::Talking {
            on: true,
            to: Some(Target::Channel("Lobby".into())),
            scripted: true,
        });
        assert_eq!(m.log.last().unwrap(), "A script started talking to Lobby.");
        assert!(m.status_line().contains("talking to Lobby"));
    }

    #[test]
    fn line_editing_moves_by_characters() {
        let mut m = connected();
        m.focus = Focus::Command;
        type_text(&mut m, "hÃ©llo");
        m.key(key(KeyCode::Left));
        m.key(key(KeyCode::Backspace));
        assert_eq!(m.input.text, "hÃ©lo");
        assert_eq!(m.input.before_cursor(), "hÃ©l");
        m.key(key(KeyCode::Home));
        m.key(key(KeyCode::Delete));
        assert_eq!(m.input.text, "Ã©lo");
        m.paste("a\nb");
        assert_eq!(m.input.text, "a bÃ©lo");
    }

    #[test]
    fn recovery_words_are_not_kept_for_up() {
        let mut m = connected();
        m.submit("account recover one two three");
        m.submit("list");
        assert_eq!(m.typed, vec!["list".to_string()]);
    }

    #[test]
    fn a_lost_connection_shows_in_the_status_line_until_it_is_back() {
        let mut m = connected();
        m.event(talking(true, Some(echo())));
        m.event(Event::Reconnecting);
        assert!(
            m.status_line()
                .starts_with("Not connected, reconnecting as kim@example.org")
        );
        assert!(!m.talking);
        // Still the session: commands go to the engine, which answers.
        assert!(m.connected);
        m.event(Event::Connected {
            name: "kim".into(),
            address: "kim@example.org".into(),
            server: "wss://heimdall.example.org/ws".into(),
            admin: false,
            owner: false,
            quic: true,
            web: true,
            resumed: true,
        });
        assert!(m.status_line().starts_with("Connected as kim@example.org"));
        assert_eq!(m.screen, Screen::Main);
    }

    const LOGIN: &str = "heimdall://login?address=kim%40example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&token=abc";
    const INVITE: &str = "heimdall://invite?domain=example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&code=abcdefghijklmnopqrstuv";
    const CHANNEL: &str = "heimdall://channel/example.org/Book%20club";

    fn enter(m: &mut Model) -> Vec<Action> {
        m.key(key(KeyCode::Enter))
    }

    #[test]
    fn the_settings_pane_lists_them_and_enter_starts_a_change() {
        let mut m = connected();
        m.event(Event::OwnProfile {
            display_name: "Kim Lee".into(),
        });
        m.key(key(KeyCode::F(9)));
        assert_eq!(m.focus, Focus::Settings);
        let lines = m.settings_lines();
        assert!(lines[0].starts_with("display-name = Kim Lee (account, every device)."));
        m.key(key(KeyCode::Down));
        enter(&mut m);
        assert_eq!(m.focus, Focus::Command);
        assert_eq!(m.input.text, "settings set status ");

        // This computer's: kept, and the engine told.
        let a = m.submit("settings set say-listeners off");
        assert!(
            matches!(&a[..], [Action::KeepSettings(v), Action::Engine(Command::SayListeners(false))] if !v.say_listeners),
            "{a:?}"
        );
        // The account's: to the engine, which says what it did.
        let a = m.submit("settings set display-name Kimberly");
        assert!(
            matches!(&a[..], [Action::Engine(Command::SetDisplayName(n))] if n == "Kimberly"),
            "{a:?}"
        );
        // Escape closes the pane; settings with nothing after opens it.
        m.submit("settings");
        assert_eq!(m.focus, Focus::Settings);
        m.key(key(KeyCode::Esc));
        assert_ne!(m.focus, Focus::Settings);
    }

    #[test]
    fn muted_conversations_are_not_read_into_the_log() {
        let mut m = connected();
        m.event(Event::Lists {
            channels: vec![ChannelInfo {
                name: "Lobby".into(),
                muted: true,
                ..Default::default()
            }],
            contacts: Vec::new(),
        });
        let before = m.log.len();
        m.event(Event::Item {
            conversation: Target::Channel("Lobby".into()),
            item: text_item(7, "psst"),
            live: true,
        });
        assert_eq!(m.log.len(), before);
    }

    #[test]
    fn the_password_is_changed_with_hidden_answers() {
        let mut m = connected();
        m.focus = Focus::Command;
        type_text(&mut m, "account password");
        assert!(enter(&mut m).is_empty());
        assert!(m.hides_input());
        assert_eq!(m.prompt(), "Current password, not shown: ");
        type_text(&mut m, "old secret");
        assert!(enter(&mut m).is_empty());
        assert_eq!(m.prompt(), "New password, not shown: ");
        type_text(&mut m, "new secret");
        enter(&mut m);
        assert_eq!(m.prompt(), "New password again: ");
        type_text(&mut m, "new secret");
        let a = enter(&mut m);
        assert!(
            matches!(&a[..], [Action::Engine(Command::ChangePassword { current, new })] if current == "old secret" && new == "new secret"),
            "{a:?}"
        );
        assert!(!m.hides_input());
        // The passwords are nowhere to be brought back or read.
        assert_eq!(m.typed, vec!["account password".to_string()]);
        assert!(!m.log.iter().any(|l| l.contains("secret")));

        // Too short a new password is never sent.
        m.submit("account password");
        m.submit("old secret");
        m.submit("short");
        assert!(m.submit("short").is_empty());
        assert!(m.log.last().unwrap().contains("at least 8"));

        // Different new passwords, or Escape, leave it.
        m.submit("account password");
        m.submit("old");
        m.submit("one");
        assert!(m.submit("two").is_empty());
        assert!(m.log.last().unwrap().contains("differ"));
        m.submit("account password");
        m.key(key(KeyCode::Esc));
        assert!(m.pending.is_none());

        // Working another Heimdall, it is left to that program.
        m.attached = true;
        assert!(m.submit("account password").is_empty());
        assert_eq!(m.log.last().unwrap(), ONLY_WHERE_RUNNING);
    }

    #[test]
    fn links_pasted_on_the_command_line_are_not_kept() {
        let mut m = connected();
        m.submit("account paste");
        assert!(m.hides_input());
        let a = m.submit(CHANNEL);
        assert!(
            matches!(&a[..], [Action::Engine(Command::JoinLink(l))] if l == CHANNEL),
            "{a:?}"
        );
        // A login link or invitation pasted on the command line itself.
        m.focus = Focus::Command;
        m.paste(LOGIN);
        assert!(m.hides_input());
        assert!(enter(&mut m).is_empty());
        assert!(m.log.last().unwrap().contains("account logout"));
        assert!(m.submit(INVITE).is_empty());
        assert!(m.log.last().unwrap().contains("sign up"));
        assert_eq!(m.typed, vec!["account paste".to_string()]);
        assert!(!m.log.iter().any(|l| l.contains("abc")));
    }

    fn devices() -> Vec<DeviceInfo> {
        vec![
            DeviceInfo {
                id: 7,
                name: "Phone".into(),
                created_at: 0,
                last_seen: None,
                this_device: false,
            },
            DeviceInfo {
                id: 3,
                name: "Laptop".into(),
                created_at: 0,
                last_seen: None,
                this_device: true,
            },
        ]
    }

    #[test]
    fn devices_are_listed_and_logged_out_by_number() {
        let mut m = connected();
        // Not asked for here: kept, not shown.
        let before = m.log.len();
        m.event(Event::Devices(devices()));
        assert_eq!(m.log.len(), before);
        let a = m.submit("account devices");
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::Send(ClientMessage::ListDevices))]
        ));
        m.event(Event::Devices(devices()));
        assert!(m.log.iter().any(|l| l.starts_with("1: Phone")));
        assert!(m.log.last().unwrap().contains("forget-device"));

        assert!(m.submit("account forget-device 2").is_empty());
        assert!(m.log.last().unwrap().contains("account logout"));
        assert!(m.submit("account forget-device 1").is_empty());
        assert!(m.log.last().unwrap().contains("Phone"));
        let a = m.submit("yes");
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::Send(ClientMessage::ForgetDevice {
                device: Some(7)
            }))]
        ));
        // The list that follows is shown.
        m.event(Event::Devices(devices()[1..].to_vec()));
        assert!(m.log.last().unwrap().starts_with("1: Laptop"));

        m.attached = true;
        assert!(m.submit("account forget-device 1").is_empty());
        assert_eq!(m.log.last().unwrap(), ONLY_WHERE_RUNNING);
    }

    #[test]
    fn server_invitations_asked_for_here_are_shown() {
        let mut m = connected();
        let invite = heimdall_proto::InviteInfo {
            id: 4,
            uses_left: 1,
            used: 0,
            created_at: 0,
            expires_at: 0,
            by: Some("kim".into()),
        };
        let made = || Event::InviteCreated {
            invite: invite.clone(),
            code: "abcdefghijklmnop".into(),
            link: "heimdall://invite?domain=example.org&code=abcdefghijklmnop".into(),
        };
        // Made by another program working this one: not shown here.
        let before = m.log.len();
        m.event(made());
        assert_eq!(m.log.len(), before);
        let a = m.submit("server invite create");
        assert!(matches!(
            &a[..],
            [Action::Engine(Command::Send(ClientMessage::Invite { .. }))]
        ));
        m.event(made());
        assert!(m.log.iter().any(|l| l == "Code: abcdefghijklmnop"));
        m.submit("server invite list");
        m.event(Event::Invites(vec![]));
        assert_eq!(m.log.last().unwrap(), "No invitations are waiting.");
    }

    #[test]
    fn an_invitation_pasted_at_the_address_signs_up() {
        let mut m = Model::new(false);
        m.paste(INVITE);
        assert_eq!(m.login.mode, LoginMode::SignUp);
        assert_eq!(m.login.field, LoginField::Address);
        assert_eq!(m.login.invite.text, "abcdefghijklmnopqrstuv");
        assert!(m.login.address.text.is_empty());
        // Nothing of the code is said.
        assert!(!m.login.message.iter().any(|l| l.contains("abcdefgh")));
        type_text(&mut m, "kim");
        assert!(enter(&mut m).is_empty());
        assert_eq!(m.login.field, LoginField::Password);
        type_text(&mut m, "secret");
        enter(&mut m);
        type_text(&mut m, "secret");
        enter(&mut m);
        assert_eq!(m.login.field, LoginField::Invite);
        enter(&mut m);
        type_text(&mut m, "Kim from the book club");
        let a = enter(&mut m);
        let [
            Action::Signup {
                address,
                password,
                invite,
                note,
                server,
            },
        ] = &a[..]
        else {
            panic!("{a:?}")
        };
        assert_eq!(address, "kim@example.org");
        assert_eq!(password, "secret");
        assert_eq!(invite.as_deref(), Some("abcdefghijklmnopqrstuv"));
        assert_eq!(note, "Kim from the book club");
        assert_eq!(server.as_deref(), Some("wss://ptt.example.org/ws"));
        assert!(m.login.password.text.is_empty() && m.login.again.text.is_empty());
    }

    #[test]
    fn signing_up_checks_what_is_typed() {
        let mut m = Model::new(false);
        m.key(key(KeyCode::F(2)));
        assert_eq!(m.login.mode, LoginMode::SignUp);
        type_text(&mut m, "kim@example.org");
        m.key(key(KeyCode::Tab));
        type_text(&mut m, "one");
        m.key(key(KeyCode::Tab));
        type_text(&mut m, "two");
        // Back round to the note, then Enter.
        m.key(key(KeyCode::BackTab));
        m.key(key(KeyCode::BackTab));
        m.key(key(KeyCode::BackTab));
        assert_eq!(m.login.field, LoginField::Note);
        assert!(enter(&mut m).is_empty());
        assert_eq!(m.login.field, LoginField::Password);
        assert!(m.login.message[0].contains("differ"));
        // An invitation that is not one.
        m.login.password.set("one");
        m.login.again.set("one");
        m.login.invite.set("too short");
        m.login.field = LoginField::Note;
        assert!(enter(&mut m).is_empty());
        assert_eq!(m.login.field, LoginField::Invite);
        // Without one, it goes.
        m.login.invite.set("");
        m.login.field = LoginField::Note;
        let a = enter(&mut m);
        assert!(
            matches!(
                &a[..],
                [Action::Signup {
                    invite: None,
                    server: None,
                    ..
                }]
            ),
            "{a:?}"
        );

        // Waiting for approval: back to logging in, saying so.
        m.new_session(false);
        m.event(Event::SignupPending {
            address: "kim@example.org".into(),
        });
        m.event(Event::Closed("Your account waits for an admin.".into()));
        assert_eq!(m.screen, Screen::Login);
        assert_eq!(m.login.mode, LoginMode::LogIn);
        assert_eq!(m.login.message, vec!["Your account waits for an admin."]);

        // F2 twice: signing up, then back to logging in.
        m.key(key(KeyCode::F(2)));
        m.key(key(KeyCode::F(2)));
        assert_eq!(m.login.mode, LoginMode::LogIn);

        assert_eq!(
            complete_address("kim", Some("example.org")).as_deref(),
            Ok("kim@example.org")
        );
        assert!(complete_address("kim@heimdall.test", Some("example.org")).is_err());
        assert!(complete_address("kim", None).is_err());
    }

    #[test]
    fn a_login_link_pasted_at_the_address_logs_in_on_enter() {
        let mut m = Model::new(false);
        m.paste(LOGIN);
        assert!(m.login.link.is_some());
        assert!(m.login.message[0].contains("a login link for kim@example.org on ptt.example.org"));
        assert!(!m.login.message[0].contains("abc"));
        let a = enter(&mut m);
        assert!(
            matches!(&a[..], [Action::LoginLink(l)] if l.token == "abc"),
            "{a:?}"
        );
        // Escape leaves it.
        m.paste(LOGIN);
        m.key(key(KeyCode::Esc));
        assert!(m.login.link.is_none());

        // A channel link is kept for once logged in.
        m.login.address.set("");
        m.paste(CHANNEL);
        assert_eq!(m.login.join_after.as_deref(), Some(CHANNEL));
        assert!(m.login.address.text.is_empty());
    }

    #[test]
    fn logging_in_with_the_browser_shows_a_code_to_approve() {
        let mut m = Model::new(false);
        assert!(m.key(key(KeyCode::F(3))).is_empty());
        assert!(m.login.message[0].contains("full address"));
        type_text(&mut m, "kim@example.org");
        let a = m.key(key(KeyCode::F(3)));
        assert!(
            matches!(&a[..], [Action::BrowserStart { address }] if address == "kim@example.org")
        );
        assert_eq!(m.login.mode, LoginMode::Browser);
        m.browser_ready("https://ptt.example.org/device", "BCDF-GHJK", 15, false);
        assert_eq!(m.login.message[1], "https://ptt.example.org/device");
        assert!(m.login.message[2].ends_with("type this code: BCDF-GHJK"));
        assert!(m.login.message[3].contains("15 minutes"));
        // Enter only says it still waits.
        assert!(enter(&mut m).is_empty());
        assert!(m.login.message.last().unwrap().contains("Still waiting"));
        m.browser_failed(&format!("{}.", heimdall_core::oauth::NO_WEB_LOGIN));
        assert_eq!(m.login.mode, LoginMode::LogIn);
        assert!(m.login.message[0].starts_with(heimdall_core::oauth::NO_WEB_LOGIN));
        // Escape while waiting goes back.
        m.key(key(KeyCode::F(3)));
        assert!(matches!(
            &m.key(key(KeyCode::Esc))[..],
            [Action::BrowserCancel]
        ));
        assert_eq!(m.login.mode, LoginMode::LogIn);
    }

    #[test]
    fn a_login_asking_for_a_code_asks_on_the_command_line() {
        let mut m = Model::new(false);
        m.new_session(false);
        m.event(Event::SecondFactorNeeded {
            totp: true,
            problem: None,
        });
        assert_eq!(m.prompt(), "Code, not shown: ");
        assert!(matches!(
            &m.submit("123 456")[..],
            [Action::Engine(Command::SecondFactor(code))] if code == "123 456"
        ));
        // Asked again, with why; Escape gives the login up.
        m.event(Event::SecondFactorNeeded {
            totp: true,
            problem: Some("That code is not right.".into()),
        });
        assert!(matches!(&m.escape()[..], [Action::Engine(Command::Quit)]));
    }
}
