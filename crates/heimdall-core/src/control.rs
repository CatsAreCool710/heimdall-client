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
//! a named pipe only this user can open on Windows. Each line is JSON: a
//! [`Command`] from a client, an [`Event`] from the engine. A client that
//! connects first gets the current state again (the lists, status,
//! invitations, ...), then every event as it comes.

use std::collections::BTreeMap;
use std::io;
use std::sync::Arc;

use interprocess::local_socket::tokio::{Listener, Stream, prelude::*};
use interprocess::local_socket::{ListenerOptions, Name};
use parking_lot::Mutex;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::broadcast;

use crate::engine::{Command, Event};

/// Longest line a client may send, in bytes.
const MAX_LINE: usize = 64 * 1024;

/// Events kept for clients that connect later.
const EVENTS_KEPT: usize = 256;

/// Where the socket is, for showing.
pub fn socket_name() -> String {
    #[cfg(unix)]
    {
        socket_path().display().to_string()
    }
    #[cfg(windows)]
    {
        pipe_name()
    }
}

#[cfg(unix)]
fn socket_path() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("HEIMDALL_SOCKET") {
        return path.into();
    }
    match std::env::var_os("XDG_RUNTIME_DIR") {
        Some(dir) => std::path::PathBuf::from(dir)
            .join("heimdall")
            .join("control.sock"),
        None => crate::links::data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("control.sock"),
    }
}

#[cfg(windows)]
fn pipe_name() -> String {
    if let Ok(name) = std::env::var("HEIMDALL_SOCKET") {
        return name;
    }
    let user = std::env::var("USERNAME").unwrap_or_default();
    let user: String = user
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("heimdall-control-{user}")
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
        pipe_name().to_ns_name::<GenericNamespaced>()
    }
}

/// Whether some program serves the socket now.
pub fn running() -> bool {
    std::thread::spawn(|| {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
            .is_some_and(|rt| {
                rt.block_on(async { Stream::connect(name()?).await })
                    .is_ok()
            })
    })
    .join()
    .unwrap_or(false)
}

/// Makes the socket: the one systemd handed over, if it started this
/// program for its socket, else a new one. Fails if another program serves
/// it already. Must be called inside a Tokio runtime.
fn listen() -> io::Result<Listener> {
    #[cfg(unix)]
    {
        let mut fds = listenfd::ListenFd::from_env();
        if let Ok(Some(std)) = fds.take_unix_listener(0) {
            std.set_nonblocking(true)?;
            let fd = std::os::fd::OwnedFd::from(std);
            let uds = interprocess::os::unix::uds_local_socket::tokio::Listener::try_from(fd)?;
            return Ok(Listener::from(uds));
        }
        let path = socket_path();
        if let Some(dir) = path.parent() {
            crate::links::create_private_dir(dir)?;
        }
        use interprocess::os::unix::local_socket::ListenerOptionsExt;
        ListenerOptions::new()
            .name(name()?)
            .mode(0o600)
            .try_overwrite(true)
            .create_tokio()
    }
    #[cfg(windows)]
    {
        use interprocess::os::windows::local_socket::ListenerOptionsExt;
        use interprocess::os::windows::security_descriptor::SecurityDescriptor;
        // Protected: only the pipe's owner, and the system, may open it.
        let sddl = widestring::U16CString::from_str("D:P(A;;GA;;;OW)(A;;GA;;;SY)")
            .map_err(io::Error::other)?;
        ListenerOptions::new()
            .name(name()?)
            .security_descriptor(SecurityDescriptor::deserialize(&sddl)?)
            .create_tokio()
    }
}

/// What the engine said that a client connecting later needs: the newest
/// of each kind of state.
#[derive(Default)]
struct State {
    latest: BTreeMap<&'static str, Event>,
}

impl State {
    fn keep(&mut self, event: &Event) {
        let kind = match event {
            Event::Connected { .. } => "0 connected",
            Event::OwnStatus(_) => "1 status",
            Event::AdminChanged(_) | Event::Admin { .. } => "2 admin",
            Event::Lists { .. } => "3 lists",
            Event::Invitations { .. } => "4 invitations",
            Event::Missed(_) => "5 missed",
            Event::Talking(_) => "6 talking",
            Event::Motd(_) => "7 motd",
            Event::Keep(_) => "8 keep",
            Event::NeedsLink { .. } => "9 link",
            Event::Closed(_) => {
                self.latest.clear();
                return;
            }
            _ => return,
        };
        self.latest.insert(kind, event.clone());
    }
}

/// The serving side: give it every event the engine sends. Serving stops
/// when the last clone is dropped: connected clients get the events
/// already published, then the connection closes.
#[derive(Clone)]
pub struct Hub(Arc<Serving>);

struct Serving {
    /// `None` once stopping, so clients see the end of the events.
    events: Option<broadcast::Sender<Event>>,
    state: Arc<Mutex<State>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Hub {
    /// Passes an event on to the connected clients.
    pub fn publish(&self, event: &Event) {
        // The login token stays with the program that keeps it.
        if matches!(event, Event::DeviceToken(_)) {
            return;
        }
        self.0.state.lock().keep(event);
        if let Some(events) = &self.0.events {
            let _ = events.send(event.clone());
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
const STOP_WAIT: std::time::Duration = std::time::Duration::from_secs(1);

/// Serves the socket on a thread of its own: commands from clients go to
/// `commands`, and events given to the returned [`Hub`] go to them. Fails
/// if another program serves it already. Dropping the hub (every clone of
/// it) stops serving.
pub fn serve(commands: impl Fn(Command) + Send + Sync + 'static) -> io::Result<Hub> {
    // Started by systemd for its socket: the socket answers, but it is
    // this program's to serve.
    let handed_over = cfg!(unix) && std::env::var_os("LISTEN_FDS").is_some();
    if !handed_over && running() {
        return Err(io::Error::new(
            io::ErrorKind::AddrInUse,
            "another Heimdall serves the control socket",
        ));
    }
    let (events, events_rx) = broadcast::channel(EVENTS_KEPT);
    let state: Arc<Mutex<State>> = Arc::default();
    let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let served = state.clone();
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
                let listener = match listen() {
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
                                continue;
                            }
                        },
                    };
                    if !same_user(&stream) {
                        tracing::warn!("control socket: a connection from another user");
                        continue;
                    }
                    let events = events_rx.resubscribe();
                    let (state, commands) = (served.clone(), commands.clone());
                    clients.spawn(async move {
                        if let Err(e) = client(stream, events, state, commands).await {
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
    Ok(Hub(Arc::new(Serving {
        events: Some(events),
        state,
        stop: Some(stop_tx),
        thread: Some(thread),
    })))
}

/// On Linux, only this user's programs: the socket's mode already says so,
/// and the peer's user id is checked too.
fn same_user(stream: &Stream) -> bool {
    #[cfg(unix)]
    {
        stream
            .peer_creds()
            .ok()
            .and_then(|c| c.euid())
            .is_none_or(|uid| uid == rustix::process::geteuid().as_raw())
    }
    #[cfg(not(unix))]
    {
        let _ = stream;
        true
    }
}

async fn client(
    stream: Stream,
    mut events: broadcast::Receiver<Event>,
    state: Arc<Mutex<State>>,
    commands: Arc<impl Fn(Command) + Send + Sync + 'static>,
) -> io::Result<()> {
    let mut write = &stream;
    let catch_up: Vec<Event> = state.lock().latest.values().cloned().collect();
    for event in catch_up {
        write_event(&mut write, &event).await?;
    }
    let mut lines = BufReader::new(&stream);
    let mut line = String::new();
    loop {
        tokio::select! {
            // Commands first: a client that writes its last command and
            // hangs up still has it done, even if an event for it fails
            // to go out.
            biased;
            read = read_line(&mut lines, &mut line) => {
                if read? == 0 {
                    return Ok(());
                }
                if !line.ends_with('\n') {
                    return Err(io::Error::other("a line too long"));
                }
                match serde_json::from_str::<Command>(&line) {
                    Ok(command) => commands(command),
                    Err(e) => tracing::debug!("control: not a command: {e}"),
                }
                line.clear();
            }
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

/// Reads a line of at most [`MAX_LINE`] bytes.
async fn read_line(
    lines: &mut BufReader<impl tokio::io::AsyncRead + Unpin>,
    line: &mut String,
) -> io::Result<usize> {
    use tokio::io::AsyncReadExt;
    lines.take(MAX_LINE as u64).read_line(line).await
}

async fn write_event(write: &mut (impl AsyncWriteExt + Unpin), event: &Event) -> io::Result<()> {
    let mut json = serde_json::to_vec(event).map_err(io::Error::other)?;
    json.push(b'\n');
    write.write_all(&json).await
}

/// The client side: commands to send to the program serving the socket.
/// Dropping it disconnects.
pub struct Remote {
    commands: tokio::sync::mpsc::UnboundedSender<Command>,
}

impl Remote {
    pub fn send(&self, command: Command) {
        let _ = self.commands.send(command);
    }
}

/// Connects to the program serving the socket. Its events go to
/// `on_event`, from a thread of its own, starting with the current state;
/// `Event::Closed` when the connection ends.
pub fn connect(mut on_event: impl FnMut(Event) + Send + 'static) -> io::Result<Remote> {
    let (commands, mut commands_rx) = tokio::sync::mpsc::unbounded_channel::<Command>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("heimdall-control-client".into())
        .spawn(move || {
            let runtime = match tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(e) => return drop(ready_tx.send(Err(e))),
            };
            runtime.block_on(async move {
                let stream = match name() {
                    Ok(n) => Stream::connect(n).await,
                    Err(e) => Err(e),
                };
                let stream = match stream {
                    Ok(s) => {
                        let _ = ready_tx.send(Ok(()));
                        s
                    }
                    Err(e) => return drop(ready_tx.send(Err(e))),
                };
                let mut write = &stream;
                let mut lines = BufReader::new(&stream).lines();
                loop {
                    tokio::select! {
                        line = lines.next_line() => match line {
                            Ok(Some(line)) => match serde_json::from_str::<Event>(&line) {
                                Ok(event) => on_event(event),
                                Err(e) => tracing::debug!("control: not an event: {e}"),
                            },
                            _ => {
                                on_event(Event::Closed("Heimdall stopped.".into()));
                                return;
                            }
                        },
                        command = commands_rx.recv() => {
                            let Some(command) = command else { return };
                            let Ok(mut json) = serde_json::to_vec(&command) else { continue };
                            json.push(b'\n');
                            if write.write_all(&json).await.is_err() {
                                on_event(Event::Closed("Heimdall stopped.".into()));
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
    Ok(Remote { commands })
}

#[cfg(test)]
mod tests {
    use super::*;
    use heimdall_proto::Target;
    use std::time::Duration;

    #[test]
    fn commands_and_events_cross_the_socket() {
        let dir = tempfile::tempdir().unwrap();
        // SAFETY: set before any thread of this test reads it; tests in
        // this crate do not read this variable otherwise.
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
        let (got_tx, got_rx) = std::sync::mpsc::channel();
        let hub = serve(move |c| drop(got_tx.send(c))).unwrap();
        assert!(running());
        // A second program does not take over.
        assert!(serve(|_| {}).is_err());

        hub.publish(&Event::Talking(false));
        hub.publish(&Event::DeviceToken("secret".into()));
        let (events_tx, events_rx) = std::sync::mpsc::channel();
        let remote = connect(move |e| drop(events_tx.send(e))).unwrap();
        // The state so far comes first; the token never does.
        let first = events_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(first, Event::Talking(false));

        remote.send(Command::TalkStart(Target::Channel("Lobby".into())));
        let got = got_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(matches!(got, Command::TalkStart(Target::Channel(c)) if c == "Lobby"));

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

    /// The lines scripts write, as the README shows them.
    #[test]
    fn command_lines_scripts_write() {
        let line = |c: &Command| serde_json::to_string(c).unwrap();
        assert_eq!(
            line(&Command::TalkStart(Target::Channel("Lobby".into()))),
            r#"{"TalkStart":{"kind":"channel","name":"Lobby"}}"#
        );
        assert_eq!(line(&Command::TalkStop), r#""TalkStop""#);
        assert_eq!(
            line(&Command::SendMessage {
                to: Target::Contact("sam@example.org".into()),
                text: "hello".into(),
            }),
            r#"{"SendMessage":{"to":{"kind":"contact","name":"sam@example.org"},"text":"hello"}}"#
        );
    }
}
