//! The terminal: logging in, the input line, and printing what the engine
//! says.

use std::collections::HashSet;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc;

use parking_lot::Mutex;
use std::time::Duration;

use clap::{Parser, Subcommand};
use heimdall_core::control;
use heimdall_core::engine::{
    self, Command, CommandSender, Event, Handle, InvitationInfo, Login, Secret, describe_status,
    printable,
};
use heimdall_core::terminal::Saved;
use heimdall_core::{links, logs, sounds};
use heimdall_proto::{AdminRequest, ClientMessage, Target, is_echo};
use rustyline::error::ReadlineError;
use rustyline::{
    Cmd, ConditionalEventHandler, DefaultEditor, EventContext, EventHandler, ExternalPrinter,
    KeyCode, KeyEvent, Modifiers, RepeatCount,
};

use heimdall_core::commands::{self, Context, Input, Item};

/// Heimdall push-to-talk in a terminal.
///
/// With no command, or only an address, it is interactive: type commands,
/// F1 or Enter talks. With a command after it, such as `heimdall-cli
/// contact add sam@example.org` or `heimdall-cli talk Lobby`, it does that
/// through the Heimdall already running (`heimdall-cli daemon`, the
/// terminal UI, or another heimdall-cli) and ends. `heimdall-cli daemon`
/// runs Heimdall in the background, without a terminal or a desktop.
#[derive(Parser, Debug)]
#[command(version, about, disable_help_subcommand = true)]
pub(crate) struct Args {
    /// Your address, name@domain, or a heimdall://login link from the
    /// account page. Without one, the last address used.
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
    /// Runs Heimdall in the background with the saved login, for scripts,
    /// one-shot commands and other terminals, until stopped. It needs no
    /// terminal or desktop; systemd can run it as a user service.
    Daemon {
        /// Your address. Without one, the last address used.
        address: Option<String>,
    },
    /// Any command typed in heimdall-cli, such as `contact add
    /// sam@example.org` or `talk Lobby`, or your address to log in as.
    #[command(external_subcommand)]
    Command(Vec<String>),
}

/// Where the session stands, shared with the engine's thread and the keys.
#[derive(Default)]
pub(crate) struct State {
    pub(crate) items: Vec<Item>,
    /// The conversation F1 talks to.
    pub(crate) current: Option<Target>,
    /// Turns waiting to be played, per conversation.
    pub(crate) missed: Vec<(Target, u32)>,
    pub(crate) talking: bool,
    pub(crate) connected: bool,
    /// Our own address, once logged in.
    pub(crate) address: String,
    pub(crate) remember: bool,
    /// A token the server gave, saved once logged in.
    pub(crate) new_token: Option<String>,
    /// Logged in with a saved token: forget it if it is refused.
    pub(crate) saved_login: Option<String>,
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
    /// The user is leaving: no hint to log in again.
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

/// Prints above the input line as it is being typed.
fn line_printer(external: impl ExternalPrinter + Send + 'static) -> Printer {
    let external = Mutex::new(external);
    Arc::new(move |text: &str| {
        if external.lock().print(format!("{text}\n")).is_err() {
            println!("{text}");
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
        None => print(printer, "Not connected. Type account login."),
    }
}

fn send(engine: &Engine, command: Command) {
    if let Some(e) = engine.lock().as_ref() {
        e.send(command);
    }
}

pub fn main() -> ExitCode {
    let mut args = Args::parse();
    // First, before any other thread starts.
    heimdall_core::audio::prepare_openal(args.audio_driver.as_deref());
    let mut saved = Saved::load();
    logs::init(logs::Level::from_name(&saved.log));
    for problem in sounds::restore() {
        eprintln!("{}", printable(&problem));
    }
    match args.mode.take() {
        None => {}
        Some(Mode::Daemon { address }) => {
            if address.is_some() {
                args.address = address;
            }
            return crate::background::daemon(&args, &mut saved);
        }
        // A lone address or login link is who to log in as, not a command.
        Some(Mode::Command(words))
            if args.address.is_none()
                && words.len() == 1
                && (words[0].contains('@') || words[0].starts_with("heimdall:")) =>
        {
            args.address = words.into_iter().next();
        }
        Some(Mode::Command(words)) => {
            args.words = words;
            return crate::background::one_shot(&args);
        }
    }
    match run(args, &mut saved) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args, saved: &mut Saved) -> anyhow::Result<()> {
    let mut rl = DefaultEditor::new()?;
    let printer = line_printer(rl.create_external_printer()?);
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

    // Heimdall already runs here, as the daemon or in another terminal:
    // this one works it, with no login of its own.
    if control::running() {
        return attached(&mut rl, &state, &engine, &printer, saved);
    }
    // Scripts and other terminals reach this one through the control
    // socket while it runs.
    let sender: Arc<Mutex<Option<CommandSender>>> = Arc::default();
    let hub = {
        let sender = sender.clone();
        control::serve(move |command| {
            if let Some(s) = sender.lock().as_ref() {
                s.send(command);
            }
        })
        .inspect_err(|e| tracing::info!("no control socket: {e}"))
        .ok()
    };

    let mut link = args.address.as_deref().and_then(engine::parse_login_link);
    // As in the desktop app: never a link that would send its token in the
    // clear to another computer.
    if let Some(l) = &link
        && let Err(why) = links::link_server_host(&l.server, &l.address)
    {
        println!("{}", printable(&why));
        link = None;
    }
    let mut address = match (&link, args.address) {
        (Some(l), _) => l.address.clone(),
        (None, Some(a)) => a,
        (None, None) => saved.address.clone(),
    };
    let remember = !args.no_remember;

    loop {
        // --- log in ---------------------------------------------------------
        // The full address: this computer's keys for it are kept by it.
        if !address.contains('@') {
            if !address.trim().is_empty() {
                println!("Type your full address, such as name@example.org.");
            }
            match rl.readline("Your address: ") {
                Ok(a) => address = a.trim().to_string(),
                Err(_) => return Ok(()),
            }
            continue;
        }
        let refused = std::mem::take(&mut state.lock().refused);
        let server = args
            .server
            .clone()
            .or_else(|| link.as_ref().map(|l| l.server.clone()))
            .or_else(|| saved.servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        // A token from the web page is kept like a device token, when
        // remembering; otherwise it is given back on leaving.
        let mut from_browser = None;
        let (secret, saved_login) = if let Some(l) = link.take() {
            (Secret::Token(l.token), None)
        } else if let Some(token) = (!refused && remember)
            .then(|| links::saved_token(&address))
            .flatten()
        {
            (Secret::Token(token), Some(address.clone()))
        } else if args.browser {
            match browser_login(&mut rl, &server, &address) {
                Some(token) => {
                    from_browser = Some(token.clone());
                    (Secret::Token(token), Some(address.clone()))
                }
                None => match rl.readline("Press Enter to try again, or Control+D to quit. ") {
                    Ok(_) => continue,
                    Err(_) => return Ok(()),
                },
            }
        } else {
            match rpassword::prompt_password(format!("Password for {address}: ")) {
                Ok(p) if !p.is_empty() => (Secret::Password(p), None),
                Ok(_) => {
                    println!(
                        "No password typed. Type your address again, or press Control+D to quit."
                    );
                    address.clear();
                    continue;
                }
                Err(_) => return Ok(()),
            }
        };
        let uses_password = matches!(secret, Secret::Password(_));
        let temporary = from_browser.is_some() && !remember;
        {
            let mut s = state.lock();
            *s = State {
                remember,
                saved_login: saved_login.filter(|_| remember),
                new_token: from_browser,
                ..State::default()
            };
        }
        println!("Connecting...");
        let (closed_tx, closed_rx) = mpsc::channel();
        let login = Login {
            server,
            username: address.clone(),
            secret,
            remember_as: (remember && uses_password)
                .then(|| format!("{} (terminal)", links::device_label())),
            key_store: links::key_store(&address),
        };
        let handle = {
            let state = state.clone();
            let printer = printer.clone();
            // What is kept goes under the address typed, not the one the
            // server answers with (the engine checks they agree anyway).
            let typed = address.clone();
            let hub = hub.clone();
            engine::start(login, move |event| {
                if let Some(hub) = &hub {
                    hub.publish(&event);
                }
                on_event(event, &typed, &state, &printer, &closed_tx);
            })
        };
        *sender.lock() = Some(handle.sender());
        *engine.lock() = Some(Backend::Here(handle));

        let again = input_loop(&mut rl, &state, &engine, &printer, saved)?;

        // --- end of the session -----------------------------------------------
        state.lock().quitting = !again;
        let connected = state.lock().connected;
        if temporary && connected {
            // Not to be remembered: the login goes back, however the
            // session ends. The keys stay, as other logins of the account
            // on this computer share them.
            send(&engine, Command::GiveBackLogin);
        }
        let got_in = state.lock().address.clone();
        *sender.lock() = None;
        *engine.lock() = None;
        if connected {
            let _ = closed_rx.recv_timeout(Duration::from_secs(3));
        }
        if !got_in.is_empty() {
            saved.address = got_in;
            saved.store();
        }
        if !again {
            return Ok(());
        }
    }
}

/// Works the Heimdall that runs elsewhere, through the control socket.
fn attached(
    rl: &mut DefaultEditor,
    state: &Arc<Mutex<State>>,
    engine: &Engine,
    printer: &Printer,
    saved: &mut Saved,
) -> anyhow::Result<()> {
    println!("Heimdall is already running on this computer; this terminal works it.");
    state.lock().attached = true;
    let (closed_tx, _closed_rx) = mpsc::channel();
    let remote = {
        let (state, printer) = (state.clone(), printer.clone());
        control::connect(move |event| on_event(event, "", &state, &printer, &closed_tx))?
    };
    *engine.lock() = Some(Backend::Remote(remote));
    input_loop(rl, state, engine, printer, saved)?;
    state.lock().quitting = true;
    *engine.lock() = None;
    Ok(())
}

/// The input line, until the user leaves (false) or asks to log in again
/// (true).
fn input_loop(
    rl: &mut DefaultEditor,
    state: &Arc<Mutex<State>>,
    engine: &Engine,
    printer: &Printer,
    saved: &mut Saved,
) -> anyhow::Result<bool> {
    let (state, engine) = (state.clone(), engine.clone());
    let again = loop {
        let line = match rl.readline("") {
            Ok(line) => line,
            Err(ReadlineError::Interrupted | ReadlineError::Eof) => break false,
            Err(e) => return Err(e.into()),
        };
        if !line.trim().is_empty() {
            let _ = rl.add_history_entry(line.trim());
        }
        let input = {
            let s = state.lock();
            commands::parse(
                &line,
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
                println!("Talking goes to {}.", engine::target_name(&target));
                state.lock().current = Some(target);
            }
            Input::List => list(&state.lock()),
            Input::Help => {
                let s = state.lock();
                let channel_admin = s
                    .items
                    .iter()
                    .any(|i| matches!(i, Item::Channel(c) if c.admin));
                println!("{}", commands::help(s.admin, channel_admin));
            }
            Input::Sounds(arg) => println!("{}", printable(&sounds::command(&arg))),
            Input::Invitations(arg) => {
                let s = state.lock();
                match commands::invitations(&arg, &s.invitations, s.auto_join) {
                    Ok(command) => send(&engine, command),
                    Err(text) => println!("{}", printable(&text)),
                }
            }
            Input::Say(text) => println!("{}", printable(&text)),
            Input::Missed => missed(&state.lock()),
            Input::Engine(command) => {
                if state.lock().connected {
                    send(&engine, command);
                } else {
                    println!("Not connected. Type account login.");
                }
            }
            Input::Confirm(command, question) => {
                match rl.readline(&format!("{question} Type yes to go ahead: ")) {
                    Ok(a) if a.trim().eq_ignore_ascii_case("yes") => send(&engine, command),
                    Ok(_) => println!("Left as it was."),
                    Err(_) => break false,
                }
            }
            Input::AdminShow if !state.lock().connected => {
                println!("Not connected. Type account login.");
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
                saved.log = level.name().to_string();
                saved.store();
                println!("Diagnostic log {}.", level.name());
            }
            Input::Logout if state.lock().attached => {
                println!(
                    "This terminal works the Heimdall running in the background. To log out, stop it (systemctl --user stop heimdall), then run heimdall-cli and type account logout."
                );
            }
            Input::Login if state.lock().attached => {
                println!(
                    "This terminal works the Heimdall running in the background, which logs in by itself."
                );
            }
            Input::Logout => {
                let address = state.lock().address.clone();
                if !address.is_empty() && links::saved_token(&address).is_some() {
                    // This deletes the account's keys on this computer.
                    match rl.readline(
                            "Log out for good? This computer's encryption keys for the account are deleted too, so using it here again needs another of your devices or your recovery key. Type yes to go ahead: ",
                        ) {
                            Ok(a) if a.trim().eq_ignore_ascii_case("yes") => {}
                            Ok(_) => {
                                println!("Still logged in.");
                                continue;
                            }
                            Err(_) => break false,
                        }
                    send(&engine, Command::Send(ClientMessage::ForgetDevice));
                    links::forget_token(&address);
                }
                println!("Logged out on this computer.");
                break false;
            }
            Input::Login => {
                if state.lock().connected {
                    println!("Already logged in.");
                } else {
                    break true;
                }
            }
            Input::Quit => break false,
        }
    };
    Ok(again)
}

/// Says how many turns wait to be played, where.
pub(crate) fn missed(s: &State) {
    if s.missed.is_empty() {
        println!("No missed turns.");
    }
    for (target, n) in &s.missed {
        println!(
            "{}: {n} missed turn{}.",
            engine::target_name(target),
            if *n == 1 { "" } else { "s" }
        );
    }
}

pub(crate) fn list(s: &State) {
    if s.items.is_empty() {
        println!("No conversations yet.");
        return;
    }
    for (i, item) in s.items.iter().enumerate() {
        let chosen = if s.current.as_ref() == Some(&item.target()) {
            ", chosen"
        } else {
            ""
        };
        println!("{}. {}{chosen}", i + 1, printable(&item.label()));
    }
}

/// Logs in through the server's web page: shows the address to open and
/// reads back the code it gives. The token, or None after saying why not.
fn browser_login(rl: &mut DefaultEditor, server: &str, address: &str) -> Option<String> {
    println!("Finding the server for {address}...");
    let name = format!("{} (terminal)", links::device_label());
    let login = match heimdall_core::oauth::BrowserLogin::start(server, address, &name) {
        Ok(login) => login,
        Err(e) => {
            println!(
                "Could not log in through the web page: {}.",
                printable(&format!("{e:#}"))
            );
            return None;
        }
    };
    println!(
        "Open this address in a browser, on this or any other device. Log in there as {address} and allow the app:"
    );
    println!("{}", printable(&login.url));
    let code = match rl.readline("Then type the code the page shows: ") {
        Ok(code) if !code.trim().is_empty() => code,
        _ => return None,
    };
    match login.finish(&code) {
        Ok(token) => Some(token),
        Err(e) => {
            println!("{}.", printable(&format!("{e:#}")));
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
            if let Some(token) = s.new_token.take()
                && s.remember
                && let Err(e) = links::save_token(&address, &token)
            {
                say(format!(
                    "Could not keep the login on this computer, so you will need your password next time: {e}."
                ));
            }
            drop(s);
            let mut saved = Saved::load();
            saved.address = address.clone();
            saved.servers.insert(address.to_lowercase(), server);
            saved.store();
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
                        "{} asks for an account{note}. Type approve {} or reject {}.",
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
        Event::Talking(on) => {
            let mut s = state.lock();
            // Our own key press already set it; otherwise the engine ended
            // the turn and says why itself.
            let by_us = !on && !s.talking;
            s.talking = on;
            let to = s
                .current
                .as_ref()
                .map(|t| engine::target_name(t).to_string())
                .unwrap_or_default();
            drop(s);
            if on {
                say(format!("Talking to {to}."));
            } else if by_us {
                say("Stopped talking.".into());
            }
        }
        Event::NeedsLink { .. } => say(
            "Here, type account startover to start over with new keys, or account recover followed by your twelve recovery words.".into(),
        ),
        Event::RecoveryKey { words } => {
            say("Your recovery key. Write these twelve words down and keep them private; they get your account back without another device:".into());
            say(words.join(" "));
        }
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
        Event::LoginRefused => {
            let mut s = state.lock();
            s.refused = true;
            if let Some(address) = s.saved_login.take() {
                links::forget_token(&address);
            }
        }
        Event::Closed(reason) => {
            let mut s = state.lock();
            let refused = s.refused;
            let quitting = s.quitting;
            let attached = s.attached;
            s.connected = false;
            s.talking = false;
            drop(s);
            say(reason);
            if attached && !quitting {
                say("Press Control+D to leave, and start Heimdall again.".into());
            }
            if quitting || attached {
                let _ = closed.send(());
                return;
            }
            say(if refused {
                "Type account login to try again with your password, or quit.".into()
            } else {
                "Type account login to connect again, or quit.".into()
            });
            let _ = closed.send(());
        }
    }
}
