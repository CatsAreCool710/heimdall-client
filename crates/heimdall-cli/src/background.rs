//! Heimdall without the input line: one-shot commands given after the
//! program's name, and the daemon that runs Heimdall in the background
//! (from a terminal, or as a systemd user service) with no desktop.

use std::io::IsTerminal;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use heimdall_core::commands::{self, Context, Input};
use heimdall_core::control::{self, Hub};
use heimdall_core::engine::{
    self, Command, CommandSender, Event, Login, Refusal, Secret, printable,
};
use heimdall_core::terminal::Saved;
use heimdall_core::{links, sounds};
use heimdall_proto::{AdminRequest, ClientMessage, Target};
use parking_lot::Mutex;

use crate::app::{
    Args, Pasted, Printer, STOP_BACKGROUND, State, list, missed, note_asked, on_event, pasted,
    recovery,
};

/// How long a one-shot command waits for the current state.
const CATCH_UP: Duration = Duration::from_secs(5);
/// A one-shot command ends after this long with nothing more said...
const QUIET: Duration = Duration::from_millis(1500);
/// ...or after this long in all.
const MOST: Duration = Duration::from_secs(10);

/// The daemon's exit status when starting it again would not help until
/// someone does something: it has no login it can use (log in with
/// `heimdall-cli login`), the server turned the account away, or another
/// Heimdall serves the socket. The systemd unit does not restart it then.
const GIVE_UP: u8 = 3;

const NOT_RUNNING: &str = "Heimdall is not running here. Start it with heimdall-cli daemon, or systemctl --user start heimdall.service, or run heimdall-cli on its own to log in.";

/// What a one-shot command heard, besides the session's state.
#[derive(Default)]
struct Heard {
    /// Said before the command went: why Heimdall cannot do it, perhaps.
    before: Vec<String>,
    closed: Option<String>,
    /// The command was turned down: only the program running Heimdall
    /// may do it.
    refused: bool,
    /// What the engine last said of talking, after the command went, and
    /// to which conversation.
    talking: Option<bool>,
    talking_to: Option<Target>,
}

/// Runs the command given after the program's name through the Heimdall
/// already running, prints what comes of it, and ends.
pub(crate) fn one_shot(args: &Args) -> ExitCode {
    let line = args.words.join(" ");
    let first = args.words.first().map(|w| w.to_lowercase());
    // Words the shell's history and other programs would see: not taken,
    // and not sent anywhere.
    let (with_words, wants_words) = recovery(&line);
    if with_words || wants_words {
        err!(
            "Recovery keys are never accepted on the command line, where the shell's history and other programs can see them. Recover in the program running Heimdall: for Heimdall in the background, stop it ({STOP_BACKGROUND}), run heimdall-cli on its own and type account recover; it asks for your recovery key without showing it."
        );
        return ExitCode::FAILURE;
    }
    match first.as_deref() {
        Some("quit" | "exit" | "q") => {
            err!(
                "heimdall-cli quit does nothing on its own: it would only end this command. To stop Heimdall running in the background: {STOP_BACKGROUND}, or Control+C where heimdall-cli daemon runs."
            );
            return ExitCode::FAILURE;
        }
        Some("help" | "h" | "?") if !control::running() => {
            out!(
                "{}",
                commands::help(
                    Some(heimdall_proto::ServerRole::Owner),
                    Some(heimdall_proto::moderation::Level::Owner)
                )
            );
            return ExitCode::SUCCESS;
        }
        _ => {}
    }
    if !control::running() {
        err!("{NOT_RUNNING}");
        return ExitCode::FAILURE;
    }

    let state = Arc::new(Mutex::new(State {
        attached: true,
        quitting: true,
        ..State::default()
    }));
    let heard = Arc::new(Mutex::new(Heard::default()));
    // Silent until the command is sent: what comes before is the state so
    // far, not news.
    let quiet = Arc::new(AtomicBool::new(true));
    let last = Arc::new(Mutex::new(Instant::now()));
    let printer: Printer = Arc::new(|text: &str| out!("{text}"));
    let silent: Printer = Arc::new(|_: &str| {});
    let remote = {
        let (state, heard, last, quiet) =
            (state.clone(), heard.clone(), last.clone(), quiet.clone());
        let (closed_tx, _closed_rx) = mpsc::channel();
        control::connect(move |event| {
            *last.lock() = Instant::now();
            let quiet = quiet.load(Ordering::Relaxed);
            {
                let mut h = heard.lock();
                match &event {
                    Event::Say(text) if quiet => {
                        h.before.push(text.clone());
                        let n = h.before.len();
                        if n > 5 {
                            h.before.drain(..n - 5);
                        }
                    }
                    Event::Say(text)
                        if text == control::ONLY_WHERE_RUNNING
                            || text == control::LINK_WHERE_RUNNING =>
                    {
                        h.refused = true
                    }
                    Event::Closed(reason) => h.closed = Some(reason.clone()),
                    Event::Talking { on, to, .. } if !quiet => {
                        h.talking = Some(*on);
                        h.talking_to = to.clone();
                    }
                    _ => {}
                }
            }
            // Only what answers a command: not other people's messages or
            // turns, nor what other programs working Heimdall do.
            let answers = !quiet
                && matches!(
                    event,
                    Event::Say(_)
                        | Event::ChannelLink { .. }
                        | Event::History { .. }
                        | Event::SafetyWords { .. }
                        | Event::OwnStatus(_)
                        | Event::Audience { .. }
                        | Event::Warning(_)
                        | Event::Admin { .. }
                        | Event::ServerChannels(_)
                        | Event::Devices(_)
                        | Event::Invites(_)
                        | Event::InviteCreated { .. }
                        | Event::Closed(_)
                );
            on_event(
                event,
                "",
                &state,
                if answers { &printer } else { &silent },
                &closed_tx,
            );
        })
    };
    let remote = match remote {
        Ok(r) => r,
        Err(e) => {
            err!("{NOT_RUNNING} ({e})");
            return ExitCode::FAILURE;
        }
    };

    // The conversation list, so names can be found; or the end, from a
    // Heimdall that cannot run (as when systemd started it with no login).
    let start = Instant::now();
    while start.elapsed() < CATCH_UP {
        std::thread::sleep(Duration::from_millis(50));
        let s = state.lock();
        if heard.lock().closed.is_some()
            || s.connected && s.lists_seen && last.lock().elapsed() > Duration::from_millis(200)
        {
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
    let mut code = ExitCode::SUCCESS;
    let fail = |code: &mut ExitCode, text: &str| {
        err!("{}", printable(text));
        *code = ExitCode::FAILURE;
    };
    // Why the running Heimdall cannot do what needs the server now.
    let offline = || {
        let h = heard.lock();
        let mut why = h.before.join(" ");
        if let Some(closed) = &h.closed {
            if !why.is_empty() {
                why.push(' ');
            }
            why.push_str(closed);
        }
        if why.is_empty() {
            "Heimdall is running here but not connected to its server now; it keeps trying. Try again in a moment.".to_string()
        } else {
            format!("Heimdall is running here but cannot do that now. {why}")
        }
    };
    // All but help and what is done here needs the running Heimdall
    // connected, and the lists it has then.
    let here = matches!(
        input,
        Input::Help
            | Input::TalkStatus
            | Input::Sounds(_)
            | Input::Log(_)
            | Input::Say(_)
            | Input::Toggle
            | Input::Go(_)
            | Input::Login
            | Input::Logout
            | Input::ChangePassword
            | Input::ForgetDevice(_)
            | Input::Quit
    );
    if !here && !connected {
        fail(&mut code, &offline());
        remote.finish();
        return code;
    }
    let mut talk_to = None;
    // A talk command that names no conversation: said where it went.
    let mut check_talk = false;
    let mut toggled = false;
    match input {
        Input::Toggle => fail(&mut code, "Say who to talk to: heimdall-cli talk NAME."),
        Input::TalkTo(target) => {
            remote.send(Command::TalkStart(target.clone()));
            talk_to = Some(target);
            wait = true;
        }
        Input::Stop => remote.send(Command::TalkStop),
        // Chooses it in the program running Heimdall: talk on, and key
        // bindings that name no conversation, go there.
        Input::Go(target) => {
            remote.send(Command::Select(Some(target.clone())));
            out!(
                "Talking goes to {}.",
                printable(engine::target_name(&target))
            );
        }
        Input::TalkStatus => {
            let s = state.lock();
            out!("{}", printable(&s.talk.describe(s.connected)));
        }
        Input::Engine(command @ (Command::Talk | Command::TalkToggle | Command::TalkReply)) => {
            toggled = command == Command::TalkToggle;
            check_talk = true;
            remote.send(command);
            wait = true;
        }
        Input::List => {
            // Nothing is chosen for a single command.
            let mut s = state.lock();
            s.current = None;
            list(&s);
        }
        Input::Help => {
            let s = state.lock();
            out!(
                "{}",
                commands::help(s.role, commands::highest_level(&s.items))
            );
        }
        Input::Missed => missed(&state.lock()),
        Input::Sounds(arg) => {
            out!("{}", printable(&sounds::command(&arg)));
            out!("Heimdall uses the new sounds once it starts again.");
        }
        Input::Audio(arg) => {
            let deafened = state.lock().deafened;
            match commands::audio(&arg, deafened) {
                Ok(command) => {
                    remote.send(command);
                    wait = true;
                }
                Err(text) => out!("{}", printable(&text)),
            }
        }
        Input::ContactRequests(arg) => {
            let waiting = state.lock().contact_requests.clone();
            match commands::contact_requests(&arg, &waiting) {
                Ok(command) => {
                    remote.send(command);
                    wait = true;
                }
                Err(text) => out!("{}", printable(&text)),
            }
        }
        Input::Invitations(arg) => {
            let (waiting, auto_join) = {
                let s = state.lock();
                (s.invitations.clone(), s.auto_join)
            };
            match commands::invitations(&arg, &waiting, auto_join) {
                Ok(command) => {
                    remote.send(command);
                    wait = true;
                }
                Err(text) => out!("{}", printable(&text)),
            }
        }
        Input::Settings(ask) => {
            let sent = AtomicBool::new(false);
            let text = crate::app::settings(ask, &state, |c| {
                sent.store(true, Ordering::Relaxed);
                remote.send(c);
            });
            if !text.is_empty() {
                out!("{}", printable(&text));
            }
            wait = sent.load(Ordering::Relaxed);
        }
        Input::Say(text) => fail(&mut code, &text),
        // They count in a history shown before, which a single command
        // has not.
        Input::Reply { .. }
        | Input::Original(_)
        | Input::React { .. }
        | Input::ReportItem { .. }
        | Input::DeleteItem { .. } => fail(
            &mut code,
            "history reply, history original, history react, history report and history delete work on the history shown: start heimdall-cli or heimdall-tui, type history, then the command.",
        ),
        Input::Engine(command) | Input::Confirm(command, _) if !control::allowed(&command) => fail(
            &mut code,
            &format!(
                "{} For Heimdall running in the background, stop it ({STOP_BACKGROUND}), then run heimdall-cli on its own.",
                control::ONLY_WHERE_RUNNING
            ),
        ),
        Input::Engine(command) => {
            note_asked(&mut state.lock(), &command);
            remote.send(command);
            wait = true;
        }
        Input::ChangePassword | Input::ForgetDevice(_) => fail(
            &mut code,
            &format!(
                "Changing the password and logging out other devices are done in the program running Heimdall. For Heimdall running in the background, stop it ({STOP_BACKGROUND}), then run heimdall-cli on its own; account devices lists them here."
            ),
        ),
        Input::PasteLink if !std::io::stdin().is_terminal() => fail(
            &mut code,
            "heimdall-cli account paste needs a terminal, to paste the link where it is not shown.",
        ),
        Input::PasteLink => {
            match rpassword::prompt_password("Paste the link (it is not shown): ") {
                Ok(text) if !text.trim().is_empty() => match pasted(&text) {
                    Pasted::Join(link) => {
                        remote.send(Command::JoinLink(link));
                        wait = true;
                    }
                    Pasted::Say(text) => out!("{}", printable(&text)),
                },
                _ => fail(&mut code, "No link pasted."),
            }
        }
        Input::Confirm(command, _) if args.yes => {
            remote.send(command);
            wait = true;
        }
        Input::Confirm(_, question) => {
            fail(&mut code, &format!("{question} Add --yes to go ahead."))
        }
        Input::AdminShow => {
            state.lock().show_admin = true;
            remote.send(Command::Send(ClientMessage::Admin(AdminRequest::State)));
            wait = true;
        }
        Input::Log(level) => {
            Saved::update(|s| s.log = level.name().to_string());
            // The Heimdall running here sets it at once.
            remote.send(Command::Log(level));
            out!("{}", crate::app::log_set(level));
        }
        Input::Login | Input::Logout => fail(
            &mut code,
            &format!(
                "To log in, run heimdall-cli login. To log out, stop Heimdall ({STOP_BACKGROUND}, or quit the program running it), then run heimdall-cli and type account logout."
            ),
        ),
        Input::Quit => {}
    }

    if wait {
        *last.lock() = Instant::now();
        quiet.store(false, Ordering::Relaxed);
        let start = Instant::now();
        // A talk turn is turned down a moment after it is asked for: the
        // same wait for quiet tells.
        while start.elapsed() < MOST && last.lock().elapsed() < QUIET {
            std::thread::sleep(Duration::from_millis(50));
        }
        let h = heard.lock();
        if h.refused || h.closed.is_some() {
            code = ExitCode::FAILURE;
        }
        if check_talk {
            match (h.talking, &h.talking_to) {
                (Some(true), to) => out!(
                    "Talking to {}. heimdall-cli talk off stops talking.",
                    printable(to.as_ref().map_or("a conversation", engine::target_name))
                ),
                (Some(false), _) if toggled => out!("Stopped talking."),
                _ => fail(&mut code, "Could not start talking."),
            }
        }
        if let Some(target) = &talk_to {
            if h.talking == Some(true) {
                out!(
                    "Talking to {}. heimdall-cli stop stops talking.",
                    printable(engine::target_name(target))
                );
            } else {
                fail(&mut code, "Could not start talking.");
            }
        }
    }
    // What was sent is written before this program ends.
    remote.finish();
    code
}

/// What the daemon waits for.
enum Note {
    Closed {
        refusal: Option<Refusal>,
    },
    /// The engine's thread ended without saying the session closed.
    Gone,
    Stop,
}

/// Watches one engine session from its callback, and says on the notes how
/// it ended, even if its thread dies without a word.
struct Watch {
    notes: mpsc::Sender<Note>,
    refusal: Option<Refusal>,
    told: bool,
}

impl Drop for Watch {
    fn drop(&mut self) {
        if !self.told {
            let _ = self.notes.send(Note::Gone);
        }
    }
}

/// Says why the daemon stops for good, to its output and to the programs
/// connecting (one of them may have started it, through systemd), then
/// stops with [`GIVE_UP`].
fn give_up(hub: &Hub, text: &str) -> ExitCode {
    err!("{text}");
    hub.tell(text);
    // Programs connecting now, such as the one whose connecting had
    // systemd start this, hear it.
    std::thread::sleep(Duration::from_secs(2));
    ExitCode::from(GIVE_UP)
}

/// Runs Heimdall in the background with the saved login, serving the
/// control socket, until stopped.
///
/// A connection that is lost, a server that restarts, and a first
/// connection that fails are the engine's to get back
/// ([`heimdall_core::engine::run`]): it keeps trying for as long as this
/// runs. Only a session the engine itself gives up on comes back here:
/// a login the server refuses stops Heimdall with [`GIVE_UP`], so systemd
/// does not start it again and again; anything else is started anew
/// after a pause.
pub(crate) fn daemon(args: &Args) -> ExitCode {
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
        Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {
            err!("Heimdall is already running here: {e}.");
            return ExitCode::from(GIVE_UP);
        }
        Err(e) => {
            err!("Could not serve the control socket: {e}.");
            return ExitCode::FAILURE;
        }
    };

    let address = args
        .address
        .clone()
        .unwrap_or_else(|| Saved::load().address);
    if !address.contains('@') {
        return give_up(
            &hub,
            "Heimdall in the background has no login yet. Log in once with heimdall-cli login name@example.org; Heimdall in the background uses that login when it next starts.",
        );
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
                Ok(p) if !p.is_empty() => Secret::Password(p.into()),
                _ => return ExitCode::from(GIVE_UP),
            }
        }
        None => {
            return give_up(
                &hub,
                &format!(
                    "Heimdall in the background has no login for {address}. Log in once with heimdall-cli login {address}; Heimdall in the background uses that login when it next starts."
                ),
            );
        }
    };

    // Between sessions the engine gave up on, which is rare: it keeps a
    // lost connection itself.
    let delay = Duration::from_secs(30);
    loop {
        let uses_password = matches!(secret, Secret::Password(_));
        let server = args
            .server
            .clone()
            .or_else(|| Saved::load().servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        let login = Login {
            server,
            username: address.clone(),
            secret: secret.clone(),
            remember_as: uses_password.then(|| format!("{} (background)", links::device_label())),
            key_store: links::key_store(&address),
            // It may start before the network is up, and runs unattended.
            keep_trying: true,
        };
        out!("Connecting as {address}...");
        let handle = {
            let (hub, address) = (hub.clone(), address.clone());
            let mut tokens = links::Tokens::new(None, None, Some(address.clone()));
            let mut watch = Watch {
                notes: notes_tx.clone(),
                refusal: None,
                told: false,
            };
            engine::start(login, move |event| {
                hub.publish(&event);
                if let Some(Err(e)) = tokens.event(&event) {
                    out!("Could not save the login: {}.", printable(&e.why));
                }
                match event {
                    // Back after a lost connection: the engine has said
                    // so, and nothing is new.
                    Event::Connected { resumed: true, .. } => {}
                    Event::Connected { server, .. } => {
                        // As the interactive client does: next time, no
                        // address or server is needed.
                        Saved::update(|saved| {
                            saved.address = address.clone();
                            saved.servers.insert(address.to_lowercase(), server);
                        });
                        out!("Connected as {address}.");
                    }
                    Event::Say(text) => out!("{}", printable(&text)),
                    Event::LoginRefused(refusal) => watch.refusal = Some(refusal),
                    Event::Closed(reason) => {
                        out!("{}", printable(&reason));
                        watch.told = true;
                        let _ = watch.notes.send(Note::Closed {
                            refusal: watch.refusal,
                        });
                    }
                    _ => {}
                }
            })
        };
        // This computer's settings the engine uses.
        for command in Saved::load().engine_settings() {
            handle.send(command);
        }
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
            Note::Closed {
                refusal: Some(Refusal::Invalid),
                ..
            } => {
                if !uses_password {
                    links::forget_token(&address);
                }
                return give_up(
                    &hub,
                    &format!(
                        "The server refused the login for {address}: it is no longer valid. Log in again with heimdall-cli login {address}; Heimdall in the background uses that login when it next starts."
                    ),
                );
            }
            Note::Closed {
                refusal: Some(Refusal::Blocked),
                ..
            } => {
                return give_up(
                    &hub,
                    &format!(
                        "The server refused the login for {address} for now, as its message says. The login is still saved: once that is sorted out, start Heimdall again (systemctl --user restart heimdall.service)."
                    ),
                );
            }
            Note::Closed { .. } => {}
            Note::Gone => {
                err!("Heimdall stopped unexpectedly.");
                hub.publish(&Event::Closed(
                    "Heimdall in the background stopped unexpectedly; restarting.".into(),
                ));
            }
        }
        out!("Starting again in {} seconds.", delay.as_secs());
        if let Ok(Note::Stop) = notes.recv_timeout(delay) {
            return ExitCode::SUCCESS;
        }
        // A password login kept a token: use it from now on.
        if let Some(token) = links::saved_token(&address) {
            secret = Secret::Token(token);
        }
    }
}
