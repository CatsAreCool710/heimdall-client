//! The terminal itself: reading keys, drawing, logging in, and running the
//! engine here or working the one another program runs.

use std::io::stdout;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use clap::Parser;
use crossterm::event::{
    DisableBracketedPaste, EnableBracketedPaste, KeyboardEnhancementFlags,
    PopKeyboardEnhancementFlags, PushKeyboardEnhancementFlags,
};
use crossterm::execute;
use heimdall_core::control::{self, Hub, Remote};
use heimdall_core::engine::{self, Command, CommandSender, Event, Handle, Login, Refusal, Secret};
use heimdall_core::oauth::{self, DeviceLogin};
use heimdall_core::talk_latch::DOUBLE_TAP;
use heimdall_core::terminal::Saved;
use heimdall_core::{links, logs, sounds};
use heimdall_proto::ClientMessage;
use heimdall_proto::Target;

use crate::model::{Action, LoginField, LoginMode, Model, Screen};
use crate::view;

/// Heimdall push-to-talk as a full-screen terminal app.
///
/// With no address, it works the Heimdall already running on this
/// computer, if there is one; otherwise, or with an address, it logs in
/// itself.
#[derive(Parser, Debug)]
#[command(version = heimdall_core::VERSION, long_version = heimdall_core::BUILD_INFO, about)]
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
    /// The wait for a second tap of F1 is over.
    TapOver,
    /// An event from the engine, or the program running it, tagged with
    /// the session it belongs to. Boxed: an event is far bigger than a key.
    Engine(u64, Box<Event>),
    /// Logging in through the web page, for the try numbered: where to
    /// approve it and the code to type there (address, code, minutes), or
    /// why not.
    Browser(u64, Result<(String, String, u64), String>),
    /// The address and the login token the approval brought, or why not.
    BrowserToken(u64, Result<(String, heimdall_core::engine::Hidden), String>),
}

/// How a login is made, besides the address and the secret.
#[derive(Default)]
struct How {
    /// Where to connect, from a link: before the saved server.
    server: Option<String>,
    /// The secret works like a password (a login link): ask the server
    /// for a device token to keep.
    like_password: bool,
    /// A token from the web page: kept like a device token once in, when
    /// remembering.
    new_token: Option<heimdall_core::engine::Hidden>,
    /// Given back on leaving: not remembered.
    temporary: bool,
}

/// What a failed start of logging in through the web page says.
fn browser_error(e: &anyhow::Error) -> String {
    if e.chain().any(|c| c.to_string() == oauth::NO_WEB_LOGIN) {
        format!("{}.", oauth::NO_WEB_LOGIN)
    } else {
        format!("Could not log in through the web page: {e:#}.")
    }
}

/// Whether there is a desktop to open a browser on.
fn has_display() -> bool {
    ["DISPLAY", "WAYLAND_DISPLAY"]
        .iter()
        .any(|v| std::env::var_os(v).is_some_and(|d| !d.is_empty()))
}

/// The engine this program runs, and what its login needs kept.
struct Hosted {
    handle: Handle,
    /// The address typed: what is kept goes under it.
    typed: String,
    /// A token the server gave, saved once logged in.
    new_token: Option<heimdall_core::engine::Hidden>,
    /// Logged in with a saved token (or kept one on getting in): forget it
    /// if it is no good any more, else try it again if the session ends.
    saved_login: Option<String>,
    /// How the server turned the login down, if it did.
    refusal: Option<Refusal>,
    /// The engine said the session is over.
    closed: bool,
    /// The login is given back on leaving (from the web page, not
    /// remembered).
    temporary: bool,
}

enum Link {
    None,
    Hosted(Hosted),
    Attached(Remote),
}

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
    /// Logging in through the web page: which try is current, and what
    /// gives the one waiting for approval up.
    browser_try: u64,
    browser: Option<Arc<AtomicBool>>,
    done: bool,
    /// The conversation last told to the engine as chosen, where talk
    /// commands that name none go; `None` before this engine was told.
    told_selected: Option<Option<Target>>,
}

pub fn main() -> ExitCode {
    let args = Args::parse();
    // First, before any thread starts.
    heimdall_core::audio::prepare_openal(args.audio_driver.as_deref());
    // Logging everything is for one session: normal again now.
    logs::init(Saved::load().log_level());
    heimdall_core::crash::install("heimdall-tui");
    let mut problems = sounds::restore();
    // Said once, on the start after a crash.
    if let Some(file) = heimdall_core::crash::unseen()
        && let Some(dir) = file.parent()
    {
        problems.push(format!(
            "{} The log folder is {}.",
            heimdall_core::crash::NOTICE,
            dir.display()
        ));
    }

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
    // Terminals that speak the kitty keyboard protocol say when a key is
    // let go: F1 is then held to talk, as in the desktop app.
    let releases = matches!(
        crossterm::terminal::supports_keyboard_enhancement(),
        Ok(true)
    ) && execute!(
        stdout(),
        PushKeyboardEnhancementFlags(
            KeyboardEnhancementFlags::DISAMBIGUATE_ESCAPE_CODES
                | KeyboardEnhancementFlags::REPORT_EVENT_TYPES
        )
    )
    .is_ok();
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
        browser_try: 0,
        browser: None,
        done: false,
        told_selected: None,
    };
    app.model.settings = Saved::load().settings();
    app.model.releases = releases;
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
    if releases {
        let _ = execute!(stdout(), PopKeyboardEnhancementFlags);
    }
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
        if given.as_deref().is_some_and(links::holds_secret_link) {
            self.model.show_login(
                "A login link or an invitation works like a password, so it is not taken on the command line, where the shell's history and other programs can see it. Paste it at the address here instead, where it is not shown.",
            );
            self.model.login.field = LoginField::Address;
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
                self.start_engine(
                    address,
                    Secret::Token(token),
                    Some(address.into()),
                    How::default(),
                );
                return;
            }
            self.model.need_password(address);
        } else {
            self.model.show_login(
                "Type your address, such as name@example.org, or paste a Heimdall link. F2 signs up for a new account.",
            );
            self.model.login.field = LoginField::Address;
        }
        self.model.screen = Screen::Login;
    }

    fn saved_token(&self, address: &str) -> Option<heimdall_core::engine::Hidden> {
        (self.remember() && !self.model.refused)
            .then(|| links::saved_token(address))
            .flatten()
    }

    /// Works the engine another program runs, through the control socket.
    fn attach(&mut self) -> std::io::Result<()> {
        self.session += 1;
        let (tx, session) = (self.tx.clone(), self.session);
        let remote = control::connect(move |e| drop(tx.send(Msg::Engine(session, Box::new(e)))))?;
        self.link = Link::Attached(remote);
        self.model.new_session(true);
        self.model.say(
            "Working the Heimdall already running on this computer, which keeps the login. To log in here instead, start heimdall-tui with your address.",
        );
        Ok(())
    }

    /// Runs the engine here. The control socket is served for other
    /// programs once it is logged in.
    fn start_engine(
        &mut self,
        address: &str,
        secret: Secret,
        saved_login: Option<String>,
        how: How,
    ) {
        self.end_session(Some("Logging in again."));
        let server = self
            .args
            .server
            .clone()
            .or(how.server.filter(|s| !s.is_empty()))
            .or_else(|| Saved::load().servers.get(&address.to_lowercase()).cloned())
            .unwrap_or_default();
        let uses_password =
            how.like_password || matches!(secret, Secret::Password(_) | Secret::Signup { .. });
        let login = Login {
            server,
            username: address.to_string(),
            secret,
            remember_as: (self.remember() && uses_password)
                .then(|| format!("{} (terminal)", links::device_label())),
            key_store: links::key_store(address),
            // A login kept from before is tried until it gets through: a
            // server that cannot be reached, or that says to wait, is
            // the engine's to try again. One typed in just now fails
            // with the reason, for the login screen to show.
            keep_trying: saved_login.is_some() && how.new_token.is_none(),
        };
        self.session += 1;
        let (tx, session) = (self.tx.clone(), self.session);
        let handle = engine::start(login, move |e| {
            drop(tx.send(Msg::Engine(session, Box::new(e))))
        });
        // This computer's settings the engine uses.
        for command in Saved::load().engine_settings() {
            handle.send(command);
        }
        *self.engine.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle.sender());
        self.link = Link::Hosted(Hosted {
            handle,
            typed: address.to_string(),
            new_token: how.new_token,
            saved_login: saved_login.filter(|_| self.remember()),
            refusal: None,
            closed: false,
            temporary: how.temporary,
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
        let typed = matches!(msg, Msg::Key(_) | Msg::Paste(_));
        self.handle_msg(msg);
        self.tell_selected(typed);
    }

    /// Tells the engine the conversation chosen here, if it changed. The
    /// engine run here is told any change; one in another program only
    /// what is chosen by a key here, so attaching does not move its
    /// choice.
    fn tell_selected(&mut self, typed: bool) {
        let now = self.model.current.clone();
        if self.told_selected.as_ref() == Some(&now) {
            return;
        }
        match &self.link {
            Link::Hosted(_) if self.model.connected => {}
            Link::Attached(_) if typed => {}
            Link::Attached(_) => {
                self.told_selected = Some(now);
                return;
            }
            _ => return,
        }
        self.told_selected = Some(now.clone());
        self.send(Command::Select(now));
    }

    fn handle_msg(&mut self, msg: Msg) {
        let actions = match msg {
            Msg::Key(key) => self.model.key(key),
            Msg::Paste(text) => {
                self.model.paste(&text);
                Vec::new()
            }
            Msg::Redraw => Vec::new(),
            Msg::TapOver => self.model.tap_over(),
            Msg::Engine(session, event) => {
                if session == self.session {
                    self.engine_event(*event);
                }
                Vec::new()
            }
            Msg::Browser(n, result) => {
                // Not if the user has gone on to something else meanwhile.
                if n == self.browser_try && self.model.login.mode == LoginMode::Browser {
                    match result {
                        Ok((url, code, minutes)) => {
                            // With a desktop, the browser is opened too;
                            // the address is always shown, to open on
                            // another device.
                            let opened = has_display() && webbrowser::open(&url).is_ok();
                            self.model.browser_ready(&url, &code, minutes, opened);
                        }
                        Err(why) => self.model.browser_failed(&why),
                    }
                }
                Vec::new()
            }
            Msg::BrowserToken(n, result) => {
                if n == self.browser_try {
                    match result {
                        Ok((address, token)) => {
                            let remember = self.remember();
                            self.start_engine(
                                &address,
                                Secret::Token(token.clone()),
                                Some(address.clone()),
                                How {
                                    new_token: Some(token),
                                    temporary: !remember,
                                    ..How::default()
                                },
                            );
                        }
                        Err(why) => self.model.browser_failed(&why),
                    }
                }
                Vec::new()
            }
        };
        for action in actions {
            self.act(action);
        }
    }

    fn engine_event(&mut self, event: Event) {
        // A new session starts with nothing chosen.
        if matches!(event, Event::Connected { resumed: false, .. }) {
            self.told_selected = None;
        }
        let remember = self.remember();
        if let Link::Hosted(hosted) = &mut self.link {
            match &event {
                Event::DeviceToken(token) => hosted.new_token = Some(token.clone()),
                // The new token came first: it replaces the login kept.
                Event::PasswordChanged => {
                    if let Some(token) = hosted.new_token.take()
                        && remember
                    {
                        match links::save_token(&hosted.typed, &token) {
                            Ok(()) => hosted.saved_login = Some(hosted.typed.clone()),
                            Err(e) => self.model.say(format!(
                                "Could not keep the new login on this computer, so you will need your new password next time: {e}."
                            )),
                        }
                    }
                }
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
                Event::Closed(_) => hosted.closed = true,
                _ => {}
            }
            self.hub.publish(&event);
        }
        let connected = matches!(event, Event::Connected { .. });
        self.model.event(event);
        if connected && matches!(self.link, Link::Hosted(_)) {
            self.serve();
        }
        // The channel from a link pasted before logging in.
        if connected && let Some(link) = self.model.login.join_after.take() {
            self.send(Command::JoinLink(link));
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

    fn act(&mut self, action: Action) {
        match action {
            Action::Engine(command) => self.send(command),
            Action::TapWait => {
                let tx = self.tx.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(DOUBLE_TAP);
                    let _ = tx.send(Msg::TapOver);
                });
            }
            Action::Login {
                address,
                password: None,
            } => match self.saved_token(&address) {
                Some(token) => self.start_engine(
                    &address,
                    Secret::Token(token),
                    Some(address.clone()),
                    How::default(),
                ),
                None => self.model.need_password(&address),
            },
            Action::Login {
                address,
                password: Some(password),
            } => self.start_engine(
                &address,
                Secret::Password(password.into()),
                None,
                How::default(),
            ),
            Action::LoginLink(link) => self.start_engine(
                &link.address,
                Secret::Token(link.token),
                None,
                How {
                    server: Some(link.server),
                    like_password: true,
                    ..How::default()
                },
            ),
            Action::Signup {
                address,
                password,
                invite,
                note,
                server,
            } => self.start_engine(
                &address,
                Secret::Signup {
                    password: password.into(),
                    invite,
                    note,
                },
                None,
                How {
                    server,
                    ..How::default()
                },
            ),
            Action::BrowserStart { address } => {
                self.browser_try += 1;
                if let Some(cancel) = self.browser.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
                let (tx, n) = (self.tx.clone(), self.browser_try);
                let server = self
                    .args
                    .server
                    .clone()
                    .or_else(|| Saved::load().servers.get(&address.to_lowercase()).cloned())
                    .unwrap_or_default();
                let name = format!("{} (terminal)", links::device_label());
                // Finding the server takes a moment: not on this thread,
                // which draws the screen.
                let cancel = Arc::new(AtomicBool::new(false));
                self.browser = Some(cancel.clone());
                std::thread::spawn(move || {
                    let login = match DeviceLogin::start(&server, &address, &name) {
                        Ok(login) => login,
                        Err(e) => {
                            let _ = tx.send(Msg::Browser(n, Err(browser_error(&e))));
                            return;
                        }
                    };
                    let shown = (
                        login.verification_uri.clone(),
                        login.user_code.clone(),
                        login.expires_in.as_secs().div_ceil(60),
                    );
                    let _ = tx.send(Msg::Browser(n, Ok(shown)));
                    let token = login
                        .finish(&cancel)
                        .map(|token| (address, token))
                        .map_err(|e| format!("{e:#}."));
                    if !cancel.load(Ordering::Relaxed) {
                        let _ = tx.send(Msg::BrowserToken(n, token));
                    }
                });
            }
            Action::BrowserCancel => {
                self.browser_try += 1;
                if let Some(cancel) = self.browser.take() {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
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
                self.send(Command::Send(ClientMessage::ForgetDevice { device: None }));
                links::forget_token(&address);
                self.logged_out();
            }
            Action::Log(level) => {
                logs::set_level(level);
                self.model.settings.log = level;
                Saved::update(|s| s.log = level.name().to_string());
                // The Heimdall running here too, if this program works
                // one.
                self.send(Command::Log(level));
                self.model.say(match level {
                    logs::Level::Everything => "Diagnostic log everything, until Heimdall next starts: then normal again. It grows fast and names your conversations, so share it only with someone you trust.".to_string(),
                    level => format!("Diagnostic log {}.", level.name()),
                });
            }
            Action::Report(file) => {
                let said = match heimdall_core::report::write(
                    std::path::Path::new(&file),
                    "heimdall-tui",
                    &self.model.settings.for_report(),
                ) {
                    Ok(said) => said,
                    Err(e) => format!("Could not save the diagnostic report: {e:#}."),
                };
                self.model.say(said);
            }
            Action::Sounds(arg) => {
                let said = sounds::command(&arg);
                self.model.say(said);
                self.model.settings.sounds = sounds::current();
            }
            Action::KeepSettings(values) => {
                Saved::update(|s| s.keep_settings(&values));
            }
            Action::Quit => self.done = true,
        }
    }

    fn logged_out(&mut self) {
        self.model.quitting = true;
        self.end_session(Some("Logged out."));
        self.model.say("Logged out on this computer.");
        self.model.show_login("Logged out on this computer.");
    }

    /// On leaving: lets the engine run here end its session cleanly.
    fn finish(&mut self, rx: &mpsc::Receiver<Msg>) {
        self.model.quitting = true;
        let connected = self.model.connected;
        let hosted = matches!(self.link, Link::Hosted(_));
        if connected && matches!(&self.link, Link::Hosted(h) if h.temporary) {
            // Not to be remembered: the login from the web page goes back.
            // The keys stay, as other logins of the account on this
            // computer share them.
            self.send(Command::GiveBackLogin);
        }
        let session = self.session;
        // Programs working this one hear it stop as the socket closes.
        self.end_session(None);
        if hosted && connected {
            let deadline = Instant::now() + Duration::from_secs(3);
            while let Some(left) = deadline.checked_duration_since(Instant::now()) {
                match rx.recv_timeout(left) {
                    Ok(Msg::Engine(s, e)) if s == session && matches!(*e, Event::Closed(_)) => {
                        break;
                    }
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
        }
    }
}
