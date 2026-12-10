//! The terminal: logging in, the input line, and printing what the engine
//! says.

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
    self, Command, CommandSender, Event, Handle, InvitationInfo, Login, Refusal, Secret,
    describe_status, printable,
};
use heimdall_core::terminal::Saved;
use heimdall_core::{links, logs, sounds};
use heimdall_proto::{AdminRequest, ClientMessage, Target, is_echo};
use parking_lot::Mutex;
use rustyline::error::ReadlineError;
use rustyline::{
    Cmd, ConditionalEventHandler, DefaultEditor, EventContext, EventHandler, ExternalPrinter,
    KeyCode, KeyEvent, Modifiers, RepeatCount,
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
#[command(version, about, disable_help_subcommand = true)]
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
    /// Log in by allowing this app on the server's web page, in any
    /// browser, instead of typing your password here.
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
        /// never taken on the command line.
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
    #[command(external_subcommand)]
    Command(Vec<String>),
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
    /// Our own address, once logged in.
    pub(crate) address: String,
    pub(crate) remember: bool,
    /// A token the server gave, saved once logged in.
    pub(crate) new_token: Option<String>,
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
    pub(crate) auto_join: bool,
    /// The user is leaving, or the program says what to do next itself:
    /// no hint to log in again.
    pub(crate) quitting: bool,
    /// Working a Heimdall that runs elsewhere, through the control socket.
    pub(crate) attached: bool,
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

/// Whether text holds a login link, which works like a password.
pub(crate) fn holds_login_link(text: &str) -> bool {
    text.split_whitespace()
        .any(|w| w.to_lowercase().starts_with("heimdall:") && engine::parse_login_link(w).is_some())
}

pub(crate) const LINK_NOT_ON_COMMAND_LINE: &str = "A login link works like a password, and on the command line the shell's history and other programs can see it. Run heimdall-cli login --link and paste it when asked, where it is not shown.";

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
}

pub fn main() -> ExitCode {
    let mut args = Args::parse();
    // First, before any other thread starts.
    heimdall_core::audio::prepare_openal(args.audio_driver.as_deref());
    let saved = Saved::load();
    logs::init(logs::Level::from_name(&saved.log));
    for problem in sounds::restore() {
        err!("{}", printable(&problem));
    }
    let start = match args.mode.take() {
        Some(Mode::Daemon { who }) => {
            if who.is_some() {
                args.address = who;
            }
            if args.address.as_deref().is_some_and(holds_login_link) {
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
        Some(Mode::Command(words)) if words.iter().any(|w| holds_login_link(w)) => {
            err!("{LINK_NOT_ON_COMMAND_LINE}");
            return ExitCode::FAILURE;
        }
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
    if args.address.as_deref().is_some_and(holds_login_link) {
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
    let mut rl = DefaultEditor::new()?;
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
    rl: &'a mut DefaultEditor,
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

    let (fresh, from_input) = match start {
        Start::Usual => (false, false),
        Start::Login { fresh, link } => (fresh, link),
    };
    let mut link = None;
    if from_input {
        let pasted = match rpassword::prompt_password("Paste the login link (it is not shown): ") {
            Ok(text) => text,
            Err(_) => return Ok(ExitCode::FAILURE),
        };
        match engine::parse_login_link(pasted.trim()) {
            Some(l) => link = Some(l),
            None => {
                out!("That is not a Heimdall login link.");
                return Ok(ExitCode::FAILURE);
            }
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
    let mut address = match (&link, args.address.clone()) {
        (Some(l), _) => l.address.clone(),
        (None, Some(a)) => a,
        (None, None) => saved.address.clone(),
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
            match line.read("Your address: ") {
                Ok(a) => address = a.trim().to_string(),
                Err(_) => return Ok(ExitCode::SUCCESS),
            }
            continue;
        }
        let refused = std::mem::take(&mut state.lock().refused);
        let server = args
            .server
            .clone()
            .or_else(|| link.as_ref().map(|l| l.server.clone()))
            .or_else(|| Saved::load().servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        // A token from the web page is kept like a device token, when
        // remembering; otherwise it is given back on leaving.
        let mut from_browser = None;
        let mut from_link = false;
        let (secret, saved_login) = if let Some(l) = link.take() {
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
                Ok(p) if !p.is_empty() => (Secret::Password(p), None),
                Ok(_) => {
                    out!("No password typed. Type your address again, or press Control+D to quit.");
                    address.clear();
                    continue;
                }
                Err(_) => return Ok(ExitCode::FAILURE),
            }
        };
        skip_saved = false;
        let uses_password = matches!(secret, Secret::Password(_));
        let temporary = from_browser.is_some() && !remember;
        // Logging in on purpose with nothing served yet: in, or not, before
        // the input line opens, and what next is said here.
        let first_in = start != Start::Usual && !hub.serving();
        *state.lock() = State {
            remember,
            saved_login: saved_login.filter(|_| remember),
            new_token: from_browser,
            quitting: first_in,
            ..State::default()
        };
        out!("Connecting...");
        let (closed_tx, closed_rx) = mpsc::channel();
        // Told once the login is through (true) or has failed (false).
        let (ready_tx, ready_rx) = mpsc::channel();
        let login = Login {
            server,
            username: address.clone(),
            secret,
            remember_as: (remember && (uses_password || from_link))
                .then(|| format!("{} (terminal)", links::device_label())),
            key_store: links::key_store(&address),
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
                    Event::Connected { .. } => Some(true),
                    Event::Closed(_) => Some(false),
                    _ => None,
                };
                on_event(event, &typed, &state, &printer, &closed_tx);
                if let Some(ready) = ready {
                    let _ = ready_tx.send(ready);
                }
            })
        };
        *sender.lock() = Some(handle.sender());
        *engine.lock() = Some(Backend::Here(handle));

        if first_in {
            if !ready_rx.recv().unwrap_or(false) {
                *sender.lock() = None;
                *engine.lock() = None;
                if state.lock().refused {
                    out!("Type the password again, or press Control+D to quit.");
                    skip_saved = true;
                    continue;
                }
                return Ok(ExitCode::FAILURE);
            }
            match serve() {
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
        // asked for unseen when not given.
        let (with_words, wants_words) = recovery(&text);
        if !text.trim().is_empty() && !with_words && !wants_words {
            let _ = line.rl.add_history_entry(text.trim());
        }
        let input = if wants_words && !state.lock().attached {
            match rpassword::prompt_password("Your twelve recovery words (not shown): ") {
                Ok(words) if !words.trim().is_empty() => Input::Engine(Command::Recover(
                    words.split_whitespace().collect::<Vec<_>>().join(" "),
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
                toggle(&state, &engine, printer);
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
            Input::Invitations(arg) => {
                let s = state.lock();
                match commands::invitations(&arg, &s.invitations, s.auto_join) {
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
            Input::Engine(command) => {
                let s = state.lock();
                if s.connected {
                    drop(s);
                    send(&engine, command);
                } else {
                    out!("{}", not_connected(&s));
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
                if state.lock().attached {
                    out!(
                        "Diagnostic log {} in this terminal only. The Heimdall running here keeps its own until it starts again, then uses this one.",
                        level.name()
                    );
                } else {
                    out!("Diagnostic log {}.", level.name());
                }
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
                    send(&engine, Command::Send(ClientMessage::ForgetDevice));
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
const ONLY_WHERE_RUNNING: &str = "This terminal works the Heimdall already running on this computer. Linking devices, new keys and recovery are done there. For Heimdall running in the background, stop it (systemctl --user stop heimdall.socket heimdall.service), then run heimdall-cli on its own.";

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

/// Logs in through the server's web page: shows the address to open and
/// reads back the code it gives. The token, or None after saying why not.
fn browser_login(line: &mut Line, server: &str, address: &str) -> Option<String> {
    out!("Finding the server for {address}...");
    let name = format!("{} (terminal)", links::device_label());
    let login = match heimdall_core::oauth::BrowserLogin::start(server, address, &name) {
        Ok(login) => login,
        Err(e) => {
            out!(
                "Could not log in through the web page: {}.",
                printable(&format!("{e:#}"))
            );
            return None;
        }
    };
    out!(
        "Open this address in a browser, on this or any other device. Log in there as {address} and allow the app:"
    );
    out!("{}", printable(&login.url));
    let code = match line.read("Then type the code the page shows: ") {
        Ok(code) if !code.trim().is_empty() => code,
        _ => return None,
    };
    match login.finish(&code) {
        Ok(token) => Some(token),
        Err(e) => {
            out!("{}.", printable(&format!("{e:#}")));
            None
        }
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
    match event {
        Event::DeviceToken(token) => state.lock().new_token = Some(token),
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
        Event::OwnStatus(status) => say(format!("Your status: {}.", describe_status(&status))),
        // The engine has said it; help lists the commands from now on.
        Event::AdminChanged(admin) => {
            state.lock().admin = admin;
            if admin {
                say("Type admin for server administration.".into());
            }
        }
        Event::Admin {
            signups,
            pending,
            accounts,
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
            drop(s);
            if show {
                say(format!("Sign-ups: {}.", signups.as_str()));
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
                say(format!("{count}: {}.", names.join(", ")));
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
            live: true,
        } if !item.own => {
            if let heimdall_core::history::ItemKind::Text { text } = &item.kind {
                say(format!(
                    "{} in {}: {text}",
                    item.name,
                    engine::target_name(&conversation)
                ));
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
                for item in items {
                    say(item.line());
                }
            }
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
        | Event::Item { .. }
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
            say(words.join(" "));
        }
        Event::LinkRequested if state.lock().attached => say(
            "A new device wants to be linked. Link it in the program running Heimdall, with the code the new device shows.".into(),
        ),
        Event::LinkRequested => {
            say("A new device wants to be linked. Type account link followed by the code it shows.".into())
        }
        Event::SafetyWords { contact, words } => {
            say(format!("Safety words with {contact}: {}.", words.join(" ")));
            say(format!(
                "Compare them with {contact}. If they match, type contact verify {contact}."
            ));
        }
        Event::KeysChanged { contact, verified } => {
            if verified {
                say(format!(
                    "{contact}'s audio is held until you type contact accept {contact}, best after comparing safety words again with contact words {contact}."
                ));
            }
        }
        Event::LoginRefused(refusal) => {
            let mut s = state.lock();
            let saved_login = s.saved_login.take();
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

    #[test]
    fn secrets_stay_off_the_command_line() {
        assert!(holds_login_link(
            "heimdall://login?address=kim%40example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&token=abc"
        ));
        assert!(!holds_login_link("msg Sam: see heimdall.test"));
        assert_eq!(recovery("account recover one two three"), (true, false));
        assert_eq!(recovery("account recover"), (false, true));
        assert_eq!(recovery("acct recover  "), (false, true));
        assert_eq!(recovery("msg Sam: account recover"), (false, false));
        assert_eq!(recovery("list"), (false, false));
    }
}
