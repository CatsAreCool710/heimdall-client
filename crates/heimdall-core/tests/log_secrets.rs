//! Nothing secret reaches the log, even at trace.
//!
//! Real engine flows run against a real server with both sides logging
//! everything they can: the engine through the app's own filter for
//! `HEIMDALL_LOG=trace` into a buffer, the server at `trace` into a file.
//! Afterwards neither may hold the password, a login token, a login
//! link, a recovery word list, a second-factor code, a key of the
//! encrypted files, or what was written in a message.
//!
//! This is its own test program: the log's subscriber is the whole
//! process's.

mod common;

use std::io::Write;
use std::sync::{Arc, Mutex};

use common::*;
use heimdall_core::engine::{self, Command, Event, Login, Secret};
use heimdall_proto::Target;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Collects what is logged.
#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);

impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for Buffer {
    type Writer = Buffer;
    fn make_writer(&'a self) -> Buffer {
        self.clone()
    }
}

const MESSAGE: &str = "the heron lands at noon by the old pier";
const NEW_PASSWORD: &str = "another test password";

#[tokio::test(flavor = "multi_thread")]
async fn nothing_secret_is_logged_even_at_trace() {
    let logged = Buffer::default();
    tracing_subscriber::registry()
        // As the apps build it for HEIMDALL_LOG=trace: everything, but
        // for the libraries they hold back.
        .with(heimdall_core::logs::filter("trace").unwrap())
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(logged.clone())
                .with_ansi(false),
        )
        .init();

    // Over the WebSocket, whose library would print every message.
    let mut server = start_server_logging("example.org", false, false, "", "trace", true).await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let mut secrets: Vec<(String, String)> = vec![
        ("the password".into(), PASSWORD.into()),
        ("the new password".into(), NEW_PASSWORD.into()),
        ("a message".into(), MESSAGE.into()),
    ];

    // A password login that stays logged in: a device token, and for a
    // new account a recovery key.
    let mut kim = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Test desktop".into()),
        key_store: Some(store.clone()),
        keep_trying: false,
    });
    let got = kim
        .wait_all(&[
            &|e| matches!(e, Event::DeviceToken(_)),
            &|e| matches!(e, Event::RecoveryKey { .. }),
            &|e| matches!(e, Event::Lists { .. }),
        ])
        .await;
    let mut token = None;
    for event in got {
        match event {
            Event::DeviceToken(t) => token = Some(t),
            Event::RecoveryKey { words } => {
                let words = words.expose().to_string();
                // The whole key, and any three of its words in a row.
                let parts: Vec<&str> = words.split_whitespace().collect();
                for run in parts.windows(3) {
                    secrets.push(("recovery words".into(), run.join(" ")));
                }
                secrets.push(("the recovery key".into(), words));
            }
            _ => {}
        }
    }
    let token = token.unwrap();
    secrets.push(("a device token".into(), token.expose().to_string()));
    // The keys of the encrypted files on this device.
    let store_key = heimdall_core::links::store_key(&store).unwrap();
    secrets.push(("the key store's key".into(), hex::encode(*store_key)));

    // A session that keeps its login in memory only, over the WebSocket.
    let mut sam = Client::with_keys(&server, "Sam", &dir.path().join("sam.db")).await;

    // Talk, a message, a nudge, history.
    let lobby = share_channel(&mut kim, &mut sam, "Lobby").await;
    befriend(&mut kim, &mut sam).await;
    kim.send(Command::TalkStart(lobby.clone()));
    sam.wait_say("Kim talking in Lobby").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    kim.send(Command::SendMessage {
        to: Target::Contact("Sam".into()),
        text: MESSAGE.into(),
        reply_to: None,
    });
    sam.wait(|e| matches!(e, Event::Item { live: true, .. }))
        .await;
    kim.send(Command::SendMessage {
        to: lobby.clone(),
        text: MESSAGE.into(),
        reply_to: None,
    });
    sam.wait(|e| matches!(e, Event::Item { live: true, .. }))
        .await;
    sam.send(Command::History(Target::Contact("Kim".into())));
    sam.wait(|e| matches!(e, Event::History { .. })).await;

    // The server restarts under them: both come back with kept logins.
    server.kill();
    server.start_again().await;
    for client in [&mut kim, &mut sam] {
        client
            .wait(|e| matches!(e, Event::Connected { resumed: true, .. }))
            .await;
    }

    // Changing the password: a new device token.
    kim.send(Command::ChangePassword {
        current: PASSWORD.into(),
        new: NEW_PASSWORD.into(),
    });
    let Event::DeviceToken(new_token) = kim.wait(|e| matches!(e, Event::DeviceToken(_))).await
    else {
        unreachable!()
    };
    secrets.push((
        "the new device token".into(),
        new_token.expose().to_string(),
    ));
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    sam.send(Command::Quit);
    sam.wait(|e| matches!(e, Event::Closed(_))).await;

    // A login link, as pasted or opened from the web page, and the login
    // with its token.
    let link = format!(
        "heimdall://login?address=Kim%40example.org&server=ws%3A%2F%2F{}%2Fws&token={}",
        server.addr.replace(':', "%3A"),
        new_token.expose()
    );
    secrets.push(("a login link".into(), link.clone()));
    let link = engine::parse_login_link(&link).expect("a login link");
    tracing::debug!(?link, "opening a login link");
    let mut again = Client::start_with(Login {
        server: link.server.clone(),
        username: link.address.clone(),
        secret: Secret::Token(link.token.clone()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    });
    again.wait(|e| matches!(e, Event::Lists { .. })).await;
    // A wrong password too: what is refused is not logged either.
    let mut wrong = Client::start(&server, "Sam", "not the test password");
    wrong.wait(|e| matches!(e, Event::Closed(_))).await;
    secrets.push(("a wrong password".into(), "not the test password".into()));
    again.send(Command::Quit);
    again.wait(|e| matches!(e, Event::Closed(_))).await;
    server.kill();

    // The same over QUIC, briefly: a login that is kept, a turn, and the
    // login used again.
    let quic = start_server_logging("example.org", false, true, "", "trace", true).await;
    let bo_login = |secret: Secret| Login {
        server: quic.to_string(),
        username: "Bo".into(),
        secret,
        remember_as: Some("Test phone".into()),
        key_store: Some(dir.path().join("bo.db")),
        keep_trying: false,
    };
    let mut bo = Client::start_with(bo_login(Secret::Password(PASSWORD.into())));
    let got = bo
        .wait_all(&[
            &|e| matches!(e, Event::DeviceToken(_)),
            &|e| matches!(e, Event::Connected { quic: true, .. }),
            &|e| matches!(e, Event::Lists { .. }),
        ])
        .await;
    let Some(Event::DeviceToken(bo_token)) = got.into_iter().next() else {
        unreachable!()
    };
    secrets.push((
        "a device token used over QUIC".into(),
        bo_token.expose().to_string(),
    ));
    bo.send(Command::TalkStart(echo()));
    bo.wait(|e| *e == talking(true, &echo())).await;
    bo.send(Command::TalkStop);
    bo.wait(|e| *e == talking(false, &echo())).await;
    bo.send(Command::Quit);
    bo.wait(|e| matches!(e, Event::Closed(_))).await;
    let mut bo = Client::start_with(bo_login(Secret::Token(bo_token)));
    bo.wait(|e| matches!(e, Event::Lists { .. })).await;
    bo.send(Command::Quit);
    bo.wait(|e| matches!(e, Event::Closed(_))).await;
    drop(bo);
    let quic_log = {
        let mut quic = quic;
        quic.kill();
        std::fs::read_to_string(quic.log.as_ref().unwrap()).unwrap()
    };

    let app_log = String::from_utf8_lossy(&logged.0.lock().unwrap()).into_owned();
    let server_log = std::fs::read_to_string(server.log.as_ref().unwrap()).unwrap() + &quic_log;
    // Both really logged at trace, the flows above among it.
    assert!(
        app_log.contains("TRACE"),
        "the engine logged no trace lines"
    );
    assert!(
        app_log.contains("from the server"),
        "{}",
        &app_log[..app_log.len().min(2000)]
    );
    assert!(
        app_log.contains("[REDACTED]"),
        "the login link was not logged redacted"
    );
    assert!(server_log.contains("TRACE") || server_log.contains("DEBUG"));
    assert!(
        server_log.contains("logged in"),
        "the server log is not the server's"
    );

    for (log, text) in [
        ("the app's log", &app_log),
        ("the server's log", &server_log),
    ] {
        for (what, secret) in &secrets {
            if let Some(at) = text.find(secret.as_str()) {
                let line = text[..at].lines().count();
                let shown: String = text
                    .lines()
                    .nth(line.saturating_sub(1))
                    .unwrap_or_default()
                    .replace(secret.as_str(), "<<the secret>>")
                    .chars()
                    .take(400)
                    .collect();
                panic!("{what} is in {log}, line {line}: {shown}");
            }
        }
        assert!(
            !text.contains("PRAGMA key"),
            "a file key statement is in {log}"
        );
    }
    // At info the server names no account.
    for line in server_log.lines().filter(|l| l.contains(" INFO ")) {
        for name in ["Kim", "kim", "Sam@", "sam@"] {
            assert!(
                !line.contains(name),
                "an info line of the server names an account: {line}"
            );
        }
    }
}
