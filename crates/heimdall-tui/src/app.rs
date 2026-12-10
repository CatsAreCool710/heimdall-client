//! The terminal itself: reading keys, drawing, logging in, and running the
//! engine here or working the one another program runs.

use std::io::stdout;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use clap::Parser;
use crossterm::event::{DisableBracketedPaste, EnableBracketedPaste};
use crossterm::execute;
use heimdall_core::control::{self, Hub, Remote};
use heimdall_core::engine::{self, Command, CommandSender, Event, Handle, Login, Refusal, Secret};
use heimdall_core::terminal::Saved;
use heimdall_core::{links, logs, sounds};
use heimdall_proto::ClientMessage;

use crate::model::{Action, Model, Screen};
use crate::view;

/// Heimdall push-to-talk as a full-screen terminal app.
///
/// With no address, it works the Heimdall already running on this
/// computer, if there is one; otherwise, or with an address, it logs in
/// itself.
#[derive(Parser, Debug)]
#[command(version, about)]
struct Args {
    /// Your address, name@domain. Without one, the last address used.
    address: Option<String>,
    /// The same as the address above, as an option.
    #[arg(
        long = "address",
        short = 'a',
        value_name = "ADDRESS",
        conflicts_with = "address"
    )]
    address_option: Option<String>,
    /// The server, if it cannot be found from the address's domain: a host,
    /// host:port, or a ws:// or wss:// URL.
    #[arg(long, short)]
    server: Option<String>,
    /// Do not stay logged in on this computer.
    #[arg(long)]
    no_remember: bool,
    /// No colours, bold or reversed text: the selection shows only by its
    /// marker.
    #[arg(long)]
    plain: bool,
    /// The sound system to use: pipewire, pulse, alsa or oss. Without it,
    /// the first that works.
    #[arg(long, env = "HEIMDALL_AUDIO_DRIVER", value_name = "DRIVER")]
    audio_driver: Option<String>,
}

/// What the main loop waits for.
enum Msg {
    Key(crossterm::event::KeyEvent),
    Paste(String),
    /// The terminal changed size.
    Redraw,
    /// An event from the engine, or the program running it, tagged with
    /// the session it belongs to.
    Engine(u64, Event),
    /// Time to try the saved login again, for the session that ended.
    Retry(u64),
}

/// The engine this program runs, and what its login needs kept.
struct Hosted {
    handle: Handle,
    /// The address typed: what is kept goes under it.
    typed: String,
    /// A token the server gave, saved once logged in.
    new_token: Option<String>,
    /// Logged in with a saved token (or kept one on getting in): forget it
    /// if it is no good any more, else try it again if the session ends.
    saved_login: Option<String>,
    /// How the server turned the login down, if it did.
    refusal: Option<Refusal>,
    /// The engine said the session is over.
    closed: bool,
}

enum Link {
    None,
    Hosted(Hosted),
    Attached(Remote),
}

/// The first wait before trying a saved login again, and the longest.
const RETRY_FIRST: Duration = Duration::from_secs(5);
const RETRY_MOST: Duration = Duration::from_secs(60);

struct App {
    args: Args,
    model: Model,
    link: Link,
    /// Which session engine events belong to; older ones are ignored.
    session: u64,
    tx: mpsc::Sender<Msg>,
    /// The control socket: it keeps the state of the engine run here, and
    /// is served while that engine is logged in.
    hub: Hub,
    /// Where commands from the control socket go: the engine running now.
    engine: Arc<Mutex<Option<CommandSender>>>,
    /// How long until the saved login is tried again, next time, and for
    /// which address.
    retry: Duration,
    retry_address: Option<String>,
    done: bool,
}

pub fn main() -> ExitCode {
    let args = Args::parse();
    // First, before any thread starts.
    heimdall_core::audio::prepare_openal(args.audio_driver.as_deref());
    logs::init(logs::Level::from_name(&Saved::load().log));
    let problems = sounds::restore();

    let mut terminal = match ratatui::try_init() {
        Ok(t) => t,
        Err(e) => {
            eprintln!(
                "heimdall-tui needs a terminal to show itself in ({e}). For Heimdall without one, use heimdall-cli daemon and heimdall-cli's one-shot commands."
            );
            return ExitCode::FAILURE;
        }
    };
    let _ = execute!(stdout(), EnableBracketedPaste);
    let (tx, rx) = mpsc::channel();
    {
        // Keys on a thread of their own, so the loop below waits on one
        // channel for keys and events alike.
        let tx = tx.clone();
        std::thread::spawn(move || {
            use crossterm::event::Event as Term;
            loop {
                let msg = match crossterm::event::read() {
                    Ok(Term::Key(key)) => Msg::Key(key),
                    Ok(Term::Paste(text)) => Msg::Paste(text),
                    Ok(Term::Resize(..)) => Msg::Redraw,
                    Ok(_) => continue,
                    Err(_) => return,
                };
                if tx.send(msg).is_err() {
                    return;
                }
            }
        });
    }

    let plain = args.plain;
    let mut app = App {
        args,
        model: Model::new(plain),
        link: Link::None,
        session: 0,
        tx,
        hub: Hub::new(),
        engine: Arc::default(),
        retry: RETRY_FIRST,
        retry_address: None,
        done: false,
    };
    app.start();
    for problem in problems {
        app.model.say(problem);
    }

    let mut result = Ok(());
    while !app.done {
        // Drawn only when something came: an unchanged screen is not
        // redrawn, so screen readers are not flooded.
        if let Err(e) = terminal.draw(|f| view::draw(f, &mut app.model)) {
            result = Err(e);
            break;
        }
        let Ok(msg) = rx.recv() else { break };
        app.handle(msg);
        // Whatever else came at once, such as the state on attaching, is
        // handled before drawing again.
        while !app.done {
            match rx.try_recv() {
                Ok(msg) => app.handle(msg),
                Err(_) => break,
            }
        }
    }
    app.finish(&rx);
    let _ = execute!(stdout(), DisableBracketedPaste);
    ratatui::restore();
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

impl App {
    fn remember(&self) -> bool {
        !self.args.no_remember
    }

    /// Attaches to a running Heimdall, or logs in. Given an address, it
    /// always logs in itself.
    fn start(&mut self) {
        let given = self
            .args
            .address
            .clone()
            .or_else(|| self.args.address_option.clone());
        if given
            .as_deref()
            .is_some_and(|a| engine::parse_login_link(a.trim()).is_some())
        {
            self.model.show_login(
                "A login link works like a password, so it is not taken on the command line, where the shell's history and other programs can see it. Log in here with your password, or with heimdall-cli login --link.",
            );
            self.model.login.on_password = false;
            return;
        }
        // Asking whether one runs starts it, if systemd keeps its socket.
        if given.is_none() && control::running() {
            match self.attach() {
                Ok(()) => return,
                Err(e) => self.model.say(format!(
                    "Could not work the Heimdall already running here: {e}."
                )),
            }
        }
        let address = given.unwrap_or_else(|| Saved::load().address);
        self.login_or_form(&address);
    }

    /// Logs in with the saved login for an address, if there is one;
    /// otherwise shows the login screen.
    fn login_or_form(&mut self, address: &str) {
        self.model.login.address.set(address);
        if address.contains('@') {
            if let Some(token) = self.saved_token(address) {
                self.start_engine(address, Secret::Token(token), Some(address.into()));
                return;
            }
            self.model.need_password(address);
        } else {
            self.model
                .show_login("Type your address, such as name@example.org.");
            self.model.login.on_password = false;
        }
        self.model.screen = Screen::Login;
    }

    fn saved_token(&self, address: &str) -> Option<String> {
        (self.remember() && !self.model.refused)
            .then(|| links::saved_token(address))
            .flatten()
    }

    /// Works the engine another program runs, through the control socket.
    fn attach(&mut self) -> std::io::Result<()> {
        self.session += 1;
        let (tx, session) = (self.tx.clone(), self.session);
        let remote = control::connect(move |e| drop(tx.send(Msg::Engine(session, e))))?;
        self.link = Link::Attached(remote);
        self.model.new_session(true);
        self.model.say(
            "Working the Heimdall already running on this computer, which keeps the login. To log in here instead, start heimdall-tui with your address.",
        );
        Ok(())
    }

    /// Runs the engine here. The control socket is served for other
    /// programs once it is logged in.
    fn start_engine(&mut self, address: &str, secret: Secret, saved_login: Option<String>) {
        self.end_session(Some("Logging in again."));
        let server = self
            .args
            .server
            .clone()
            .or_else(|| Saved::load().servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        let uses_password = matches!(secret, Secret::Password(_));
        let login = Login {
            server,
            username: address.to_string(),
            secret,
            remember_as: (self.remember() && uses_password)
                .then(|| format!("{} (terminal)", links::device_label())),
            key_store: links::key_store(address),
        };
        self.session += 1;
        let (tx, session) = (self.tx.clone(), self.session);
        let handle = engine::start(login, move |e| drop(tx.send(Msg::Engine(session, e))));
        *self.engine.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle.sender());
        self.link = Link::Hosted(Hosted {
            handle,
            typed: address.to_string(),
            new_token: None,
            saved_login: saved_login.filter(|_| self.remember()),
            refusal: None,
            closed: false,
        });
        let refused = self.model.refused;
        self.model.new_session(false);
        self.model.refused = refused;
        self.model.say(format!("Connecting as {address}..."));
    }

    /// Lets go of the engine or the connection to it. An engine run here
    /// stops when its handle goes; programs working it through the control
    /// socket are told, with `reason`, and the socket is no longer served,
    /// so they do not work a session that is over. Events still on their
    /// way from it are ignored.
    fn end_session(&mut self, reason: Option<&str>) {
        *self.engine.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Link::Hosted(hosted) = &self.link {
            if !hosted.closed
                && let Some(reason) = reason
            {
                self.hub.publish(&Event::Closed(reason.to_string()));
            }
            self.hub.stop_in_background();
        }
        self.link = Link::None;
        self.session += 1;
    }

    fn send(&self, command: Command) {
        match &self.link {
            Link::Hosted(h) => h.handle.send(command),
            Link::Attached(r) => r.send(command),
            Link::None => {}
        }
    }

    fn handle(&mut self, msg: Msg) {
        let actions = match msg {
            Msg::Key(key) => self.model.key(key),
            Msg::Paste(text) => {
                self.model.paste(&text);
                Vec::new()
            }
            Msg::Redraw => Vec::new(),
            Msg::Engine(session, event) => {
                if session == self.session {
                    self.engine_event(event);
                }
                Vec::new()
            }
            Msg::Retry(session) => {
                if session == self.session {
                    self.retry_now();
                }
                Vec::new()
            }
        };
        for action in actions {
            self.act(action);
        }
    }

    fn engine_event(&mut self, event: Event) {
        let remember = self.remember();
        let mut retry = false;
        if let Link::Hosted(hosted) = &mut self.link {
            match &event {
                Event::DeviceToken(token) => hosted.new_token = Some(token.clone()),
                Event::Connected { server, .. } => {
                    let address = hosted.typed.clone();
                    if let Some(token) = hosted.new_token.take()
                        && remember
                    {
                        match links::save_token(&address, &token) {
                            // Kept: tried again if the connection drops.
                            Ok(()) => hosted.saved_login = Some(address.clone()),
                            Err(e) => self.model.say(format!(
                                "Could not keep the login on this computer, so you will need your password next time: {e}."
                            )),
                        }
                    }
                    Saved::update(|saved| {
                        saved.address = address.clone();
                        saved.servers.insert(address.to_lowercase(), server.clone());
                    });
                    self.retry = RETRY_FIRST;
                }
                Event::LoginRefused(refusal) => {
                    hosted.refusal = Some(*refusal);
                    // Only a login that is no good any more is forgotten.
                    if *refusal == Refusal::Invalid
                        && let Some(address) = hosted.saved_login.take()
                    {
                        links::forget_token(&address);
                    }
                }
                Event::Closed(_) => {
                    hosted.closed = true;
                    retry = hosted.saved_login.is_some()
                        && hosted.refusal.is_none_or(|r| r == Refusal::ForNow)
                        && !self.model.quitting;
                    if retry {
                        self.retry_address = Some(hosted.typed.clone());
                    }
                }
                _ => {}
            }
            self.hub.publish(&event);
        }
        let connected = matches!(event, Event::Connected { .. });
        self.model.event(event);
        if connected && matches!(self.link, Link::Hosted(_)) {
            self.serve();
        }
        if retry {
            self.schedule_retry();
        }
    }

    /// Serves the control socket for scripts and other terminals, if
    /// nothing else does.
    fn serve(&mut self) {
        if self.hub.serving() {
            return;
        }
        let engine = self.engine.clone();
        let served = self.hub.serve(move |command| {
            if let Some(e) = engine.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                e.send(command);
            }
        });
        match served {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => self.model.say(
                "Another Heimdall program already runs on this computer (perhaps the one in the background), so scripts and other terminals work that one, not this.",
            ),
            Err(e) => self.model.say(format!(
                "Other programs cannot work this one through the control socket: {e}."
            )),
        }
    }

    /// Tries the saved login again after a while, and longer each time.
    fn schedule_retry(&mut self) {
        let wait = self.retry;
        self.retry = (self.retry * 2).min(RETRY_MOST);
        self.model.retrying(wait.as_secs());
        let (tx, session) = (self.tx.clone(), self.session);
        std::thread::spawn(move || {
            std::thread::sleep(wait);
            let _ = tx.send(Msg::Retry(session));
        });
    }

    /// The time to try the saved login again has come: unless the user
    /// has started on something else meanwhile.
    fn retry_now(&mut self) {
        let Some(address) = self.retry_address.take() else {
            return;
        };
        let busy = self.model.connected
            || self.model.quitting
            || !matches!(self.link, Link::Hosted(_))
            || (self.model.screen == Screen::Login
                && (!self.model.login.password.text.is_empty()
                    || self.model.login.address.text.trim() != address));
        if !busy {
            self.login_or_form(&address);
        }
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Engine(command) => self.send(command),
            Action::Login {
                address,
                password: None,
            } => match self.saved_token(&address) {
                Some(token) => {
                    self.start_engine(&address, Secret::Token(token), Some(address.clone()))
                }
                None => self.model.need_password(&address),
            },
            Action::Login {
                address,
                password: Some(password),
            } => self.start_engine(&address, Secret::Password(password), None),
            Action::Relogin => {
                let was_hosted = matches!(self.link, Link::Hosted(_));
                self.end_session(Some("Logging in again."));
                // Another program may have started meanwhile: work that
                // one. (Not when this one served the socket until now: it
                // would find itself.)
                if !was_hosted && control::running() && self.attach().is_ok() {
                    return;
                }
                let address = if self.model.address.is_empty() {
                    self.model.login.address.text.clone()
                } else {
                    self.model.address.clone()
                };
                self.login_or_form(&address);
            }
            Action::AskLogout => {
                let address = self.model.address.clone();
                if !address.is_empty() && links::saved_token(&address).is_some() {
                    self.model.ask_logout();
                } else {
                    self.logged_out();
                }
            }
            Action::Logout => {
                let address = self.model.address.clone();
                // The engine deletes this computer's keys as the session ends.
                self.send(Command::Send(ClientMessage::ForgetDevice));
                links::forget_token(&address);
                self.logged_out();
            }
            Action::Log(level) => {
                logs::set_level(level);
                Saved::update(|s| s.log = level.name().to_string());
                if matches!(self.link, Link::Attached(_)) {
                    self.model.say(format!(
                        "Diagnostic log {} in this program only. The Heimdall running here keeps its own until it starts again, then uses this one.",
                        level.name()
                    ));
                } else {
                    self.model.say(format!("Diagnostic log {}.", level.name()));
                }
            }
            Action::Sounds(arg) => {
                let said = sounds::command(&arg);
                self.model.say(said);
            }
            Action::Quit => self.done = true,
        }
    }

    fn logged_out(&mut self) {
        self.model.quitting = true;
        self.end_session(Some("Logged out."));
        self.model.say("Logged out on this computer.");
        self.model.show_login("Logged out on this computer.");
        self.model.login.on_password = self.model.login.address.text.contains('@');
    }

    /// On leaving: lets the engine run here end its session cleanly.
    fn finish(&mut self, rx: &mpsc::Receiver<Msg>) {
        self.model.quitting = true;
        let connected = self.model.connected;
        let hosted = matches!(self.link, Link::Hosted(_));
        let session = self.session;
        // Programs working this one hear it stop as the socket closes.
        self.end_session(None);
        if hosted && connected {
            let deadline = Instant::now() + Duration::from_secs(3);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(Msg::Engine(s, Event::Closed(_))) if s == session => break,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
    }
}
