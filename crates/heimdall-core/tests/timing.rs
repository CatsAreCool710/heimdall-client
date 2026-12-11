//! Timing: a slow, uneven or stalling server, and a server whose clock is
//! wrong. Packets lost, late or out of order on the way are in the
//! decoder's own tests (`audio.rs`), and a device too slow to keep up in
//! its pace check.
//!
//! A proxy stands between the apps and the server here, and holds what
//! the server sends: a while, an uneven while, or all of it for a stall,
//! then lets it through at once. As a real connection does, it keeps it in
//! order.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use common::*;
use heimdall_core::engine::{Command, Event};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// What the proxy does to what the server sends.
#[derive(Default)]
struct Fault {
    /// Held this long, in ms.
    delay: AtomicU64,
    /// And up to this much more, unevenly, in ms.
    jitter: AtomicU64,
    /// Held entirely while set; then let through at once.
    stalled: AtomicBool,
}

impl Fault {
    fn set(&self, delay: u64, jitter: u64) {
        self.delay.store(delay, Ordering::SeqCst);
        self.jitter.store(jitter, Ordering::SeqCst);
    }
}

/// A proxy to `server`; its address, for the apps.
async fn proxy(server: &str, fault: Arc<Fault>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap().to_string();
    let server = server.to_string();
    tokio::spawn(async move {
        while let Ok((app, _)) = listener.accept().await {
            let Ok(upstream) = TcpStream::connect(&server).await else {
                continue;
            };
            let (mut app_read, mut app_write) = app.into_split();
            let (mut up_read, mut up_write) = upstream.into_split();
            // What the app sends goes straight on.
            tokio::spawn(async move {
                let _ = tokio::io::copy(&mut app_read, &mut up_write).await;
                let _ = up_write.shutdown().await;
            });
            // What the server sends is held: a delay line, in order.
            let (tx, mut rx) =
                tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
            let held = fault.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                let mut n_read = 0u64;
                let mut last = tokio::time::Instant::now();
                loop {
                    let n = match up_read.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => n,
                    };
                    n_read += 1;
                    let jitter = held.jitter.load(Ordering::SeqCst);
                    // Uneven, the same way each run.
                    let extra = if jitter == 0 {
                        0
                    } else {
                        (n_read * 7919) % (jitter + 1)
                    };
                    let at = tokio::time::Instant::now()
                        + Duration::from_millis(held.delay.load(Ordering::SeqCst) + extra);
                    last = last.max(at);
                    if tx.send((last, buf[..n].to_vec())).is_err() {
                        break;
                    }
                }
            });
            let stall = fault.clone();
            tokio::spawn(async move {
                while let Some((at, bytes)) = rx.recv().await {
                    tokio::time::sleep_until(at).await;
                    while stall.stalled.load(Ordering::SeqCst) {
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    if app_write.write_all(&bytes).await.is_err() {
                        break;
                    }
                }
            });
        }
    });
    addr
}

/// Waits for `text` said or warned.
async fn wait_told(c: &mut Client, text: &str) -> String {
    let text = text.to_lowercase();
    let e = c
        .wait_up_to(
            LOGIN_WAIT,
            |e| matches!(e, Event::Say(t) | Event::Warning(t) if t.to_lowercase().contains(&text)),
        )
        .await;
    match e {
        Event::Say(t) | Event::Warning(t) => t,
        _ => unreachable!(),
    }
}

/// A turn to Echo and back: its frames come back whole, in order.
async fn echo_turn(kim: &mut Client) {
    kim.send(Command::TalkStart(echo()));
    assert_eq!(
        kim.wait_up_to(LOGIN_WAIT, is_talking).await,
        talking(true, &echo())
    );
    kim.send(Command::TalkStop);
    assert_eq!(
        kim.wait_up_to(LOGIN_WAIT, is_talking).await,
        talking(false, &echo())
    );
    wait_told(kim, "Echo done").await;
    let played = kim.played();
    let voice: Vec<&str> = played
        .iter()
        .map(String::as_str)
        .filter(|p| p.starts_with("start") || p.starts_with("frame") || *p == "end")
        .collect();
    let last = voice.len().saturating_sub(5);
    assert_eq!(
        voice[last..],
        ["start", "frame 1", "frame 2", "frame 3", "end"],
        "{played:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn voice_comes_through_a_slow_uneven_stalling_server() {
    // Over the WebSocket: QUIC's datagrams would go around the proxy.
    let server = start_server_with("example.org", false, false).await;
    let fault = Arc::new(Fault::default());
    let via = proxy(&server, fault.clone()).await;
    let mut kim = Client::logged_in(&via, "Kim").await;

    // Slow and uneven: 250 to 650 ms.
    fault.set(250, 400);
    echo_turn(&mut kim).await;

    // Stalled for two seconds as the turn goes, then all at once.
    fault.stalled.store(true, Ordering::SeqCst);
    let release = fault.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(2)).await;
        release.stalled.store(false, Ordering::SeqCst);
    });
    echo_turn(&mut kim).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_too_slow_to_give_the_floor_is_said_and_then_used_again() {
    let server = start_server_with("example.org", false, false).await;
    let fault = Arc::new(Fault::default());
    let via = proxy(&server, fault.clone()).await;
    let mut kim = Client::logged_in(&via, "Kim").await;

    // Longer than the five seconds a request to talk waits.
    fault.set(7000, 0);
    kim.send(Command::TalkStart(echo()));
    wait_told(&mut kim, "The server did not answer").await;
    // The late grant, when it comes, is handed back, not taken as a turn.
    tokio::time::sleep(Duration::from_secs(3)).await;

    // Quick again: talking works, on the same connection.
    fault.set(0, 0);
    tokio::time::sleep(Duration::from_secs(8)).await;
    echo_turn(&mut kim).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pressing_again_while_a_late_grant_is_on_its_way_talks_with_the_new_turn() {
    let server = start_server_with("example.org", false, false).await;
    let fault = Arc::new(Fault::default());
    let via = proxy(&server, fault.clone()).await;
    let mut kim = Client::logged_in(&via, "Kim").await;

    fault.set(7000, 0);
    kim.send(Command::TalkStart(echo()));
    wait_told(&mut kim, "The server did not answer").await;
    // At once, before the first answer is in: that answer is the given-up
    // request's, handed back; this turn is heard whole, with its own key.
    fault.set(0, 0);
    echo_turn(&mut kim).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_whose_clock_is_off_is_said_and_voice_still_goes() {
    let mut server = start_server().await;

    // Fifteen minutes behind: this device's clock is said to be ahead.
    server.start_again_with_clock(-900).await;
    // Said as the login is welcomed, before the lists come.
    let mut kim = Client::start(&server, "Kim", PASSWORD);
    let told = wait_told(&mut kim, "clock is").await;
    kim.wait_logged_in().await;
    assert!(told.contains("15 minutes ahead of the server's"), "{told}");
    echo_turn(&mut kim).await;
    drop(kim);

    // A year ahead, then a dead clock battery: still logged in, still
    // heard. The apps' own clocks agree, and only they judge notes.
    for (offset, said) in [
        (365 * 86_400, "behind the server's"),
        (-1_700_000_000, "ahead of the server's"),
    ] {
        server.start_again_with_clock(offset).await;
        let mut kim = Client::start(&server, "Kim", PASSWORD);
        wait_told(&mut kim, said).await;
        kim.wait_logged_in().await;
        echo_turn(&mut kim).await;
    }
}
