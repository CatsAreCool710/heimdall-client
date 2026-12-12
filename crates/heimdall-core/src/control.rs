//! The control socket: how other programs work a running Heimdall.
//!
//! Whichever program runs the engine (the desktop app, the terminal
//! client, or `heimdall-cli daemon`, perhaps started by systemd) serves
//! this socket; the others connect to it. A script can then press talk
//! (`heimdall-cli talk Lobby`), the terminal UI and the line client can
//! share one login, and no desktop is needed.
//!
//! It is a local socket only this user can open: `control.sock` in a
//! private folder of `$XDG_RUNTIME_DIR` on Linux (or `$HEIMDALL_SOCKET`),
//! a named pipe named after the user's security id, that only this user
//! can open, on Windows. Both sides check that the other runs as the same
//! user. Each line is JSON: a [`Command`] from a client, an [`Event`] from
//! the engine. A client that connects first gets the current state again
//! (the lists, status, invitations, ...), then every event as it comes.
//!
//! Only everyday commands are taken from the socket (see [`allowed`]):
//! what changes the account's keys or this device's login is done in the
//! program running Heimdall, and the secrets those show stay there.

use std::collections::{BTreeMap, HashMap};
use std::io;
use std::sync::Arc;
use std::time::Duration;

use futures_util::StreamExt;
use heimdall_proto::ClientMessage;
use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
use interprocess::local_socket::{ListenerOptions, Name};
use parking_lot::Mutex;
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt};
use tokio::sync::broadcast;
use tokio_util::codec::{FramedRead, LinesCodec};

use crate::engine::{Command, Event};

/// Longest line a client may send, in bytes.
const MAX_LINE: usize = 64 * 1024;

/// Longest line of events a client takes, in bytes: a long history fits.
const MAX_EVENT_LINE: usize = 16 * 1024 * 1024;

/// Events kept for clients that connect later.
const EVENTS_KEPT: usize = 256;

/// How long to wait before accepting again after accepting failed.
const ACCEPT_BACKOFF: Duration = Duration::from_millis(100);

/// What a program connected through the socket is told when it asks for
/// something only the program running Heimdall may do.
pub const ONLY_WHERE_RUNNING: &str = "That can only be done in the program running Heimdall.";

/// Said by [`connect`]'s `Event::Closed` when the program running
/// Heimdall goes away (it stopped, or stopped serving the socket), as
/// against the engine's own `Closed` passed on while that program carries
/// on, say to connect again.
pub const STOPPED: &str = "Heimdall stopped.";

/// Told to connected programs instead of the code for linking this device.
pub const LINK_WHERE_RUNNING: &str = "This device is not linked to your account yet. Link it, recover the account or start over in the program running Heimdall. For Heimdall running in the background, stop it, then run heimdall-cli on its own.";

/// Whether a program connected through the socket may have the engine do
/// `command`. Talking, messages, history, lists, moderation, server
/// administration, server invitations and listing devices are allowed;
/// linking devices, new keys, recovery, logging out, other raw account
/// requests, and marking contacts verified or accepting their new keys
/// are not: trusting someone's keys is a person's choice, not a
/// script's. Commands added later are refused until listed here.
pub fn allowed(command: &Command) -> bool {
    matches!(
        command,
        Command::TalkStart(_)
            | Command::TalkStop
            | Command::Talk
            | Command::TalkToggle
            | Command::TalkReply
            | Command::Select(_)
            | Command::SetTalkMode(_)
            | Command::AddChannel(_)
            | Command::CreateChannel(_)
            | Command::CreatePrivateChannel(_)
            | Command::NewChannel(_)
            | Command::InviteToChannel { .. }
            | Command::AcceptInvitation(_)
            | Command::DeclineInvitation(_)
            | Command::DeclineContact(_)
            | Command::SetVoiceMuted(..)
            | Command::SetVolume(..)
            | Command::SetLocalVolume(..)
            | Command::SetPinned(..)
            | Command::SetLocalPinned(..)
            | Command::SetSort(_)
            | Command::SetLocalSort(_)
            | Command::SetDeafened(_)
            | Command::SetVox(_)
            | Command::UseDevices { .. }
            | Command::SetAutoJoin(_)
            | Command::JoinLink(_)
            | Command::ChannelLink(_)
            | Command::AddContact(_)
            | Command::Remove(_)
            | Command::Who(_)
            | Command::Moderate { .. }
            | Command::Solo(_)
            | Command::Nudge(_)
            | Command::SendMessage { .. }
            | Command::History(_)
            | Command::PlayMissed(_)
            | Command::PlayItem { .. }
            | Command::PlayAgain
            | Command::Motd
            | Command::StopPlaying
            | Command::MarkHeard { .. }
            | Command::DeleteItem { .. }
            | Command::React { .. }
            | Command::SetIdle(_)
            | Command::PushSubscribe { .. }
            | Command::PushUnsubscribe
            | Command::ClearHistory(_)
            | Command::SetRetention(..)
            | Command::HistoryLimits(_)
            | Command::SetStatus(_)
            | Command::SetDisplayName(_)
            | Command::AskBot(_)
            | Command::WhoCanHear(_)
            | Command::SayListeners(_)
            | Command::Log(_)
            | Command::SetMuted(..)
            | Command::SetReadAloud(..)
            | Command::SafetyWords(_)
            | Command::Send(ClientMessage::Admin(_))
            // Server staff's channel tools, reports, and a channel's staff
            // for an app's channel settings.
            | Command::ServerChannel(..)
            | Command::Report { .. }
            | Command::ChannelStaff(_)
            // Server invitations (the server decides who may make them) and
            // the list of devices. Changing the password, forgetting a
            // device and signing up stay with the program running Heimdall.
            | Command::Send(ClientMessage::Invite { .. })
            | Command::Send(ClientMessage::ListDevices)
    )
}

#[cfg(unix)]
fn socket_path() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("HEIMDALL_SOCKET") {
        return path.into();
    }
    default_socket_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join("control.sock")
}

/// The folder Heimdall keeps its socket in when `HEIMDALL_SOCKET` does not
/// say where: this one, and only this one, is made private. A socket
/// placed elsewhere is left to whoever chose the place.
#[cfg(unix)]
fn default_socket_dir() -> Option<std::path::PathBuf> {
    if std::env::var_os("HEIMDALL_SOCKET").is_some() {
        return None;
    }
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => Some(std::path::PathBuf::from(dir).join("heimdall")),
        None => crate::links::data_dir(),
    }
}

/// The pipe's name: after the user's security id, which, unlike the user
/// name, no other account shares.
#[cfg(windows)]
fn pipe_name() -> io::Result<String> {
    if let Ok(name) = std::env::var("HEIMDALL_SOCKET") {
        return Ok(name);
    }
    Ok(format!("heimdall-control-{}", win::own_sid()?))
}

fn name() -> io::Result<Name<'static>> {
    #[cfg(unix)]
    {
        use interprocess::local_socket::{GenericFilePath, ToFsName};
        socket_path().to_fs_name::<GenericFilePath>()
    }
    #[cfg(windows)]
    {
        use interprocess::local_socket::{GenericNamespaced, ToNsName};
        pipe_name()?.to_ns_name::<GenericNamespaced>()
    }
}

fn in_use() -> io::Error {
    io::Error::new(
        io::ErrorKind::AddrInUse,
        "another Heimdall serves the control socket",
    )
}

fn other_user() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "the control socket is served by another user",
    )
}

/// Both ways of a connection.
trait Duplex: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Duplex for T {}

/// Connects to the program serving the socket, and checks it runs as this
/// user. Must be called inside a Tokio runtime.
#[cfg(unix)]
async fn connect_checked() -> io::Result<Box<dyn Duplex>> {
    let stream = Stream::connect(name()?).await?;
    if !same_user(&stream) {
        return Err(other_user());
    }
    Ok(Box::new(stream))
}

/// Connects to the program serving the pipe, and checks it runs as this
/// user. The pipe is opened for identification only, so whoever serves it
/// cannot act as this user. Must be called inside a Tokio runtime.
#[cfg(windows)]
async fn connect_checked() -> io::Result<Box<dyn Duplex>> {
    use std::os::windows::io::AsRawHandle;
    use tokio::net::windows::named_pipe::ClientOptions;
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;
    use windows_sys::Win32::Storage::FileSystem::SECURITY_IDENTIFICATION;

    let path = format!(r"\\.\pipe\{}", pipe_name()?);
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    let client = loop {
        match ClientOptions::new()
            .security_qos_flags(SECURITY_IDENTIFICATION)
            .open(&path)
        {
            Ok(client) => break client,
            // Every instance taken for a moment: the server makes another.
            Err(e)
                if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32)
                    && tokio::time::Instant::now() < deadline =>
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            Err(e) => return Err(e),
        }
    };
    let server = win::pipe_server_pid(client.as_raw_handle())?;
    if !win::runs_as_this_user(server)? {
        return Err(other_user());
    }
    Ok(Box::new(client))
}

/// Whether some program of this user serves the socket now.
pub fn running() -> bool {
    std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
            .is_some_and(|rt| rt.block_on(connect_checked()).is_ok())
    })
    .join()
    .unwrap_or(false)
}

/// What keeps the socket this program's while it serves: on Linux, a lock
/// on a file next to the socket, so two programs starting at once cannot
/// both take it.
#[cfg(unix)]
type Claim = Option<std::fs::File>;
#[cfg(windows)]
type Claim = ();

/// Makes the socket: the one systemd handed over, if it started this
/// program for its socket, else a new one. Fails with
/// [`io::ErrorKind::AddrInUse`] if another program serves it already.
/// Must be called inside a Tokio runtime.
async fn listen() -> io::Result<(Listener, Claim)> {
    #[cfg(unix)]
    {
        // Started by systemd for its socket: the socket answers, but it is
        // this program's to serve.
        let mut fds = listenfd::ListenFd::from_env();
        if let Ok(Some(std)) = fds.take_unix_listener(0) {
            std.set_nonblocking(true)?;
            let fd = std::os::fd::OwnedFd::from(std);
            let uds = interprocess::os::unix::uds_local_socket::tokio::Listener::try_from(fd)?;
            return Ok((Listener::from(uds), None));
        }
        let path = socket_path();
        if let Some(dir) = default_socket_dir() {
            crate::links::create_private_dir(&dir)?;
        }
        let claim = {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(path.with_extension("lock"))?
        };
        match claim.try_lock() {
            Ok(()) => {}
            Err(std::fs::TryLockError::WouldBlock) => return Err(in_use()),
            Err(std::fs::TryLockError::Error(e)) => return Err(e),
        }
        // A program that holds no lock may serve it still.
        if connect_checked().await.is_ok() {
            return Err(in_use());
        }
        // Whatever is left there is from a program that stopped: with the
        // lock held, nobody else is making it now.
        use interprocess::os::unix::local_socket::ListenerOptionsExt;
        let listener = ListenerOptions::new()
            .name(name()?)
            .mode(0o600)
            .try_overwrite(true)
            .create_tokio()?;
        Ok((listener, Some(claim)))
    }
    #[cfg(windows)]
    {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        if connect_checked().await.is_ok() {
            return Err(in_use());
        }
        // Protected: only this user, and the system, may open it. The
        // user by their security id, not as the owner: for a program run
        // as administrator, the owner is the Administrators group.
        let sddl = format!("D:P(A;;GA;;;{})(A;;GA;;;SY)", win::own_sid()?);
        let sddl = widestring::U16CString::from_str(sddl).map_err(io::Error::other)?;
        let listener = ListenerOptions::new()
            .name(name()?)
            .security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
            .create_tokio()
            .map_err(|e| {
                // The first instance of the name is another program's.
                if e.kind() == io::ErrorKind::PermissionDenied {
                    io::Error::new(
                        io::ErrorKind::AddrInUse,
                        "another program holds the control pipe's name",
                    )
                } else {
                    e
                }
            })?;
        Ok((listener, ()))
    }
}

/// Where the state keeps that the connection is down.
const RECONNECTING: &str = "0a reconnecting";

/// Where [`Hub::tell`] keeps what it said.
const TOLD: &str = "9 told";

/// What the engine said that a client connecting later needs: the newest
/// of each kind of state. Also each connected client's own way in, for
/// what is for one client alone.
#[derive(Default)]
struct State {
    latest: BTreeMap<&'static str, Event>,
    /// Connected clients, by a number of their own.
    clients: HashMap<u64, tokio::sync::mpsc::UnboundedSender<Event>>,
    /// The number the next client gets.
    next_client: u64,
    /// The client that last asked for a server invite, which its code
    /// goes to. The newest asker, as the engine marks the newest request.
    invite_asker: Option<u64>,
}

impl State {
    fn keep(&mut self, event: &Event) {
        let kind = match event {
            Event::Connected { .. } => {
                self.latest.remove(TOLD);
                self.latest.remove(RECONNECTING);
                "0 connected"
            }
            // Until it is back: a program connecting meanwhile is told.
            Event::Reconnecting => {
                self.latest.remove("6 talking");
                RECONNECTING
            }
            Event::OwnStatus(_) => "1 status",
            Event::OwnProfile { .. } => "1 profile",
            Event::OwnBot { .. } => "1 bot",
            Event::Deafened(_) => "1 deafened",
            Event::Vox(_) => "1 vox",
            Event::ServerName(_) => "1 server name",
            Event::AdminChanged { .. } | Event::Admin { .. } => "2 admin",
            // Before the lists, which it says the order of.
            Event::Sort { .. } => "2 sort",
            Event::Lists { .. } => "3 lists",
            Event::Invitations { .. } => "4 invitations",
            Event::ContactRequests { .. } => "4 requests",
            Event::Missed(_) => "5 missed",
            Event::Talking { .. } => "6 talking",
            Event::TalkTargets { .. } => "6 targets",
            Event::Motd(_) => "7 motd",
            Event::Keep(_) => "8 keep",
            // What `NeedsLink` becomes for the socket.
            Event::Say(text) if text == LINK_WHERE_RUNNING => "9 link",
            Event::Linked => {
                self.latest.remove("9 link");
                return;
            }
            Event::Closed(_) => {
                self.latest.clear();
                return;
            }
            _ => return,
        };
        self.latest.insert(kind, event.clone());
    }
}

/// What of an engine event goes out to every client on the socket. The
/// login token, a login link for another device, the code for linking
/// this device, a new recovery key, and an authenticator app's secret and
/// backup codes stay with the program running Heimdall, which shows them:
/// account commands are its alone, and none of them is for scripts. A new
/// server invitation's code goes only to the client that asked for it
/// (see [`Hub::publish`]), never to all.
fn for_socket(event: &Event) -> Option<Event> {
    match event {
        Event::DeviceToken(_)
        | Event::RecoveryKey { .. }
        | Event::LoginLink { .. }
        | Event::Security(_)
        | Event::InviteCreated { .. } => None,
        Event::NeedsLink { .. } => Some(Event::Say(LINK_WHERE_RUNNING.into())),
        other => Some(other.clone()),
    }
}

/// The control socket of a session: it keeps the state scripts need from
/// the start, whether or not it is served yet, so serving it later still
/// gives connecting programs the lists, status and talking. Give it every
/// event the engine sends. Clones share it; when the last goes, serving
/// stops.
#[derive(Clone, Default)]
pub struct Hub(Arc<Inner>);

#[derive(Default)]
struct Inner {
    state: Arc<Mutex<State>>,
    serving: Mutex<Option<Serving>>,
}

struct Serving {
    /// Dropped first when stopping, so clients see the end of the events.
    events: Option<broadcast::Sender<Event>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// A hub stopping on a thread of its own; serving again waits for it, so
/// the socket is free.
static STOPPING: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);

impl Hub {
    /// A hub that keeps the state but does not serve yet.
    pub fn new() -> Hub {
        Hub::default()
    }

    /// Passes an event on to the connected clients, and keeps what a
    /// client connecting later needs. A new server invitation a client
    /// asked for goes to that client alone, if it is still connected.
    pub fn publish(&self, event: &Event) {
        if let Event::InviteCreated { scripted: true, .. } = event {
            let mut state = self.0.state.lock();
            if let Some(asker) = state.invite_asker.take()
                && let Some(client) = state.clients.get(&asker)
            {
                let _ = client.send(event.clone());
            }
            return;
        }
        let Some(event) = for_socket(event) else {
            return;
        };
        // One lock for both, so a client connecting meanwhile gets the
        // event either in its state or after it.
        let mut state = self.0.state.lock();
        state.keep(&event);
        if let Some(events) = self
            .0
            .serving
            .lock()
            .as_ref()
            .and_then(|s| s.events.as_ref())
        {
            let _ = events.send(event);
        }
        drop(state);
    }

    /// Tells the connected clients something, and those that connect
    /// later too until the engine connects or closes: such as why the
    /// program running Heimdall is about to stop, for the program whose
    /// connecting started it.
    pub fn tell(&self, text: &str) {
        let event = Event::Say(text.to_string());
        let mut state = self.0.state.lock();
        state.latest.insert(TOLD, event.clone());
        if let Some(events) = self
            .0
            .serving
            .lock()
            .as_ref()
            .and_then(|s| s.events.as_ref())
        {
            let _ = events.send(event);
        }
        drop(state);
    }

    /// Whether the socket is served.
    pub fn serving(&self) -> bool {
        self.0.serving.lock().is_some()
    }

    /// Serves the socket on a thread of its own: commands from clients go,
    /// wrapped in [`Command::Scripted`], to `commands`, and events published
    /// go to them. Fails with [`io::ErrorKind::AddrInUse`] if another
    /// program serves it already; other errors are other problems.
    pub fn serve(&self, commands: impl Fn(Command) + Send + Sync + 'static) -> io::Result<()> {
        if self.serving() {
            return Ok(());
        }
        // A hub stopping in the background lets go of the socket first.
        let stopping = STOPPING.lock().take();
        if let Some(stopping) = stopping {
            let _ = stopping.join();
        }
        let serving = start(self.0.state.clone(), commands)?;
        *self.0.serving.lock() = Some(serving);
        Ok(())
    }

    /// Stops serving, and waits up to a second for clients to take the
    /// last events. The state is kept for serving again.
    pub fn stop(&self) {
        let serving = self.0.serving.lock().take();
        drop(serving);
    }

    /// Stops serving without waiting: for a user interface's thread.
    pub fn stop_in_background(&self) {
        let Some(serving) = self.0.serving.lock().take() else {
            return;
        };
        let thread = std::thread::Builder::new()
            .name("heimdall-control-stop".into())
            .spawn(move || drop(serving));
        if let Ok(thread) = thread {
            let earlier = STOPPING.lock().replace(thread);
            if let Some(earlier) = earlier {
                let _ = earlier.join();
            }
        }
    }
}

impl Drop for Serving {
    fn drop(&mut self) {
        self.events = None;
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        // Waits for the socket to close, so serving again right after
        // works.
        if let Some(thread) = self.thread.take()
            && thread.thread().id() != std::thread::current().id()
        {
            let _ = thread.join();
        }
    }
}

/// How long stopping waits for clients to take the last events.
const STOP_WAIT: Duration = Duration::from_secs(1);

/// Serves the socket on a thread of its own, as [`Hub::serve`] does, with
/// a new hub. Dropping the hub (every clone of it) stops serving.
pub fn serve(commands: impl Fn(Command) + Send + Sync + 'static) -> io::Result<Hub> {
    let hub = Hub::new();
    hub.serve(commands)?;
    Ok(hub)
}

fn start(
    state: Arc<Mutex<State>>,
    commands: impl Fn(Command) + Send + Sync + 'static,
) -> io::Result<Serving> {
    let (events, events_rx) = broadcast::channel(EVENTS_KEPT);
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let thread = std::thread::Builder::new()
        .name("heimdall-control".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => return drop(ready_tx.send(Err(e))),
            };
            runtime.block_on(async move {
                // The claim is held for as long as the socket is served.
                let (listener, _claim) = match listen().await {
                    Ok(l) => {
                        let _ = ready_tx.send(Ok(()));
                        l
                    }
                    Err(e) => return drop(ready_tx.send(Err(e))),
                };
                let commands = Arc::new(commands);
                let mut clients = tokio::task::JoinSet::new();
                loop {
                    let stream = tokio::select! {
                        _ = &mut stop_rx => break,
                        // Clears away clients that have gone.
                        Some(_) = clients.join_next(), if !clients.is_empty() => continue,
                        accepted = listener.accept() => match accepted {
                            Ok(s) => s,
                            Err(e) => {
                                tracing::warn!("control socket: {e}");
                                // Not again at once: a lasting fault would
                                // keep this thread busy.
                                tokio::select! {
                                    _ = &mut stop_rx => break,
                                    _ = tokio::time::sleep(ACCEPT_BACKOFF) => continue,
                                }
                            }
                        },
                    };
                    if !same_user(&stream) {
                        tracing::warn!("control socket: a connection from another user");
                        continue;
                    }
                    // The state so far, and the events after it: taken
                    // together under the lock publishing holds, so none
                    // comes twice or is missed.
                    let (own_tx, own) = tokio::sync::mpsc::unbounded_channel();
                    let (catch_up, events, id) = {
                        let mut state = state.lock();
                        let kept: Vec<Event> = state.latest.values().cloned().collect();
                        let id = state.next_client;
                        state.next_client += 1;
                        state.clients.insert(id, own_tx);
                        (kept, events_rx.resubscribe(), id)
                    };
                    let commands = commands.clone();
                    let mine = Mine {
                        id,
                        state: state.clone(),
                        own,
                    };
                    clients.spawn(async move {
                        if let Err(e) = client(stream, catch_up, events, mine, commands).await {
                            tracing::debug!("control client: {e}");
                        }
                    });
                }
                // No new clients; those connected get what is left.
                drop(listener);
                let _ = tokio::time::timeout(STOP_WAIT, clients.join_all()).await;
            });
        })?;
    ready_rx
        .recv()
        .map_err(|_| io::Error::other("the control socket stopped"))??;
    Ok(Serving {
        events: Some(events),
        stop: Some(stop_tx),
        thread: Some(thread),
    })
}

/// Whether the other end runs as this user. Fails closed: a peer that
/// cannot be checked is refused.
fn same_user(stream: &Stream) -> bool {
    #[cfg(unix)]
    {
        stream
            .peer_creds()
            .ok()
            .and_then(|c| c.euid())
            .is_some_and(|uid| uid == rustix::process::geteuid().as_raw())
    }
    #[cfg(windows)]
    {
        stream
            .peer_creds()
            .ok()
            .and_then(|c| c.pid())
            .is_some_and(|pid| win::runs_as_this_user(pid).unwrap_or(false))
    }
}

/// What a client has of its own: its number, and the events for it alone.
/// Dropping it takes the client off the list.
struct Mine {
    id: u64,
    state: Arc<Mutex<State>>,
    own: tokio::sync::mpsc::UnboundedReceiver<Event>,
}

impl Drop for Mine {
    fn drop(&mut self) {
        let mut state = self.state.lock();
        state.clients.remove(&self.id);
        if state.invite_asker == Some(self.id) {
            state.invite_asker = None;
        }
    }
}

async fn client(
    stream: Stream,
    catch_up: Vec<Event>,
    mut events: broadcast::Receiver<Event>,
    mut mine: Mine,
    commands: Arc<impl Fn(Command) + Send + Sync + 'static>,
) -> io::Result<()> {
    // `&Stream` reads and writes both.
    let (read, mut write) = (&stream, &stream);
    for event in catch_up {
        write_event(&mut write, &event).await?;
    }
    // Keeps a line begun when an event goes out in between: waiting for
    // the next line can stop and start again without losing any of it.
    let mut lines = FramedRead::new(read, LinesCodec::new_with_max_length(MAX_LINE));
    loop {
        tokio::select! {
            // Commands first: a client that writes its last command and
            // hangs up still has it done, even if an event for it fails
            // to go out.
            biased;
            line = lines.next() => match line {
                None => return Ok(()),
                Some(Err(e)) => return Err(io::Error::other(e)),
                Some(Ok(line)) => match serde_json::from_str::<Command>(&line) {
                    Ok(command) if allowed(&command) => {
                        if matches!(
                            command,
                            Command::Send(ClientMessage::Invite {
                                request: heimdall_proto::InviteRequest::Create { .. }
                            })
                        ) {
                            // Its code comes back to this client alone.
                            mine.state.lock().invite_asker = Some(mine.id);
                        }
                        commands(Command::Scripted(Box::new(command)));
                    }
                    Ok(command) => {
                        tracing::debug!(
                            "control: refused {}",
                            crate::engine::kind(&command)
                        );
                        // Told to this client only.
                        let no = Event::Say(ONLY_WHERE_RUNNING.into());
                        write_event(&mut write, &no).await?;
                    }
                    Err(e) => tracing::debug!("control: not a command: {e}"),
                },
            },
            Some(event) = mine.own.recv() => write_event(&mut write, &event).await?,
            event = events.recv() => match event {
                Ok(event) => write_event(&mut write, &event).await?,
                Err(broadcast::error::RecvError::Lagged(n)) => {
                    tracing::debug!("control client fell behind by {n} events");
                }
                Err(broadcast::error::RecvError::Closed) => return Ok(()),
            },
        }
    }
}

async fn write_event(write: &mut (impl AsyncWrite + Unpin), event: &Event) -> io::Result<()> {
    let mut json = serde_json::to_vec(event).map_err(io::Error::other)?;
    json.push(b'\n');
    write.write_all(&json).await
}

/// The client side: commands to send to the program serving the socket.
/// Dropping it disconnects, perhaps before the last commands are out; see
/// [`Remote::finish`].
pub struct Remote {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
    /// Told when the connection's thread is done.
    done: std::sync::mpsc::Receiver<()>,
}

impl Remote {
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }

    /// Disconnects once the commands sent so far are written, waiting at
    /// most a few seconds: for a program about to end.
    pub fn finish(self) {
        let Remote { commands, done } = self;
        drop(commands);
        let _ = done.recv_timeout(Duration::from_secs(3));
    }
}

/// Connects to the program serving the socket. Its events go to
/// `on_event`, from a thread of its own, starting with the current state;
/// `Event::Closed` when the connection ends.
pub fn connect(mut on_event: impl FnMut(Event) + Send + 'static) -> io::Result<Remote> {
    let (commands, mut commands_rx) = tokio::sync::mpsc::unbounded_channel::<Command>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (done_tx, done) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("heimdall-control-client".into())
        .spawn(move || {
            // Said when this thread ends, however it does.
            let _done = DropSignal(done_tx);
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => return drop(ready_tx.send(Err(e))),
            };
            runtime.block_on(async move {
                let stream = match connect_checked().await {
                    Ok(s) => {
                        let _ = ready_tx.send(Ok(()));
                        s
                    }
                    Err(e) => return drop(ready_tx.send(Err(e))),
                };
                let (read, mut write) = tokio::io::split(stream);
                let mut lines =
                    FramedRead::new(read, LinesCodec::new_with_max_length(MAX_EVENT_LINE));
                loop {
                    tokio::select! {
                        line = lines.next() => match line {
                            Some(Ok(line)) => match serde_json::from_str::<Event>(&line) {
                                Ok(event) => on_event(event),
                                Err(e) => tracing::debug!("control: not an event: {e}"),
                            },
                            _ => {
                                on_event(Event::Closed(STOPPED.into()));
                                return;
                            }
                        },
                        command = commands_rx.recv() => {
                            // Every command sent is written before this.
                            let Some(command) = command else {
                                let _ = write.flush().await;
                                return;
                            };
                            let Ok(mut json) = serde_json::to_vec(&command) else { continue };
                            json.push(b'\n');
                            if write.write_all(&json).await.is_err() {
                                on_event(Event::Closed(STOPPED.into()));
                                return;
                            }
                        }
                    }
                }
            });
        })?;
    ready_rx
        .recv()
        .map_err(|_| io::Error::other("could not connect"))??;
    Ok(Remote { commands, done })
}

/// Sends on a channel when dropped.
struct DropSignal(std::sync::mpsc::Sender<()>);

impl Drop for DropSignal {
    fn drop(&mut self) {
        let _ = self.0.send(());
    }
}

/// Who runs a process, on Windows: the user's security id (SID) from the
/// process's access token.
#[cfg(windows)]
pub(crate) mod win {
    use std::io;
    use std::os::windows::io::RawHandle;
    use std::ptr::null_mut;

    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
    use windows_sys::Win32::Security::Authorization::{
        ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
        SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{
        EqualSid, GetTokenInformation, PSID, TOKEN_QUERY, TOKEN_USER, TokenUser,
    };
    use windows_sys::Win32::System::Pipes::GetNamedPipeServerProcessId;
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    /// A handle closed when dropped.
    struct Owned(HANDLE);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle is open and owned here.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// A process's `TOKEN_USER`, in a buffer aligned for it.
    struct TokenUserBuf(Vec<u64>);

    impl TokenUserBuf {
        fn sid(&self) -> PSID {
            // SAFETY: GetTokenInformation filled the buffer with a
            // TOKEN_USER, and u64 alignment is enough for it.
            unsafe { (*self.0.as_ptr().cast::<TOKEN_USER>()).User.Sid }
        }
    }

    fn token_user(process: HANDLE) -> io::Result<TokenUserBuf> {
        let mut token: HANDLE = null_mut();
        // SAFETY: `process` is a process handle; `token` receives a new one.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = Owned(token);
        let mut len = 0u32;
        // SAFETY: asks only for the size needed.
        unsafe { GetTokenInformation(token.0, TokenUser, null_mut(), 0, &mut len) };
        if len == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut buf = vec![0u64; (len as usize).div_ceil(8)];
        // SAFETY: the buffer holds at least `len` bytes.
        let ok = unsafe {
            GetTokenInformation(token.0, TokenUser, buf.as_mut_ptr().cast(), len, &mut len)
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(TokenUserBuf(buf))
    }

    fn own_user() -> io::Result<TokenUserBuf> {
        // SAFETY: the current process's pseudo handle needs no closing.
        token_user(unsafe { GetCurrentProcess() })
    }

    /// This user's security id as text, such as `S-1-5-21-...`.
    pub(crate) fn own_sid() -> io::Result<String> {
        let user = own_user()?;
        let mut text = null_mut();
        // SAFETY: the SID is valid while `user` lives; `text` gets a
        // string to free with LocalFree.
        if unsafe { ConvertSidToStringSidW(user.sid(), &mut text) } == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a NUL-ended string from ConvertSidToStringSidW.
        let sid = unsafe { widestring::U16CStr::from_ptr_str(text) }.to_string_lossy();
        // SAFETY: allocated by ConvertSidToStringSidW.
        unsafe { LocalFree(text.cast()) };
        Ok(sid)
    }

    /// Makes `dir` this user's alone, and the system's: a protected list,
    /// so nothing is inherited from the folder it is in, as for a
    /// portable copy beside the program or on a shared drive.
    pub(crate) fn make_private(dir: &std::path::Path) -> io::Result<()> {
        use windows_sys::Win32::Security::{
            DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            SetFileSecurityW,
        };
        // Full access for this user and the system, for the folder and
        // everything made in it.
        let sddl = format!("D:P(A;OICI;FA;;;{})(A;OICI;FA;;;SY)", own_sid()?);
        let sddl = widestring::U16CString::from_str(sddl).map_err(io::Error::other)?;
        let path =
            widestring::U16CString::from_os_str(dir.as_os_str()).map_err(io::Error::other)?;
        let mut sd: PSECURITY_DESCRIPTOR = null_mut();
        // SAFETY: `sddl` is NUL-ended; `sd` gets a descriptor to free
        // with LocalFree.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut sd,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `path` is NUL-ended and `sd` a valid descriptor.
        let ok = unsafe {
            SetFileSecurityW(
                path.as_ptr(),
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                sd,
            )
        };
        let result = if ok == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(())
        };
        // SAFETY: allocated by ConvertStringSecurityDescriptorToSecurityDescriptorW.
        unsafe { LocalFree(sd) };
        result
    }

    /// Whether process `pid` runs as this user.
    pub fn runs_as_this_user(pid: u32) -> io::Result<bool> {
        // SAFETY: opens a handle, closed by `Owned`.
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if process.is_null() {
            return Err(io::Error::last_os_error());
        }
        let process = Owned(process);
        let theirs = token_user(process.0)?;
        let ours = own_user()?;
        // SAFETY: both SIDs are valid while their buffers live.
        Ok(unsafe { EqualSid(ours.sid(), theirs.sid()) } != 0)
    }

    /// The process serving a pipe this program connected to.
    pub fn pipe_server_pid(pipe: RawHandle) -> io::Result<u32> {
        let mut pid = 0u32;
        // SAFETY: `pipe` is the client end of an open named pipe.
        if unsafe { GetNamedPipeServerProcessId(pipe.cast(), &mut pid) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heimdall_proto::{AdminRequest, Target};

    /// One socket for the tests of this module, which take turns at it.
    static SOCKET: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn use_test_socket() -> (std::sync::MutexGuard<'static, ()>, tempfile::TempDir) {
        let guard = SOCKET.lock().unwrap_or_else(|e| e.into_inner());
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: set while holding the lock, before any thread of these
        // tests reads it; nothing else in this crate's tests reads it.
        unsafe {
            std::env::set_var(
                "HEIMDALL_SOCKET",
                if cfg!(windows) {
                    format!("heimdall-test-{}", std::process::id())
                } else {
                    dir.path().join("control.sock").display().to_string()
                },
            );
        }
        (guard, dir)
    }

    fn talking(on: bool) -> Event {
        Event::Talking {
            on,
            to: None,
            scripted: false,
        }
    }

    fn scripted(command: Command, want: impl Fn(&Command) -> bool) -> bool {
        matches!(command, Command::Scripted(c) if want(&c))
    }

    #[test]
    fn commands_and_events_cross_the_socket() {
        let (_guard, _dir) = use_test_socket();
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        assert!(running());
        // A second program does not take over, and is told why.
        let second = serve(|_| {}).err().unwrap();
        assert_eq!(second.kind(), io::ErrorKind::AddrInUse);

        hub.publish(&talking(false));
        hub.publish(&Event::DeviceToken("secret".into()));
        hub.publish(&Event::RecoveryKey {
            words: "secret".into(),
        });
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let remote = connect(move |e| drop(events_tx.send(e))).unwrap();
        // The state so far comes first; the secrets never do.
        let first = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first, talking(false));

        remote.send(Command::TalkStart(Target::Channel("Lobby".into())));
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Marked as from a script.
        assert!(scripted(got, |c| matches!(
            c,
            Command::TalkStart(Target::Channel(n)) if n == "Lobby"
        )));

        std::thread::sleep(Duration::from_millis(100));
        hub.publish(&Event::Say("hello".into()));
        let next = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(next, Event::Say("hello".into()));

        // Dropping the last hub stops serving: the client gets what was
        // published, then the end, and the socket can be served again.
        let other = hub.clone();
        drop(hub);
        assert!(running());
        other.publish(&Event::Say("bye".into()));
        drop(other);
        let last = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(last, Event::Say("bye".into()));
        let end = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(end, Event::Closed(_)));
        drop(remote);
        assert!(!running());
        let again = serve(|_| {}).unwrap();
        assert!(running());
        drop(again);
        assert!(!running());
    }

    /// A command written in two pieces, with an event going out between
    /// them, arrives whole.
    #[test]
    fn a_command_in_pieces_survives_an_event_between() {
        let (_guard, _dir) = use_test_socket();
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            use tokio::io::AsyncBufReadExt;
            let stream = connect_checked().await.unwrap();
            let (read, mut write) = tokio::io::split(stream);
            let mut read = tokio::io::BufReader::new(read).lines();
            let line = r#"{"Nudge":{"kind":"contact","name":"sam@example.org"}}"#;
            let (first, rest) = line.split_at(20);
            write.write_all(first.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(100)).await;
            hub.publish(&Event::Say("between".into()));
            let said = read.next_line().await.unwrap().unwrap();
            assert_eq!(said, r#"{"Say":"between"}"#);
            write.write_all(rest.as_bytes()).await.unwrap();
            write.write_all(b"\n").await.unwrap();
            let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert!(scripted(got, |c| matches!(
                c,
                Command::Nudge(Target::Contact(n)) if n == "sam@example.org"
            )));
        });
        drop(hub);
    }

    /// What changes keys or the login is refused, and only the client that
    /// asked hears so.
    #[test]
    fn account_commands_are_refused_over_the_socket() {
        let (_guard, _dir) = use_test_socket();
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        let (asker_tx, asker_rx) = std::sync::mpsc::channel();
        let asker = connect(move |e| drop(asker_tx.send(e))).unwrap();
        let (other_tx, other_rx) = std::sync::mpsc::channel();
        let _other = connect(move |e| drop(other_tx.send(e))).unwrap();
        for command in [
            Command::LinkDevice("12345678".into()),
            Command::StartOver,
            Command::ChangeKeys,
            Command::SetUpRecovery,
            Command::Recover("one two".into()),
            Command::GiveBackLogin,
            Command::Quit,
            Command::Send(ClientMessage::ForgetDevice { device: None }),
            // Trusting someone's keys is a person's choice.
            Command::SetVerified("sam".into(), true),
            Command::AcceptKeys("sam".into()),
            // A program cannot pass as the one running Heimdall.
            Command::Scripted(Box::new(Command::TalkStop)),
        ] {
            asker.send(command);
            let said = asker_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(said, Event::Say(ONLY_WHERE_RUNNING.into()));
        }
        // Server administration goes through.
        asker.send(Command::Send(ClientMessage::Admin(AdminRequest::State)));
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(scripted(got, |c| matches!(
            c,
            Command::Send(ClientMessage::Admin(AdminRequest::State))
        )));
        assert!(got_rx.try_recv().is_err());
        assert!(other_rx.try_recv().is_err());
        asker.finish();
        drop(hub);
    }

    /// A conversation's volume and voice activity, as `channel volume`,
    /// `contact volume`, `audio vox` and the terminal UI's F7 send them,
    /// go through.
    #[test]
    fn volume_and_voice_activity_cross_the_socket() {
        let (_guard, _dir) = use_test_socket();
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        let (said_tx, said_rx) = std::sync::mpsc::channel();
        let remote = connect(move |e| drop(said_tx.send(e))).unwrap();
        remote.send(Command::SetVolume(Target::Channel("Lobby".into()), 150));
        remote.send(Command::SetVox(true));
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(scripted(got, |c| matches!(
            c,
            Command::SetVolume(Target::Channel(n), 150) if n == "Lobby"
        )));
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(scripted(got, |c| matches!(c, Command::SetVox(true))));
        // Neither was refused.
        assert!(said_rx.try_recv().is_err());
        remote.finish();
        drop(hub);
    }

    /// A new server invite's code goes to the program that asked for it,
    /// and to no other; one made in the program running Heimdall goes to
    /// none, and none is kept for programs connecting later.
    #[test]
    fn a_new_invite_goes_only_to_the_program_that_asked() {
        let (_guard, _dir) = use_test_socket();
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        let (asker_tx, asker_rx) = std::sync::mpsc::channel();
        let asker = connect(move |e| drop(asker_tx.send(e))).unwrap();
        let (other_tx, other_rx) = std::sync::mpsc::channel();
        let other = connect(move |e| drop(other_tx.send(e))).unwrap();
        let made = |id: i64, scripted: bool| Event::InviteCreated {
            invite: heimdall_proto::InviteInfo {
                id,
                uses_left: 1,
                used: 0,
                created_at: 0,
                expires_at: 0,
                by: Some("kim".into()),
            },
            code: "abcdefghijklmnop".into(),
            link: "heimdall://invite?domain=example.org&code=abcdefghijklmnop".into(),
            scripted,
        };

        // Made in the program running Heimdall: no program gets it.
        hub.publish(&made(1, false));
        asker.send(Command::Send(ClientMessage::Invite {
            request: heimdall_proto::InviteRequest::Create {
                uses: None,
                days: None,
            },
        }));
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(scripted(got, |c| matches!(
            c,
            Command::Send(ClientMessage::Invite { .. })
        )));
        hub.publish(&made(2, true));
        let came = asker_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(came, made(2, true));
        // Once only: another made for a script that did not ask goes
        // nowhere.
        hub.publish(&made(3, true));
        hub.publish(&Event::Say("after".into()));
        for rx in [&asker_rx, &other_rx] {
            let next = rx.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!(next, Event::Say("after".into()));
            assert!(rx.try_recv().is_err());
        }
        assert!(
            hub.0
                .state
                .lock()
                .latest
                .values()
                .all(|e| !matches!(e, Event::InviteCreated { .. }))
        );
        asker.finish();
        other.finish();
        drop(hub);
    }

    /// A program that connects late is told this device needs linking,
    /// but not the code, and no more once it is linked.
    #[test]
    fn the_link_code_stays_with_the_program_running_heimdall() {
        let mut state = State::default();
        for event in [
            Event::NeedsLink {
                code: "12345678".into(),
            },
            Event::Say("x".into()),
        ] {
            if let Some(e) = for_socket(&event) {
                state.keep(&e);
            }
        }
        let kept: Vec<_> = state.latest.values().cloned().collect();
        assert_eq!(kept, vec![Event::Say(LINK_WHERE_RUNNING.into())]);
        state.keep(&Event::Linked);
        assert!(state.latest.is_empty());
    }

    /// A program connecting late gets contact requests, deafening, voice
    /// activity, the lists' order and the server's name, the newest of
    /// each.
    #[test]
    fn a_late_program_gets_requests_deafening_vox_order_and_name() {
        let hub = Hub::new();
        let requests = |name: &str| Event::ContactRequests {
            waiting: vec![crate::engine::ContactRequestInfo {
                name: name.into(),
                address: format!("{name}@heimdall.test"),
                display_name: None,
                since: 1,
            }],
        };
        let sort = Event::Sort {
            account: heimdall_proto::SortOrder::Name,
            here: None,
        };
        for event in [
            requests("sam"),
            requests("ana"),
            Event::Deafened(false),
            Event::Deafened(true),
            Event::Vox(true),
            sort.clone(),
            Event::ServerName(Some("Example".into())),
            Event::Lists {
                channels: Vec::new(),
                contacts: Vec::new(),
            },
        ] {
            hub.publish(&event);
        }
        let kept: Vec<Event> = hub.0.state.lock().latest.values().cloned().collect();
        assert_eq!(
            kept,
            vec![
                Event::Deafened(true),
                Event::ServerName(Some("Example".into())),
                Event::Vox(true),
                // The order comes before the lists it orders.
                sort,
                Event::Lists {
                    channels: Vec::new(),
                    contacts: Vec::new(),
                },
                requests("ana"),
            ]
        );
    }

    /// What the program running Heimdall tells, such as why it stops, is
    /// given to clients connecting later, until the engine connects.
    #[test]
    fn what_is_told_is_kept_until_connected() {
        let hub = Hub::new();
        hub.tell("No login.");
        let kept = || -> Vec<Event> { hub.0.state.lock().latest.values().cloned().collect() };
        assert_eq!(kept(), vec![Event::Say("No login.".into())]);
        let connected = Event::Connected {
            name: "kim".into(),
            address: "kim@heimdall.test".into(),
            server: "ws://127.0.0.1:7373/ws".into(),
            role: None,
            quic: false,
            web: true,
            resumed: false,
        };
        hub.publish(&connected);
        assert_eq!(kept(), vec![connected.clone()]);
        // While the connection is down, a program connecting is told;
        // once it is back, no longer.
        hub.publish(&talking(true));
        hub.publish(&Event::Reconnecting);
        assert_eq!(kept(), vec![connected.clone(), Event::Reconnecting]);
        hub.publish(&connected);
        assert_eq!(kept(), vec![connected]);
    }

    /// State published before serving starts is given to clients after.
    #[test]
    fn a_hub_served_later_replays_the_state() {
        let (_guard, _dir) = use_test_socket();
        let hub = Hub::new();
        hub.publish(&Event::Motd(Some("hello".into())));
        assert!(!hub.serving());
        hub.serve(|_| {}).unwrap();
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let remote = connect(move |e| drop(events_tx.send(e))).unwrap();
        let first = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first, Event::Motd(Some("hello".into())));
        // Stopped in the background, then served again at once.
        hub.stop_in_background();
        assert!(!hub.serving());
        hub.serve(|_| {}).unwrap();
        assert!(running());
        hub.stop();
        drop(remote);
        assert!(!running());
    }

    /// A command a one-shot program sends just before it ends still goes
    /// out.
    #[test]
    fn finishing_writes_the_commands_sent() {
        let (_guard, _dir) = use_test_socket();
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        let remote = connect(|_| {}).unwrap();
        remote.send(Command::TalkStop);
        remote.finish();
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(scripted(got, |c| matches!(c, Command::TalkStop)));
        drop(hub);
    }

    /// The lines scripts write and read, as the README shows them.
    #[test]
    fn command_lines_scripts_write() {
        let line = |c: &Command| serde_json::to_string(c).unwrap();
        assert_eq!(
            line(&Command::TalkStart(Target::Channel("Lobby".into()))),
            r#"{"TalkStart":{"kind":"channel","name":"Lobby"}}"#
        );
        assert_eq!(line(&Command::TalkStop), r#""TalkStop""#);
        assert_eq!(line(&Command::Talk), r#""Talk""#);
        assert_eq!(line(&Command::TalkToggle), r#""TalkToggle""#);
        assert_eq!(line(&Command::TalkReply), r#""TalkReply""#);
        assert_eq!(
            line(&Command::Select(Some(Target::Channel("Lobby".into())))),
            r#"{"Select":{"kind":"channel","name":"Lobby"}}"#
        );
        assert_eq!(
            line(&Command::SetTalkMode(crate::engine::TalkMode::LastHeard)),
            r#"{"SetTalkMode":"last_heard"}"#
        );
        assert_eq!(
            serde_json::to_string(&Event::TalkTargets {
                mode: crate::engine::TalkMode::Selected,
                selected: Some(Target::Channel("Lobby".into())),
                last_heard: None,
            })
            .unwrap(),
            r#"{"TalkTargets":{"mode":"selected","selected":{"kind":"channel","name":"Lobby"},"last_heard":null}}"#
        );
        assert!(allowed(&Command::Talk) && allowed(&Command::SetTalkMode(Default::default())));
        assert_eq!(
            line(&Command::SendMessage {
                to: Target::Contact("sam@example.org".into()),
                text: "hello".into(),
                reply_to: None,
            }),
            r#"{"SendMessage":{"to":{"kind":"contact","name":"sam@example.org"},"text":"hello"}}"#
        );
        // A reply names the item it answers by its number on this computer.
        assert_eq!(
            line(&Command::SendMessage {
                to: Target::Channel("Lobby".into()),
                text: "yes".into(),
                reply_to: Some(41),
            }),
            r#"{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"yes","reply_to":41}}"#
        );
        assert_eq!(
            serde_json::from_str::<Command>(
                r#"{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"yes"}}"#
            )
            .unwrap(),
            Command::SendMessage {
                to: Target::Channel("Lobby".into()),
                text: "yes".into(),
                reply_to: None,
            }
        );
        // A new channel is invite-only unless a script says otherwise.
        let new = |json: &str| match serde_json::from_str::<Command>(json).unwrap() {
            Command::NewChannel(new) => new,
            other => panic!("{other:?}"),
        };
        let lab = new(r#"{"NewChannel":{"name":"Lab"}}"#);
        assert!(lab.invite_only);
        assert_eq!(
            lab,
            crate::engine::NewChannel {
                name: "Lab".into(),
                ..Default::default()
            }
        );
        assert!(!new(r#"{"NewChannel":{"name":"Lab","invite_only":false}}"#).invite_only);
        let event = |e: &Event| serde_json::to_string(e).unwrap();
        assert_eq!(
            event(&Event::Talking {
                on: true,
                to: Some(Target::Channel("Lobby".into())),
                scripted: true,
            }),
            r#"{"Talking":{"on":true,"to":{"kind":"channel","name":"Lobby"},"scripted":true}}"#
        );
    }
}
