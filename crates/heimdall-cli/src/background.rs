//! Heimdall without the input line: one-shot commands given after the
//! program's name, and the daemon that runs Heimdall in the background
//! (from a terminal, or as a systemd user service) with no desktop.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use heimdall_core::commands::{self, Context, Input, Item};
use heimdall_core::control;
use heimdall_core::engine::{self, Command, CommandSender, Event, Login, Secret, printable};
use heimdall_core::terminal::Saved;
use heimdall_core::{links, sounds};
use heimdall_proto::{AdminRequest, ClientMessage};
use parking_lot::Mutex;

use crate::app::{Args, Printer, State, list, missed, on_event};

/// How long a one-shot command waits for the current state.
const CATCH_UP: Duration = Duration::from_secs(3);
/// A one-shot command ends after this long with nothing more said...
const QUIET: Duration = Duration::from_millis(1500);
/// ...or after this long in all.
const MOST: Duration = Duration::from_secs(10);

const NOT_RUNNING: &str = "Heimdall is not running here. Start it with heimdall-cli daemon, or systemctl --user start heimdall, or run heimdall-cli on its own to log in.";

/// Runs the command given after the program's name through the Heimdall
/// already running, prints what comes of it, and ends.
pub(crate) fn one_shot(args: &Args) -> ExitCode {
    let line = args.words.join(" ");
    let first = args.words.first().map(|w| w.to_lowercase());
    if !control::running() {
        if matches!(first.as_deref(), Some("help" | "h" | "?")) {
            println!("{}", commands::help(true, true));
            return ExitCode::SUCCESS;
        }
        eprintln!("{NOT_RUNNING}");
        return ExitCode::FAILURE;
    }

    let state = Arc::new(Mutex::new(State {
        attached: true,
        quitting: true,
        ..State::default()
    }));
    // Silent until the command is sent: what comes before is the state so
    // far, not news.
    let quiet = Arc::new(AtomicBool::new(true));
    let last = Arc::new(Mutex::new(Instant::now()));
    let printer: Printer = {
        let quiet = quiet.clone();
        Arc::new(move |text: &str| {
            if !quiet.load(Ordering::Relaxed) {
                println!("{text}");
            }
        })
    };
    let remote = {
        let (state, last, printer) = (state.clone(), last.clone(), printer.clone());
        let (closed_tx, _closed_rx) = mpsc::channel();
        control::connect(move |event| {
            *last.lock() = Instant::now();
            on_event(event, "", &state, &printer, &closed_tx);
        })
    };
    let remote = match remote {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{NOT_RUNNING} ({e})");
            return ExitCode::FAILURE;
        }
    };

    // The conversation list, so names can be found.
    let start = Instant::now();
    while start.elapsed() < CATCH_UP {
        std::thread::sleep(Duration::from_millis(50));
        if state.lock().lists_seen && last.lock().elapsed() > Duration::from_millis(200) {
            break;
        }
    }

    let input = {
        let s = state.lock();
        commands::parse(
            &line,
            &Context {
                items: &s.items,
                current: None,
            },
        )
    };
    let connected = state.lock().connected;
    let mut wait = false;
    let mut send = |command: Command| {
        remote.send(command);
        wait = true;
    };
    let mut code = ExitCode::SUCCESS;
    let mut fail = |text: &str| {
        eprintln!("{}", printable(text));
        code = ExitCode::FAILURE;
    };
    match input {
        Input::Toggle => fail("Say who to talk to: heimdall-cli talk NAME."),
        Input::TalkTo(target) => {
            println!(
                "Talking to {}. heimdall-cli stop ends the turn.",
                engine::target_name(&target)
            );
            remote.send(Command::TalkStart(target));
        }
        Input::Stop => remote.send(Command::TalkStop),
        Input::Go(_) => fail("To talk, type heimdall-cli talk NAME."),
        Input::List => {
            // Nothing is chosen for a single command.
            let mut s = state.lock();
            s.current = None;
            list(&s);
        }
        Input::Help => {
            let s = state.lock();
            let channel_admin = s
                .items
                .iter()
                .any(|i| matches!(i, Item::Channel(c) if c.admin));
            println!("{}", commands::help(s.admin, channel_admin));
        }
        Input::Missed => missed(&state.lock()),
        Input::Sounds(arg) => {
            println!("{}", printable(&sounds::command(&arg)));
            println!("Heimdall uses the new sounds once it starts again.");
        }
        Input::Invitations(arg) => {
            let (waiting, auto_join) = {
                let s = state.lock();
                (s.invitations.clone(), s.auto_join)
            };
            match commands::invitations(&arg, &waiting, auto_join) {
                Ok(command) => send(command),
                Err(text) => println!("{}", printable(&text)),
            }
        }
        Input::Say(text) => fail(&text),
        Input::Engine(_) | Input::Confirm(..) | Input::AdminShow if !connected => {
            fail("Heimdall is not connected to its server yet.")
        }
        Input::Engine(command) => send(command),
        Input::Confirm(command, _) if args.yes => send(command),
        Input::Confirm(_, question) => fail(&format!("{question} Add --yes to go ahead.")),
        Input::AdminShow => {
            state.lock().show_admin = true;
            send(Command::Send(ClientMessage::Admin(AdminRequest::State)));
        }
        Input::Log(level) => {
            let mut saved = Saved::load();
            saved.log = level.name().to_string();
            saved.store();
            println!(
                "Diagnostic log {} from the next start of Heimdall.",
                level.name()
            );
        }
        Input::Login | Input::Logout => {
            fail("To log in or out, run heimdall-cli on its own, with Heimdall stopped.")
        }
        Input::Quit => {}
    }

    if wait {
        *last.lock() = Instant::now();
        quiet.store(false, Ordering::Relaxed);
        let start = Instant::now();
        while start.elapsed() < MOST && last.lock().elapsed() < QUIET {
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    code
}

/// What the daemon waits for.
enum Note {
    Closed { refused: bool, got_in: bool },
    Stop,
}

/// Runs Heimdall in the background with the saved login, serving the
/// control socket, until stopped. Logs in again if the connection ends.
pub(crate) fn daemon(args: &Args, saved: &mut Saved) -> ExitCode {
    let sender: Arc<Mutex<Option<CommandSender>>> = Arc::default();
    let hub = {
        let sender = sender.clone();
        control::serve(move |command| {
            if let Some(s) = sender.lock().as_ref() {
                s.send(command);
            }
        })
    };
    let hub = match hub {
        Ok(h) => h,
        Err(e) => {
            eprintln!("Heimdall is already running here: {e}.");
            return ExitCode::FAILURE;
        }
    };

    let address = args
        .address
        .clone()
        .unwrap_or_else(|| saved.address.clone());
    if !address.contains('@') {
        eprintln!(
            "Log in once with heimdall-cli first, or give your address: heimdall-cli daemon name@example.org."
        );
        return ExitCode::FAILURE;
    }

    let (notes_tx, notes) = mpsc::channel();
    {
        let notes_tx = notes_tx.clone();
        if let Err(e) = ctrlc::set_handler(move || drop(notes_tx.send(Note::Stop))) {
            tracing::warn!("no signal handler: {e}");
        }
    }

    // The saved login; else a password, when someone is there to type it.
    let mut secret = match links::saved_token(&address) {
        Some(token) => Secret::Token(token),
        None if std::io::stdin().is_terminal() => {
            match rpassword::prompt_password(format!("Password for {address}: ")) {
                Ok(p) if !p.is_empty() => Secret::Password(p),
                _ => return ExitCode::FAILURE,
            }
        }
        None => {
            eprintln!(
                "No saved login for {address}. Log in once with heimdall-cli {address}, then start Heimdall again."
            );
            return ExitCode::FAILURE;
        }
    };

    let mut delay = Duration::from_secs(5);
    loop {
        let uses_password = matches!(secret, Secret::Password(_));
        let server = args
            .server
            .clone()
            .or_else(|| saved.servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        let login = Login {
            server,
            username: address.clone(),
            secret: secret.clone(),
            remember_as: uses_password.then(|| format!("{} (background)", links::device_label())),
            key_store: links::key_store(&address),
        };
        println!("Connecting as {address}...");
        let handle = {
            let (hub, notes_tx, address) = (hub.clone(), notes_tx.clone(), address.clone());
            let mut token = None;
            let (mut refused, mut got_in) = (false, false);
            engine::start(login, move |event| {
                hub.publish(&event);
                match event {
                    Event::DeviceToken(t) => token = Some(t),
                    Event::Connected { server, .. } => {
                        got_in = true;
                        // As the interactive client does: next time, no
                        // address or server is needed.
                        let mut saved = Saved::load();
                        saved.address = address.clone();
                        saved.servers.insert(address.to_lowercase(), server);
                        saved.store();
                        if let Some(t) = token.take()
                            && let Err(e) = links::save_token(&address, &t)
                        {
                            println!("Could not keep the login: {}.", printable(&e));
                        }
                        println!("Connected as {address}.");
                    }
                    Event::Say(text) => println!("{}", printable(&text)),
                    Event::LoginRefused => refused = true,
                    Event::Closed(reason) => {
                        println!("{}", printable(&reason));
                        let _ = notes_tx.send(Note::Closed { refused, got_in });
                    }
                    _ => {}
                }
            })
        };
        *sender.lock() = Some(handle.sender());

        let note = notes.recv().unwrap_or(Note::Stop);
        *sender.lock() = None;
        drop(handle);
        match note {
            Note::Stop => {
                // A moment for the engine to say goodbye to the server.
                let _ = notes.recv_timeout(Duration::from_secs(3));
                return ExitCode::SUCCESS;
            }
            Note::Closed { refused: true, .. } => {
                if !uses_password {
                    links::forget_token(&address);
                }
                eprintln!(
                    "The server refused the login. Log in again with heimdall-cli {address}, then start Heimdall again."
                );
                return ExitCode::FAILURE;
            }
            Note::Closed { got_in, .. } => {
                if got_in {
                    delay = Duration::from_secs(5);
                }
                println!("Connecting again in {} seconds.", delay.as_secs());
                if let Ok(Note::Stop) = notes.recv_timeout(delay) {
                    return ExitCode::SUCCESS;
                }
                delay = (delay * 2).min(Duration::from_secs(60));
            }
        }
        // A password login kept a token: use it from now on.
        if let Some(token) = links::saved_token(&address) {
            secret = Secret::Token(token);
        }
    }
}
