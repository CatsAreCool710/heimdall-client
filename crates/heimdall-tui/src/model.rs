//! What the terminal UI shows, and how keys and the engine's events change
//! it. Nothing here touches the terminal, the engine or the disk: keys and
//! events go in, and [`Action`]s come out for the program to carry out. So
//! it can be tested anywhere.

use std::collections::HashSet;

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use heimdall_core::commands::{self, Context, Input, Item};
use heimdall_core::control;
use heimdall_core::engine::{
    self, Command, Event, InvitationInfo, Refusal, describe_status, printable,
};
use heimdall_core::history::{HistoryItem, ItemKind};
use heimdall_core::logs::Level;
use heimdall_proto::{AdminRequest, ClientMessage, Status, Target, is_echo};

/// Lines kept in the activity log.
pub const LOG_KEPT: usize = 2000;
/// Typed commands kept for Up and Down on the command line.
const TYPED_KEPT: usize = 100;

/// Said when working the Heimdall running elsewhere, for what only that
/// program does.
const ONLY_WHERE_RUNNING: &str = "This works the Heimdall already running on this computer. Linking devices, new keys and recovery are done there. For Heimdall running in the background, stop it (systemctl --user stop heimdall.socket heimdall.service), then start heimdall-tui again.";
/// How far Page Up and Page Down move in a list.
pub const PAGE: usize = 10;

/// The keys, for the help pane. The commands follow them.
pub const KEYS: &str = "\
Keys: Tab and Shift+Tab move between the conversation list, the history, the activity log and the command line.
In a list, the Up and Down arrows, Home, End, Page Up and Page Down move. In the conversation list, a letter moves to the next conversation starting with it.
Enter on a conversation chooses it: talking goes there, and its history is shown.
Enter on a voice turn in the history plays it; on a message, it starts a reply on the command line.
F1 or Control+T starts talking to the chosen conversation; press again to stop. Terminals do not say when a key is let go, so it is a toggle.
F2 goes to the command line. Up and Down there bring back commands typed before. Enter on an empty command line starts or stops talking, as F1 does.
Escape stops playback, or closes this help. F12 shows or hides this help.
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

/// The login screen.
#[derive(Debug, Default)]
pub struct LoginForm {
    pub address: Field,
    pub password: Field,
    /// Typing goes to the password, not the address.
    pub on_password: bool,
    /// Why we are here, or what to do.
    pub message: Vec<String>,
}

/// A question waiting for the user to type yes.
#[derive(Debug)]
pub enum Pending {
    Command(Box<Command>),
    Logout,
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
    /// Connect again after the session ended.
    Relogin,
    /// Log out for good: ask first if this computer keeps a login.
    AskLogout,
    /// Log out for good, as the user said yes.
    Logout,
    Log(Level),
    /// The sounds command, with what followed it.
    Sounds(String),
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
    pub log: Vec<String>,
    pub log_pane: Pane,
    pub help_pane: Pane,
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
    pub connected: bool,
    /// Got in during this session: a later close is a disconnect, not a
    /// failed login.
    pub ever_connected: bool,
    /// Working another program's engine through the control socket.
    pub attached: bool,
    pub address: String,
    pub own_status: Option<Status>,
    pub admin: bool,
    pub invitations: Vec<InvitationInfo>,
    pub auto_join: bool,
    /// The login was turned down.
    pub refused: bool,
    /// Leaving, or logged out: no hint to log in again.
    pub quitting: bool,
    show_admin: bool,
    pending_seen: HashSet<String>,
    lists_seen: bool,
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
            log: Vec::new(),
            log_pane: Pane::default(),
            help_pane: Pane::default(),
            input: Field::default(),
            typed: Vec::new(),
            recall: None,
            pending: None,
            missed: Vec::new(),
            talking: false,
            engine_talking: false,
            talk_to: None,
            connected: false,
            ever_connected: false,
            attached: false,
            address: String::new(),
            own_status: None,
            admin: false,
            invitations: Vec::new(),
            auto_join: false,
            refused: false,
            quitting: false,
            show_admin: false,
            pending_seen: HashSet::new(),
            lists_seen: false,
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
        self.login.password.take();
        self.login.message.clear();
    }

    /// Back to the login screen, saying why.
    pub fn show_login(&mut self, message: &str) {
        self.screen = Screen::Login;
        self.connected = false;
        self.talking = false;
        self.login.message = printable(message).lines().map(str::to_string).collect();
        self.login.on_password = self.login.address.text.contains('@');
    }

    /// The address has no saved login: ask for the password.
    pub fn need_password(&mut self, address: &str) {
        self.screen = Screen::Login;
        self.login.address.set(address);
        self.login.on_password = true;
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
        if self.pending.is_some() {
            "Type yes to go ahead: "
        } else {
            "Command: "
        }
    }

    // --- keys ---------------------------------------------------------------

    pub fn key(&mut self, key: KeyEvent) -> Vec<Action> {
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
        match key.code {
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down => {
                self.login.on_password = !self.login.on_password;
            }
            KeyCode::Enter => return self.login_enter(),
            _ => {
                let field = if self.login.on_password {
                    &mut self.login.password
                } else {
                    &mut self.login.address
                };
                field.edit(&key);
            }
        }
        Vec::new()
    }

    fn login_enter(&mut self) -> Vec<Action> {
        let address = self.login.address.text.trim().to_string();
        if !address.contains('@') {
            self.login.on_password = false;
            self.login.message = vec!["Type your full address, such as name@example.org.".into()];
            return Vec::new();
        }
        if !self.login.on_password {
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
            Focus::Command => self.command_key(key),
        }
    }

    fn cycle(&mut self, back: bool) {
        if self.focus == Focus::Help {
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
            self.before_help = self.focus;
            self.help_pane = Pane::default();
            self.focus = Focus::Help;
        }
    }

    fn escape(&mut self) -> Vec<Action> {
        if self.focus == Focus::Help {
            self.focus = self.before_help;
            return Vec::new();
        }
        if self.pending.take().is_some() {
            self.input.take();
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
                // A reply: to the chosen conversation as is, else named.
                if self.current.as_ref() == Some(&conversation) {
                    self.input.set("msg ");
                } else {
                    self.input
                        .set(&format!("msg {}: ", engine::target_name(&conversation)));
                }
                self.focus = Focus::Command;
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
            Screen::Login if self.login.on_password => self.login.password.insert(&text),
            Screen::Login => self.login.address.insert(&text),
            Screen::Main => {
                self.focus = Focus::Command;
                self.input.insert(&text);
            }
        }
    }

    // --- commands -------------------------------------------------------------

    /// F1: start or stop talking.
    pub fn toggle(&mut self) -> Vec<Action> {
        if !self.connected {
            self.say("Not connected. Type account login.");
            return Vec::new();
        }
        if self.talking {
            // Stopped here at once, so a quick second press is not lost
            // while the engine's event is on its way.
            self.talking = false;
            return vec![Action::Engine(Command::TalkStop)];
        }
        match self.current.clone() {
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
            if !line.trim().eq_ignore_ascii_case("yes") {
                self.say("Left as it was.");
                return Vec::new();
            }
            return match pending {
                Pending::Command(command) => vec![Action::Engine(*command)],
                Pending::Logout => vec![Action::Logout],
            };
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

    fn input_action(&mut self, input: Input) -> Vec<Action> {
        match input {
            Input::Toggle => return self.toggle(),
            Input::Stop => {
                self.talking = false;
                return vec![Action::Engine(Command::TalkStop)];
            }
            Input::Go(target) => return self.choose(target),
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
            Input::Invitations(arg) => {
                match commands::invitations(&arg, &self.invitations, self.auto_join) {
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
            Input::Engine(command) => return self.engine_command(command),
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
        match event {
            Event::DeviceToken(_) | Event::Secured(_) | Event::Linked => {}
            Event::Connected { address, admin, .. } => {
                self.connected = true;
                self.ever_connected = true;
                self.refused = false;
                self.admin = admin;
                self.address = address;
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
                self.own_status = Some(status);
            }
            Event::AdminChanged(admin) => {
                self.admin = admin;
                if admin {
                    self.say("Type admin for server administration.");
                }
            }
            Event::Admin {
                signups,
                pending,
                accounts,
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
                if show {
                    self.say(format!("Sign-ups: {}.", signups.as_str()));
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
                    let names: Vec<String> = accounts
                        .iter()
                        .map(|a| {
                            let mut n = a.name.clone();
                            if a.admin {
                                n.push_str(" (admin)");
                            }
                            if a.disabled {
                                n.push_str(" (disabled)");
                            }
                            n
                        })
                        .collect();
                    let count = match names.len() {
                        1 => "1 account".to_string(),
                        n => format!("{n} accounts"),
                    };
                    self.say(format!("{count}: {}.", names.join(", ")));
                }
            }
            Event::Lists { channels, contacts } => self.lists(channels, contacts),
            Event::Say(text) => self.say(text),
            Event::Invitations { waiting, auto_join } => {
                self.invitations = waiting;
                self.auto_join = auto_join;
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
                    && let ItemKind::Text { text } = &item.kind
                {
                    self.say(format!(
                        "{} in {}: {text}",
                        item.name,
                        engine::target_name(&conversation)
                    ));
                }
                if self.history_of.as_ref() == Some(&conversation) {
                    let follow = self.history_pane.at_end(self.history.len());
                    match self.history.iter_mut().find(|i| i.id == item.id) {
                        Some(old) => *old = item,
                        None => self.history.push(item),
                    }
                    if follow {
                        self.history_pane.selected = self.history.len() - 1;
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
                self.say(words.join(" "));
            }
            Event::LinkRequested if self.attached => self.say(
                "A new device wants to be linked. Link it in the program running Heimdall, with the code the new device shows.",
            ),
            Event::LinkRequested => self.say(
                "A new device wants to be linked. Type account link followed by the code it shows.",
            ),
            Event::SafetyWords { contact, words } => {
                self.say(format!("Safety words with {contact}: {}.", words.join(" ")));
                self.say(format!(
                    "Compare them with {contact}. If they match, type contact verify {contact}."
                ));
            }
            Event::KeysChanged { contact, verified } => {
                if verified {
                    self.say(format!(
                        "{contact}'s audio is held until you type contact accept {contact}, best after comparing safety words again with contact words {contact}."
                    ));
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

    /// The saved login is tried again by itself in `seconds`: says so, and
    /// that Enter on the address tries it at once.
    pub fn retrying(&mut self, seconds: u64) {
        let text = format!(
            "Trying the saved login again in {seconds} seconds. Press Enter on the address to try it now."
        );
        if self.screen == Screen::Login {
            self.login.on_password = false;
            self.login.message.push(text.clone());
        }
        self.say(text);
    }

    fn closed(&mut self, reason: &str) {
        let was_connected = self.connected;
        self.connected = false;
        self.talking = false;
        if self.quitting {
            return;
        }
        if !self.attached && !self.ever_connected && self.screen == Screen::Main {
            // The login did not get in: back to the login screen.
            let mut message = reason.to_string();
            if self.refused {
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
            }],
            contacts: vec![
                ContactInfo {
                    name: "Echo".into(),
                    online: true,
                    mutual: true,
                    status: Status::default(),
                    verified: false,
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
            quic: true,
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
            matches!(&a[..], [Action::Engine(Command::SendMessage { to: Target::Contact(c), text })] if c == "Echo" && text == "hello there")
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
        assert_eq!(m.input.text, "msg ");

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
        assert!(m.login.on_password);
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
        type_text(&mut m, "héllo");
        m.key(key(KeyCode::Left));
        m.key(key(KeyCode::Backspace));
        assert_eq!(m.input.text, "hélo");
        assert_eq!(m.input.before_cursor(), "hél");
        m.key(key(KeyCode::Home));
        m.key(key(KeyCode::Delete));
        assert_eq!(m.input.text, "élo");
        m.paste("a\nb");
        assert_eq!(m.input.text, "a bélo");
    }

    #[test]
    fn recovery_words_are_not_kept_for_up() {
        let mut m = connected();
        m.submit("account recover one two three");
        m.submit("list");
        assert_eq!(m.typed, vec!["list".to_string()]);
    }

    #[test]
    fn a_saved_login_turned_away_for_now_is_tried_again() {
        let mut m = Model::new(false);
        m.login.address.set("kim@example.org");
        m.new_session(false);
        m.event(Event::LoginRefused(Refusal::ForNow));
        m.event(Event::Closed("too many attempts".into()));
        assert!(!m.refused);
        m.retrying(5);
        assert_eq!(m.screen, Screen::Login);
        assert!(!m.login.on_password);
        assert!(
            m.login
                .message
                .iter()
                .any(|l| l.contains("Enter on the address"))
        );
    }
}
