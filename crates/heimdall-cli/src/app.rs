//! The terminal: logging in, the input line, and printing what the engine
//! says.

use std::borrow::Cow;
use std::collections::HashSet;
use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use heimdall_core::commands::{self, Context, Input, Item};
use heimdall_core::control::{self, Hub};
use heimdall_core::engine::{
    self, Command, CommandSender, ContactRequestInfo, Event, Handle, InvitationInfo, Login,
    LoginLink, Refusal, Secret, describe_status, printable,
};
use heimdall_core::links::HeimdallLink;
use heimdall_core::terminal::Saved;
use heimdall_core::{links, logs, oauth, sounds};
use heimdall_proto::{AdminRequest, ClientMessage, DeviceInfo, InviteLink, Target, is_echo};
use parking_lot::Mutex;
use rustyline::completion::Completer;
use rustyline::config::Configurer;
use rustyline::error::ReadlineError;
use rustyline::highlight::{CmdKind, Highlighter};
use rustyline::hint::Hinter;
use rustyline::history::DefaultHistory;
use rustyline::validate::Validator;
use rustyline::{
    Cmd, ColorMode, ConditionalEventHandler, Editor, EventContext, EventHandler, ExternalPrinter,
    Helper, KeyCode, KeyEvent, Modifiers, RepeatCount,
};

/// Heimdall push-to-talk in a terminal.
///
/// With no command it is interactive: type commands, F1 or Enter talks. It
/// works the Heimdall already running here, if there is one, or else logs
/// in itself. `heimdall-cli login [ADDRESS]` (or just `heimdall-cli
/// ADDRESS`) always logs in itself and keeps the login, for the daemon
/// too. With a command after it, such as `heimdall-cli contact add
/// sam@example.org` or `heimdall-cli talk Lobby`, it does that through the
/// Heimdall already running (`heimdall-cli daemon`, the terminal UI, or
/// another heimdall-cli) and ends. `heimdall-cli daemon` runs Heimdall in
/// the background, without a terminal or a desktop.
#[derive(Parser, Debug)]
#[command(version = heimdall_core::VERSION, long_version = heimdall_core::BUILD_INFO, about, disable_help_subcommand = true)]
pub(crate) struct Args {
    /// Your address, name@domain. Without one, the last address used.
    #[arg(long, short, global = true)]
    pub(crate) address: Option<String>,
    /// Answer yes to a one-shot command's question, such as removing a
    /// contact.
    #[arg(long, short, global = true)]
    pub(crate) yes: bool,
    /// The sound system for OpenAL: pipewire, pulse, alsa or oss. Without
    /// one, the first that works.
    #[arg(long, env = "HEIMDALL_AUDIO_DRIVER", global = true)]
    pub(crate) audio_driver: Option<String>,
    /// The server, if it cannot be found from the address's domain: a host,
    /// host:port, or a ws:// or wss:// URL.
    #[arg(long, short, global = true)]
    pub(crate) server: Option<String>,
    /// Do not stay logged in on this computer.
    #[arg(long, global = true)]
    pub(crate) no_remember: bool,
    /// Log in by approving this app on the server's web page, in a
    /// browser on any device, with a short code: instead of typing your
    /// password here, or to use a passkey.
    #[arg(long, short, global = true)]
    pub(crate) browser: bool,
    #[command(subcommand)]
    mode: Option<Mode>,
    /// The command to run and end, as its words; empty when interactive.
    #[arg(skip)]
    pub(crate) words: Vec<String>,
}

#[derive(Subcommand, Debug)]
enum Mode {
    /// Logs in here, with your password (or --browser, or --link), and
    /// keeps the login on this computer, for heimdall-cli daemon too. It
    /// never works a Heimdall already running. Then it stays as the
    /// interactive client; or, if Heimdall already runs here (such as
    /// started by systemd), it leaves the login to that one and ends.
    Login {
        /// Your address. Without one, the last address used.
        #[arg(value_name = "ADDRESS")]
        who: Option<String>,
        /// Log in with a login link from the account page, pasted when
        /// asked (it is not shown). A link works like a password, so it is
        /// never taken on the command line. An invitation link signs up
        /// with it instead; a channel link is added once logged in.
        #[arg(long)]
        link: bool,
    },
    /// Runs Heimdall in the background with the saved login, for scripts,
    /// one-shot commands and other terminals, until stopped. It needs no
    /// terminal or desktop; systemd can run it as a user service. It ends
    /// with exit status 3 when starting it again would not help, such as
    /// when it has no login it can use.
    Daemon {
        /// Your address. Without one, the last address used.
        #[arg(value_name = "ADDRESS")]
        who: Option<String>,
    },
    /// Any command typed in heimdall-cli, such as `contact add
    /// sam@example.org` or `talk Lobby`, or your address to log in as.
    /// `account signup` makes a new account (see `heimdall-cli account
    /// signup --help`).
    #[command(external_subcommand)]
    Command(Vec<String>),
}

/// Makes a new account on a Heimdall server, then logs in and keeps the
/// login, as heimdall-cli login does. The password is asked for twice,
/// without being shown. A server may need an invitation, or have an admin
/// approve the account first.
#[derive(Parser, Debug)]
#[command(name = "heimdall-cli account signup", disable_help_subcommand = true)]
struct SignupArgs {
    /// The address to make, name@domain. Asked for if not given.
    #[arg(value_name = "ADDRESS")]
    who: Option<String>,
    /// Sign up with an invitation: its code or link is asked for, and not
    /// shown. It works like a password, so it is never taken on the
    /// command line. An invitation link can also say which server it is.
    #[arg(long)]
    invite: bool,
    /// The address to make, as an option.
    #[arg(long, short)]
    address: Option<String>,
    /// The server, if it cannot be found from the address's domain: a
    /// host, host:port, or a ws:// or wss:// URL.
    #[arg(long, short)]
    server: Option<String>,
    /// Do not stay logged in on this computer.
    #[arg(long)]
    no_remember: bool,
}

/// Said when `account signup` is given what it does not take.
const SIGNUP_USAGE: &str = "Type heimdall-cli account signup, then if you like the address to make, and --invite to give an invitation (it is asked for, not shown). heimdall-cli account signup --help says more.";

/// Whether words are `account signup`, which makes an account here rather
/// than going to the Heimdall already running.
pub(crate) fn is_signup<S: AsRef<str>>(words: &[S]) -> bool {
    match words {
        [group, sub, ..] => {
            matches!(group.as_ref().to_lowercase().as_str(), "account" | "acct")
                && matches!(sub.as_ref().to_lowercase().as_str(), "signup" | "sign-up")
        }
        _ => false,
    }
}

/// Whether `account signup` was given an invitation itself, which the
/// shell's history and other programs would see.
fn invite_on_command_line(words: &[String]) -> bool {
    words
        .iter()
        .any(|w| w.to_lowercase().starts_with("--invite=") || links::holds_secret_link(w))
}

/// The options after `account signup`.
fn signup_args(words: &[String]) -> Result<SignupArgs, clap::Error> {
    SignupArgs::try_parse_from(
        std::iter::once("heimdall-cli account signup".to_string())
            .chain(words.iter().skip(2).cloned()),
    )
}

/// How to stop Heimdall running in the background, socket and all, so it
/// does not start again at once.
pub(crate) const STOP_BACKGROUND: &str = "systemctl --user stop heimdall.socket heimdall.service";

/// Where the session stands, shared with the engine's thread and the keys.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) items: Vec<Item>,
    /// The conversation F1 talks to.
    pub(crate) current: Option<Target>,
    /// Turns waiting to be played, per conversation.
    pub(crate) missed: Vec<(Target, u32)>,
    /// Talking, as far as this terminal knows: set at once on a press.
    pub(crate) talking: bool,
    /// Talking, as the engine last said.
    pub(crate) engine_talking: bool,
    pub(crate) connected: bool,
    /// The connection is down and the engine is getting it back. Still
    /// `connected`: commands go to the engine, which says so.
    pub(crate) reconnecting: bool,
    /// Our own address, once logged in.
    pub(crate) address: String,
    pub(crate) remember: bool,
    /// A token the server gave, saved once logged in.
    pub(crate) new_token: Option<engine::Hidden>,
    /// Logged in with a saved token: forget it if it is no good any more.
    pub(crate) saved_login: Option<String>,
    /// The login was turned down for good: ask for the password next.
    pub(crate) refused: bool,
    /// Show the admin state when it comes, as it was asked for.
    pub(crate) show_admin: bool,
    /// A server admin, as of the last word from the server.
    pub(crate) admin: bool,
    pub(crate) pending_seen: HashSet<String>,
    pub(crate) lists_seen: bool,
    /// Invitations to channels waiting for an answer.
    pub(crate) invitations: Vec<InvitationInfo>,
    /// People who added us, waiting for an answer.
    pub(crate) contact_requests: Vec<ContactRequestInfo>,
    /// No voices play on this computer.
    pub(crate) deafened: bool,
    /// How the lists are ordered: the account's, and this device's own.
    pub(crate) sort: heimdall_proto::SortOrder,
    pub(crate) sort_here: Option<heimdall_proto::SortOrder>,
    pub(crate) auto_join: bool,
    /// The user is leaving, or the program says what to do next itself:
    /// no hint to log in again.
    pub(crate) quitting: bool,
    /// Working a Heimdall that runs elsewhere, through the control socket.
    pub(crate) attached: bool,
    /// The account's devices, as last listed: for account forget-device N.
    pub(crate) devices: Vec<DeviceInfo>,
    /// Show the devices, or the server invitations, when they come: this
    /// terminal asked. (Those another program asked for are its own.)
    pub(crate) show_devices: bool,
    pub(crate) show_invites: bool,
    /// The account just signed up for waits for an admin's approval.
    pub(crate) signup_pending: bool,
    /// The history last shown, and whose it is: `history reply N` and
    /// `history original N` count in it. Messages that come for that
    /// conversation afterwards are added at its end.
    pub(crate) shown_of: Option<Target>,
    pub(crate) shown: Vec<heimdall_core::history::HistoryItem>,
    /// The account's own display name and status, as the engine last said.
    pub(crate) display_name: String,

    pub(crate) status: heimdall_proto::Status,
    /// Talking as the engine last told it, for `talk status`.
    pub(crate) talk: commands::TalkState,
    /// The conversation last told to the engine as chosen; `None` before
    /// this engine was told anything.
    pub(crate) told_selected: Option<Option<Target>>,
}

/// The conversation chosen here, to tell the engine, if it changed since
/// it was last told.
pub(crate) fn selection_to_tell(s: &mut State) -> Option<Command> {
    if !s.connected || s.told_selected.as_ref() == Some(&s.current) {
        return None;
    }
    s.told_selected = Some(s.current.clone());
    Some(Command::Select(s.current.clone()))
}

/// Answers a `settings` line: lists, reads or changes a setting. The
/// account's settings go to the engine, which says what changed; this
/// computer's are kept here, and those the engine uses are sent to it
/// too. Gives what to print.
pub(crate) fn settings(
    ask: heimdall_core::settings::Ask,
    state: &Mutex<State>,
    send: impl Fn(Command),
) -> String {
    use heimdall_core::settings::{Ask, Change, Values};
    let mut values = {
        let s = state.lock();
        Values {
            display_name: s.display_name.clone(),
            status: s.status.clone(),
            auto_join: s.auto_join,
            sort: s.sort,
            sort_here: s.sort_here,
            ..Saved::load().settings()
        }
    };
    match ask {
        Ask::List => values.list(),
        Ask::Get(name) => match values.get(&name) {
            Ok(value) => format!("{} = {value}.", name.trim().to_lowercase()),
            Err(e) => e,
        },
        Ask::Set(name, value) => match values.set(&name, &value) {
            Err(e) => e,
            // The engine says what it did.
            Ok(Change::Engine(command)) => {
                send(command);
                String::new()
            }
            Ok(Change::Local(command)) => {
                Saved::update(|s| s.keep_settings(&values));
                if let Some(command) = command {
                    send(command);
                }
                format!(
                    "{} = {}.",
                    name.trim().to_lowercase(),
                    values.get(&name).unwrap_or_default()
                )
            }
            Ok(Change::Sounds(pack)) => sounds::command(&pack),
            Ok(Change::Log(level)) => {
                logs::set_level(level);
                Saved::update(|s| s.log = level.name().to_string());
                // The Heimdall running here, if this terminal works one.
                send(Command::Log(level));
                log_set(level)
            }
        },
        Ask::Report(file) => {
            let file = std::path::PathBuf::from(file);
            match heimdall_core::report::write(&file, "heimdall-cli", &values.for_report()) {
                Ok(said) => said,
                Err(e) => format!("Could not save the diagnostic report: {e:#}."),
            }
        }
    }
}

/// What to say once the diagnostic log's level is set.
pub(crate) fn log_set(level: logs::Level) -> String {
    match level {
        logs::Level::Everything => "Diagnostic log everything, until Heimdall next starts: then normal again. It grows fast and names your conversations, so share it only with someone you trust.".into(),
        level => format!("Diagnostic log {}.", level.name()),
    }
}

/// Says once, on the start after a crash, that Heimdall closed
/// unexpectedly, and where the crash report is.
pub(crate) fn crash_notice() -> Option<String> {
    let file = heimdall_core::crash::unseen()?;
    let dir = file.parent()?.display().to_string();
    Some(format!(
        "{} The log folder is {dir}.",
        heimdall_core::crash::NOTICE
    ))
}

/// `history reply N TEXT`: the message to send, answering item N of the
/// history last shown.
pub(crate) fn reply(s: &State, item: commands::Pick, text: String) -> Result<Command, String> {
    let (Some(to), Ok(found)) = (s.shown_of.clone(), item.of(&s.shown)) else {
        return Err(item
            .of(&s.shown)
            .err()
            .unwrap_or_else(|| "Show the conversation's history first: type history.".into()));
    };
    Ok(Command::SendMessage {
        to,
        text,
        reply_to: Some(found.id),
    })
}

/// `history original N`: the message item N of the history last shown
/// answers.
pub(crate) fn original(s: &State, item: commands::Pick) -> String {
    match item.of(&s.shown) {
        Ok(found) => commands::original_line(found, &s.shown),
        Err(e) => e,
    }
}

/// Whether a live message in `conversation` is printed: not when it is
/// muted or set not to be read aloud.
fn shows_live(s: &State, conversation: &Target) -> bool {
    s.items
        .iter()
        .find(|i| &i.target() == conversation)
        .is_none_or(|i| match i {
            Item::Channel(c) => !c.muted && c.read_aloud != Some(false),
            Item::Contact(c) => !c.muted && c.read_aloud != Some(false),
        })
}

/// Notes what a command sent from here will answer, so the answer is
/// shown here.
pub(crate) fn note_asked(s: &mut State, command: &Command) {
    match command {
        Command::Send(
            ClientMessage::ListDevices | ClientMessage::ForgetDevice { device: Some(_) },
        ) => s.show_devices = true,
        Command::Send(ClientMessage::Invite { .. }) => s.show_invites = true,
        _ => {}
    }
}

/// Where lines go: above the input line, or plainly to the output.
pub(crate) type Printer = Arc<dyn Fn(&str) + Send + Sync>;

/// Prints a line. Text from the server or other people may hold control
/// characters that would move the cursor or recolour the terminal: they
/// are taken out.
pub(crate) fn print(printer: &Printer, text: impl Into<String>) {
    printer(&printable(&text.into()));
}

/// Prints above the input line while it is being typed (`in_line`), else
/// plainly: lines given to the input line's printer while it is not open
/// would wait for it.
fn line_printer(
    external: impl ExternalPrinter + Send + 'static,
    in_line: Arc<AtomicBool>,
) -> Printer {
    let external = Mutex::new(external);
    Arc::new(move |text: &str| {
        if !in_line.load(Ordering::Relaxed) || external.lock().print(format!("{text}\n")).is_err() {
            out!("{text}");
        }
    })
}

/// What commands go to: the engine running here, or the Heimdall running
/// elsewhere.
pub(crate) enum Backend {
    Here(Handle),
    Remote(control::Remote),
}

impl Backend {
    fn send(&self, command: Command) {
        match self {
            Backend::Here(h) => h.send(command),
            Backend::Remote(r) => r.send(command),
        }
    }
}

type Engine = Arc<Mutex<Option<Backend>>>;

/// F1: start or stop talking, without leaving the input line.
struct TalkKey {
    state: Arc<Mutex<State>>,
    engine: Engine,
    printer: Printer,
}

impl ConditionalEventHandler for TalkKey {
    fn handle(
        &self,
        _: &rustyline::Event,
        _: RepeatCount,
        _: bool,
        _: &EventContext,
    ) -> Option<Cmd> {
        toggle(&self.state, &self.engine, &self.printer);
        Some(Cmd::Noop)
    }
}

fn toggle(state: &Arc<Mutex<State>>, engine: &Engine, printer: &Printer) {
    let command = {
        let mut s = state.lock();
        if !s.connected {
            None
        } else if s.talking {
            // Stopped here at once, so a quick second press is not lost
            // while the engine's event is on its way.
            s.talking = false;
            Some(Command::TalkStop)
        } else if let Some(target) = s.current.clone() {
            s.talking = true;
            Some(Command::TalkStart(target))
        } else {
            drop(s);
            print(
                printer,
                "Choose a conversation first: type list, then go and its name.",
            );
            return;
        }
    };
    match command {
        Some(command) => send(engine, command),
        None => {
            let text = not_connected(&state.lock());
            print(printer, text);
        }
    }
}

/// What to say when a command needs a connection that is not there.
fn not_connected(s: &State) -> &'static str {
    if s.attached {
        "The Heimdall running here is not connected to its server now."
    } else {
        "Not connected. Type account login."
    }
}

/// Tells the engine the conversation chosen here, if it changed.
fn tell_selected(state: &Mutex<State>, engine: &Engine) {
    let tell = selection_to_tell(&mut state.lock());
    if let Some(command) = tell {
        send(engine, command);
    }
}

fn send(engine: &Engine, command: Command) {
    if let Some(e) = engine.lock().as_ref() {
        e.send(command);
    }
}

/// Whether a lone word on the command line is an address to log in as,
/// such as name@example.org, rather than a command.
fn is_address(word: &str) -> bool {
    !word.contains(|c: char| c.is_whitespace() || c == ':' || c == '/')
        && word.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

pub(crate) const LINK_NOT_ON_COMMAND_LINE: &str = "A login link or an invitation works like a password, and on the command line the shell's history and other programs can see it. Run heimdall-cli login --link, or heimdall-cli account signup --invite, and paste it when asked, where it is not shown.";

/// The input line's helper: a line holding a login link or an invitation
/// shows as stars, so a link pasted where an address or a command is typed
/// is neither shown nor read out, nor left on the screen.
struct HideLinks;

/// A line as it shows while it holds a secret link: stars for its
/// characters, as wide as they were.
pub(crate) fn starred(line: &str) -> String {
    line.chars()
        .map(|c| if c.is_ascii() { '*' } else { c })
        .collect()
}

impl Highlighter for HideLinks {
    fn highlight<'l>(&self, line: &'l str, _pos: usize) -> Cow<'l, str> {
        if links::holds_secret_link(line) {
            Cow::Owned(starred(line))
        } else {
            Cow::Borrowed(line)
        }
    }

    fn highlight_char(&self, line: &str, _pos: usize, kind: CmdKind) -> bool {
        // Only a line with a link in it is drawn again as it changes, so
        // everyday typing is echoed as usual.
        kind != CmdKind::MoveCursor && line.to_lowercase().contains("heimdall:")
    }
}

impl Completer for HideLinks {
    type Candidate = String;
}

impl Hinter for HideLinks {
    type Hint = String;
}

impl Validator for HideLinks {}

impl Helper for HideLinks {}

type LineEditor = Editor<HideLinks, DefaultHistory>;

/// What a line typed or pasted where an address is asked for is.
#[derive(Debug, PartialEq)]
pub(crate) enum Typed {
    /// An address, or the start of one.
    Address(String),
    /// A login link: log in with it, after asking.
    Login(LoginLink),
    /// A server invitation: sign up with it.
    Invite(InviteLink),
    /// A channel to add once logged in: its link, and what it is.
    Channel { link: String, what: String },
    /// A link this version cannot read.
    BadLink,
}

pub(crate) fn typed(text: &str) -> Typed {
    match links::parse_link(text) {
        Some(HeimdallLink::Login(l)) => Typed::Login(l),
        Some(HeimdallLink::Invite(i)) => Typed::Invite(i),
        Some(link @ HeimdallLink::Channel(_)) => {
            let what = link.describe();
            let HeimdallLink::Channel(c) = link else {
                unreachable!()
            };
            Typed::Channel {
                link: c.to_string(),
                what,
            }
        }
        None if text.to_lowercase().contains("heimdall:") => Typed::BadLink,
        None => Typed::Address(text.trim().to_string()),
    }
}

/// The address for a new account: as typed, or a bare name on the domain
/// of the invitation. Says what is wrong otherwise.
pub(crate) fn complete_address(text: &str, domain: Option<&str>) -> Result<String, String> {
    let text = text.trim();
    let address = match domain {
        Some(domain) if !text.is_empty() && !text.contains('@') => format!("{text}@{domain}"),
        _ => text.to_string(),
    };
    if !is_address(&address) {
        return Err(match domain {
            Some(domain) => {
                format!("Type a name for your new account, or a full address ending in @{domain}.")
            }
            None => "Type the full address, such as name@example.org.".to_string(),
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

/// What to do with a link given to account paste: add a channel, or say
/// what the link is for.
#[derive(Debug, PartialEq)]
pub(crate) enum Pasted {
    Join(String),
    Say(String),
}

pub(crate) fn pasted(text: &str) -> Pasted {
    let Some(link) = links::parse_link(text) else {
        return Pasted::Say("That is not a Heimdall link this version can read.".into());
    };
    let what = link.describe();
    match link {
        HeimdallLink::Channel(c) => Pasted::Join(c.to_string()),
        HeimdallLink::Login(_) => Pasted::Say(format!(
            "That is {what}. To log in with it on this computer, run heimdall-cli login --link and paste it when asked, where it is not shown. To log out of the account used here now first, type account logout."
        )),
        HeimdallLink::Invite(_) => Pasted::Say(format!(
            "That is {what}. It is for someone new to sign up: give it to them, to open in the Heimdall app or to paste into heimdall-cli account signup --invite."
        )),
    }
}

/// Whether a line is `account recover` with the twelve words (first), or
/// without them (second): what must not go in the history or on the
/// command line, and when to ask for them unseen.
pub(crate) fn recovery(line: &str) -> (bool, bool) {
    let empty = Context {
        items: &[],
        current: None,
    };
    let with_words = matches!(
        commands::parse(line, &empty),
        Input::Engine(Command::Recover(_))
    );
    let wants_words = !with_words
        && matches!(
            commands::parse(&format!("{} words", line.trim()), &empty),
            Input::Engine(Command::Recover(w)) if w == "words"
        );
    (with_words, wants_words)
}

/// How the interactive client starts.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Start {
    /// Work the Heimdall running here, or log in.
    Usual,
    /// Log in here: an address was given, or `heimdall-cli login`. With
    /// `fresh`, as `heimdall-cli login`, with the password (or the
    /// browser, or a link), not the saved login.
    Login { fresh: bool, link: bool },
    /// Sign up for a new account, then go on as `Login` does. With
    /// `invite`, ask for an invitation first.
    Signup { invite: bool },
}

pub fn main() -> ExitCode {
    let mut args = Args::parse();
    // First, before any other thread starts.
    heimdall_core::audio::prepare_openal(args.audio_driver.as_deref());
    let saved = Saved::load();
    // Logging everything is for one session: normal again now.
    logs::init(saved.log_level());
    heimdall_core::crash::install("heimdall-cli");
    if let Some(notice) = crash_notice() {
        err!("{}", printable(&notice));
    }
    for problem in sounds::restore() {
        err!("{}", printable(&problem));
    }
    let start = match args.mode.take() {
        Some(Mode::Daemon { who }) => {
            if who.is_some() {
                args.address = who;
            }
            if args
                .address
                .as_deref()
                .is_some_and(links::holds_secret_link)
            {
                err!("{LINK_NOT_ON_COMMAND_LINE}");
                return ExitCode::FAILURE;
            }
            return crate::background::daemon(&args);
        }
        Some(Mode::Login { who, link }) => {
            if who.is_some() {
                args.address = who;
            }
            Start::Login { fresh: true, link }
        }
        Some(Mode::Command(words))
            if words.iter().any(|w| links::holds_secret_link(w))
                || is_signup(&words) && invite_on_command_line(&words) =>
        {
            err!("{LINK_NOT_ON_COMMAND_LINE}");
            return ExitCode::FAILURE;
        }
        // Signing up is done here, not by the Heimdall already running.
        Some(Mode::Command(words)) if is_signup(&words) => match signup_args(&words) {
            Ok(signup) => {
                if let Some(who) = signup.who.or(signup.address) {
                    args.address = Some(who);
                }
                if signup.server.is_some() {
                    args.server = signup.server;
                }
                args.no_remember |= signup.no_remember;
                Start::Signup {
                    invite: signup.invite,
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
                ) =>
            {
                e.exit()
            }
            // Not clap's own message, which would repeat what was typed.
            Err(_) => {
                err!("{SIGNUP_USAGE}");
                return ExitCode::FAILURE;
            }
        },
        // A lone address is who to log in as, not a command.
        Some(Mode::Command(words))
            if args.address.is_none() && words.len() == 1 && is_address(&words[0]) =>
        {
            args.address = words.into_iter().next();
            Start::Login {
                fresh: false,
                link: false,
            }
        }
        Some(Mode::Command(words)) => {
            args.words = words;
            return crate::background::one_shot(&args);
        }
        None if args.address.is_some() => Start::Login {
            fresh: false,
            link: false,
        },
        None => Start::Usual,
    };
    if args
        .address
        .as_deref()
        .is_some_and(links::holds_secret_link)
    {
        err!("{LINK_NOT_ON_COMMAND_LINE}");
        return ExitCode::FAILURE;
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        err!(
            "heimdall-cli needs a terminal to log in or to take commands one after another. Without one, give it a command to run, such as heimdall-cli list, or run heimdall-cli daemon."
        );
        return ExitCode::FAILURE;
    }
    match run(args, &saved, start) {
        Ok(code) => code,
        Err(e) => {
            err!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args, saved: &Saved, start: Start) -> anyhow::Result<ExitCode> {
    let mut rl = LineEditor::new()?;
    rl.set_helper(Some(HideLinks));
    // Lines are drawn through the helper, to hide links, whatever the
    // terminal says of colours. Nothing is coloured.
    rl.set_color_mode(ColorMode::Forced);
    let in_line = Arc::new(AtomicBool::new(false));
    let printer = line_printer(rl.create_external_printer()?, in_line.clone());
    let state = Arc::new(Mutex::new(State::default()));
    let engine: Engine = Arc::new(Mutex::new(None));
    let talk = || {
        EventHandler::Conditional(Box::new(TalkKey {
            state: state.clone(),
            engine: engine.clone(),
            printer: printer.clone(),
        }))
    };
    rl.bind_sequence(KeyEvent(KeyCode::F(1), Modifiers::NONE), talk());
    // F10 quits, as Control+C does.
    rl.bind_sequence(
        KeyEvent(KeyCode::F(10), Modifiers::NONE),
        EventHandler::Simple(Cmd::Interrupt),
    );
    let line = Line {
        rl: &mut rl,
        in_line,
    };

    // Heimdall already runs here, as the daemon or in another terminal:
    // this one works it, with no login of its own. (Asking whether it runs
    // starts it, if systemd keeps its socket.)
    if start == Start::Usual && control::running() {
        return attached(line, &state, &engine, &printer);
    }
    hosted(line, &state, &engine, &printer, &args, saved, start)
}

/// The input line, and whether lines printed go above it.
struct Line<'a> {
    rl: &'a mut LineEditor,
    in_line: Arc<AtomicBool>,
}

impl Line<'_> {
    /// Reads a line typed, with the engine's lines above it meanwhile.
    fn read(&mut self, prompt: &str) -> rustyline::Result<String> {
        self.in_line.store(true, Ordering::Relaxed);
        let line = self.rl.readline(prompt);
        self.in_line.store(false, Ordering::Relaxed);
        line
    }
}

/// How a login started here went, as far as the terminal waiting for it
/// needs to know.
#[derive(Debug, PartialEq)]
enum Ready {
    In,
    Out,
    /// The account asks for a second-factor code.
    Code {
        totp: bool,
        problem: Option<String>,
    },
}

/// Logs in and runs Heimdall here, serving the control socket.
fn hosted(
    mut line: Line,
    state: &Arc<Mutex<State>>,
    engine: &Engine,
    printer: &Printer,
    args: &Args,
    saved: &Saved,
    start: Start,
) -> anyhow::Result<ExitCode> {
    // Scripts and other terminals reach this one through the control
    // socket while it runs. Logging in on purpose, it is served once in:
    // asking first would start the Heimdall that systemd runs, before
    // there is a login for it.
    let sender: Arc<Mutex<Option<CommandSender>>> = Arc::default();
    let hub = Hub::new();
    let serve = {
        let (hub, sender) = (hub.clone(), sender.clone());
        move || {
            let sender = sender.clone();
            hub.serve(move |command| {
                if let Some(s) = sender.lock().as_ref() {
                    s.send(command);
                }
            })
        }
    };
    if start == Start::Usual
        && let Err(e) = serve()
    {
        tracing::info!("no control socket: {e}");
    }

    let (fresh, from_input, signing_up) = match start {
        Start::Usual => (false, false, None),
        Start::Login { fresh, link } => (fresh, link, None),
        Start::Signup { invite } => (true, false, Some(invite)),
    };
    let mut link = None;
    let mut signup: Option<Box<SignupDetails>> = None;
    let mut invited = None;
    // A channel from a link, added once logged in.
    let join_after: Arc<Mutex<Option<String>>> = Arc::default();
    if from_input {
        let pasted = match rpassword::prompt_password("Paste the link (it is not shown): ") {
            Ok(text) => text,
            Err(_) => return Ok(ExitCode::FAILURE),
        };
        match typed(&pasted) {
            Typed::Login(l) => link = Some(l),
            Typed::Invite(i) => invited = Some(i),
            Typed::Channel { link, what } => {
                out!(
                    "That is {}. It is added once you are logged in.",
                    printable(&what)
                );
                *join_after.lock() = Some(link);
            }
            Typed::Address(_) | Typed::BadLink => {
                out!("That is not a Heimdall link this version can read.");
                return Ok(ExitCode::FAILURE);
            }
        }
    }
    if signing_up.is_some() || invited.is_some() {
        let given = signing_up.and(args.address.clone());
        match ask_signup(
            &mut line,
            given,
            signing_up == Some(true),
            invited.take(),
            &join_after,
        ) {
            Next::SignUp(s) => signup = Some(s),
            Next::LogIn(l) => link = Some(l),
            Next::Quit => return Ok(ExitCode::FAILURE),
        }
    }
    // As in the desktop app: never a link that would send its token in the
    // clear to another computer.
    if let Some(l) = &link
        && let Err(why) = links::link_server_host(&l.server, &l.address)
    {
        out!("{}", printable(&why));
        return Ok(ExitCode::FAILURE);
    }
    let mut address = match (&link, &signup, args.address.clone()) {
        (Some(l), _, _) => l.address.clone(),
        (None, Some(s), _) => s.address.clone(),
        (None, None, Some(a)) => a,
        (None, None, None) => saved.address.clone(),
    };
    let remember = !args.no_remember;
    // Which login engine events belong to: those of an earlier one, still
    // on their way, are left out.
    let session = Arc::new(AtomicU64::new(0));
    // Logging in on purpose, the saved login is not used the first time.
    let mut skip_saved = fresh;

    loop {
        // --- log in ---------------------------------------------------------
        // The full address: this computer's keys for it are kept by it.
        if !address.contains('@') {
            if !address.trim().is_empty() {
                out!("Type your full address, such as name@example.org.");
            }
            let text = match line.read(ADDRESS_PROMPT) {
                Ok(text) => text,
                Err(_) => return Ok(ExitCode::SUCCESS),
            };
            match typed(&text) {
                Typed::Address(a) => address = a,
                Typed::Login(l) => match confirm_login_link(&mut line, &l) {
                    Some(true) => {
                        address = l.address.clone();
                        link = Some(l);
                    }
                    Some(false) => {}
                    None => return Ok(ExitCode::SUCCESS),
                },
                Typed::Invite(i) => {
                    match ask_signup(&mut line, None, false, Some(i), &join_after) {
                        Next::SignUp(s) => {
                            address = s.address.clone();
                            signup = Some(s);
                        }
                        Next::LogIn(l) => {
                            address = l.address.clone();
                            link = Some(l);
                        }
                        Next::Quit => return Ok(ExitCode::SUCCESS),
                    }
                }
                Typed::Channel { link, what } => {
                    out!(
                        "That is {}. It is added once you are logged in.",
                        printable(&what)
                    );
                    *join_after.lock() = Some(link);
                }
                Typed::BadLink => out!("That is not a Heimdall link this version can read."),
            }
            continue;
        }
        let refused = std::mem::take(&mut state.lock().refused);
        let server = args
            .server
            .clone()
            .or_else(|| link.as_ref().map(|l| l.server.clone()))
            .or_else(|| signup.as_ref().and_then(|s| s.server.clone()))
            .or_else(|| Saved::load().servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        // A token from the web page is kept like a device token, when
        // remembering; otherwise it is given back on leaving.
        let mut from_browser = None;
        let mut from_link = false;
        // Signing up: whether with an invitation, to say what may help if
        // the server turns it down.
        let mut signup_invited = None;
        let (secret, saved_login) = if let Some(s) = signup.take() {
            signup_invited = Some(s.invite.is_some());
            (
                Secret::Signup {
                    password: s.password.into(),
                    invite: s.invite,
                    note: s.note,
                },
                None,
            )
        } else if let Some(l) = link.take() {
            from_link = true;
            (Secret::Token(l.token), None)
        } else if let Some(token) = (!refused && !skip_saved && remember)
            .then(|| links::saved_token(&address))
            .flatten()
        {
            (Secret::Token(token), Some(address.clone()))
        } else if args.browser {
            match browser_login(&mut line, &server, &address) {
                Some(token) => {
                    from_browser = Some(token.clone());
                    (Secret::Token(token), Some(address.clone()))
                }
                None => match line.read("Press Enter to try again, or Control+D to quit. ") {
                    Ok(_) => continue,
                    Err(_) => return Ok(ExitCode::FAILURE),
                },
            }
        } else {
            match rpassword::prompt_password(format!("Password for {address}: ")) {
                Ok(p) if !p.is_empty() => (Secret::Password(p.into()), None),
                Ok(_) => {
                    out!("No password typed. Type your address again, or press Control+D to quit.");
                    address.clear();
                    continue;
                }
                Err(_) => return Ok(ExitCode::FAILURE),
            }
        };
        skip_saved = false;
        let uses_password = matches!(secret, Secret::Password(_) | Secret::Signup { .. });
        let temporary = from_browser.is_some() && !remember;
        // Logging in on purpose with nothing served yet: in, or not, before
        // the input line opens, and what next is said here. So too for a
        // sign-up, which may not get in.
        let first_in = start != Start::Usual && !hub.serving();
        let wait_first = first_in || signup_invited.is_some();
        *state.lock() = State {
            remember,
            saved_login: saved_login.filter(|_| remember),
            new_token: from_browser,
            quitting: wait_first,
            ..State::default()
        };
        out!("Connecting...");
        let (closed_tx, closed_rx) = mpsc::channel();
        // Told once the login is through (true) or has failed (false).
        let (ready_tx, ready_rx) = mpsc::channel();
        let login = Login {
            server: server.clone(),
            username: address.clone(),
            secret,
            remember_as: (remember && (uses_password || from_link))
                .then(|| format!("{} (terminal)", links::device_label())),
            key_store: links::key_store(&address),
            keep_trying: false,
        };
        let mine = session.fetch_add(1, Ordering::SeqCst) + 1;
        // Set when this terminal leaves the session to another Heimdall:
        // its end is not news.
        let mute = Arc::new(AtomicBool::new(false));
        let handle = {
            let state = state.clone();
            let printer = printer.clone();
            // What is kept goes under the address typed, not the one the
            // server answers with (the engine checks they agree anyway).
            let typed = address.clone();
            let (hub, session, mute) = (hub.clone(), session.clone(), mute.clone());
            let (join_after, sender) = (join_after.clone(), sender.clone());
            engine::start(login, move |event| {
                if session.load(Ordering::SeqCst) != mine {
                    return;
                }
                if mute.load(Ordering::SeqCst) {
                    if matches!(event, Event::Closed(_)) {
                        let _ = closed_tx.send(());
                    }
                    return;
                }
                hub.publish(&event);
                let ready = match &event {
                    Event::Connected { .. } => Some(Ready::In),
                    Event::Closed(_) => Some(Ready::Out),
                    Event::SecondFactorNeeded { totp, problem } => Some(Ready::Code {
                        totp: *totp,
                        problem: problem.clone(),
                    }),
                    _ => None,
                };
                on_event(event, &typed, &state, &printer, &closed_tx);
                // The engine run here talks where this terminal chose.
                let tell = selection_to_tell(&mut state.lock());
                if let Some(command) = tell
                    && let Some(s) = sender.lock().as_ref()
                {
                    s.send(command);
                }
                if ready == Some(Ready::In) {
                    // The channel from a link given before logging in.
                    let join = join_after.lock().take();
                    if let Some(link) = join
                        && let Some(s) = sender.lock().as_ref()
                    {
                        s.send(Command::JoinLink(link));
                    }
                }
                if let Some(ready) = ready {
                    let _ = ready_tx.send(ready);
                }
            })
        };
        // This computer's settings the engine uses.
        for command in Saved::load().engine_settings() {
            handle.send(command);
        }
        *sender.lock() = Some(handle.sender());
        *engine.lock() = Some(Backend::Here(handle));

        if wait_first {
            // In, or not; asking for a code on the way if the account has
            // a second factor.
            let got_in = loop {
                match ready_rx.recv() {
                    Ok(Ready::In) => break true,
                    Ok(Ready::Code { totp, problem }) => {
                        if let Some(problem) = problem {
                            out!("{}", printable(&problem));
                        }
                        let prompt = if totp {
                            "The 6-digit code from your authenticator app, or a backup code: "
                        } else {
                            "A backup code (or log in with heimdall-cli login --browser to use a passkey): "
                        };
                        match line.read(prompt) {
                            Ok(code) if !code.trim().is_empty() => {
                                if let Some(s) = sender.lock().as_ref() {
                                    s.send(Command::SecondFactor(code.trim().into()));
                                }
                            }
                            _ => {
                                if let Some(s) = sender.lock().as_ref() {
                                    s.send(Command::Quit);
                                }
                            }
                        }
                    }
                    Ok(Ready::Out) | Err(_) => break false,
                }
            };
            if !got_in {
                *sender.lock() = None;
                *engine.lock() = None;
                if state.lock().signup_pending {
                    // Next time, heimdall-cli login needs no address.
                    Saved::update(|s| {
                        s.address = address.clone();
                        if !server.is_empty() {
                            s.servers.insert(address.to_lowercase(), server.clone());
                        }
                    });
                    out!(
                        "Once an admin has approved it, log in with heimdall-cli login {address}."
                    );
                    return Ok(ExitCode::SUCCESS);
                }
                if let Some(invited) = signup_invited {
                    if !invited {
                        out!(
                            "If you have an invitation from the server, sign up with it: heimdall-cli account signup --invite."
                        );
                    }
                    if start != Start::Usual {
                        return Ok(ExitCode::FAILURE);
                    }
                    out!("Type an address to log in, or paste a Heimdall link.");
                    address.clear();
                    continue;
                }
                if state.lock().refused {
                    out!("Type the password again, or press Control+D to quit.");
                    skip_saved = true;
                    continue;
                }
                return Ok(ExitCode::FAILURE);
            }
            match if first_in { serve() } else { Ok(()) } {
                Ok(()) => state.lock().quitting = false,
                Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
                    // The daemon, perhaps started by systemd just now, or
                    // another terminal: it uses the login kept, so this
                    // one goes.
                    let kept = remember && links::saved_token(&address).is_some();
                    out!(
                        "{} Heimdall already runs on this computer, so this terminal leaves it to that one: work it with heimdall-cli on its own, or a command such as heimdall-cli talk Lobby. If it was logged in before, as you or someone else, restart it to use this login: systemctl --user restart heimdall.service.",
                        if kept {
                            "Logged in, and the login is kept on this computer."
                        } else {
                            "Logged in, but the login is not kept on this computer."
                        }
                    );
                    mute.store(true, Ordering::SeqCst);
                    *sender.lock() = None;
                    *engine.lock() = None;
                    let _ = closed_rx.recv_timeout(Duration::from_secs(3));
                    return Ok(if kept {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    });
                }
                Err(e) => {
                    state.lock().quitting = false;
                    tracing::info!("no control socket: {e}");
                }
            }
        }

        let again = input_loop(&mut line, state, engine, printer)?;

        // --- end of the session -----------------------------------------------
        state.lock().quitting = !again;
        let connected = state.lock().connected;
        if temporary && connected {
            // Not to be remembered: the login goes back, however the
            // session ends. The keys stay, as other logins of the account
            // on this computer share them.
            send(engine, Command::GiveBackLogin);
        }
        let got_in = state.lock().address.clone();
        *sender.lock() = None;
        *engine.lock() = None;
        if connected {
            let _ = closed_rx.recv_timeout(Duration::from_secs(3));
        }
        if !got_in.is_empty() {
            // Into what is kept now: the engine's thread kept the server
            // meanwhile, and other programs may have kept more.
            Saved::update(|s| s.address = got_in);
        }
        if !again {
            return Ok(ExitCode::SUCCESS);
        }
    }
}

/// How long a terminal attaching waits to hear the running Heimdall is
/// connected (or has stopped) before it opens the input line anyway.
const ATTACH_WAIT: Duration = Duration::from_secs(8);

/// Works the Heimdall that runs elsewhere, through the control socket.
fn attached(
    mut line: Line,
    state: &Arc<Mutex<State>>,
    engine: &Engine,
    printer: &Printer,
) -> anyhow::Result<ExitCode> {
    out!(
        "Heimdall is already running on this computer; this terminal works it, with no login of its own. To log in here instead, run heimdall-cli login."
    );
    {
        let mut s = state.lock();
        s.attached = true;
        // Until it is clear what is there, this terminal says what next.
        s.quitting = true;
    }
    let (closed_tx, closed_rx) = mpsc::channel();
    let (ready_tx, ready_rx) = mpsc::channel();
    // Keys typed from now until the input line opens, perhaps a password
    // for a prompt that does not come here, are neither shown nor kept.
    let held = HeldKeys::start();
    let remote = {
        let (state, printer) = (state.clone(), printer.clone());
        control::connect(move |event| {
            let connected = matches!(event, Event::Connected { .. });
            on_event(event, "", &state, &printer, &closed_tx);
            // Working another Heimdall: its choice stands until one is
            // made here.
            {
                let mut s = state.lock();
                s.told_selected = Some(s.current.clone());
            }
            if connected {
                let _ = ready_tx.send(());
            }
        })?
    };
    *engine.lock() = Some(Backend::Remote(remote));
    let deadline = Instant::now() + ATTACH_WAIT;
    let ready = loop {
        if ready_rx.try_recv().is_ok() {
            break true;
        }
        if closed_rx.try_recv().is_ok() {
            // It said why, such as that it has no login.
            drop(held);
            *engine.lock() = None;
            out!(
                "Nothing to work here, so this terminal leaves. To log in, run heimdall-cli login."
            );
            return Ok(ExitCode::FAILURE);
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    drop(held);
    state.lock().quitting = false;
    if !ready {
        out!(
            "The Heimdall running here is not connected to its server yet; it keeps trying. Commands that need the server work once it says it is connected. Type quit to leave."
        );
    }
    input_loop(&mut line, state, engine, printer)?;
    state.lock().quitting = true;
    *engine.lock() = None;
    Ok(ExitCode::SUCCESS)
}

/// The terminal set not to show or act on keys typed, until dropped; then
/// what was typed meanwhile is thrown away and the terminal is as it was.
struct HeldKeys(Option<rustix::termios::Termios>);

impl HeldKeys {
    fn start() -> HeldKeys {
        use rustix::termios::{LocalModes, OptionalActions, tcgetattr, tcsetattr};
        let stdin = std::io::stdin();
        let Ok(was) = tcgetattr(&stdin) else {
            return HeldKeys(None);
        };
        let mut quiet = was.clone();
        // Not shown, and Control+C waits too, so the terminal is always put
        // back as it was.
        quiet
            .local_modes
            .remove(LocalModes::ECHO | LocalModes::ISIG);
        if tcsetattr(&stdin, OptionalActions::Now, &quiet).is_err() {
            return HeldKeys(None);
        }
        HeldKeys(Some(was))
    }
}

impl Drop for HeldKeys {
    fn drop(&mut self) {
        use rustix::termios::{OptionalActions, QueueSelector, tcflush, tcsetattr};
        let Some(was) = self.0.take() else { return };
        let stdin = std::io::stdin();
        let _ = tcflush(&stdin, QueueSelector::IFlush);
        let _ = tcsetattr(&stdin, OptionalActions::Now, &was);
    }
}

/// The input line, until the user leaves (false) or asks to log in again
/// (true).
fn input_loop(
    line: &mut Line,
    state: &Arc<Mutex<State>>,
    engine: &Engine,
    printer: &Printer,
) -> anyhow::Result<bool> {
    let (state, engine) = (state.clone(), engine.clone());
    let again = loop {
        let text = match line.read("") {
            Ok(text) => text,
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => break false,
            Err(e) => return Err(e.into()),
        };
        // Recovery words are a secret: never kept in the history, and
        // asked for unseen when not given. So are login links and
        // invitations.
        let (with_words, wants_words) = recovery(&text);
        let secret_link = links::holds_secret_link(&text);
        if !text.trim().is_empty() && !with_words && !wants_words && !secret_link {
            let _ = line.rl.add_history_entry(text.trim());
        }
        if secret_link {
            // Pasted here: taken as account paste takes it.
            open_pasted(&text, &state, &engine);
            continue;
        }
        if is_signup(&text.split_whitespace().collect::<Vec<_>>()) {
            out!("To sign up for another account, quit, then run heimdall-cli account signup.");
            continue;
        }
        let input = if wants_words && !state.lock().attached {
            match rpassword::prompt_password("Your twelve recovery words (not shown): ") {
                Ok(words) if !words.trim().is_empty() => Input::Engine(Command::Recover(
                    words
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .into(),
                )),
                _ => {
                    out!("Left as it was.");
                    continue;
                }
            }
        } else {
            let s = state.lock();
            commands::parse(
                &text,
                &Context {
                    items: &s.items,
                    current: s.current.as_ref(),
                },
            )
        };
        match input {
            Input::Toggle => toggle(&state, &engine, printer),
            Input::TalkTo(target) => {
                {
                    let mut s = state.lock();
                    s.current = Some(target);
                    s.talking = false;
                }
                tell_selected(&state, &engine);
                toggle(&state, &engine, printer);
            }
            Input::TalkStatus => {
                let s = state.lock();
                out!("{}", printable(&s.talk.describe(s.connected)));
            }
            Input::Stop => {
                state.lock().talking = false;
                send(&engine, Command::TalkStop);
            }
            Input::Go(target) => {
                out!(
                    "Talking goes to {}.",
                    printable(engine::target_name(&target))
                );
                state.lock().current = Some(target);
                tell_selected(&state, &engine);
            }
            Input::List => list(&state.lock()),
            Input::Help => {
                let s = state.lock();
                let channel_admin = s
                    .items
                    .iter()
                    .any(|i| matches!(i, Item::Channel(c) if c.admin));
                out!("{}", commands::help(s.admin, channel_admin));
            }
            Input::Sounds(arg) => out!("{}", printable(&sounds::command(&arg))),
            Input::Settings(ask) => {
                let text = settings(ask, &state, |c| send(&engine, c));
                if !text.is_empty() {
                    out!("{}", printable(&text));
                }
            }
            Input::Reply { item, text } => match reply(&state.lock(), item, text) {
                Ok(command) => send(&engine, command),
                Err(text) => out!("{}", printable(&text)),
            },
            Input::Original(item) => out!("{}", printable(&original(&state.lock(), item))),
            Input::React { item, emoji } => {
                let command = {
                    let s = state.lock();
                    commands::reaction(s.shown_of.clone(), item.of(&s.shown), &emoji)
                };
                match command {
                    Ok(command) => send(&engine, command),
                    Err(text) => out!("{}", printable(&text)),
                }
            }
            Input::Invitations(arg) => {
                let s = state.lock();
                match commands::invitations(&arg, &s.invitations, s.auto_join) {
                    Ok(command) => send(&engine, command),
                    Err(text) => out!("{}", printable(&text)),
                }
            }
            Input::Audio(arg) => {
                let deafened = state.lock().deafened;
                match commands::audio(&arg, deafened) {
                    Ok(command) => send(&engine, command),
                    Err(text) => out!("{}", printable(&text)),
                }
            }
            Input::ContactRequests(arg) => {
                let s = state.lock();
                match commands::contact_requests(&arg, &s.contact_requests) {
                    Ok(command) => send(&engine, command),
                    Err(text) => out!("{}", printable(&text)),
                }
            }
            Input::Say(text) => out!("{}", printable(&text)),
            Input::Missed => missed(&state.lock()),
            Input::Engine(command) | Input::Confirm(command, _)
                if state.lock().attached && !control::allowed(&command) =>
            {
                out!("{ONLY_WHERE_RUNNING}");
            }
            // Answers a login that is not through yet.
            Input::Engine(Command::SecondFactor(code)) => {
                send(&engine, Command::SecondFactor(code));
            }
            Input::Engine(command) => {
                let mut s = state.lock();
                if s.connected {
                    note_asked(&mut s, &command);
                    drop(s);
                    send(&engine, command);
                } else {
                    out!("{}", not_connected(&s));
                }
            }
            Input::ChangePassword | Input::ForgetDevice(_) if state.lock().attached => {
                out!("{ONLY_WHERE_RUNNING}");
            }
            Input::ChangePassword | Input::ForgetDevice(_) if !state.lock().connected => {
                out!("{}", not_connected(&state.lock()));
            }
            Input::ChangePassword => {
                let Some(old) = hidden("Your current password (it is not shown): ") else {
                    out!("Left as it was.");
                    continue;
                };
                let Some(new) = hidden("The new password: ") else {
                    out!("Left as it was.");
                    continue;
                };
                if hidden("The new password again: ").as_ref() != Some(&new) {
                    out!("The new passwords differ. Left as it was.");
                    continue;
                }
                if let Err(problem) = heimdall_core::check_new_password(&new) {
                    out!("{}. Left as it was.", printable(&problem));
                    continue;
                }
                out!("Changing the password...");
                send(
                    &engine,
                    Command::ChangePassword {
                        current: old.into(),
                        new: new.into(),
                    },
                );
            }
            Input::ForgetDevice(n) => {
                let found = commands::forget_device(n, &state.lock().devices);
                match found {
                    Err(text) => out!("{}", printable(&text)),
                    Ok((command, question)) => {
                        match line.read(&format!("{} Type yes to go ahead: ", printable(&question)))
                        {
                            Ok(a) if a.trim().eq_ignore_ascii_case("yes") => {
                                note_asked(&mut state.lock(), &command);
                                send(&engine, command);
                            }
                            Ok(_) => out!("Left as it was."),
                            Err(_) => break false,
                        }
                    }
                }
            }
            Input::PasteLink => {
                match rpassword::prompt_password("Paste the link (it is not shown): ") {
                    Ok(text) if !text.trim().is_empty() => open_pasted(&text, &state, &engine),
                    _ => out!("Left as it was."),
                }
            }
            Input::Confirm(command, question) => {
                match line.read(&format!("{question} Type yes to go ahead: ")) {
                    Ok(a) if a.trim().eq_ignore_ascii_case("yes") => send(&engine, command),
                    Ok(_) => out!("Left as it was."),
                    Err(_) => break false,
                }
            }
            Input::AdminShow if !state.lock().connected => {
                out!("{}", not_connected(&state.lock()));
            }
            Input::AdminShow => {
                state.lock().show_admin = true;
                send(
                    &engine,
                    Command::Send(ClientMessage::Admin(AdminRequest::State)),
                );
            }
            Input::Log(level) => {
                logs::set_level(level);
                Saved::update(|s| s.log = level.name().to_string());
                // The Heimdall running here too, if this terminal works
                // one.
                send(&engine, Command::Log(level));
                out!("{}", log_set(level));
            }
            Input::Logout if state.lock().attached => {
                out!(
                    "This terminal works the Heimdall already running on this computer, which keeps the login. To log out, stop it ({STOP_BACKGROUND}, or quit the program running it), then run heimdall-cli and type account logout."
                );
            }
            Input::Login if state.lock().attached => {
                out!(
                    "This terminal works the Heimdall already running on this computer, which logs in by itself. To log in again, as yourself or someone else, run heimdall-cli login; Heimdall in the background uses that login from its next start (systemctl --user restart heimdall.service)."
                );
            }
            Input::Logout => {
                let address = state.lock().address.clone();
                if !address.is_empty() && links::saved_token(&address).is_some() {
                    // This deletes the account's keys on this computer.
                    match line.read(
                        "Log out for good? This computer's encryption keys for the account are deleted too, so using it here again needs another of your devices or your recovery key. Type yes to go ahead: ",
                    ) {
                        Ok(a) if a.trim().eq_ignore_ascii_case("yes") => {}
                        Ok(_) => {
                            out!("Still logged in.");
                            continue;
                        }
                        Err(_) => break false,
                    }
                    send(
                        &engine,
                        Command::Send(ClientMessage::ForgetDevice { device: None }),
                    );
                    links::forget_token(&address);
                }
                out!("Logged out on this computer.");
                break false;
            }
            Input::Login => {
                if state.lock().connected {
                    out!("Already logged in.");
                } else {
                    break true;
                }
            }
            Input::Quit => break false,
        }
    };
    Ok(again)
}

/// Said in a terminal working the Heimdall running elsewhere, for what
/// only that program does.
const ONLY_WHERE_RUNNING: &str = "This terminal works the Heimdall already running on this computer. Linking devices, new keys, recovery, changing the password and logging out other devices are done there. For Heimdall running in the background, stop it (systemctl --user stop heimdall.socket heimdall.service), then run heimdall-cli on its own.";

/// What to say when the engine says talking is `on`, to `to`. A turn is
/// announced as it starts; its end only when this terminal stopped it or a
/// script did, as the engine says why itself otherwise.
pub(crate) fn talking_said(
    s: &mut State,
    on: bool,
    to: Option<&Target>,
    scripted: bool,
) -> Option<String> {
    let was = std::mem::replace(&mut s.engine_talking, on);
    // Our own key press already set it off.
    let by_us = !on && !s.talking;
    s.talking = on;
    // Working another Heimdall, every turn comes through the socket: only
    // the one running Heimdall tells a script's turns from its own.
    let script = scripted && !s.attached;
    let to = to.map_or("a conversation", engine::target_name);
    match (was, on) {
        (false, true) if script => Some(format!("A script started talking to {to}.")),
        (false, true) => Some(format!("Talking to {to}.")),
        (true, false) if by_us || script => Some("Stopped talking.".into()),
        _ => None,
    }
}

/// Says how many turns wait to be played, where.
pub(crate) fn missed(s: &State) {
    if s.missed.is_empty() {
        out!("No missed turns.");
    }
    for (target, n) in &s.missed {
        out!(
            "{}: {n} missed turn{}.",
            printable(engine::target_name(target)),
            if *n == 1 { "" } else { "s" }
        );
    }
}

pub(crate) fn list(s: &State) {
    if s.items.is_empty() {
        out!("No conversations yet.");
        return;
    }
    for (i, item) in s.items.iter().enumerate() {
        let chosen = if s.current.as_ref() == Some(&item.target()) {
            ", chosen"
        } else {
            ""
        };
        out!("{}. {}{chosen}", i + 1, printable(&item.label()));
    }
}

/// Logs in through the server's web page, approved on any device: shows
/// the address to open and the code to type there, then waits for the
/// approval. The token, or None after saying why not.
fn browser_login(_line: &mut Line, server: &str, address: &str) -> Option<engine::Hidden> {
    out!("Finding the server for {address}...");
    let name = format!("{} (terminal)", links::device_label());
    let login = match heimdall_core::oauth::DeviceLogin::start(server, address, &name) {
        Ok(login) => login,
        Err(e) if e.chain().any(|c| c.to_string() == oauth::NO_WEB_LOGIN) => {
            out!("{}.", oauth::NO_WEB_LOGIN);
            return None;
        }
        Err(e) => {
            out!(
                "Could not log in through the web page: {}.",
                printable(&format!("{e:#}"))
            );
            return None;
        }
    };
    out!("Open this address in a browser, on this or any other device, such as a phone:");
    out!("{}", printable(&login.verification_uri));
    out!(
        "Log in there as {address}, with your password or a passkey, and type this code: {}",
        printable(&login.user_code)
    );
    out!(
        "The code works for {} minutes. Waiting for the approval; press Control+C to give up.",
        login.expires_in.as_secs().div_ceil(60)
    );
    match login.finish(&AtomicBool::new(false)) {
        Ok(token) => Some(token),
        Err(e) => {
            out!("{}.", printable(&format!("{e:#}")));
            None
        }
    }
}

/// Where the address to log in as is asked for.
const ADDRESS_PROMPT: &str = "Your address, such as name@example.org, or paste a Heimdall link: ";

/// What a sign-up needs. Not printable: it holds the password.
struct SignupDetails {
    address: String,
    password: String,
    invite: Option<String>,
    note: String,
    /// Where to connect, from an invitation link.
    server: Option<String>,
}

/// What asking for a sign-up's details came to.
enum Next {
    SignUp(Box<SignupDetails>),
    /// A login link was pasted instead, and the user said to use it.
    LogIn(LoginLink),
    Quit,
}

/// Reads a password without showing it; None if none was typed.
fn hidden(prompt: &str) -> Option<String> {
    rpassword::prompt_password(prompt)
        .ok()
        .filter(|p| !p.is_empty())
}

/// Says what a login link pasted is for, and asks whether to log in with
/// it: Some(true) for yes, None if the user left.
fn confirm_login_link(line: &mut Line, link: &LoginLink) -> Option<bool> {
    // As in the desktop app: never a link that would send its token in
    // the clear to another computer.
    if let Err(why) = links::link_server_host(&link.server, &link.address) {
        out!("{}", printable(&why));
        return Some(false);
    }
    let what = HeimdallLink::Login(link.clone()).describe();
    let answer = line
        .read(&format!(
            "That is {}. Log in with it? Type yes to go ahead: ",
            printable(&what)
        ))
        .ok()?;
    let yes = answer.trim().eq_ignore_ascii_case("yes");
    if !yes {
        out!("Left as it was.");
    }
    Some(yes)
}

/// Asks what a sign-up needs: the invitation if `ask_invite` (hidden), the
/// address unless `given`, the password twice (hidden) and a note for the
/// admins. An invitation link fills in its code, server and domain; a
/// login link pasted for the address is used instead, if the user says
/// so; a channel link is kept in `join_after`.
fn ask_signup(
    line: &mut Line,
    mut given: Option<String>,
    ask_invite: bool,
    mut invited: Option<InviteLink>,
    join_after: &Mutex<Option<String>>,
) -> Next {
    out!("Signing up for a new Heimdall account.");
    let mut code = invited.as_ref().map(|i| i.code.clone());
    if ask_invite && code.is_none() {
        loop {
            let Ok(text) = rpassword::prompt_password(
                "Your invitation, its code or link (it is not shown), or Enter for none: ",
            ) else {
                return Next::Quit;
            };
            if text.trim().is_empty() {
                out!("Signing up without an invitation.");
                break;
            }
            match links::invite_code(&text) {
                Some((c, link)) => {
                    code = Some(c);
                    if link.is_some() {
                        invited = link;
                    }
                    break;
                }
                None => out!(
                    "That is not an invitation code or link. Try again, or press Enter for none."
                ),
            }
        }
    }
    if let Some(i) = &invited {
        out!("The invitation is for {}.", printable(&i.domain));
    }

    let address = loop {
        let text = match given.take() {
            Some(text) => text,
            None => {
                let prompt = match &invited {
                    Some(i) => format!(
                        "Name for your new account on {}, or a full address, or paste a Heimdall link: ",
                        printable(&i.domain)
                    ),
                    None => "Address for your new account, such as name@example.org, or paste a Heimdall link: ".to_string(),
                };
                match line.read(&prompt) {
                    Ok(text) => text,
                    Err(_) => return Next::Quit,
                }
            }
        };
        match typed(&text) {
            Typed::Address(a) => {
                match complete_address(&a, invited.as_ref().map(|i| i.domain.as_str())) {
                    Ok(address) => break address,
                    Err(why) => out!("{}", printable(&why)),
                }
            }
            Typed::Invite(i) => {
                out!(
                    "That is an invitation to sign up on {}: it is used for this sign-up.",
                    printable(&i.domain)
                );
                code = Some(i.code.clone());
                invited = Some(i);
            }
            Typed::Login(l) => match confirm_login_link(line, &l) {
                Some(true) => return Next::LogIn(l),
                Some(false) => {}
                None => return Next::Quit,
            },
            Typed::Channel { link, what } => {
                out!(
                    "That is {}. It is added once you are logged in.",
                    printable(&what)
                );
                *join_after.lock() = Some(link);
            }
            Typed::BadLink => out!("That is not a Heimdall link this version can read."),
        }
    };

    let password = loop {
        let Ok(first) = rpassword::prompt_password(format!(
            "Password for {} (it is not shown): ",
            printable(&address)
        )) else {
            return Next::Quit;
        };
        if first.is_empty() {
            out!("No password typed. Type one, or press Control+D to stop.");
            continue;
        }
        let Ok(again) = rpassword::prompt_password("The same password again: ") else {
            return Next::Quit;
        };
        if again != first {
            out!("The two passwords differ. Type them again.");
            continue;
        }
        break first;
    };
    let note = match line
        .read("A note for the server's admins, if they approve new accounts, or Enter for none: ")
    {
        Ok(note) => note.trim().to_string(),
        Err(_) => return Next::Quit,
    };
    Next::SignUp(Box::new(SignupDetails {
        address,
        password,
        invite: code,
        note,
        server: invited.and_then(|i| i.server),
    }))
}

/// A link given to account paste, or typed or pasted on the input line.
fn open_pasted(text: &str, state: &Mutex<State>, engine: &Engine) {
    match pasted(text) {
        Pasted::Join(link) => {
            let s = state.lock();
            if s.connected {
                drop(s);
                send(engine, Command::JoinLink(link));
            } else {
                out!("{}", not_connected(&s));
            }
        }
        Pasted::Say(text) => out!("{}", printable(&text)),
    }
}

/// An event from the engine, on its thread. `typed` is the address the
/// login was for.
pub(crate) fn on_event(
    event: Event,
    typed: &str,
    state: &Mutex<State>,
    printer: &Printer,
    closed: &mpsc::Sender<()>,
) {
    let say = |text: String| print(printer, text);
    {
        let mut s = state.lock();
        s.talk.event(&event);
        if matches!(event, Event::Connected { resumed: false, .. }) {
            s.told_selected = None;
        }
        // Another program, or a script, chose a conversation: this
        // terminal follows, so talking here goes there too.
        if let Event::TalkTargets {
            selected: Some(t), ..
        } = &event
            && s.current.as_ref() != Some(t)
            && s.items.iter().any(|i| &i.target() == t)
        {
            s.current = Some(t.clone());
            s.told_selected = Some(Some(t.clone()));
            drop(s);
            say(format!(
                "Talking goes to {}.",
                printable(engine::target_name(t))
            ));
        }
    }
    match event {
        Event::TalkTargets { .. } => {}
        Event::DeviceToken(token) => state.lock().new_token = Some(token),
        // The connection is down; the engine has said so, and gets it
        // back by itself. Commands still go to it: it refuses out loud
        // what needs the server.
        Event::Reconnecting => {
            let mut s = state.lock();
            s.reconnecting = true;
            s.talking = false;
            s.engine_talking = false;
        }
        // Back: the engine has said "Reconnected."; the session carried
        // on, so there is nothing to set up or say again.
        Event::Connected {
            admin,
            resumed: true,
            ..
        } => {
            let mut s = state.lock();
            s.reconnecting = false;
            s.connected = true;
            s.admin = admin;
        }
        Event::Connected {
            server,
            admin,
            address: theirs,
            ..
        } => {
            // Attached to a Heimdall running elsewhere: its address.
            let address = if typed.is_empty() {
                theirs
            } else {
                typed.to_string()
            };
            let mut s = state.lock();
            s.connected = true;
            s.reconnecting = false;
            s.admin = admin;
            s.address = address.clone();
            let attached = s.attached;
            if let Some(token) = s.new_token.take()
                && s.remember
                && let Err(e) = links::save_token(&address, &token)
            {
                say(format!(
                    "Could not keep the login on this computer, so you will need your password next time: {e}."
                ));
            }
            drop(s);
            // The program running Heimdall keeps its own.
            if !attached {
                Saved::update(|saved| {
                    saved.address = address.clone();
                    saved.servers.insert(address.to_lowercase(), server);
                });
            }
            say("F1 or Enter talks; type help for commands.".into());
            if admin {
                say("You are an admin of this server: type admin.".into());
            }
        }
        Event::OwnStatus(status) => {
            state.lock().status = status.clone();
            say(format!("Your status: {}.", describe_status(&status)));
        }
        Event::OwnProfile { display_name } => state.lock().display_name = display_name,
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
        } => say(commands::audience_lines(
            &conversation,
            &hearers,
            online,
            &strangers,
        )),
        Event::Warning(text) => say(format!("Warning: {text}")),
        // The engine has said it; help lists the commands from now on.
        Event::AdminChanged { admin, .. } => {
            state.lock().admin = admin;
            if admin {
                say("Type admin for server administration.".into());
            }
        }
        Event::Admin {
            pending,
            accounts,
            bots,
            settings,
        } => {
            let mut s = state.lock();
            let show = std::mem::take(&mut s.show_admin);
            for p in &pending {
                if s.pending_seen.insert(p.name.clone()) && !show {
                    let note = if p.note.is_empty() {
                        String::new()
                    } else {
                        format!(": {}", p.note)
                    };
                    say(format!(
                        "{} asks for an account{note}. Type server approve {} or server reject {}.",
                        p.name, p.name, p.name
                    ));
                }
            }
            for b in &bots {
                if s.pending_seen.insert(format!("bot {}", b.name)) && !show {
                    say(heimdall_core::commands::bot_request_line(b));
                }
            }
            drop(s);
            if show {
                for line in heimdall_core::commands::settings_lines(&settings) {
                    say(line);
                }
                if pending.is_empty() {
                    say("Nobody is waiting for an account.".into());
                }
                for p in &pending {
                    let note = if p.note.is_empty() {
                        String::new()
                    } else {
                        format!(", saying: {}", p.note)
                    };
                    say(format!("Waiting: {}{note}.", p.name));
                }
                for b in &bots {
                    say(heimdall_core::commands::bot_request_line(b));
                }
                say(heimdall_core::commands::accounts_line(&accounts));
            }
        }
        Event::Lists { channels, contacts } => {
            let mut s = state.lock();
            s.items = channels
                .into_iter()
                .map(Item::Channel)
                .chain(contacts.into_iter().map(Item::Contact))
                .collect();
            let first = !std::mem::replace(&mut s.lists_seen, true);
            match &s.current {
                Some(t) if !s.items.iter().any(|i| &i.target() == t) => {
                    s.current = None;
                    say("The conversation you had chosen is gone from your lists. Choose another with go.".into());
                }
                None if first => {
                    // Start on Echo, so F1 can be tried at once.
                    s.current = s
                        .items
                        .iter()
                        .find(|i| matches!(i, Item::Contact(c) if is_echo(&c.name)))
                        .map(Item::target);
                }
                _ => {}
            }
        }
        Event::Say(text) => say(text),
        Event::Invitations { waiting, auto_join } => {
            let mut s = state.lock();
            s.invitations = waiting;
            s.auto_join = auto_join;
        }
        Event::ContactRequests { waiting } => state.lock().contact_requests = waiting,
        Event::Deafened(on) => state.lock().deafened = on,
        Event::Vox(_) => {}
        Event::Sort { account, here } => {
            let mut s = state.lock();
            s.sort = account;
            s.sort_here = here;
        }
        Event::ChannelLink {
            channel,
            link,
            private,
        } => say(if private {
            format!(
                "Link to {channel}: {link} Anyone with it can join, until the channel moves to a new key."
            )
        } else {
            format!("Link to {channel}: {link}")
        }),
        Event::Secured(_) | Event::Linked => {}
        Event::Item {
            conversation,
            item,
            live,
        } => {
            let shows = {
                let mut s = state.lock();
                // The history shown follows what comes, so `history reply
                // last` answers a message that just came.
                if s.shown_of.as_ref() == Some(&conversation) {
                    heimdall_core::history::place(&mut s.shown, item.clone());
                }
                live && !item.own && shows_live(&s, &conversation)
            };
            if shows && let Some(text) = item.announcement(engine::target_name(&conversation)) {
                say(text);
            }
        }
        Event::History {
            conversation,
            items,
        } => {
            let name = engine::target_name(&conversation);
            if items.is_empty() {
                say(format!("Nothing kept of {name} on this computer."));
            } else {
                say(format!("History of {name}:"));
                for line in commands::history_lines(&items) {
                    say(line);
                }
            }
            let mut s = state.lock();
            s.shown_of = Some(conversation);
            s.shown = items;
        }
        Event::Missed(counts) => state.lock().missed = counts,
        Event::Retention {
            conversation,
            retention,
        } => say(format!(
            "The server now keeps {} of {}.",
            engine::describe_retention(&retention),
            engine::target_name(&conversation)
        )),
        Event::Nudged { .. }
        | Event::ItemRemoved { .. }
        | Event::Announcement { .. }
        | Event::Motd(_)
        | Event::Keep(_) => {}
        Event::Talking { on, to, scripted } => {
            let said = talking_said(&mut state.lock(), on, to.as_ref(), scripted);
            if let Some(text) = said {
                say(text);
            }
        }
        Event::NeedsLink { .. } => say(
            "Here, type account startover to start over with new keys, or account recover to give your twelve recovery words.".into(),
        ),
        Event::RecoveryKey { words } => {
            say("Your recovery key. Write these twelve words down and keep them private; they get your account back without another device:".into());
            say(words.expose().to_string());
        }
        Event::LinkRequested if state.lock().attached => say(
            "A new device wants to be linked. Link it in the program running Heimdall, with the code the new device shows.".into(),
        ),
        Event::LinkRequested => {
            say("A new device wants to be linked. Type account link followed by the code it shows.".into())
        }
        Event::SafetyWords { contact, words } => {
            say(format!("Safety words with {contact}, in two rows."));
            for row in &words {
                say(format!("{}.", row.line()));
            }
            say(format!(
                "Compare both rows with {contact}, who sees the same two rows in the same order. If they match, type contact verify {contact}."
            ));
        }
        Event::KeysChanged { contact, verified } => {
            if verified {
                say(format!(
                    "{contact}'s audio is held until you type contact accept {contact}, best after comparing safety words again with contact words {contact}."
                ));
            }
        }
        Event::SignupPending { .. } => state.lock().signup_pending = true,
        Event::SecondFactorNeeded { totp, problem } => {
            // A terminal waiting for this login asks for the code itself.
            if !state.lock().quitting {
                if let Some(problem) = problem {
                    say(problem);
                }
                say(if totp {
                    "Your account asks for a second factor. Type account code followed by the 6-digit code from your authenticator app, or a backup code.".into()
                } else {
                    "Your account asks for a second factor. Type account code followed by a backup code, or log in with heimdall-cli login --browser to use a passkey.".into()
                });
            }
        }
        Event::Security(event) => say(commands::security_lines(&event)),
        Event::PasswordChanged => {
            // The new token comes first: it replaces the login kept.
            let mut s = state.lock();
            let token = s.new_token.take();
            let address = s.address.clone();
            let remember = s.remember;
            drop(s);
            if let Some(token) = token
                && remember
                && !address.is_empty()
                && let Err(e) = links::save_token(&address, &token)
            {
                say(format!(
                    "Could not keep the new login on this computer, so you will need your new password next time: {e}."
                ));
            }
        }
        Event::Devices(devices) => {
            let mut s = state.lock();
            let show = std::mem::take(&mut s.show_devices);
            let others = devices.iter().any(|d| !d.this_device);
            let text = commands::device_lines(&devices);
            s.devices = devices;
            drop(s);
            if show {
                say(text);
                if others {
                    say("To log one out, type account forget-device and its number.".into());
                }
            }
        }
        Event::InviteCreated { invite, code, link } => {
            if std::mem::take(&mut state.lock().show_invites) {
                say(commands::invite_made(&invite, &code, &link));
            }
        }
        Event::Invites(invites) => {
            if std::mem::take(&mut state.lock().show_invites) {
                say(commands::invite_lines(&invites));
            }
        }
        Event::LoginRefused(refusal) => {
            let mut s = state.lock();
            // After a lost connection too: the login kept here was ended
            // meanwhile, such as by a changed password.
            let saved_login = s
                .saved_login
                .take()
                .or_else(|| (s.connected && !s.attached && s.remember).then(|| s.address.clone()));
            // Only a login that is no good any more is forgotten: one
            // turned down for now (too many attempts, a server error) is
            // kept for next time.
            if refusal == Refusal::Invalid {
                s.refused = true;
                if let Some(address) = saved_login {
                    links::forget_token(&address);
                }
            }
        }
        Event::Closed(reason) => {
            let mut s = state.lock();
            let refused = s.refused;
            let quitting = s.quitting;
            let attached = s.attached;
            s.connected = false;
            s.reconnecting = false;
            s.talking = false;
            s.engine_talking = false;
            drop(s);
            say(reason.clone());
            if attached {
                if reason == control::STOPPED {
                    if !quitting {
                        say("The Heimdall this terminal worked has stopped. Press Control+D to leave, then run heimdall-cli again: it works the next Heimdall started here, or logs in itself.".into());
                    }
                    let _ = closed.send(());
                } else if !quitting {
                    // The program running Heimdall lost its server but
                    // carries on, and this terminal with it.
                    say("The Heimdall running here lost its connection to the server. This terminal carries on once it connects again.".into());
                }
                return;
            }
            if !quitting {
                say(if refused {
                    "Type account login to try again with your password, or quit.".into()
                } else {
                    "Type account login to connect again, or quit.".into()
                });
            }
            let _ = closed.send(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talking_is_said_once_with_where_it_goes() {
        let lobby = Target::Channel("Lobby".into());
        let mut s = State {
            // The chosen conversation is not where the turn goes.
            current: Some(Target::Contact("Echo".into())),
            ..State::default()
        };
        s.talking = true;
        assert_eq!(
            talking_said(&mut s, true, Some(&lobby), false).as_deref(),
            Some("Talking to Lobby.")
        );
        // Said again, such as when a second press is refused: not again.
        assert_eq!(talking_said(&mut s, true, Some(&lobby), false), None);
        s.talking = false;
        assert_eq!(
            talking_said(&mut s, false, Some(&lobby), false).as_deref(),
            Some("Stopped talking.")
        );

        // A script's turn, in the terminal running Heimdall.
        assert_eq!(
            talking_said(&mut s, true, Some(&lobby), true).as_deref(),
            Some("A script started talking to Lobby.")
        );
        assert_eq!(
            talking_said(&mut s, false, Some(&lobby), true).as_deref(),
            Some("Stopped talking.")
        );

        // Attached, this terminal's own turns come through the socket too.
        s.attached = true;
        assert_eq!(
            talking_said(&mut s, true, Some(&lobby), true).as_deref(),
            Some("Talking to Lobby.")
        );
    }

    #[test]
    fn options_and_words_on_the_command_line() {
        let parse = |line: &[&str]| Args::try_parse_from(line.iter().copied()).unwrap();
        // The daemon takes the address as a word or an option.
        for line in [
            &["heimdall-cli", "daemon", "kim@heimdall.test"][..],
            &["heimdall-cli", "daemon", "-a", "kim@heimdall.test"],
            &["heimdall-cli", "daemon", "--address", "kim@heimdall.test"],
            &["heimdall-cli", "-a", "kim@heimdall.test", "daemon"],
        ] {
            let args = parse(line);
            let address = match args.mode {
                Some(Mode::Daemon { who }) => who.or(args.address),
                other => panic!("{other:?}"),
            };
            assert_eq!(address.as_deref(), Some("kim@heimdall.test"), "{line:?}");
        }
        let args = parse(&["heimdall-cli", "login", "kim@heimdall.test", "--link"]);
        assert!(matches!(
            args.mode,
            Some(Mode::Login { who: Some(w), link: true }) if w == "kim@heimdall.test"
        ));
        // A command in one quoted word stays a command.
        let args = parse(&["heimdall-cli", "msg Lobby: meet @ five"]);
        assert!(matches!(&args.mode, Some(Mode::Command(w)) if w.len() == 1));
        assert!(!is_address("msg Lobby: meet @ five"));
        assert!(!is_address("@five"));
        assert!(!is_address("kim@"));
        assert!(is_address("kim@heimdall.test"));
        assert!(is_address("Kim@example.org"));
        assert!(!is_address(
            "heimdall://login?address=kim%40example.org&token=abc"
        ));
    }

    const LOGIN: &str = "heimdall://login?address=kim%40example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&token=abc";
    const INVITE: &str = "heimdall://invite?domain=example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&code=abcdefghijklmnopqrstuv";
    const CHANNEL: &str = "heimdall://channel/example.org/Book%20club";

    fn words(line: &[&str]) -> Vec<String> {
        line.iter().map(|w| w.to_string()).collect()
    }

    #[test]
    fn account_signup_takes_its_own_options() {
        let parse = |line: &[&str]| Args::try_parse_from(line.iter().copied()).unwrap();
        // It reaches main as command words, as any account command does.
        let args = parse(&[
            "heimdall-cli",
            "account",
            "signup",
            "kim@heimdall.test",
            "--invite",
        ]);
        let Some(Mode::Command(w)) = args.mode else {
            panic!()
        };
        assert!(is_signup(&w));
        assert!(!invite_on_command_line(&w));
        let signup = signup_args(&w).unwrap();
        assert_eq!(signup.who.as_deref(), Some("kim@heimdall.test"));
        assert!(signup.invite);
        assert!(!signup.no_remember);

        let w = words(&[
            "Acct",
            "Sign-Up",
            "--server",
            "ptt.heimdall.test",
            "--no-remember",
        ]);
        assert!(is_signup(&w));
        let signup = signup_args(&w).unwrap();
        assert_eq!(signup.who, None);
        assert!(!signup.invite);
        assert!(signup.no_remember);
        assert_eq!(signup.server.as_deref(), Some("ptt.heimdall.test"));

        assert!(!is_signup(&words(&["account", "devices"])));
        assert!(!is_signup(&words(&["account"])));
        assert!(!is_signup(&words(&["msg", "account", "signup"])));
        // The invitation is never a value on the command line.
        for line in [
            &["account", "signup", "--invite=abcdefghijklmnop"][..],
            &["account", "signup", "kim@heimdall.test", INVITE],
        ] {
            assert!(invite_on_command_line(&words(line)), "{line:?}");
        }
        assert!(
            signup_args(&words(&[
                "account",
                "signup",
                "kim@heimdall.test",
                "abcdefghijklmnop"
            ]))
            .is_err()
        );
        assert!(is_signup(
            &"account signup".split_whitespace().collect::<Vec<_>>()
        ));
    }

    #[test]
    fn links_typed_for_an_address_lead_where_they_should() {
        assert_eq!(
            typed(" kim@example.org "),
            Typed::Address("kim@example.org".into())
        );
        let Typed::Login(l) = typed(&format!("<{LOGIN}>")) else {
            panic!()
        };
        assert_eq!(l.address, "kim@example.org");
        let Typed::Invite(i) = typed(INVITE) else {
            panic!()
        };
        assert_eq!(i.server.as_deref(), Some("wss://ptt.example.org/ws"));
        assert_eq!(
            typed(CHANNEL),
            Typed::Channel {
                link: CHANNEL.into(),
                what: "a link to the channel Book club on example.org".into()
            }
        );
        assert_eq!(typed("heimdall://nothing"), Typed::BadLink);

        // A bare name is on the invitation's domain; another domain is not.
        assert_eq!(
            complete_address("kim", Some("example.org")).as_deref(),
            Ok("kim@example.org")
        );
        assert_eq!(
            complete_address("Kim@Example.org", Some("example.org")).as_deref(),
            Ok("Kim@Example.org")
        );
        assert!(complete_address("kim@heimdall.test", Some("example.org")).is_err());
        assert!(complete_address("kim", None).is_err());
        assert!(complete_address("", Some("example.org")).is_err());
        assert_eq!(
            complete_address("kim@heimdall.test", None).as_deref(),
            Ok("kim@heimdall.test")
        );

        // account paste: a channel is added; the others say what they are
        // for, never with their secret.
        assert_eq!(pasted(CHANNEL), Pasted::Join(CHANNEL.into()));
        for (link, says) in [
            (LOGIN, "heimdall-cli login --link"),
            (INVITE, "account signup --invite"),
            ("hello", "not a Heimdall link"),
        ] {
            let Pasted::Say(text) = pasted(link) else {
                panic!("{link}")
            };
            assert!(text.contains(says), "{text}");
            assert!(!text.contains("abc"), "{text}");
        }
    }

    #[test]
    fn answers_are_shown_where_they_were_asked() {
        let mut s = State::default();
        note_asked(&mut s, &Command::Send(ClientMessage::ListDevices));
        assert!(s.show_devices && !s.show_invites);
        let mut s = State::default();
        note_asked(
            &mut s,
            &Command::Send(ClientMessage::Invite {
                request: heimdall_proto::InviteRequest::List,
            }),
        );
        assert!(s.show_invites && !s.show_devices);
        let mut s = State::default();
        note_asked(
            &mut s,
            &Command::Send(ClientMessage::ForgetDevice { device: None }),
        );
        assert!(!s.show_devices);
    }

    #[test]
    fn secrets_stay_off_the_command_line() {
        for secret in [LOGIN, INVITE] {
            assert!(links::holds_secret_link(secret));
            // As typed or pasted on the input line, it shows as stars, as
            // wide as it is.
            let shown = HideLinks.highlight(secret, 0);
            assert_eq!(shown, "*".repeat(secret.len()));
            assert!(HideLinks.highlight_char(secret, 0, CmdKind::Other));
        }
        assert_eq!(starred("é heimdall"), "é*********");
        assert_eq!(HideLinks.highlight("list", 0), "list");
        assert_eq!(HideLinks.highlight(CHANNEL, 0), CHANNEL);
        assert!(!HideLinks.highlight_char("list", 0, CmdKind::Other));
        assert!(!links::holds_secret_link("msg Sam: see heimdall.test"));
        assert_eq!(recovery("account recover one two three"), (true, false));
        assert_eq!(recovery("account recover"), (false, true));
        assert_eq!(recovery("acct recover  "), (false, true));
        assert_eq!(recovery("msg Sam: account recover"), (false, false));
        assert_eq!(recovery("list"), (false, false));
    }
}
