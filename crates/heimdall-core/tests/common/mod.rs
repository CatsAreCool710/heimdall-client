//! What the engine's tests share: a real server run for one test, and
//! clients driving the engine with a fake microphone and speaker.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use heimdall_core::audio::Tone;
use heimdall_core::engine::{self, Command, Event, Login, Mic, Secret, Speaker};
use heimdall_proto::Target;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

pub const PASSWORD: &str = "test password";

/// The server program the tests run: `HEIMDALL_SERVER`, or the debug
/// build of the heimdall-server repository checked out next to this one.
pub fn server_binary() -> PathBuf {
    if let Ok(path) = std::env::var("HEIMDALL_SERVER") {
        return path.into();
    }
    let exe = format!("heimdall-server{}", std::env::consts::EXE_SUFFIX);
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../heimdall-server/target/debug")
        .join(exe);
    assert!(
        path.exists(),
        "these tests run a real server: build it in the heimdall-server repository \
         (cargo build), or set HEIMDALL_SERVER to the program. Looked for {}",
        path.display()
    );
    path
}

/// A server running for one test, stopped when dropped. Derefs to its
/// address, `127.0.0.1:port`.
pub struct Server {
    pub addr: String,
    pub child: Child,
    pub config: PathBuf,
    /// Where its log goes, if it is kept for the test to read.
    pub log: Option<PathBuf>,
    /// How far off its clock runs, in seconds: a debug build of the
    /// server reads it ([`Server::start_again_with_clock`]).
    pub clock_offset: i64,
    pub _dir: tempfile::TempDir,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl std::ops::Deref for Server {
    type Target = str;
    fn deref(&self) -> &str {
        &self.addr
    }
}

impl std::fmt::Display for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.addr)
    }
}

/// The server program, set to run with `config`.
fn server_command(config: &Path) -> std::process::Command {
    let mut command = std::process::Command::new(server_binary());
    // CI and containers often run as root.
    command
        .env("HEIMDALL_ALLOW_ROOT", "1")
        .arg("--config")
        .arg(config);
    command
}

/// Starts the server program serving, its log to `log` or to the test's
/// own output when `HEIMDALL_TEST_LOG` is set.
fn spawn_server(config: &Path, log: Option<&Path>, clock_offset: i64) -> Child {
    let stderr = match log {
        Some(file) => std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .unwrap()
            .into(),
        None if std::env::var_os("HEIMDALL_TEST_LOG").is_some() => Stdio::inherit(),
        None => Stdio::null(),
    };
    server_command(config)
        .env("HEIMDALL_TEST_CLOCK_OFFSET", clock_offset.to_string())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(stderr)
        .spawn()
        .unwrap()
}

impl Server {
    /// Waits until the server takes connections.
    async fn listening(&self) {
        for _ in 0..400 {
            if tokio::net::TcpStream::connect(&self.addr).await.is_ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("the server did not start listening on {}", self.addr);
    }

    /// Stops the server at once, as a crash or a power cut would.
    pub fn kill(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Asks the server to stop, as `systemctl stop` does, and waits until
    /// it has: it tells its connections it is restarting first.
    #[cfg(unix)]
    pub fn stop(&mut self) {
        let pid = rustix::process::Pid::from_child(&self.child);
        rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
        let status = self.child.wait().unwrap();
        assert!(status.success(), "the server stopped with {status}");
    }

    /// Starts the server again after [`Server::kill`] or [`Server::stop`]:
    /// the same database, the same address.
    pub async fn start_again(&mut self) {
        self.child = spawn_server(&self.config, self.log.as_deref(), self.clock_offset);
        self.listening().await;
    }

    /// Starts the server again with its clock `offset` seconds off: ahead
    /// when positive.
    pub async fn start_again_with_clock(&mut self, offset: i64) {
        self.kill();
        self.clock_offset = offset;
        self.start_again().await;
    }

    /// Runs a command of the server program on this server's database,
    /// such as `user passwd`, giving it `stdin`.
    pub fn run(&self, args: &[&str], stdin: &str) {
        let mut child = server_command(&self.config)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        let done = child.wait_with_output().unwrap();
        assert!(
            done.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&done.stderr)
        );
    }
}

pub async fn start_server() -> Server {
    start_server_for("example.org", false).await
}

/// Starts a server for `domain` with accounts Kim, Sam and Root (its
/// owner, and so an admin).
/// With `advertise`, its discovery document gives its own address as the
/// WebSocket URL, as a server on another host than its domain would.
pub async fn start_server_for(domain: &str, advertise: bool) -> Server {
    // Deafening and the like stay in memory, off the tester's own files.
    heimdall_core::audio_settings::in_memory_only();
    start_server_with(domain, advertise, true).await
}

/// As [`start_server_for`], with QUIC (on a free local port) or without.
pub async fn start_server_with(domain: &str, advertise: bool, quic: bool) -> Server {
    start_server_configured(domain, advertise, quic, "").await
}

/// As [`start_server_with`], with `extra` added to the config file.
pub async fn start_server_configured(
    domain: &str,
    advertise: bool,
    quic: bool,
    extra: &str,
) -> Server {
    // Logs show with --nocapture, for a failing test.
    let log = std::env::var("HEIMDALL_TEST_LOG").ok();
    let _ = tracing_subscriber::fmt()
        .with_env_filter(log.clone().unwrap_or_else(|| "off".into()))
        .with_test_writer()
        .try_init();
    let level = if log.is_some() { "info" } else { "warn" };
    start_server_logging(domain, advertise, quic, extra, level, false).await
}

/// As [`start_server_configured`], logging at `level`; with `keep_log`,
/// into a file the test can read ([`Server::log`]).
pub async fn start_server_logging(
    domain: &str,
    advertise: bool,
    quic: bool,
    extra: &str,
    level: &str,
    keep_log: bool,
) -> Server {
    let port = own_port();
    let addr = format!("127.0.0.1:{port}");
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("heimdall.toml");
    let websocket = if advertise {
        format!("websocket_url = \"ws://{addr}/ws\"\n")
    } else {
        String::new()
    };
    // No pushes, unless `extra` turns them on.
    let push = if extra.contains("[push]") {
        ""
    } else {
        "[push]\nenabled = false\n\n"
    };
    // A short restart estimate: the apps wait that long before they come
    // back after the server is stopped on purpose.
    std::fs::write(
        &config,
        format!(
            "[server]\ndomain = \"{domain}\"\nbind = \"{addr}\"\nrestart_seconds = 1\n{websocket}\n\
             [database]\npath = \"heimdall.db\"\n\n{push}\
             [quic]\n{quic}\n\n\
             [logging]\nlevel = \"{level}\"\n{extra}",
            quic = if quic {
                "bind = \"127.0.0.1:0\""
            } else {
                "enabled = false"
            }
        ),
    )
    .unwrap();
    let log = keep_log.then(|| dir.path().join("server.log"));
    let mut server = Server {
        addr,
        // Replaced below: the accounts are made first.
        child: server_command(&config)
            .arg("--version")
            .stdout(Stdio::null())
            .spawn()
            .unwrap(),
        config,
        log,
        clock_offset: 0,
        _dir: dir,
    };
    let _ = server.child.wait();
    for (name, admin) in [
        ("Kim", false),
        ("Sam", false),
        ("Bo", false),
        ("Root", true),
    ] {
        let mut args = vec!["user", "add", name, "--password-stdin"];
        if admin {
            args.push("--owner");
        }
        server.run(&args, &format!("{PASSWORD}\n"));
    }
    server.start_again().await;
    server
}

/// How long a test waits for a login.
pub const LOGIN_WAIT: Duration = Duration::from_secs(30);

/// Sends three frames when a turn starts and the end marker when it stops,
/// like the real encoder.
pub struct FakeMic(pub UnboundedSender<Vec<u8>>);

impl Mic for FakeMic {
    fn begin_turn(&self, _quality: heimdall_core::audio::Quality) {
        for i in 1..=3u8 {
            let _ = self.0.send(vec![i; 10]);
        }
    }
    fn end_turn(&self) {
        let _ = self.0.send(Vec::new());
    }
}

/// A microphone that panics the first time a turn starts, as a fault in
/// the engine would, and works after.
pub struct FaultyMic {
    pub mic: FakeMic,
    pub faulted: std::sync::atomic::AtomicBool,
}

impl Mic for FaultyMic {
    fn begin_turn(&self, quality: heimdall_core::audio::Quality) {
        if !self.faulted.swap(true, std::sync::atomic::Ordering::SeqCst) {
            panic!("a deliberate fault in the engine, for the test");
        }
        self.mic.begin_turn(quality);
    }
    fn end_turn(&self) {
        self.mic.end_turn();
    }
}

/// Writes down what it was asked to play.
#[derive(Clone, Default)]
pub struct FakeSpeaker(pub Arc<Mutex<Vec<String>>>);

impl Speaker for FakeSpeaker {
    fn voice_started(&mut self, _stream: u32, codec: heimdall_core::audio::Codec) {
        // Opus, as nearly every turn is, says only "start".
        let line = match codec {
            heimdall_core::audio::Codec::Opus => "start".to_string(),
            other => format!("start {other:?}"),
        };
        self.0.lock().unwrap().push(line);
    }
    fn voice_frame(&mut self, _stream: u32, _seq: u32, payload: &[u8]) {
        self.0.lock().unwrap().push(format!("frame {}", payload[0]));
    }
    fn voice_ended(&mut self, _stream: u32) {
        self.0.lock().unwrap().push("end".into());
    }
    fn tone(&mut self, tone: Tone) {
        self.0.lock().unwrap().push(format!("tone {tone:?}"));
    }
    fn hush(&mut self, on: bool) {
        self.0.lock().unwrap().push(format!("hush {on}"));
    }
    fn voice_gain(&mut self, _stream: u32, gain: f32) {
        self.0.lock().unwrap().push(format!("gain {gain}"));
    }
    fn duck(&mut self, gain: Option<f32>) {
        self.0.lock().unwrap().push(match gain {
            Some(g) => format!("duck {g}"),
            None => "duck off".into(),
        });
    }
}

/// A local port for one test's server, which no other test gets.
///
/// Not a port the system hands out (binding port 0): the server binds it
/// a while after it is chosen, and binds it again when a test stops and
/// starts it, and meanwhile the system could give the same port to
/// another test's server. Two tests would then share a server, and fail
/// in ways that say nothing of why. These are counted up within this
/// program, below the range the system hands out from, starting at a
/// place of the program's own so that two test programs do not meet.
fn own_port() -> u16 {
    use std::sync::atomic::{AtomicU32, Ordering};
    const FIRST: u32 = 10_000;
    const COUNT: u32 = 20_000;
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let start = (std::process::id() % 200) * 100;
    for _ in 0..COUNT {
        let port = FIRST + (start + NEXT.fetch_add(1, Ordering::Relaxed)) % COUNT;
        let port = u16::try_from(port).expect("below 30000");
        // Free now; nothing else here will ask for it.
        if std::net::TcpListener::bind(("127.0.0.1", port)).is_ok() {
            return port;
        }
    }
    panic!("no free port for a test server");
}

/// The first part of an event, as text.
impl Client {
    /// The start of every event the waits so far took.
    pub fn earlier(&self) -> &[String] {
        &self.earlier
    }
}

fn start_of(event: &Event) -> String {
    format!("{event:?}").chars().take(120).collect()
}

pub struct Client {
    pub commands: UnboundedSender<Command>,
    pub events: UnboundedReceiver<Event>,
    pub played: FakeSpeaker,
    /// The newest lists seen, whichever wait saw them.
    pub lists: Option<Event>,
    /// The start of every event that earlier waits took, for the message
    /// of a wait that fails: what led up to it is often the reason.
    earlier: Vec<String>,
}

impl Client {
    pub fn start(server: &str, username: &str, password: &str) -> Client {
        Client::start_with(Login {
            server: server.into(),
            username: username.into(),
            secret: Secret::Password(password.into()),
            remember_as: None,
            key_store: None,
            keep_trying: false,
        })
    }

    pub fn start_with(login: Login) -> Client {
        Client::start_faulty(login, false)
    }

    /// As [`Client::start_with`]; with `faulty`, the engine panics the
    /// first time a turn of ours starts.
    pub fn start_faulty(login: Login, faulty: bool) -> Client {
        let (commands, commands_rx) = unbounded_channel();
        let (events_tx, events) = unbounded_channel();
        let (packets_tx, packets_rx) = unbounded_channel();
        let played = FakeSpeaker::default();
        let mut speaker = played.clone();
        tokio::spawn(async move {
            let mic = FaultyMic {
                mic: FakeMic(packets_tx),
                faulted: std::sync::atomic::AtomicBool::new(!faulty),
            };
            let mut notify = move |e: Event| {
                let _ = events_tx.send(e);
            };
            engine::run(
                login,
                &mic,
                packets_rx,
                &mut speaker,
                commands_rx,
                &mut notify,
            )
            .await;
        });
        Client {
            commands,
            events,
            played,
            lists: None,
            earlier: Vec::new(),
        }
    }

    /// Logs in keeping the device's keys in `store`, as the apps do, and
    /// without asking to stay logged in.
    pub async fn with_keys(server: &str, username: &str, store: &Path) -> Client {
        let mut c = Client::start_with(Login {
            server: server.into(),
            username: username.into(),
            secret: Secret::Password(PASSWORD.into()),
            remember_as: None,
            key_store: Some(store.to_path_buf()),
            keep_trying: false,
        });
        c.wait_logged_in().await;
        c
    }

    pub async fn logged_in(server: &str, username: &str) -> Client {
        let mut c = Client::start(server, username, PASSWORD);
        c.wait_logged_in().await;
        c
    }

    pub fn send(&self, command: Command) {
        self.commands.send(command).unwrap();
    }

    /// Waits for the lists that come once logged in. A login stretches
    /// the password (OPAQUE, Argon2) on both sides, which on a busy test
    /// machine running many at once can take longer than other waits.
    pub async fn wait_logged_in(&mut self) {
        self.wait_up_to(LOGIN_WAIT, |e| matches!(e, Event::Lists { .. }))
            .await;
    }

    /// Waits for an event matching `want`, returning it.
    pub async fn wait(&mut self, want: impl Fn(&Event) -> bool) -> Event {
        self.wait_up_to(Duration::from_secs(5), want).await
    }

    /// As [`Client::wait`], allowing `each` between events: for waits
    /// that span a reconnect, whose backoff with jitter can pass 5 seconds.
    pub async fn wait_up_to(&mut self, each: Duration, want: impl Fn(&Event) -> bool) -> Event {
        let mut seen = Vec::new();
        loop {
            let got = tokio::time::timeout(each, self.events.recv()).await;
            if let Ok(Some(e @ Event::Lists { .. })) = &got {
                self.lists = Some(e.clone());
            }
            match got {
                Ok(Some(e)) if want(&e) => {
                    self.earlier.extend(seen.iter().chain([&e]).map(start_of));
                    return e;
                }
                Ok(Some(e)) => seen.push(e),
                other => panic!(
                    "did not get the event; got {other:?} after {seen:?}; before that wait: {:?}",
                    self.earlier
                ),
            }
        }
    }

    /// Waits to hear `text`, in any case: a name is in lower case until
    /// the directory has said how its owner writes it.
    pub async fn wait_say(&mut self, text: &str) {
        let text = text.to_lowercase();
        self.wait(|e| matches!(e, Event::Say(t) if t.to_lowercase().contains(&text)))
            .await;
    }

    /// Waits until the lists say `online` other members are in `channel`.
    pub async fn wait_online(&mut self, channel: &str, online: u32) {
        self.wait(|e| {
            matches!(e, Event::Lists { channels, .. }
                if channels.iter().any(|c| c.name == channel && c.online >= online))
        })
        .await;
    }

    /// The lists once they match `want`: the newest seen already, or the
    /// next that do.
    pub async fn wait_lists(
        &mut self,
        want: impl Fn(&[heimdall_proto::ChannelInfo], &[heimdall_proto::ContactInfo]) -> bool,
    ) -> (
        Vec<heimdall_proto::ChannelInfo>,
        Vec<heimdall_proto::ContactInfo>,
    ) {
        let matches = |e: &Event| matches!(e, Event::Lists { channels, contacts } if want(channels, contacts));
        let found = match self.lists.clone() {
            Some(e) if matches(&e) => e,
            _ => self.wait(matches).await,
        };
        let Event::Lists { channels, contacts } = found else {
            unreachable!()
        };
        (channels, contacts)
    }

    /// Waits until every one of `wants` has matched an event, in
    /// whatever order they come.
    pub async fn wait_all(&mut self, wants: &[&dyn Fn(&Event) -> bool]) -> Vec<Event> {
        let mut found: Vec<Option<Event>> = wants.iter().map(|_| None).collect();
        while found.iter().any(Option::is_none) {
            // Often the events of a login: given as long as one.
            let event = self
                .wait_up_to(LOGIN_WAIT, |e| {
                    wants
                        .iter()
                        .zip(&found)
                        .any(|(want, got)| got.is_none() && want(e))
                })
                .await;
            for (want, got) in wants.iter().zip(found.iter_mut()) {
                if got.is_none() && want(&event) {
                    *got = Some(event.clone());
                    break;
                }
            }
        }
        found.into_iter().flatten().collect()
    }

    pub fn played(&self) -> Vec<String> {
        self.played.0.lock().unwrap().clone()
    }
}

pub fn echo() -> Target {
    Target::Contact("Echo".into())
}

/// Talking on or off in a conversation, as asked for in the program
/// running the engine.
pub fn talking(on: bool, to: &Target) -> Event {
    Event::Talking {
        on,
        to: Some(to.clone()),
        scripted: false,
    }
}

pub fn is_talking(e: &Event) -> bool {
    matches!(e, Event::Talking { .. })
}

pub async fn share_channel(kim: &mut Client, sam: &mut Client, channel: &str) -> Target {
    kim.send(Command::CreateChannel(channel.into()));
    kim.wait(|e| matches!(e, Event::Lists { channels, .. } if !channels.is_empty()))
        .await;
    sam.send(Command::AddChannel(channel.to_lowercase()));
    let target = Target::Channel(channel.into());
    kim.wait(|e| *e == Event::Secured(target.clone())).await;
    sam.wait(|e| *e == Event::Secured(target.clone())).await;
    // Each tells the channel it is there only once everyone in its group
    // checks out, which is also when it may talk and write: so once each
    // sees the other there, both are ready.
    for client in [&mut *kim, &mut *sam] {
        client.wait_online(channel, 1).await;
    }
    target
}

/// Adds each as the other's contact and waits until both have their room's
/// encryption set up.
pub async fn befriend(kim: &mut Client, sam: &mut Client) {
    kim.send(Command::AddContact("Sam@example.org".into()));
    sam.wait_say("kim@example.org wants to add you as a contact")
        .await;
    sam.send(Command::AddContact("Kim".into()));
    // Mutual, and each sees the other there: a device says it is there
    // only once everyone in the room's group checks out, which is also
    // when it may talk and write.
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.mutual && c.online)))
        .await;
    sam.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Kim" && c.mutual && c.online)))
        .await;
}
