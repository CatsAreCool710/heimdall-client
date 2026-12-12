//! Drives the client engine against a real server, with a fake microphone
//! and speaker.

mod common;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use common::*;
use heimdall_core::engine::{self, Command, Event, Hidden, Login, Moderate, Refusal, Secret};
use heimdall_e2ee::RoomKey;
use heimdall_proto::moderation::{QualityRange, VoiceQuality};
use heimdall_proto::{AdminRequest, Availability, ClientMessage, Status, Target};

#[tokio::test(flavor = "multi_thread")]
async fn bad_password_closes_with_the_reason() {
    let server = start_server().await;
    let mut c = Client::start(&server, "Kim", "wrong password");
    let Event::Closed(reason) = c.wait(|e| matches!(e, Event::Closed(_))).await else {
        unreachable!()
    };
    assert!(reason.contains("Wrong address or password"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn unreachable_server_is_reported() {
    let mut c = Client::start("127.0.0.1:1", "Kim", PASSWORD);
    let Event::Closed(reason) = c.wait(|e| matches!(e, Event::Closed(_))).await else {
        unreachable!()
    };
    assert!(reason.contains("Could not connect"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn login_shows_address_and_echo() {
    let server = start_server().await;
    let mut c = Client::start(&server, "kim", PASSWORD);
    let connected = c.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(
        matches!(&connected, Event::Connected { name, address, role: None, .. } if name == "Kim" && address == "Kim@example.org"),
        "{connected:?}"
    );
    let Event::Lists { channels, contacts } = c
        .wait_up_to(LOGIN_WAIT, |e| matches!(e, Event::Lists { .. }))
        .await
    else {
        unreachable!()
    };
    assert!(channels.is_empty());
    assert_eq!(contacts[0].name, "Echo");
}

#[tokio::test(flavor = "multi_thread")]
async fn echo_round_trip() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;

    kim.send(Command::TalkStart(echo()));
    assert_eq!(kim.wait(is_talking).await, talking(true, &echo()));
    kim.send(Command::TalkStop);
    assert_eq!(kim.wait(is_talking).await, talking(false, &echo()));

    kim.wait_say("Echo done").await;
    // Let go before the grant arrived: the frames were held, not lost.
    let played = kim.played();
    // The three frames come back in order, between start and end.
    let voice: Vec<&str> = played
        .iter()
        .map(String::as_str)
        .filter(|p| !p.starts_with("tone") && !p.starts_with("duck"))
        .collect();
    assert_eq!(
        voice,
        ["start", "frame 1", "frame 2", "frame 3", "end"],
        "{played:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn talk_goes_to_the_chosen_conversation_or_whoever_talked_last() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;

    // Nothing chosen, no one heard: said, not talked.
    kim.send(Command::Talk);
    kim.wait_say("No conversation is selected").await;
    kim.send(Command::TalkReply);
    kim.wait_say("No one has talked to you yet").await;

    // Chosen: told back for scripts, and talk goes there.
    kim.send(Command::Select(Some(echo())));
    let targets = kim.wait(|e| matches!(e, Event::TalkTargets { .. })).await;
    assert_eq!(
        targets,
        Event::TalkTargets {
            mode: engine::TalkMode::Selected,
            selected: Some(echo()),
            last_heard: None,
        }
    );
    kim.send(Command::TalkToggle);
    assert_eq!(kim.wait(is_talking).await, talking(true, &echo()));
    kim.send(Command::TalkToggle);
    assert_eq!(kim.wait(is_talking).await, talking(false, &echo()));

    // Echo's turn coming back makes it the one last heard: reply goes there.
    let heard = kim
        .wait(|e| {
            matches!(
                e,
                Event::TalkTargets {
                    last_heard: Some(_),
                    ..
                }
            )
        })
        .await;
    assert!(
        matches!(&heard, Event::TalkTargets { last_heard: Some(t), .. } if *t == echo()),
        "{heard:?}"
    );
    kim.wait_say("Echo done").await;
    kim.send(Command::SetTalkMode(engine::TalkMode::LastHeard));
    kim.wait(|e| {
        matches!(
            e,
            Event::TalkTargets {
                mode: engine::TalkMode::LastHeard,
                ..
            }
        )
    })
    .await;
    kim.send(Command::Scripted(Box::new(Command::TalkReply)));
    assert_eq!(
        kim.wait(is_talking).await,
        Event::Talking {
            on: true,
            to: Some(echo()),
            scripted: true,
        }
    );
    kim.send(Command::TalkStop);
    kim.wait(is_talking).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn hands_free_talks_while_you_speak_but_never_ends_a_key_turn() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    kim.send(Command::Select(Some(echo())));
    kim.wait(|e| matches!(e, Event::TalkTargets { .. })).await;

    // Off: speaking starts nothing.
    kim.send(Command::SetVox(false));
    kim.wait(|e| matches!(e, Event::Vox(false))).await;
    kim.send(Command::VoiceHeard(true));
    kim.send(Command::VoiceHeard(false));

    // On: a turn while you speak.
    kim.send(Command::SetVox(true));
    kim.wait(|e| matches!(e, Event::Vox(true))).await;
    kim.wait_say("Voice activity on").await;
    kim.send(Command::VoiceHeard(true));
    assert_eq!(kim.wait(is_talking).await, talking(true, &echo()));
    kim.send(Command::VoiceHeard(false));
    assert_eq!(kim.wait(is_talking).await, talking(false, &echo()));
    kim.wait_say("Echo done").await;

    // A turn of the talk key's: speaking and stopping leave it on.
    kim.send(Command::TalkToggle);
    assert_eq!(kim.wait(is_talking).await, talking(true, &echo()));
    kim.send(Command::VoiceHeard(true));
    kim.send(Command::VoiceHeard(false));
    kim.send(Command::TalkToggle);
    assert_eq!(kim.wait(is_talking).await, talking(false, &echo()));

    kim.send(Command::SetVox(false));
    kim.wait_say("Voice activity off").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_server_the_address_needs_a_domain() {
    let mut c = Client::start("", "kim", PASSWORD);
    let Event::Closed(reason) = c.wait(|e| matches!(e, Event::Closed(_))).await else {
        unreachable!()
    };
    assert!(reason.contains("full address"), "{reason}");
}

#[tokio::test(flavor = "multi_thread")]
async fn discovery_finds_the_server_for_a_domain() {
    // Users are kim@example.net; the server answers somewhere else.
    let addr = start_server_for("example.net", true).await;
    let doc = engine::discover_at(&format!("http://{addr}/.well-known/heimdall"))
        .await
        .unwrap();
    assert_eq!(doc.domain, "example.net");
    assert_eq!(doc.websocket, format!("ws://{addr}/ws"));

    // Logging in at the discovered address with the full address works.
    let mut c = Client::start(&doc.websocket, "kim@example.net", PASSWORD);
    let connected = c.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(
        matches!(&connected, Event::Connected { address, .. } if address == "Kim@example.net"),
        "{connected:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_is_not_heimdall_is_refused() {
    let addr = start_server().await;
    // The server's root page is plain text, not a discovery document.
    assert!(
        engine::discover_at(&format!("http://{addr}/"))
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn staying_logged_in_uses_a_device_token() {
    let server = start_server().await;
    let mut c = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Test laptop".into()),
        key_store: None,
        keep_trying: false,
    });
    let Event::DeviceToken(token) = c.wait(|e| matches!(e, Event::DeviceToken(_))).await else {
        unreachable!()
    };
    c.wait(|e| matches!(e, Event::Connected { .. })).await;
    c.send(Command::Quit);

    // Next start: no password, just the saved token.
    let token_login = |token: &Hidden| Login {
        server: server.to_string(),
        username: String::new(),
        secret: Secret::Token(token.clone()),
        remember_as: None,
        key_store: None,
        keep_trying: false,
    };
    let mut again = Client::start_with(token_login(&token));
    let connected = again.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(matches!(&connected, Event::Connected { name, .. } if name == "Kim"));

    // Logging out for good revokes it, and the app hears so next time.
    again.send(Command::Send(ClientMessage::ForgetDevice { device: None }));
    again.wait_say("This device is logged out").await;
    let mut third = Client::start_with(token_login(&token));
    third
        .wait(|e| matches!(e, Event::LoginRefused(Refusal::Invalid)))
        .await;
}

/// What a person does in their browser: log in on the server's page and
/// allow the app. Returns the code the page shows.
async fn approve_in_browser(server: &str, url: &str, name: &str) -> String {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let cookie = web_session(server, name).await;
    let page = http
        .get(url)
        .header("cookie", &cookie)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let csrf = form_value(&page, "csrf");
    let res = http
        .post(url)
        .header("cookie", &cookie)
        .form(&[("csrf", csrf.as_str()), ("decision", "allow")])
        .send()
        .await
        .unwrap();
    // Back to the app's listener on this computer.
    res.headers()["location"].to_str().unwrap().to_string()
}

/// A value in a form on a page: `<input ... name="NAME" value="...">`.
fn form_value(page: &str, name: &str) -> String {
    let needle = format!("name=\"{name}\" value=\"");
    let at = page.find(&needle).expect("the form field") + needle.len();
    page[at..at + page[at..].find('"').unwrap()].to_string()
}

/// A browser's session cookie for `name`'s account on the web pages, from
/// the login form. The session cookie is Secure, so it is carried by hand
/// over plain HTTP.
async fn web_session(server: &str, name: &str) -> String {
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    // As the login page's script does: the OPAQUE login, then the form
    // with its last message and no password.
    let (login, request) = heimdall_opaque::login_start(PASSWORD).unwrap();
    let body = format!(
        r#"{{"username":"{name}","request":"{}"}}"#,
        heimdall_proto::to_b64(&request)
    );
    let answer = http
        .post(format!("http://{server}/login/start"))
        .header("content-type", "application/json")
        .body(body)
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    let answer: serde_json::Value = serde_json::from_str(&answer).unwrap();
    let response = heimdall_proto::from_b64(answer["response"].as_str().unwrap()).unwrap();
    let finalization = heimdall_proto::to_b64(&login.finish(PASSWORD, &response).unwrap());
    let res = http
        .post(format!("http://{server}/login"))
        .form(&[
            ("username", name),
            ("login_id", answer["id"].as_str().unwrap()),
            ("finalization", finalization.as_str()),
        ])
        .send()
        .await
        .unwrap();
    res.headers()["set-cookie"]
        .to_str()
        .unwrap()
        .split(';')
        .next()
        .unwrap()
        .to_string()
}

/// Pressing talk again while a turn is on leaves the turn on, and says so,
/// so it can still be stopped.
#[tokio::test(flavor = "multi_thread")]
async fn starting_while_talking_keeps_the_turn_on() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;

    kim.send(Command::TalkStart(echo()));
    assert_eq!(kim.wait(is_talking).await, talking(true, &echo()));
    kim.send(Command::TalkStart(Target::Contact(
        "Sam@example.org".into(),
    )));
    // The turn on now, to where it is: not talking off.
    assert_eq!(kim.wait(is_talking).await, talking(true, &echo()));
    kim.wait_say("Already talking to Echo").await;
    kim.send(Command::TalkStop);
    assert_eq!(kim.wait(is_talking).await, talking(false, &echo()));
    kim.wait_say("Echo done").await;
}

/// A turn a script starts through the control socket says so, and what
/// only the program running Heimdall may do is refused.
#[tokio::test(flavor = "multi_thread")]
async fn scripted_turns_are_marked_and_account_commands_refused() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;

    kim.send(Command::Scripted(Box::new(Command::TalkStart(echo()))));
    assert_eq!(
        kim.wait(is_talking).await,
        Event::Talking {
            on: true,
            to: Some(echo()),
            scripted: true
        }
    );
    kim.send(Command::Scripted(Box::new(Command::TalkStop)));
    assert_eq!(
        kim.wait(is_talking).await,
        Event::Talking {
            on: false,
            to: Some(echo()),
            scripted: true
        }
    );
    kim.send(Command::Scripted(Box::new(Command::ChangeKeys)));
    kim.wait_say(heimdall_core::control::ONLY_WHERE_RUNNING)
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn quic_first_and_the_websocket_without_it() {
    for quic in [true, false] {
        let server = start_server_with("example.org", false, quic).await;
        let mut c = Client::start(&server, "Kim", PASSWORD);
        let connected = c.wait(|e| matches!(e, Event::Connected { .. })).await;
        assert!(
            matches!(connected, Event::Connected { quic: q, .. } if q == quic),
            "with QUIC {quic}: {connected:?}"
        );
        // Echo plays back either way: audio as datagrams, or WebSocket frames.
        c.send(Command::TalkStart(echo()));
        c.wait(|e| matches!(e, Event::Talking { on: true, .. }))
            .await;
        c.send(Command::TalkStop);
        c.wait(|e| matches!(e, Event::Talking { on: false, .. }))
            .await;
        c.wait_say("Echo done").await;
        let voice = c
            .played()
            .iter()
            .filter(|p| !p.starts_with("tone") && !p.starts_with("duck"))
            .count();
        assert!(voice >= 3, "with QUIC {quic}: {:?}", c.played());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_in_through_the_web_page() {
    use heimdall_core::oauth::BrowserLogin;
    let server = start_server().await;
    let addr = server.to_string();
    let login = tokio::task::spawn_blocking(move || {
        BrowserLogin::start(&addr, "kim@example.org", "Test terminal")
    })
    .await
    .unwrap()
    .unwrap();
    assert!(login.url.contains("/oauth/authorize?"), "{}", login.url);
    let back = approve_in_browser(&server, &login.url, "Kim").await;
    assert!(back.starts_with("http://127.0.0.1:"), "{back}");
    let waiting = tokio::task::spawn_blocking(move || {
        login.finish(&AtomicBool::new(false), Duration::from_secs(10))
    });
    // The browser follows the redirect to the app.
    let page = reqwest::get(&back).await.unwrap().text().await.unwrap();
    assert!(page.contains("close this tab"), "{page}");
    let token = waiting.await.unwrap().unwrap();

    // The account's first device: logging in through the browser sets up
    // its keys, as a password login does, and the conversations open.
    let dir = tempfile::tempdir().unwrap();
    let mut c = Client::start_with(Login {
        server: server.to_string(),
        username: String::new(),
        secret: Secret::Token(token),
        remember_as: None,
        key_store: Some(dir.path().join("kim.db")),
        keep_trying: false,
    });
    let connected = c.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(matches!(&connected, Event::Connected { name, .. } if name == "Kim"));
    let Event::Lists { contacts, .. } = c
        .wait_up_to(LOGIN_WAIT, |e| matches!(e, Event::Lists { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(contacts[0].name, "Echo");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_browser_login_kept_on_this_device_gets_a_login_to_save() {
    use heimdall_core::oauth::BrowserLogin;
    let server = start_server().await;
    let addr = server.to_string();
    let login = tokio::task::spawn_blocking(move || {
        BrowserLogin::start(&addr, "kim@example.org", "Test terminal")
    })
    .await
    .unwrap()
    .unwrap();
    let back = approve_in_browser(&server, &login.url, "Kim").await;
    let waiting = tokio::task::spawn_blocking(move || {
        login.finish(&AtomicBool::new(false), Duration::from_secs(10))
    });
    reqwest::get(&back).await.unwrap().text().await.unwrap();
    let token = waiting.await.unwrap().unwrap();

    // Asked to stay logged in: the browser's login is used up, and the
    // app is handed the login to save in its place.
    let dir = tempfile::tempdir().unwrap();
    let login = |token, remember: bool| Login {
        server: server.to_string(),
        username: String::new(),
        secret: Secret::Token(token),
        remember_as: remember.then(|| "Test computer".to_string()),
        key_store: Some(dir.path().join("kim.db")),
        keep_trying: false,
    };
    let mut c = Client::start_with(login(token.clone(), true));
    let Event::DeviceToken(saved) = c.wait(|e| matches!(e, Event::DeviceToken(_))).await else {
        unreachable!()
    };
    c.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert_ne!(saved.expose(), token.expose());
    drop(c);

    // Next time, the saved login gets in; the browser's does not.
    let mut again = Client::start_with(login(saved, false));
    again.wait(|e| matches!(e, Event::Connected { .. })).await;
    drop(again);
    let mut used = Client::start_with(login(token, false));
    used.wait(|e| matches!(e, Event::LoginRefused(_))).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_link_for_a_phone_logs_it_in_once() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    kim.send(Command::Send(ClientMessage::LoginLink));
    let Event::LoginLink { link, seconds } =
        kim.wait(|e| matches!(e, Event::LoginLink { .. })).await
    else {
        unreachable!()
    };
    assert_eq!(seconds, 600);
    let read = engine::parse_login_link(link.expose()).expect("a login link");
    assert_eq!(read.address, "Kim@example.org");
    // The WebSocket address this app is connected to.
    assert_eq!(read.server, format!("ws://{server}/ws"));

    // The phone logs in with it, as Kim.
    let dir = tempfile::tempdir().unwrap();
    let mut phone = Client::start_with(Login {
        server: read.server,
        username: String::new(),
        secret: Secret::Token(read.token),
        remember_as: None,
        key_store: Some(dir.path().join("phone.db")),
        keep_trying: false,
    });
    let connected = phone.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(matches!(&connected, Event::Connected { name, .. } if name == "Kim"));
}

#[tokio::test(flavor = "multi_thread")]
async fn admins_get_the_admin_state_and_status_is_echoed() {
    let server = start_server().await;
    let mut root = Client::start(&server, "Root", PASSWORD);
    let connected = root.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(matches!(
        connected,
        Event::Connected {
            role: Some(heimdall_proto::ServerRole::Owner),
            ..
        }
    ));
    let admin = root.wait(|e| matches!(e, Event::Admin { .. })).await;
    let Event::Admin {
        accounts, settings, ..
    } = admin
    else {
        unreachable!()
    };
    assert_eq!(accounts.len(), 4);
    assert!(
        accounts
            .iter()
            .any(|a| a.name == "Root" && a.role == Some(heimdall_proto::ServerRole::Owner))
    );
    assert!(settings.talk_seconds > 0);

    // The owner sets the longest turn, and makes Kim an admin; Kim hears.
    let mut kim = Client::logged_in(&server, "Kim").await;
    root.send(Command::Send(ClientMessage::Admin(
        AdminRequest::SetSettings {
            change: heimdall_proto::SettingsChange {
                talk_seconds: Some(20),
                name: Some("Hilltop".into()),
                ..Default::default()
            },
        },
    )));
    root.wait(|e| matches!(e, Event::Admin { settings, .. } if settings.talk_seconds == 20))
        .await;
    kim.wait(|e| matches!(e, Event::ServerName(Some(n)) if n == "Hilltop"))
        .await;
    root.send(Command::Send(ClientMessage::Admin(AdminRequest::SetRole {
        name: "Kim".into(),
        role: Some(heimdall_proto::ServerRole::Admin),
    })));
    kim.wait_say("You are now a server admin").await;
    kim.wait(|e| {
        matches!(
            e,
            Event::AdminChanged {
                role: Some(heimdall_proto::ServerRole::Admin)
            }
        )
    })
    .await;
    // Kim is an admin, not an owner: the server is not theirs to change.
    kim.send(Command::Send(ClientMessage::Admin(
        AdminRequest::SetSettings {
            change: heimdall_proto::SettingsChange {
                talk_seconds: Some(30),
                ..Default::default()
            },
        },
    )));
    kim.wait_say("Only server owners can do that").await;

    let away = Status {
        availability: Availability::Away,
        message: "lunch".into(),
    };
    root.send(Command::SetStatus(away.clone()));
    assert_eq!(
        root.wait(|e| matches!(e, Event::OwnStatus(_))).await,
        Event::OwnStatus(away)
    );
}

// --- encryption, contacts and devices -------------------------------------

/// Makes a channel known to both clients and waits until both have its
/// encryption set up.
#[tokio::test(flavor = "multi_thread")]
async fn channel_admins_take_over_set_limits_and_ban() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let general = share_channel(&mut kim, &mut sam, "General").await;
    let moderate = |what| Command::Moderate {
        channel: "General".into(),
        what,
    };

    // Kim made it, so Kim is its admin; Sam is not.
    sam.send(moderate(Moderate::Show));
    sam.wait_say("Owners: Kim").await;
    sam.send(moderate(Moderate::TalkLimit(5)));
    sam.wait_say("Only General's owners, admins and moderators")
        .await;

    kim.send(moderate(Moderate::TalkLimit(5)));
    sam.wait_say("is now 5 seconds").await;

    // An admin takes the floor.
    sam.send(Command::TalkStart(general.clone()));
    kim.wait_say("Sam talking in General").await;
    kim.send(Command::TalkStart(general.clone()));
    sam.wait_say("channel staff interrupted you").await;
    sam.wait_say("Kim talking in General").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;

    // A quality rule: everyone sends at ultra low there, so the turn's
    // signed note says Codec2 and Sam's speakers decode it so.
    kim.send(moderate(Moderate::Quality(Some(QualityRange {
        lowest: VoiceQuality::UltraLow,
        highest: VoiceQuality::UltraLow,
    }))));
    sam.wait_say("Voice in General is now sent at ultra low quality only")
        .await;
    sam.send(moderate(Moderate::Show));
    sam.wait_say("Voice is sent at ultra low quality only")
        .await;
    kim.send(Command::TalkStart(general.clone()));
    sam.wait_say("Kim talking in General").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    assert!(
        sam.played().iter().any(|p| p == "start Codec2"),
        "{:?}",
        sam.played()
    );
    kim.send(moderate(Moderate::Quality(None)));
    sam.wait_say("Voice in General is now sent at any quality")
        .await;

    // Solo on another conversation: General is not heard.
    sam.send(Command::Solo(Some(echo())));
    sam.wait_say("Solo: only Echo").await;
    kim.send(Command::TalkStart(general.clone()));
    tokio::time::sleep(Duration::from_millis(400)).await;
    kim.send(Command::TalkStop);
    tokio::time::sleep(Duration::from_millis(300)).await;
    sam.send(Command::Solo(None));
    sam.wait(|e| {
        assert!(
            !matches!(e, Event::Say(t) if t.contains("Kim talking")),
            "heard while solo on Echo"
        );
        matches!(e, Event::Say(t) if t.contains("Solo off"))
    })
    .await;

    // A ban puts Sam out and keeps him out.
    kim.send(moderate(Moderate::Ban("Sam".into())));
    // The signed rules say so too, so it comes off his channels.
    sam.wait_say("You are not allowed in General: banned").await;
    kim.send(moderate(Moderate::Show));
    kim.wait_say("Banned: Sam").await;
    // The server keeps him out: adding it again does not let him in. This
    // time the device has no signed rules saying so, only the server's
    // word, so nothing of it is taken away.
    sam.send(Command::AddChannel("General".into()));
    sam.wait_say("The server says you are not allowed in General, but the rules its staff signed do not say so")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invite_only_channels_and_their_sealed_welcome() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    kim.send(Command::CreatePrivateChannel("Book club".into()));
    kim.wait_say("Created the invite-only channel Book club")
        .await;
    let club = Target::Channel("Book club".into());
    kim.wait(|e| *e == Event::Secured(club.clone())).await;
    kim.wait(|e| matches!(e, Event::Lists { channels, .. } if channels.iter().any(|c| c.name == "Book club" && c.private && c.level == Some(heimdall_proto::moderation::Level::Owner))))
        .await;
    // Rules first, then the welcome sealed with them.
    tokio::time::sleep(Duration::from_millis(300)).await;
    kim.send(Command::Moderate {
        channel: "Book club".into(),
        what: Moderate::Welcome("One chapter a week, no spoilers.".into()),
    });
    kim.wait_say("People joining Book club are now told").await;

    // Nobody finds it by its name.
    sam.send(Command::AddChannel("Book club".into()));
    sam.wait_say("There is no channel called Book club").await;

    // Invited, Sam joins and reads the welcome Kim's device sealed again
    // for the group with Sam in it.
    kim.send(Command::InviteToChannel {
        channel: "Book club".into(),
        who: "Sam".into(),
    });
    kim.wait_say("Invited Sam to Book club").await;
    // It waits for Sam to choose.
    sam.wait_say("Kim invites you to the invite-only channel Book club")
        .await;
    accept_invitation(&mut sam, "Book club").await;
    sam.wait_say("Joined the invite-only channel Book club")
        .await;
    sam.wait(|e| *e == Event::Secured(club.clone())).await;
    sam.wait_say("Welcome to Book club: One chapter a week, no spoilers.")
        .await;
    sam.send(Command::Moderate {
        channel: "Book club".into(),
        what: Moderate::Show,
    });
    sam.wait_say("Welcome message: One chapter a week").await;

    // A member talks there like in any channel.
    sam.send(Command::TalkStart(club.clone()));
    kim.wait_say("Sam talking in Book club").await;
    sam.send(Command::TalkStop);
    kim.wait_say("Sam done").await;

    // A changed welcome reaches the members.
    kim.send(Command::Moderate {
        channel: "Book club".into(),
        what: Moderate::Welcome("Two chapters this week.".into()),
    });
    sam.wait_say("New welcome message in Book club: Two chapters this week.")
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_channel_starts_with_its_rules_and_invitations() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    kim.send(Command::NewChannel(engine::NewChannel {
        name: "Garden".into(),
        invite_only: true,
        rules: vec![
            Moderate::TalkLimit(30),
            Moderate::Welcome("Bring gloves.".into()),
        ],
        invite: vec!["Sam".into()],
    }));
    kim.wait_say("Created the invite-only channel Garden").await;
    kim.wait_say("Talk time limit in Garden: 30 seconds").await;
    kim.wait_say("Invited Sam to Garden").await;

    sam.wait_say("Kim invites you to the invite-only channel Garden")
        .await;
    accept_invitation(&mut sam, "Garden").await;
    sam.wait_say("Welcome to Garden: Bring gloves.").await;
    sam.send(Command::Moderate {
        channel: "Garden".into(),
        what: Moderate::Show,
    });
    sam.wait_say("Talk time limit: 30 seconds").await;
}

/// Joins the waiting invitation to `channel`.
async fn accept_invitation(client: &mut Client, channel: &str) {
    let event = client
        .wait(|e| matches!(e, Event::Invitations { waiting, .. } if waiting.iter().any(|i| i.channel == channel)))
        .await;
    let Event::Invitations { waiting, .. } = event else {
        unreachable!()
    };
    let id = waiting
        .iter()
        .find(|i| i.channel == channel)
        .unwrap()
        .id
        .clone();
    client.send(Command::AcceptInvitation(id));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_ban_moves_an_invite_only_channel_to_a_new_key() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let mut bo = Client::logged_in(&server, "Bo").await;
    kim.send(Command::CreatePrivateChannel("Den".into()));
    let den = Target::Channel("Den".into());
    kim.wait(|e| *e == Event::Secured(den.clone())).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    // Sam and Bo come in by a link.
    kim.send(Command::ChannelLink("Den".into()));
    let Event::ChannelLink { link, private, .. } =
        kim.wait(|e| matches!(e, Event::ChannelLink { .. })).await
    else {
        unreachable!()
    };
    assert!(private);
    for client in [&mut sam, &mut bo] {
        client.send(Command::JoinLink(link.clone()));
        client.wait(|e| *e == Event::Secured(den.clone())).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;

    kim.send(Command::Moderate {
        channel: "Den".into(),
        what: Moderate::Ban("Bo".into()),
    });
    bo.wait_say("You are not allowed in Den").await;
    sam.wait_say("Den changed its key").await;
    kim.wait_say("Den changed its key").await;
    sam.wait(|e| *e == Event::Secured(den.clone())).await;
    kim.wait(|e| *e == Event::Secured(den.clone())).await;
    tokio::time::sleep(Duration::from_millis(500)).await;

    // The two left talk in the new room.
    sam.send(Command::TalkStart(den.clone()));
    kim.wait_say("Sam talking in Den").await;
    sam.send(Command::TalkStop);
    kim.wait_say("Sam done").await;

    // The old link leads nowhere: Bo was not in the group the new key was
    // sealed for. Nor would a new account be. Having forgotten the channel
    // when banned, Bo has no admin key to check the move with, and hears
    // it is the server's word.
    bo.send(Command::JoinLink(link));
    bo.wait_say("The server says Den changed its key").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_turn_invite_only_and_public_again() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let mut bo = Client::logged_in(&server, "Bo").await;
    let lab = share_channel(&mut kim, &mut sam, "Lab").await;
    let moderate = |what| Command::Moderate {
        channel: "Lab".into(),
        what,
    };

    kim.send(moderate(Moderate::MakePrivate));
    sam.wait_say("Lab is invite-only now").await;
    sam.wait(|e| *e == Event::Secured(lab.clone())).await;
    bo.send(Command::AddChannel("Lab".into()));
    bo.wait_say("There is no channel called Lab").await;

    // Its rules came along.
    tokio::time::sleep(Duration::from_millis(500)).await;
    sam.send(moderate(Moderate::Show));
    sam.wait_say("Owners: Kim").await;

    kim.send(moderate(Moderate::MakePublic));
    sam.wait_say("Lab is public now").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    bo.send(Command::AddChannel("Lab".into()));
    bo.wait(|e| *e == Event::Secured(lab.clone())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn invitations_wait_unless_from_verified_contacts_with_auto_join() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let lobby = Target::Channel("Lobby".into());
    kim.send(Command::CreateChannel("Lobby".into()));
    kim.wait(|e| *e == Event::Secured(lobby.clone())).await;

    // Not verified: it waits, and can be declined.
    kim.send(Command::InviteToChannel {
        channel: "Lobby".into(),
        who: "Sam".into(),
    });
    sam.wait_say("Kim invites you to Lobby").await;
    let Event::Invitations { waiting, .. } = sam
        .wait(|e| matches!(e, Event::Invitations { waiting, .. } if !waiting.is_empty()))
        .await
    else {
        unreachable!()
    };
    assert!(waiting[0].contact && !waiting[0].verified);
    sam.send(Command::DeclineInvitation(waiting[0].id.clone()));
    sam.wait_say("Declined the invite to Lobby").await;
    // Invitations sent before declining are dropped if they come again; a
    // new one, sent later, is not. Times are in whole seconds.
    tokio::time::sleep(Duration::from_millis(1100)).await;

    // Verified, with joining at once on.
    sam.send(Command::SetVerified("Kim".into(), true));
    sam.send(Command::SetAutoJoin(true));
    sam.wait_say("join automatically").await;
    kim.send(Command::InviteToChannel {
        channel: "Lobby".into(),
        who: "Sam".into(),
    });
    sam.wait_say("Kim added you to Lobby").await;
    sam.wait(|e| *e == Event::Secured(lobby.clone())).await;
}

/// Waits until `client` has both said `text` and listed `channel` with
/// `level` as its staff level, in either order.
async fn wait_say_and_admin(
    client: &mut Client,
    text: &str,
    channel: &str,
    level: Option<heimdall_proto::moderation::Level>,
) {
    let text = text.to_lowercase();
    let (mut said, mut listed) = (false, false);
    while !(said && listed) {
        let event = client
            .wait(|e| match e {
                Event::Say(t) => t.to_lowercase().contains(&text),
                Event::Lists { channels, .. } => channels
                    .iter()
                    .any(|c| c.name == channel && c.level == level),
                _ => false,
            })
            .await;
        match event {
            Event::Say(_) => said = true,
            _ => listed = true,
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn channel_admin_rights_are_handed_on_and_taken() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    share_channel(&mut kim, &mut sam, "General").await;
    let moderate = |what| Command::Moderate {
        channel: "General".into(),
        what,
    };

    use heimdall_proto::moderation::Level;
    let make = |level| Moderate::Staff("Sam".into(), Some(level));
    kim.send(moderate(make(Level::Admin)));
    let said = kim
        .wait(|e| matches!(e, Event::Say(t) if t.contains("Sam is now an admin") || t.contains("Looking up")))
        .await;
    if matches!(&said, Event::Say(t) if t.contains("Looking up")) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        kim.send(moderate(make(Level::Admin)));
        kim.wait_say("Sam is now an admin").await;
    }
    // The lists say Sam is an admin now, for the app's admin commands.
    wait_say_and_admin(
        &mut sam,
        "You are now an admin of General",
        "General",
        Some(Level::Admin),
    )
    .await;
    sam.send(moderate(Moderate::TalkLimit(7)));
    kim.wait_say("is now 7 seconds").await;

    // Taken back: Sam comes off the channel's list of admins, and what
    // Sam signs counts for nothing.
    kim.send(moderate(Moderate::Staff("Sam".into(), None)));
    wait_say_and_admin(
        &mut sam,
        "You no longer have a role in General",
        "General",
        None,
    )
    .await;
    sam.send(moderate(Moderate::TalkLimit(9)));
    sam.wait_say("Only General's owners, admins and moderators")
        .await;
    // Kim is still one.
    kim.send(moderate(Moderate::TalkLimit(11)));
    sam.wait_say("is now 11 seconds").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn admins_changing_the_rules_at_once_both_count() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    share_channel(&mut kim, &mut sam, "General").await;
    let moderate = |what| Command::Moderate {
        channel: "General".into(),
        what,
    };
    kim.send(moderate(Moderate::Staff(
        "Sam".into(),
        Some(heimdall_proto::moderation::Level::Admin),
    )));
    let said = kim
        .wait(|e| matches!(e, Event::Say(t) if t.contains("Sam is now an admin") || t.contains("Looking up")))
        .await;
    if matches!(&said, Event::Say(t) if t.contains("Looking up")) {
        tokio::time::sleep(Duration::from_millis(500)).await;
        kim.send(moderate(Moderate::Staff(
            "Sam".into(),
            Some(heimdall_proto::moderation::Level::Admin),
        )));
        kim.wait_say("Sam is now an admin").await;
    }
    sam.wait_say("You are now an admin of General").await;

    // Both change the rules at the same moment, from the same version: one
    // of them is refused as outdated, and makes its change again on top.
    kim.send(moderate(Moderate::TalkLimit(20)));
    sam.send(moderate(Moderate::Ban("eve@example.org".into())));

    for client in [&mut kim, &mut sam] {
        let mut last = String::new();
        let mut both = false;
        for _ in 0..20 {
            client.send(moderate(Moderate::Show));
            if let Event::Say(text) = client
                .wait(|e| matches!(e, Event::Say(t) if t.starts_with("General:")))
                .await
            {
                both = text.contains("Talk time limit: 20 seconds") && text.contains("Banned:");
                last = text;
            }
            if both {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert!(both, "both admins' changes should stand: {last}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn volumes_of_channels_and_people_multiply() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let general = share_channel(&mut kim, &mut sam, "General").await;

    sam.send(Command::SetVolume(general.clone(), 50));
    sam.wait_say("General: notifications on").await;
    sam.send(Command::SetVolume(Target::Contact("Kim".into()), 150));
    sam.wait_say("volume 150%").await;

    // In the channel, the two multiply.
    kim.send(Command::TalkStart(general));
    sam.wait_say("Kim talking in General").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    assert!(
        sam.played().iter().any(|p| p == "gain 0.75"),
        "{:?}",
        sam.played()
    );

    // Talking to Sam directly, only Kim's own counts.
    kim.send(Command::TalkStart(Target::Contact("Sam".into())));
    kim.wait(is_talking).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    assert!(
        sam.played().iter().any(|p| p == "gain 1.5"),
        "{:?}",
        sam.played()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn channel_talk_and_busy() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let general = share_channel(&mut kim, &mut sam, "General").await;

    kim.send(Command::TalkStart(general.clone()));
    sam.wait_say("Kim talking in General").await;

    // Sam is refused and his turn is over at once.
    sam.send(Command::TalkStart(general.clone()));
    assert_eq!(sam.wait(is_talking).await, talking(true, &general));
    assert_eq!(sam.wait(is_talking).await, talking(false, &general));
    sam.wait_say("Kim is talking").await;

    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    let heard = sam.played();
    for frame in ["frame 1", "frame 2", "frame 3"] {
        assert!(heard.iter().any(|p| p == frame), "{heard:?}");
    }
    assert!(heard.iter().any(|p| p == "tone Busy"), "{heard:?}");

    // Now the floor is free for Sam.
    sam.send(Command::TalkStart(general));
    kim.wait_say("Sam talking in General").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn contacts_become_mutual_and_presence_is_announced() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;

    // Before Sam adds Kim back, there is no talking to him.
    kim.send(Command::AddContact("Sam@example.org".into()));
    sam.wait_say("kim@example.org wants to add you as a contact")
        .await;
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && !c.mutual)))
        .await;
    kim.send(Command::TalkStart(Target::Contact("Sam".into())));
    kim.wait_say("has not accepted your contact request").await;

    sam.send(Command::AddContact("Kim".into()));
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.mutual)))
        .await;
    kim.wait_say("Sam is online").await;

    sam.send(Command::Quit);
    kim.wait_say("Sam is offline").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn contact_requests_are_accepted_or_declined() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let bo = Client::logged_in(&server, "Bo").await;
    let mut sam = Client::logged_in(&server, "Sam").await;

    // Kim's request waits, named by full address.
    kim.send(Command::AddContact("Sam".into()));
    let waiting = sam
        .wait(|e| matches!(e, Event::ContactRequests { waiting } if waiting.len() == 1))
        .await;
    let Event::ContactRequests { waiting } = waiting else {
        unreachable!()
    };
    assert!(waiting[0].address.eq_ignore_ascii_case("kim@example.org"));

    // Accepting adds Kim back.
    sam.send(Command::AddContact(waiting[0].address.clone()));
    sam.wait(|e| matches!(e, Event::ContactRequests { waiting } if waiting.is_empty()))
        .await;
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.mutual && c.address.eq_ignore_ascii_case("sam@example.org"))))
        .await;

    // Declining drops Bo's quietly.
    bo.send(Command::AddContact("Sam".into()));
    sam.wait(|e| matches!(e, Event::ContactRequests { waiting } if waiting.len() == 1))
        .await;
    sam.send(Command::DeclineContact("bo@example.org".into()));
    sam.wait_say("Declined bo@example.org").await;
    sam.wait(|e| matches!(e, Event::Lists { contacts, .. } if !contacts.iter().any(|c| c.name.eq_ignore_ascii_case("bo"))))
        .await;
    sam.wait(|e| matches!(e, Event::ContactRequests { waiting } if waiting.is_empty()))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_contact_closes_it_for_both() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    kim.send(Command::Remove(Target::Contact("Sam".into())));
    sam.wait_say("Kim removed you as a contact").await;
    sam.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.len() == 1))
        .await;
}

/// A connection that is not an encrypting device: what the server, or
/// anyone who learned the room's key, would see.
async fn eavesdropper(
    server: &str,
    room: &RoomKey,
) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>> {
    use futures_util::{SinkExt, StreamExt};
    use heimdall_proto::{RoomEvent, RoomRequest, ServerMessage};
    use tokio_tungstenite::tungstenite::Message;
    let url = format!("ws://{server}/ws");
    let text = |t: String| Message::Text(t.into());
    async fn next(
        ws: &mut (impl StreamExt<Item = Result<Message, tokio_tungstenite::tungstenite::Error>> + Unpin),
    ) -> String {
        loop {
            if let Message::Text(t) = ws.next().await.unwrap().unwrap() {
                return t.to_string();
            }
        }
    }
    // Logged in as anyone; the server sends the challenge after login.
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    // An OPAQUE password login, as the engine makes it.
    let (opaque, request) = heimdall_opaque::login_start(PASSWORD).unwrap();
    let login = ClientMessage::LoginStart {
        username: "Root".into(),
        request,
        protocol: heimdall_proto::PROTOCOL_VERSION,
        device: None,
        key_device: None,
    };
    ws.send(text(login.to_json())).await.unwrap();
    let response = loop {
        if let Ok(ServerMessage::LoginChallenge { response }) =
            ServerMessage::from_json(&next(&mut ws).await)
        {
            break response;
        }
    };
    let finalization = opaque.finish(PASSWORD, &response).unwrap();
    ws.send(text(ClientMessage::LoginFinish { finalization }.to_json()))
        .await
        .unwrap();
    let challenge = loop {
        if let Ok(ServerMessage::Room {
            event: RoomEvent::Ready { challenge },
        }) = ServerMessage::from_json(&next(&mut ws).await)
        {
            break challenge;
        }
    };
    let open = ClientMessage::Room {
        request: RoomRequest::Open {
            room: room.id(),
            auth_key: room.auth_key(),
            proof: room.prove(&challenge),
            watch: None,
        },
    };
    ws.send(text(open.to_json())).await.unwrap();
    ws
}

#[tokio::test(flavor = "multi_thread")]
async fn channel_audio_is_sealed_end_to_end() {
    use futures_util::StreamExt;
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let lobby = share_channel(&mut kim, &mut sam, "Lobby").await;
    let mut eve = eavesdropper(&server, &RoomKey::for_channel("Lobby", "example.org")).await;
    tokio::time::sleep(Duration::from_millis(300)).await;

    kim.send(Command::TalkStart(lobby));
    sam.wait_say("Kim talking in Lobby").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    let heard = sam.played();
    for frame in ["frame 1", "frame 2", "frame 3"] {
        assert!(heard.iter().any(|p| p == frame), "{heard:?}");
    }

    // What went over the wire is not the audio.
    let mut frames = Vec::new();
    while frames.len() < 3 {
        let msg = tokio::time::timeout(Duration::from_secs(3), eve.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        if let tokio_tungstenite::tungstenite::Message::Binary(b) = msg {
            frames.push(heimdall_proto::AudioDown::decode(&b).unwrap().payload);
        }
    }
    for (i, payload) in frames.iter().enumerate() {
        let plain = vec![i as u8 + 1; 10];
        assert!(payload.len() > plain.len(), "header and tag added");
        assert!(
            !payload.windows(plain.len()).any(|w| w == plain.as_slice()),
            "frame {i} went out readable"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_talk_is_sealed_too() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    sam.send(Command::TalkStart(Target::Contact("Kim".into())));
    kim.wait_say("Sam talking to you").await;
    sam.send(Command::TalkStop);
    kim.wait_say("Sam done").await;
    assert!(
        kim.played().iter().any(|p| p == "frame 3"),
        "{:?}",
        kim.played()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_device_is_linked_and_gets_the_lists() {
    let server = start_server().await;
    let mut laptop = Client::logged_in(&server, "Kim").await;
    laptop.send(Command::CreateChannel("Lobby".into()));
    laptop
        .wait(|e| *e == Event::Secured(Target::Channel("Lobby".into())))
        .await;

    // The phone has no keys yet: it shows a code to type on the laptop.
    let mut phone = Client::start(&server, "Kim", PASSWORD);
    let Event::NeedsLink { code } = phone.wait(|e| matches!(e, Event::NeedsLink { .. })).await
    else {
        unreachable!()
    };
    laptop.wait(|e| *e == Event::LinkRequested).await;

    // A wrong code does not link it.
    laptop.send(Command::LinkDevice("1111 1111".into()));
    let Event::NeedsLink { code: again } =
        phone.wait(|e| matches!(e, Event::NeedsLink { .. })).await
    else {
        unreachable!()
    };
    assert_ne!(code, again);

    laptop.wait(|e| *e == Event::LinkRequested).await;
    laptop.send(Command::LinkDevice(again));
    phone.wait(|e| *e == Event::Linked).await;
    // The phone reads the lists the laptop saved, and joins the channel.
    phone
        .wait(|e| *e == Event::Secured(Target::Channel("Lobby".into())))
        .await;

    // A change on one device shows on the other.
    phone.send(Command::CreateChannel("Garden".into()));
    laptop
        .wait(|e| matches!(e, Event::Lists { channels, .. } if channels.iter().any(|c| c.name == "Garden")))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_recovery_key_restores_the_account_on_a_new_device() {
    let server = start_server().await;
    // A new account gets a recovery key at once.
    let mut laptop = Client::start(&server, "Kim", PASSWORD);
    let Event::RecoveryKey { words } = laptop
        .wait(|e| matches!(e, Event::RecoveryKey { .. }))
        .await
    else {
        unreachable!()
    };
    let words: Vec<String> = words
        .expose()
        .split_whitespace()
        .map(str::to_string)
        .collect();
    assert_eq!(words.len(), 12);
    laptop.send(Command::CreateChannel("Lobby".into()));
    laptop
        .wait(|e| *e == Event::Secured(Target::Channel("Lobby".into())))
        .await;
    // The laptop is gone; a new phone has only the words.
    drop(laptop);

    let mut phone = Client::start(&server, "Kim", PASSWORD);
    phone.wait(|e| matches!(e, Event::NeedsLink { .. })).await;
    let mut wrong = words.clone();
    wrong.swap(0, 1);
    phone.send(Command::Recover(wrong.join(" ").into()));
    phone.wait_say("Could not restore").await;
    phone.send(Command::Recover(words.join(", ").to_uppercase().into()));
    phone.wait(|e| *e == Event::Linked).await;
    // Its lists and channels come back.
    phone
        .wait(|e| *e == Event::Secured(Target::Channel("Lobby".into())))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_keys_shuts_out_other_devices_and_keeps_the_lists() {
    let server = start_server().await;
    let mut laptop = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut laptop, &mut sam).await;
    laptop.send(Command::CreateChannel("Lobby".into()));
    laptop
        .wait(|e| *e == Event::Secured(Target::Channel("Lobby".into())))
        .await;

    // A second device, linked: the one that will go missing.
    let mut phone = Client::start(&server, "Kim", PASSWORD);
    let Event::NeedsLink { code } = phone.wait(|e| matches!(e, Event::NeedsLink { .. })).await
    else {
        unreachable!()
    };
    laptop.wait(|e| *e == Event::LinkRequested).await;
    laptop.send(Command::LinkDevice(code));
    phone.wait(|e| *e == Event::Linked).await;

    laptop.send(Command::ChangeKeys);
    // The phone is logged out.
    phone.wait(|e| matches!(e, Event::Closed(_))).await;
    // Sam hears that Kim's keys changed, and the two can still talk.
    sam.wait_say("Kim's keys changed").await;
    laptop
        .wait(|e| *e == Event::Secured(Target::Contact("Sam".into())))
        .await;
    // Each hears the other only once the other's device checks out
    // against the new keys: the lists that come from here on say so, as
    // who can hear.
    let hears = |name: &'static str| {
        move |e: &Event| {
            matches!(e, Event::Lists { contacts, .. }
                if contacts.iter().any(|c| c.name == name && c.can_hear))
        }
    };
    laptop.wait(hears("Sam")).await;
    sam.wait(hears("Kim")).await;
    laptop.send(Command::TalkStart(Target::Contact("Sam".into())));
    sam.wait_say("Kim talking to you").await;
    laptop.send(Command::TalkStop);

    // The lists survive, sealed with the new keys: a new device linked
    // afterwards reads them.
    let mut tablet = Client::start(&server, "Kim", PASSWORD);
    let Event::NeedsLink { code } = tablet.wait(|e| matches!(e, Event::NeedsLink { .. })).await
    else {
        unreachable!()
    };
    laptop.wait(|e| *e == Event::LinkRequested).await;
    laptop.send(Command::LinkDevice(code));
    tablet
        .wait(|e| matches!(e, Event::Lists { channels, contacts } if channels.iter().any(|c| c.name == "Lobby") && contacts.iter().any(|c| c.name == "Sam")))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_verified_contact_whose_keys_change_is_held_until_accepted() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    // Verifying is optional: here Kim compares the words and marks Sam.
    kim.send(Command::SafetyWords("Sam".into()));
    let Event::SafetyWords { words, .. } =
        kim.wait(|e| matches!(e, Event::SafetyWords { .. })).await
    else {
        unreachable!()
    };
    sam.send(Command::SafetyWords("Kim".into()));
    let Event::SafetyWords { words: sams, .. } =
        sam.wait(|e| matches!(e, Event::SafetyWords { .. })).await
    else {
        unreachable!()
    };
    // Two rows of twelve words, one for each account, in the same order on
    // both sides; each side's own row is marked.
    let plain = |rows: &[heimdall_core::engine::SafetyRow]| -> Vec<(String, Vec<String>)> {
        rows.iter()
            .map(|r| (r.address.clone(), r.words.clone()))
            .collect()
    };
    assert_eq!(plain(&words), plain(&sams), "both see the same words");
    assert_eq!(words.len(), 2);
    assert!(words.iter().all(|r| r.words.len() == 12));
    assert_eq!(
        words.iter().map(|r| r.address.as_str()).collect::<Vec<_>>(),
        ["kim@example.org", "sam@example.org"]
    );
    assert!(words[0].own && !words[1].own && sams[1].own && !sams[0].own);
    kim.send(Command::SetVerified("Sam".into(), true));
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.verified)))
        .await;

    // Sam loses his device and starts over on a new one.
    let mut new_phone = Client::start(&server, "Sam", PASSWORD);
    new_phone
        .wait(|e| matches!(e, Event::NeedsLink { .. }))
        .await;
    new_phone.send(Command::StartOver);
    new_phone.wait(|e| *e == Event::Linked).await;
    sam.wait(|e| matches!(e, Event::Closed(_))).await;

    assert_eq!(
        kim.wait(|e| matches!(e, Event::KeysChanged { .. })).await,
        Event::KeysChanged {
            contact: "Sam".into(),
            verified: true
        }
    );
    kim.send(Command::AcceptKeys("Sam".into()));
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && !c.verified)))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unverified_contact_whose_keys_change_gets_a_gentle_notice() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    let mut new_phone = Client::start(&server, "Sam", PASSWORD);
    new_phone
        .wait(|e| matches!(e, Event::NeedsLink { .. }))
        .await;
    new_phone.send(Command::StartOver);
    assert_eq!(
        kim.wait(|e| matches!(e, Event::KeysChanged { .. })).await,
        Event::KeysChanged {
            contact: "Sam".into(),
            verified: false
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn echo_is_sorted_pinned_removed_and_added_back() {
    use heimdall_proto::SortOrder;
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let _bo = Client::logged_in(&server, "Bo").await;
    befriend(&mut kim, &mut sam).await;
    // Bo need not add Kim back to be on Kim's list.
    kim.send(Command::AddContact("Bo".into()));
    let names = |contacts: &[heimdall_proto::ContactInfo]| {
        contacts.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
    };
    let echo = Target::Contact("Echo".into());

    // By name, Echo is one of the contacts, not first.
    kim.send(Command::SetSort(SortOrder::Name));
    kim.wait_lists(|_, c| names(c) == ["Bo", "Echo", "Sam"])
        .await;
    // Pinned, it goes first.
    kim.send(Command::SetPinned(echo.clone(), true));
    kim.wait_lists(|_, c| names(c) == ["Echo", "Bo", "Sam"] && c[0].pinned)
        .await;

    // Removed: gone from the list, and it cannot be talked to.
    kim.send(Command::Remove(echo.clone()));
    kim.wait_say("Removed Echo, the test contact.").await;
    kim.wait_lists(|_, c| names(c) == ["Bo", "Sam"]).await;
    kim.send(Command::TalkStart(echo.clone()));
    kim.wait_say("Echo, the test contact, is not in your contacts.")
        .await;

    // Added back, as it was.
    kim.send(Command::AddContact("echo".into()));
    kim.wait_say("Added Echo, the test contact, back").await;
    kim.wait_lists(|_, c| names(c) == ["Echo", "Bo", "Sam"])
        .await;
    kim.send(Command::AddContact("Echo".into()));
    kim.wait_say("Echo is in your contacts already.").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pins_and_the_sort_order_put_the_lists_in_order() {
    use heimdall_proto::SortOrder;
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    for name in ["Beta", "Alpha", "Gamma"] {
        kim.send(Command::CreateChannel(name.into()));
        kim.wait(|e| matches!(e, Event::Lists { channels, .. } if channels.iter().any(|c| c.name == name)))
            .await;
    }
    let order = |want: &'static [&'static str]| {
        move |channels: &[heimdall_proto::ChannelInfo], _: &[heimdall_proto::ContactInfo]| {
            channels.iter().map(|c| c.name.as_str()).collect::<Vec<_>>() == want
        }
    };
    // As added, at first.
    kim.wait_lists(order(&["Beta", "Alpha", "Gamma"])).await;

    kim.send(Command::SetSort(SortOrder::Name));
    kim.wait(|e| {
        matches!(
            e,
            Event::Sort {
                account: SortOrder::Name,
                here: None
            }
        )
    })
    .await;
    kim.wait_lists(order(&["Alpha", "Beta", "Gamma"])).await;

    // Pinned first, on the account.
    kim.send(Command::SetPinned(Target::Channel("Gamma".into()), true));
    kim.wait_say("Gamma: pinned;").await;
    let (channels, _) = kim.wait_lists(order(&["Gamma", "Alpha", "Beta"])).await;
    assert!(channels[0].pinned && channels[0].is_pinned());

    // This device's own: Gamma unpinned here, Beta pinned here, added order.
    kim.send(Command::SetLocalPinned(
        Target::Channel("Gamma".into()),
        Some(false),
    ));
    kim.wait_say("Gamma: not pinned on this device").await;
    kim.send(Command::SetLocalPinned(
        Target::Channel("Beta".into()),
        Some(true),
    ));
    kim.wait_say("Beta: pinned on this device").await;
    kim.send(Command::SetLocalSort(Some(SortOrder::Added)));
    kim.wait(|e| {
        matches!(
            e,
            Event::Sort {
                account: SortOrder::Name,
                here: Some(SortOrder::Added)
            }
        )
    })
    .await;
    let (channels, _) = kim.wait_lists(order(&["Beta", "Alpha", "Gamma"])).await;
    let gamma = channels.iter().find(|c| c.name == "Gamma").unwrap();
    assert!(gamma.pinned && !gamma.is_pinned());

    // Following the account again.
    kim.send(Command::SetLocalPinned(
        Target::Channel("Gamma".into()),
        None,
    ));
    kim.wait_say("Gamma: pinned, as your account says.").await;
    kim.send(Command::SetLocalSort(None));
    kim.wait_say("Lists sorted as your account says: by name.")
        .await;
    kim.wait_lists(order(&["Beta", "Gamma", "Alpha"])).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn contacts_online_on_connecting_are_counted_not_each_said() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let kim_login = || Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let mut kim = Client::start_with(kim_login());
    kim.wait_logged_in().await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;

    // Back, with Sam online: counted, and Sam not said, nor a sound per
    // contact.
    let mut kim = Client::start_with(kim_login());
    kim.wait(|e| {
        assert!(
            !matches!(e, Event::Say(t) if t.contains("Sam is online")),
            "said one by one: {e:?}"
        );
        matches!(e, Event::Say(t) if t == "2 contacts online.")
    })
    .await;
    assert!(
        !kim.played().iter().any(|p| p.contains("ContactOnline")),
        "{:?}",
        kim.played()
    );

    // After that, comings and goings are said as before.
    sam.send(Command::Quit);
    kim.wait_say("Sam is offline").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn keys_carry_over_and_logging_out_deletes_them() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let kim_login = || Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let mut kim = Client::start_with(kim_login());
    kim.wait_logged_in().await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    let lobby = share_channel(&mut kim, &mut sam, "Lobby").await;
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(store.exists());
    // Sam sees Kim gone.
    sam.wait(|e| {
        matches!(e, Event::Lists { channels, .. }
            if channels.iter().any(|c| c.name == "Lobby" && c.online == 0))
    })
    .await;

    // Next session: the same device catches up with the group it is in,
    // without joining again, and is heard.
    let mut kim = Client::start_with(kim_login());
    kim.wait(|e| *e == Event::Secured(lobby.clone())).await;
    // Kim tells the channel it is there only once everyone in its group
    // checks out, which is also when it may talk: so once Sam sees Kim
    // there again, Kim is ready.
    sam.wait_online("Lobby", 1).await;
    kim.send(Command::TalkStart(lobby.clone()));
    sam.wait_say("Kim talking in Lobby").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    assert!(
        sam.played().iter().any(|p| p == "frame 1"),
        "{:?}",
        sam.played()
    );

    // Logging out for good deletes this device's keys.
    kim.send(Command::Send(ClientMessage::ForgetDevice { device: None }));
    kim.wait_say("This device is logged out").await;
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(!store.exists(), "keys deleted");
    assert!(
        !heimdall_core::history::path_for(&store).exists(),
        "history deleted"
    );
}

fn text_of(e: &Event) -> Option<String> {
    match e {
        Event::Item { item, .. } => match &item.kind {
            heimdall_core::history::ItemKind::Text { text } => Some(text.clone()),
            _ => None,
        },
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn messages_and_nudges_between_contacts_and_catching_up() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("sam.db");
    let sam_login = || Login {
        server: server.to_string(),
        username: "Sam".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::start_with(sam_login());
    sam.wait_logged_in().await;
    befriend(&mut kim, &mut sam).await;
    let to_sam = Target::Contact("Sam".into());
    let to_kim = Target::Contact("Kim".into());

    kim.send(Command::SendMessage {
        to: to_sam.clone(),
        text: "on my way".into(),
        reply_to: None,
    });
    let got = sam
        .wait(|e| matches!(e, Event::Item { live: true, .. }) && text_of(e).is_some())
        .await;
    assert_eq!(text_of(&got).as_deref(), Some("on my way"));
    let Event::Item {
        item, conversation, ..
    } = got
    else {
        unreachable!()
    };
    assert_eq!(conversation, to_kim);
    assert_eq!(item.from, "kim@example.org");
    assert!(!item.own);
    // The sound plays just before the notification is offered.
    sam.wait(|e| matches!(e, Event::Notify { body, .. } if body == "on my way"))
        .await;
    assert!(sam.played().iter().any(|p| p == "tone Message"));

    // A nudge, and a second straight after is not heard.
    sam.send(Command::Nudge(to_kim.clone()));
    kim.wait_say("Sam nudged you").await;
    sam.send(Command::Nudge(to_kim.clone()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let nudges = kim.played().iter().filter(|p| *p == "tone Nudge").count();
    assert_eq!(nudges, 1);

    // Sam is away while Kim writes; back on the same device, it catches up.
    sam.send(Command::Quit);
    sam.wait(|e| matches!(e, Event::Closed(_))).await;
    kim.send(Command::SendMessage {
        to: to_sam.clone(),
        text: "where are you".into(),
        reply_to: None,
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mut sam = Client::start_with(sam_login());
    sam.wait_say("1 new message in Kim").await;
    sam.send(Command::History(to_kim.clone()));
    let Event::History { items, .. } = sam.wait(|e| matches!(e, Event::History { .. })).await
    else {
        unreachable!()
    };
    let texts: Vec<_> = items
        .iter()
        .filter_map(|i| match &i.kind {
            heimdall_core::history::ItemKind::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, ["on my way", "where are you"]);

    // Kim deletes the second for everyone: Sam's device drops it too.
    kim.send(Command::History(to_sam.clone()));
    let Event::History { items, .. } = kim.wait(|e| matches!(e, Event::History { .. })).await
    else {
        unreachable!()
    };
    let mine = items
        .iter()
        .find(|i| i.own && i.seq > 0 && i.line().ends_with("where are you"))
        .expect("Kim's own, numbered by the server");
    kim.send(Command::DeleteItem {
        conversation: to_sam,
        id: mine.id,
        everywhere: true,
    });
    sam.wait(|e| matches!(e, Event::ItemRemoved { conversation, .. } if *conversation == to_kim))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_message_of_the_day_is_said_once_until_it_changes() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let kim_login = || Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let set = |text: &str| {
        Command::Send(ClientMessage::Admin(
            heimdall_proto::AdminRequest::SetMotd {
                motd: Some(text.into()),
            },
        ))
    };
    let mut root = Client::logged_in(&server, "Root").await;
    let mut kim = Client::start_with(kim_login());
    kim.wait_logged_in().await;

    // It changes while Kim is there: said as new.
    root.send(set("Be kind."));
    kim.wait_say("New message of the day: Be kind.").await;
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;

    // Next login on the same device: the same message is not said again,
    // though the apps still get it...
    let mut kim = Client::start_with(kim_login());
    kim.wait(|e| {
        assert!(
            !matches!(e, Event::Say(t) if t.contains("essage of the day")),
            "said again: {e:?}"
        );
        *e == Event::Motd(Some("Be kind.".into()))
    })
    .await;
    // ...and asking for it says it.
    kim.send(Command::Motd);
    kim.wait_say("Message of the day: Be kind.").await;
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;

    // It changes while Kim is away: said at the next login, once.
    root.send(set("Be very kind."));
    root.wait_say("New message of the day: Be very kind.").await;
    let mut kim = Client::start_with(kim_login());
    kim.wait_say("Message of the day: Be very kind.").await;
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    let mut kim = Client::start_with(kim_login());
    kim.wait(|e| {
        assert!(
            !matches!(e, Event::Say(t) if t.contains("essage of the day")),
            "said again: {e:?}"
        );
        matches!(e, Event::Motd(Some(_)))
    })
    .await;

    // A device that keeps nothing between sessions hears it each time.
    let mut sam = Client::logged_in(&server, "Sam").await;
    sam.send(Command::Motd);
    sam.wait_say("Message of the day: Be very kind.").await;
}

/// The message an item answers, as this device knows it.
fn original_of(e: &Event) -> Option<heimdall_core::history::Original> {
    match e {
        Event::Item { item, .. } => item.reply.as_ref().map(|r| r.original.clone()),
        _ => None,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn replies_name_what_they_answer_live_after_catching_up_and_once_it_is_deleted() {
    use heimdall_core::history::Original;
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("sam.db");
    let sam_login = || Login {
        server: server.to_string(),
        username: "Sam".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::start_with(sam_login());
    sam.wait_logged_in().await;
    befriend(&mut kim, &mut sam).await;
    let to_sam = Target::Contact("Sam".into());
    let to_kim = Target::Contact("Kim".into());

    kim.send(Command::SendMessage {
        to: to_sam.clone(),
        text: "where are you".into(),
        reply_to: None,
    });
    let Event::Item { item: asked, .. } = sam
        .wait(|e| text_of(e).as_deref() == Some("where are you"))
        .await
    else {
        unreachable!()
    };
    assert_eq!(asked.reply, None);

    // Sam answers it. Sam's own copy knows what it answers...
    sam.send(Command::SendMessage {
        to: to_kim.clone(),
        text: "on my way".into(),
        reply_to: Some(asked.id),
    });
    let own = sam
        .wait(|e| text_of(e).as_deref() == Some("on my way"))
        .await;
    assert!(
        matches!(original_of(&own), Some(Original::Known { id, own: false, ref excerpt, .. }) if id == asked.id && excerpt == "where are you"),
        "{own:?}"
    );
    // ...and Kim hears which of her messages it answers.
    let got = kim
        .wait(|e| {
            matches!(e, Event::Item { live: true, .. })
                && text_of(e).as_deref() == Some("on my way")
        })
        .await;
    let Event::Item { item: answer, .. } = got else {
        unreachable!()
    };
    let Some(Original::Known {
        own: true,
        name,
        from,
        excerpt,
        ..
    }) = answer.reply.as_ref().map(|r| r.original.clone())
    else {
        panic!("{answer:?}")
    };
    assert_eq!(name, "You");
    assert_eq!(from, "kim@example.org");
    assert_eq!(excerpt, "where are you");
    // An answer to one of yours has its own sound, not the message's.
    kim.wait(|e| matches!(e, Event::Notify { body, .. } if body == "on my way"))
        .await;
    let played = kim.played();
    assert!(played.iter().any(|p| p == "tone Reply"), "{played:?}");
    assert!(!played.iter().any(|p| p == "tone Message"), "{played:?}");
    assert!(
        answer
            .announcement("Sam")
            .unwrap()
            .ends_with(" in Sam, replying to you, \"where are you\": on my way"),
        "{:?}",
        answer.announcement("Sam")
    );

    // Sam is away while Kim answers the answer; back on the same device,
    // the message caught up on still names what it answers.
    sam.send(Command::Quit);
    sam.wait(|e| matches!(e, Event::Closed(_))).await;
    kim.send(Command::SendMessage {
        to: to_sam.clone(),
        text: "see you soon".into(),
        reply_to: Some(answer.id),
    });
    kim.wait(|e| text_of(e).as_deref() == Some("see you soon"))
        .await;
    let mut sam = Client::start_with(sam_login());
    sam.wait_say("1 new message in Kim").await;
    sam.send(Command::History(to_kim.clone()));
    let Event::History { items, .. } = sam.wait(|e| matches!(e, Event::History { .. })).await
    else {
        unreachable!()
    };
    let last = items.last().unwrap();
    assert!(last.line().ends_with(": see you soon"), "{}", last.line());
    assert!(
        matches!(&last.reply.as_ref().unwrap().original, Original::Known { own: true, name, excerpt, .. } if name == "You" && excerpt == "on my way"),
        "{last:?}"
    );
    // The stored copy of Sam's own reply reads the same after the restart.
    let mine = items.iter().find(|i| i.own).unwrap();
    assert!(
        matches!(&mine.reply.as_ref().unwrap().original, Original::Known { id, own: false, .. } if *id == asked.id),
        "{mine:?}"
    );

    // Kim deletes the first message for everyone: on both devices the
    // answer stays, and now says that what it answers was deleted.
    kim.send(Command::History(to_sam.clone()));
    let Event::History { items, .. } = kim.wait(|e| matches!(e, Event::History { .. })).await
    else {
        unreachable!()
    };
    let first = items
        .iter()
        .find(|i| i.own && i.seq > 0 && i.line().ends_with("where are you"))
        .expect("Kim's own, numbered by the server");
    kim.send(Command::DeleteItem {
        conversation: to_sam.clone(),
        id: first.id,
        everywhere: true,
    });
    for client in [&mut kim, &mut sam] {
        let changed = client
            .wait(|e| {
                text_of(e).as_deref() == Some("on my way")
                    && original_of(e) == Some(Original::Deleted)
            })
            .await;
        let Event::Item { item, live, .. } = changed else {
            unreachable!()
        };
        assert!(!live);
        assert!(
            item.line()
                .ends_with(", replying to a deleted message: on my way"),
            "{}",
            item.line()
        );
    }

    // Answering an item that is gone: said, and sent as a message of its
    // own, which names nothing.
    kim.send(Command::SendMessage {
        to: to_sam,
        text: "never mind".into(),
        reply_to: Some(first.id),
    });
    kim.wait_say("no longer on this computer").await;
    let plain = sam
        .wait(|e| text_of(e).as_deref() == Some("never mind"))
        .await;
    assert_eq!(original_of(&plain), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_missed_turn_waits_and_plays_from_the_server() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let to_kim = Target::Contact("Kim".into());

    // Sam hears only Echo, so misses Kim's turn.
    sam.send(Command::Solo(Some(echo())));
    tokio::time::sleep(Duration::from_millis(200)).await;
    kim.send(Command::TalkStart(Target::Contact("Sam".into())));
    tokio::time::sleep(Duration::from_millis(800)).await;
    kim.send(Command::TalkStop);
    sam.wait(|e| matches!(e, Event::Missed(counts) if counts.iter().any(|(t, n)| *t == to_kim && *n == 1)))
        .await;
    assert!(!sam.played().iter().any(|p| p == "frame 1"));

    // Played from the server: downloaded, opened and heard.
    sam.send(Command::Solo(None));
    sam.send(Command::PlayMissed(to_kim.clone()));
    sam.wait_say("Downloading").await;
    sam.wait(|e| matches!(e, Event::Missed(counts) if counts.is_empty()))
        .await;
    let heard = sam.played();
    for frame in ["frame 1", "frame 2", "frame 3"] {
        assert!(heard.iter().any(|p| p == frame), "{heard:?}");
    }
    // Kept on the device, heard.
    sam.send(Command::History(to_kim));
    let Event::History { items, .. } = sam.wait(|e| matches!(e, Event::History { .. })).await
    else {
        unreachable!()
    };
    assert!(items.iter().any(|i| matches!(
        i.kind,
        heimdall_core::history::ItemKind::Voice {
            heard: true,
            downloaded: true,
            ..
        }
    )));
}

#[tokio::test(flavor = "multi_thread")]
async fn one_account_s_keys_open_in_one_app_at_a_time() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let kim_login = || Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let mut kim = Client::start_with(kim_login());
    kim.wait_logged_in().await;
    // A second app on the same keys is turned away, and says why.
    let mut again = Client::start_with(kim_login());
    again
        .wait(|e| matches!(e, Event::Closed(why) if why.contains("open in another Heimdall app")))
        .await;
    // Once the first has closed, the keys open again.
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    let mut kim = Client::start_with(kim_login());
    kim.wait_logged_in().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn logging_out_deletes_the_keys_when_the_server_ends_the_session() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    // Staying logged in: logging out revokes the saved login, and the
    // server then ends the session itself, before the app quits.
    let mut kim = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Test desktop".into()),
        key_store: Some(store.clone()),
        keep_trying: false,
    });
    kim.wait_logged_in().await;
    assert!(store.exists());
    kim.send(Command::Send(ClientMessage::ForgetDevice { device: None }));
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(!store.exists(), "keys deleted");
}

#[tokio::test(flavor = "multi_thread")]
async fn giving_back_a_temporary_login_keeps_the_keys() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let mut kim = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Test terminal".into()),
        key_store: Some(store.clone()),
        keep_trying: false,
    });
    // The token and the lists come in either order.
    let got = kim
        .wait_all(&[&|e| matches!(e, Event::DeviceToken(_)), &|e| {
            matches!(e, Event::Lists { .. })
        }])
        .await;
    let Some(Event::DeviceToken(token)) = got.into_iter().next() else {
        unreachable!()
    };
    kim.send(Command::GiveBackLogin);
    // The server says so and ends the session: what is said on the way
    // differs, the end does not.
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(store.exists(), "the keys stay");

    // The login itself is gone.
    let mut again = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Token(token),
        remember_as: None,
        key_store: None,
        keep_trying: false,
    });
    again
        .wait(|e| matches!(e, Event::LoginRefused(Refusal::Invalid)))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_answered_for_another_account_is_ended() {
    let server = start_server().await;
    // The server is for example.org; it is asked for an account elsewhere.
    let mut c = Client::start(&server, "Kim@example.net", PASSWORD);
    let event = c
        .wait(|e| matches!(e, Event::Connected { .. } | Event::Closed(_)))
        .await;
    assert!(matches!(event, Event::Closed(_)), "{event:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_contact_back_with_other_keys_is_a_key_change() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    kim.send(Command::SetVerified("Sam".into(), true));
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.verified)))
        .await;

    // Sam's room is closed (by Sam here; the server could say so of its
    // own accord), and Kim's list loses him.
    sam.send(Command::Remove(Target::Contact("Kim".into())));
    kim.wait_say("Sam removed you as a contact").await;
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.len() == 1))
        .await;

    // Then "Sam" comes back with other keys and adds Kim.
    let mut new_phone = Client::start(&server, "Sam", PASSWORD);
    new_phone
        .wait(|e| matches!(e, Event::NeedsLink { .. }))
        .await;
    new_phone.send(Command::StartOver);
    new_phone.wait(|e| *e == Event::Linked).await;
    sam.wait(|e| matches!(e, Event::Closed(_))).await;
    new_phone.wait_logged_in().await;
    new_phone.send(Command::AddContact("Kim".into()));

    // Not taken on trust as someone new: held, as a verified contact's
    // changed keys are.
    assert_eq!(
        kim.wait(|e| matches!(e, Event::KeysChanged { .. })).await,
        Event::KeysChanged {
            contact: "Sam".into(),
            verified: true
        }
    );
    // Added back, Sam is still the verified Sam until Kim accepts the new
    // keys.
    kim.send(Command::AddContact("Sam".into()));
    kim.wait_say("Added Sam").await;
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.verified)))
        .await;
    kim.send(Command::AcceptKeys("Sam".into()));
    kim.wait_say("Accepted Sam's new keys").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn channel_keys_never_go_to_or_come_from_a_contact_s_changed_keys() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    kim.send(Command::SetVerified("Sam".into(), true));
    kim.wait(|e| matches!(e, Event::Lists { contacts, .. } if contacts.iter().any(|c| c.name == "Sam" && c.verified)))
        .await;
    kim.send(Command::CreatePrivateChannel("Den".into()));
    kim.wait(|e| *e == Event::Secured(Target::Channel("Den".into())))
        .await;

    // Sam starts over with new keys: the server could have done the same.
    let mut new_phone = Client::start(&server, "Sam", PASSWORD);
    new_phone
        .wait(|e| matches!(e, Event::NeedsLink { .. }))
        .await;
    new_phone.send(Command::StartOver);
    new_phone.wait(|e| *e == Event::Linked).await;
    kim.wait(|e| matches!(e, Event::KeysChanged { .. })).await;

    // Kim's channel key does not go to keys she has not accepted.
    kim.send(Command::InviteToChannel {
        channel: "Den".into(),
        who: "Sam".into(),
    });
    kim.wait_say("Sam's keys are not the ones you accepted for them, so nothing was sent")
        .await;

    // Nor does an invitation signed with them reach her lists. To the new
    // device Kim is nobody it has checked, which it is told.
    let trap = Target::Channel("Trap".into());
    new_phone.send(Command::CreatePrivateChannel("Trap".into()));
    new_phone.wait(|e| *e == Event::Secured(trap.clone())).await;
    let invite = || Command::InviteToChannel {
        channel: "Trap".into(),
        who: "Kim".into(),
    };
    new_phone.send(invite());
    new_phone.wait_say("Looking up Kim").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    new_phone.send(invite());
    new_phone.wait_say("Kim is not in your contacts").await;
    kim.wait_say("A channel invite from Sam was signed with keys you have not accepted for them")
        .await;
}

// --- accounts from the app ------------------------------------------------

fn signup_login(server: &str, name: &str, invite: Option<String>) -> Login {
    Login {
        server: server.into(),
        username: name.into(),
        secret: Secret::Signup {
            password: PASSWORD.into(),
            invite,
            note: String::new(),
        },
        remember_as: Some("New phone".into()),
        key_store: None,
        keep_trying: false,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_up_with_an_invitation_from_an_admin() {
    use heimdall_proto::InviteRequest;
    let server = start_server().await;
    // Sign-ups are closed: no account without an invitation.
    let mut lee = Client::start_with(signup_login(&server, "Lee", None));
    lee.wait(|e| matches!(e, Event::Closed(why) if why.contains("closed")))
        .await;

    let mut root = Client::logged_in(&server, "Root").await;
    root.send(Command::Send(ClientMessage::Invite {
        request: InviteRequest::Create {
            uses: None,
            days: None,
        },
    }));
    let Event::InviteCreated {
        code,
        link,
        invite,
        scripted,
    } = root
        .wait(|e| matches!(e, Event::InviteCreated { .. }))
        .await
    else {
        unreachable!()
    };
    assert_eq!(invite.uses_left, 1);
    // Asked for here, not by a program through the control socket.
    assert!(!scripted);
    // The link is what the apps read when it is pasted.
    let Some(heimdall_core::links::HeimdallLink::Invite(parsed)) =
        heimdall_core::links::parse_link(&format!("<{link}>"))
    else {
        panic!("{link}")
    };
    assert_eq!(parsed.code, code);

    let mut lee = Client::start_with(signup_login(&server, "Lee", Some(code.clone())));
    lee.wait(|e| matches!(e, Event::DeviceToken(_))).await;
    let connected = lee.wait(|e| matches!(e, Event::Connected { .. })).await;
    assert!(matches!(connected, Event::Connected { name, .. } if name == "Lee"));
    // The new account sets up its keys like any first device.
    lee.wait_logged_in().await;

    // Used up.
    let mut max = Client::start_with(signup_login(&server, "Max", Some(code)));
    max.wait(|e| matches!(e, Event::Closed(why) if why.contains("invite is not valid")))
        .await;
    root.send(Command::Send(ClientMessage::Invite {
        request: InviteRequest::List,
    }));
    root.wait(|e| matches!(e, Event::Invites(list) if list.is_empty()))
        .await;

    // One a program asks for through the control socket is marked, so
    // the socket gives its code to that program alone; the next one asked
    // for here is not.
    let create = || {
        Command::Send(ClientMessage::Invite {
            request: InviteRequest::Create {
                uses: None,
                days: None,
            },
        })
    };
    root.send(Command::Scripted(Box::new(create())));
    root.wait(|e| matches!(e, Event::InviteCreated { scripted: true, .. }))
        .await;
    root.send(create());
    root.wait(|e| {
        matches!(
            e,
            Event::InviteCreated {
                scripted: false,
                ..
            }
        )
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn devices_listed_and_the_password_changed_from_the_app() {
    let server = start_server().await;
    let remembered = |label: &str| Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some(label.into()),
        key_store: None,
        keep_trying: false,
    };
    let mut laptop = Client::start_with(remembered("Laptop"));
    let Event::DeviceToken(old) = laptop.wait(|e| matches!(e, Event::DeviceToken(_))).await else {
        unreachable!()
    };
    laptop.wait_logged_in().await;
    let mut phone = Client::start_with(remembered("Phone"));
    phone.wait(|e| matches!(e, Event::Connected { .. })).await;

    laptop.send(Command::Send(ClientMessage::ListDevices));
    let Event::Devices(devices) = laptop
        .wait(|e| matches!(e, Event::Devices(d) if d.len() == 2))
        .await
    else {
        unreachable!()
    };
    let here = devices.iter().find(|d| d.this_device).unwrap();
    assert_eq!(here.name, "Laptop");

    // A wrong current password is found out on this device.
    laptop.send(Command::ChangePassword {
        current: "not the password".into(),
        new: "another good password".into(),
    });
    laptop.wait_say("Current password is wrong").await;
    // Too short a new one is never sent.
    laptop.send(Command::ChangePassword {
        current: PASSWORD.into(),
        new: "short".into(),
    });
    laptop.wait_say("at least 8 characters").await;
    laptop.send(Command::ChangePassword {
        current: PASSWORD.into(),
        new: "another good password".into(),
    });
    let Event::DeviceToken(new) = laptop.wait(|e| matches!(e, Event::DeviceToken(_))).await else {
        unreachable!()
    };
    assert_ne!(new, old);
    laptop.wait(|e| matches!(e, Event::PasswordChanged)).await;
    phone.wait_say("password was changed").await;
    phone.wait(|e| matches!(e, Event::Closed(_))).await;
    laptop.send(Command::Send(ClientMessage::ListDevices));
    laptop
        .wait(|e| matches!(e, Event::Devices(d) if d.len() == 1 && d[0].this_device))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn browser_login_says_plainly_when_the_server_has_no_web_pages() {
    let server =
        start_server_configured("example.org", false, false, "[web]\nenabled = false\n").await;
    let addr = server.to_string();
    let started = tokio::task::spawn_blocking(move || {
        heimdall_core::oauth::BrowserLogin::start(&addr, "kim@example.org", "Test").map(|_| ())
    })
    .await
    .unwrap();
    let error = format!("{:#}", started.unwrap_err());
    assert!(
        error.contains(heimdall_core::oauth::NO_WEB_LOGIN),
        "{error}"
    );
}

// --- second factors ---------------------------------------------------------

/// The authenticator app a person sets up with the secret shown.
fn authenticator(secret: &str) -> totp_rs::Totp {
    let secret = totp_rs::Secret::try_from_base32(secret.replace(' ', "")).unwrap();
    totp_rs::Builder::new().with_secret(secret).build().unwrap()
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}

fn security(request: heimdall_proto::SecurityRequest) -> Command {
    Command::Send(ClientMessage::Security { request })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_factor_is_asked_for_at_login() {
    use heimdall_proto::{SecurityEvent, SecurityRequest};
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;

    // Turned on from the app: the secret comes as text.
    kim.send(security(SecurityRequest::TotpStart));
    let Event::Security(SecurityEvent::TotpSetup { secret, uri }) = kim
        .wait(|e| matches!(e, Event::Security(SecurityEvent::TotpSetup { .. })))
        .await
    else {
        unreachable!()
    };
    assert!(uri.starts_with("otpauth://totp/"), "{uri}");
    let app = authenticator(&secret);
    let t = now();
    kim.send(security(SecurityRequest::TotpConfirm {
        code: app.generate(t).to_string(),
    }));
    let Event::Security(SecurityEvent::BackupCodes { codes }) = kim
        .wait(|e| matches!(e, Event::Security(SecurityEvent::BackupCodes { .. })))
        .await
    else {
        unreachable!()
    };
    kim.wait(|e| matches!(e, Event::Security(SecurityEvent::Status { status }) if status.totp))
        .await;

    // The password alone is not enough now: a code is asked for, and a
    // wrong one asked for again, with why.
    let mut again = Client::start(&server, "Kim", PASSWORD);
    let asked = again
        .wait(|e| matches!(e, Event::SecondFactorNeeded { .. }))
        .await;
    assert_eq!(
        asked,
        Event::SecondFactorNeeded {
            totp: true,
            problem: None
        }
    );
    again.send(Command::SecondFactor(
        app.generate(t + 600).to_string().into(),
    ));
    again
        .wait(|e| {
            matches!(
                e,
                Event::SecondFactorNeeded {
                    problem: Some(_),
                    ..
                }
            )
        })
        .await;
    // The next step's code works (a clock a little ahead).
    again.send(Command::SecondFactor(
        app.generate(t + 30).to_string().into(),
    ));
    again.wait(|e| matches!(e, Event::Connected { .. })).await;

    // A backup code works once.
    let mut third = Client::start(&server, "Kim", PASSWORD);
    third
        .wait(|e| matches!(e, Event::SecondFactorNeeded { .. }))
        .await;
    third.send(Command::SecondFactor(codes[0].clone().into()));
    third.wait(|e| matches!(e, Event::Connected { .. })).await;
    let mut fourth = Client::start(&server, "Kim", PASSWORD);
    fourth
        .wait(|e| matches!(e, Event::SecondFactorNeeded { .. }))
        .await;
    fourth.send(Command::SecondFactor(codes[0].clone().into()));
    fourth
        .wait(|e| {
            matches!(
                e,
                Event::SecondFactorNeeded {
                    problem: Some(_),
                    ..
                }
            )
        })
        .await;
    // Giving up ends the login quietly.
    fourth.send(Command::Quit);
    let closed = fourth.wait(|e| matches!(e, Event::Closed(_))).await;
    assert_eq!(closed, Event::Closed("Login canceled.".into()));

    // A wrong password is found out here, before any code.
    let mut wrong = Client::start(&server, "Kim", "not the password");
    wrong
        .wait(|e| *e == Event::LoginRefused(engine::Refusal::Invalid))
        .await;

    // Turned off with a backup code: the password alone again.
    kim.send(security(SecurityRequest::TotpOff {
        code: codes[1].clone(),
    }));
    kim.wait(|e| matches!(e, Event::Security(SecurityEvent::Status { status }) if !status.totp))
        .await;
    let mut fifth = Client::start(&server, "Kim", PASSWORD);
    fifth.wait(|e| matches!(e, Event::Connected { .. })).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_up_sets_the_password_with_opaque() {
    let server = start_server_configured("example.org", false, false, "").await;
    // Sign-ups are closed by default; Root opens them.
    let mut root = Client::logged_in(&server, "Root").await;
    root.send(Command::Send(ClientMessage::Admin(
        heimdall_proto::AdminRequest::SetSettings {
            change: heimdall_proto::SettingsChange {
                signups: Some(heimdall_proto::SignupMode::Open),
                ..Default::default()
            },
        },
    )));
    root.wait(|e| matches!(e, Event::Admin { settings, .. } if settings.signups == heimdall_proto::SignupMode::Open))
        .await;
    let signup = |password: &str| Login {
        server: server.to_string(),
        username: "Lee".into(),
        secret: Secret::Signup {
            password: password.into(),
            invite: None,
            note: String::new(),
        },
        remember_as: None,
        key_store: None,
        keep_trying: false,
    };
    // Too short: never sent.
    let mut short = Client::start_with(signup("short"));
    let closed = short.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(
        matches!(&closed, Event::Closed(why) if why.contains("at least 8")),
        "{closed:?}"
    );
    let mut lee = Client::start_with(signup("lee's long password"));
    lee.wait(|e| matches!(e, Event::Connected { .. })).await;
    let mut back = Client::start(&server, "Lee", "lee's long password");
    back.wait(|e| matches!(e, Event::Connected { .. })).await;
}

// --- people: profiles, invisible, who can hear, settings -------------------

/// A contact's row in the lists, once it matches `want`.
async fn contact_row(
    client: &mut Client,
    name: &str,
    want: impl Fn(&heimdall_proto::ContactInfo) -> bool,
) -> heimdall_proto::ContactInfo {
    let (_, contacts) = client
        .wait_lists(|_, contacts| contacts.iter().any(|c| c.name == name && want(c)))
        .await;
    contacts.into_iter().find(|c| c.name == name).unwrap()
}

/// A channel's row in the lists, once it matches `want`.
async fn channel_row(
    client: &mut Client,
    name: &str,
    want: impl Fn(&heimdall_proto::ChannelInfo) -> bool,
) -> heimdall_proto::ChannelInfo {
    let (channels, _) = client
        .wait_lists(|channels, _| channels.iter().any(|c| c.name == name && want(c)))
        .await;
    channels.into_iter().find(|c| c.name == name).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn display_names_and_status_messages_reach_contacts_sealed() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    kim.send(Command::SetDisplayName("Kim Lee".into()));
    kim.wait(|e| {
        *e == Event::OwnProfile {
            display_name: "Kim Lee".into(),
        }
    })
    .await;
    befriend(&mut kim, &mut sam).await;

    // The key came with Kim's invitation; the sealed profile from the
    // directory.
    let row = contact_row(&mut sam, "Kim", |c| c.display_name.is_some()).await;
    assert_eq!(row.display_name.as_deref(), Some("Kim Lee"));

    // A new status message is a new version of the profile: the presence
    // note says so, and Sam fetches it.
    kim.send(Command::SetStatus(Status {
        availability: Availability::Away,
        message: "at lunch".into(),
    }));
    let row = contact_row(&mut sam, "Kim", |c| c.status.message == "at lunch").await;
    assert_eq!(row.status.availability, Availability::Away);

    // So is a new name; and messages are signed with it.
    kim.send(Command::SetDisplayName("Kimberly".into()));
    contact_row(&mut sam, "Kim", |c| {
        c.display_name.as_deref() == Some("Kimberly")
    })
    .await;
    kim.send(Command::SendMessage {
        to: Target::Contact("Sam".into()),
        text: "hello".into(),
        reply_to: None,
    });
    let got = sam
        .wait(|e| matches!(e, Event::Item { live: true, .. }) && text_of(e).is_some())
        .await;
    let Event::Item { item, .. } = got else {
        unreachable!()
    };
    assert_eq!(item.name, "Kimberly");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invisible_contact_looks_offline_but_can_still_hear() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    share_channel(&mut kim, &mut sam, "Testers").await;
    channel_row(&mut kim, "Testers", |c| c.can_hear == 1 && c.online == 1).await;

    sam.send(Command::SetStatus(Status {
        availability: Availability::Invisible,
        message: "secret".into(),
    }));
    sam.wait_say("The server still knows you are connected")
        .await;
    kim.wait_say("Sam is offline").await;
    let testers = channel_row(&mut kim, "Testers", |c| c.online == 0).await;
    // Still in the group, so still counted among those who can hear.
    assert_eq!(testers.can_hear, 1);
    let row = contact_row(&mut kim, "Sam", |c| !c.online).await;
    assert!(!row.online && row.can_hear);
    assert_eq!(row.status, Status::default());

    // Who can hear lists Sam all the same.
    kim.send(Command::WhoCanHear(Target::Channel("Testers".into())));
    let got = kim.wait(|e| matches!(e, Event::Audience { .. })).await;
    let Event::Audience {
        hearers, online, ..
    } = got
    else {
        unreachable!()
    };
    assert_eq!(online, 0);
    assert_eq!(hearers.len(), 1);
    assert_eq!(hearers[0].address, "sam@example.org");
    assert!(!hearers[0].online && !hearers[0].verified);

    // Back again: shown online at once.
    sam.send(Command::SetStatus(Status::default()));
    kim.wait_say("Sam is online").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn joins_and_leaves_are_told_from_the_group() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    kim.send(Command::CreateChannel("Testers".into()));
    kim.wait(|e| *e == Event::Secured(Target::Channel("Testers".into())))
        .await;
    sam.send(Command::AddChannel("testers".into()));
    kim.wait_say("Sam joined Testers").await;
    sam.wait(|e| *e == Event::Secured(Target::Channel("Testers".into())))
        .await;
    sam.wait_online("Testers", 1).await;

    // Said as a turn starts.
    kim.send(Command::TalkStart(Target::Channel("Testers".into())));
    kim.wait_say("To Testers, 1 can hear").await;
    kim.send(Command::TalkStop);
    // The turn is done once it is kept in the history: until then,
    // pressing again is refused.
    kim.wait(|e| matches!(e, Event::Item { item, .. } if item.own))
        .await;
    // And not, when the setting says not to.
    kim.send(Command::SayListeners(false));
    kim.send(Command::TalkStart(Target::Channel("Testers".into())));
    kim.wait(|e| {
        assert!(
            !matches!(e, Event::Say(t) if t.starts_with("To Testers")),
            "said who can hear with the setting off"
        );
        matches!(e, Event::Talking { on: true, .. })
    })
    .await;
    kim.send(Command::TalkStop);

    // A ban takes Sam's device out of the group: that is when he left.
    kim.send(Command::Moderate {
        channel: "Testers".into(),
        what: Moderate::Ban("Sam".into()),
    });
    kim.wait_say("Sam left Testers").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn talking_after_someone_unverified_joined_an_invite_only_channel_warns_first() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let club = Target::Channel("Book club".into());
    kim.send(Command::CreatePrivateChannel("Book club".into()));
    kim.wait(|e| *e == Event::Secured(club.clone())).await;
    kim.send(Command::InviteToChannel {
        channel: "Book club".into(),
        who: "Sam".into(),
    });
    accept_invitation(&mut sam, "Book club").await;
    kim.wait_say("Sam joined Book club").await;
    kim.wait_online("Book club", 1).await;

    kim.send(Command::TalkStart(club.clone()));
    let warning = kim.wait(|e| matches!(e, Event::Warning(_))).await;
    let Event::Warning(text) = warning else {
        unreachable!()
    };
    assert!(
        text.contains("sam@example.org") && text.contains("not verified"),
        "{text}"
    );
    // Told once: the next press talks.
    kim.send(Command::TalkStart(club.clone()));
    kim.wait(|e| *e == talking(true, &club)).await;
    kim.send(Command::TalkStop);
}

#[tokio::test(flavor = "multi_thread")]
async fn settings_are_kept_in_the_vault_and_come_back() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let login = || Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: None,
        key_store: Some(store.clone()),
        keep_trying: false,
    };
    let mut kim = Client::start_with(login());
    kim.wait_logged_in().await;
    let lobby = Target::Channel("Lobby".into());
    kim.send(Command::CreateChannel("Lobby".into()));
    kim.wait(|e| *e == Event::Secured(lobby.clone())).await;
    kim.send(Command::SetDisplayName("Kim Lee".into()));
    kim.send(Command::SetMuted(lobby.clone(), true));
    kim.send(Command::SetReadAloud(lobby.clone(), Some(false)));
    channel_row(&mut kim, "Lobby", |c| {
        c.muted && c.read_aloud == Some(false)
    })
    .await;
    // Quitting waits for the vault to be saved.
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;

    let mut kim = Client::start_with(login());
    kim.wait_all(&[
        &|e| *e == Event::OwnProfile {
            display_name: "Kim Lee".into(),
        },
        &|e| {
            matches!(e, Event::Lists { channels, .. }
                if channels.iter().any(|c| c.name == "Lobby" && c.muted && c.read_aloud == Some(false)))
        },
    ])
    .await;
    // Back to following the app's setting.
    kim.send(Command::SetReadAloud(lobby.clone(), None));
    kim.send(Command::SetMuted(lobby, false));
    channel_row(&mut kim, "Lobby", |c| !c.muted && c.read_aloud.is_none()).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_muted_contact_makes_no_sound() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let to_kim = Target::Contact("Kim".into());
    sam.send(Command::SetMuted(to_kim.clone(), true));
    contact_row(&mut sam, "Kim", |c| c.muted).await;
    kim.send(Command::SendMessage {
        to: Target::Contact("Sam".into()),
        text: "quiet please".into(),
        reply_to: None,
    });
    sam.wait(|e| matches!(e, Event::Item { live: true, .. }) && text_of(e).is_some())
        .await;
    kim.send(Command::Nudge(Target::Contact("Sam".into())));
    kim.send(Command::SendMessage {
        to: Target::Contact("Sam".into()),
        text: "after the nudge".into(),
        reply_to: None,
    });
    // Kept, but no tone and nothing said.
    sam.wait(|e| {
        assert!(
            !matches!(e, Event::Say(t) if t.contains("nudged you")),
            "a muted nudge was spoken"
        );
        assert!(
            !matches!(e, Event::Nudged { .. }),
            "a muted nudge was shown"
        );
        text_of(e).as_deref() == Some("after the nudge")
    })
    .await;
    let played = sam.played();
    assert!(
        !played
            .iter()
            .any(|p| p == "tone Message" || p == "tone Nudge"),
        "{played:?}"
    );
}

/// A session's event that says the connection is back.
fn is_resumed(e: &Event) -> bool {
    matches!(e, Event::Connected { resumed: true, .. })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_carries_on_when_the_server_comes_back() {
    // Over the WebSocket, where a server that is gone shows at once: QUIC
    // takes its idle time to tell.
    let mut server = start_server_with("example.org", false, false).await;
    let dir = tempfile::tempdir().unwrap();
    // Neither asked to stay logged in: the login to come back with is
    // kept in memory only.
    let mut kim = Client::with_keys(&server, "Kim", &dir.path().join("kim.db")).await;
    let mut sam = Client::with_keys(&server, "Sam", &dir.path().join("sam.db")).await;
    let lobby = share_channel(&mut kim, &mut sam, "Lobby").await;

    // The server goes without a word, as in a crash or a power cut.
    server.kill();
    for client in [&mut kim, &mut sam] {
        client.wait(|e| *e == Event::Reconnecting).await;
        client.wait_say(engine::CONNECTION_LOST).await;
    }
    // Meanwhile talking is refused at once, out loud.
    kim.send(Command::TalkStart(lobby.clone()));
    assert_eq!(kim.wait(is_talking).await, talking(false, &lobby));
    kim.wait_say(engine::NOT_CONNECTED).await;
    // Long enough for more than one try.
    tokio::time::sleep(Duration::from_millis(2500)).await;

    server.start_again().await;
    for client in [&mut kim, &mut sam] {
        // Said once, however many tries it took; never a login to save.
        client
            .wait(|e| {
                assert!(
                    !matches!(e, Event::Say(t) if t == engine::CONNECTION_LOST),
                    "the lost connection was said again"
                );
                assert!(!matches!(e, Event::Reconnecting), "said again: {e:?}");
                assert!(!matches!(e, Event::DeviceToken(_)), "a login to save");
                assert!(!matches!(e, Event::Closed(_)), "the session ended: {e:?}");
                matches!(e, Event::Say(t) if t == engine::RECONNECTED)
            })
            .await;
        client.wait(is_resumed).await;
    }
    assert!(kim.played().iter().any(|p| p == "tone ConnectionLost"));

    // The channel is joined again and its keys still fit: talk works.
    kim.wait_online("Lobby", 1).await;
    sam.wait_online("Lobby", 1).await;
    let before = sam.played().len();
    kim.send(Command::TalkStart(lobby.clone()));
    sam.wait_say("Kim talking in Lobby").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    let heard = sam.played()[before..].to_vec();
    for frame in ["frame 1", "frame 2", "frame 3"] {
        assert!(heard.iter().any(|p| p == frame), "{heard:?}");
    }
    // And the other way.
    sam.send(Command::TalkStart(lobby));
    kim.wait_say("Sam talking in Lobby").await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn a_server_stopped_on_purpose_is_waited_for() {
    let mut server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut kim = Client::with_keys(&server, "Kim", &dir.path().join("kim.db")).await;
    kim.send(Command::TalkStart(echo()));
    kim.wait(|e| *e == talking(true, &echo())).await;

    // The server says it is restarting, ends the turn and closes.
    server.stop();
    kim.wait(|e| *e == talking(false, &echo())).await;
    kim.wait(|e| *e == Event::Reconnecting).await;
    let lost = std::time::Instant::now();
    server.start_again().await;
    kim.wait(is_resumed).await;
    // Not before the second the server said it would take, and the first
    // pause after it.
    assert!(
        lost.elapsed() >= Duration::from_secs(2),
        "{:?}",
        lost.elapsed()
    );
    kim.send(Command::TalkStart(echo()));
    kim.wait(|e| *e == talking(true, &echo())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_ended_meanwhile_is_not_tried_again() {
    let mut server = start_server_with("example.org", false, false).await;
    let dir = tempfile::tempdir().unwrap();
    let mut kim = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Test desktop".into()),
        key_store: Some(dir.path().join("kim.db")),
        keep_trying: false,
    });
    kim.wait_logged_in().await;

    // While the server is down, the account's devices are logged out.
    server.kill();
    kim.wait(|e| *e == Event::Reconnecting).await;
    server.run(&["user", "logout", "Kim", "--everywhere"], "");
    server.start_again().await;

    // The kept login is refused for good: back to the login page, with
    // the saved login to be forgotten, and no more tries.
    kim.wait(|e| *e == Event::LoginRefused(Refusal::Invalid))
        .await;
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(dir.path().join("kim.db").exists(), "the keys stay");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_kept_for_the_session_only_ends_with_it() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut kim = Client::with_keys(&server, "Kim", &dir.path().join("kim.db")).await;
    let mut other = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Laptop".into()),
        key_store: None,
        keep_trying: false,
    });
    other.wait_logged_in().await;
    // While it is open, it is listed, and says what it is.
    other.send(Command::Send(ClientMessage::ListDevices));
    let Event::Devices(devices) = other
        .wait(|e| matches!(e, Event::Devices(d) if d.len() == 2))
        .await
    else {
        unreachable!()
    };
    assert!(
        devices
            .iter()
            .any(|d| d.name.ends_with("(until it closes)")),
        "{devices:?}"
    );

    // Closing the app gives the login back; the keys stay.
    kim.send(Command::Quit);
    kim.wait(|e| matches!(e, Event::Closed(_))).await;
    assert!(dir.path().join("kim.db").exists());
    for _ in 0..50 {
        other.send(Command::Send(ClientMessage::ListDevices));
        let Event::Devices(devices) = other.wait(|e| matches!(e, Event::Devices(_))).await else {
            unreachable!()
        };
        if devices.len() == 1 {
            assert_eq!(devices[0].name, "Laptop");
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("the session's login was still listed after it closed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fault_in_the_engine_is_said_and_the_session_carries_on() {
    let server = start_server().await;
    let dir = tempfile::tempdir().unwrap();
    let mut kim = Client::start_faulty(
        Login {
            server: server.to_string(),
            username: "Kim".into(),
            secret: Secret::Password(PASSWORD.into()),
            remember_as: None,
            key_store: Some(dir.path().join("kim.db")),
            keep_trying: false,
        },
        true,
    );
    kim.wait_logged_in().await;

    // The engine panics when the turn starts.
    kim.send(Command::TalkStart(echo()));
    kim.wait(|e| *e == Event::Reconnecting).await;
    kim.wait_say(engine::ENGINE_STOPPED).await;
    kim.wait_say(engine::RECONNECTED).await;
    kim.wait(is_resumed).await;

    // And works after.
    kim.send(Command::TalkStart(echo()));
    kim.wait(|e| *e == talking(true, &echo())).await;
    kim.send(Command::TalkStop);
    kim.wait(|e| *e == talking(false, &echo())).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn asked_to_keep_trying_a_first_connection_waits_for_the_server() {
    let mut server = start_server().await;
    server.kill();
    let dir = tempfile::tempdir().unwrap();
    // As Heimdall in the background starts: perhaps before the network.
    let mut kim = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Test (background)".into()),
        key_store: Some(dir.path().join("kim.db")),
        keep_trying: true,
    });
    kim.wait(|e| *e == Event::Reconnecting).await;
    server.start_again().await;
    // A try that came just before the server was back waits its backoff,
    // with jitter, before the next.
    kim.wait_up_to(Duration::from_secs(20), |e| {
        assert!(!matches!(e, Event::Closed(_)), "gave up: {e:?}");
        matches!(e, Event::Connected { resumed: false, .. })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bot_shows_as_one_once_an_admin_approves_it() {
    let server = start_server().await;
    let mut root = Client::logged_in(&server, "Root").await;
    let dir = tempfile::tempdir().unwrap();
    let store = dir.path().join("kim.db");
    let mut kim = Client::with_keys(&server, "Kim", &store).await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;

    // Sam's program asks, saying what it does; Root reads that.
    sam.send(Command::AskBot(Some(
        "A bridge to the weather radio.".into(),
    )));
    sam.wait(|e| {
        *e == Event::OwnBot {
            bot: false,
            pending: true,
        }
    })
    .await;
    root.wait(|e| {
        matches!(e, Event::Admin { bots, .. }
            if bots.iter().any(|b| b.name == "Sam" && b.about == "A bridge to the weather radio."))
    })
    .await;
    root.send(Command::Send(ClientMessage::Admin(
        heimdall_proto::AdminRequest::ApproveBot { name: "Sam".into() },
    )));
    sam.wait(|e| {
        *e == Event::OwnBot {
            bot: true,
            pending: false,
        }
    })
    .await;

    // Kim's lists say so when Kim next looks Sam up: here, logging in.
    drop(kim);
    let mut kim = Client::with_keys(&server, "Kim", &store).await;
    kim.wait_lists(|_, contacts| contacts.iter().any(|c| c.name == "Sam" && c.bot))
        .await;
    kim.send(Command::WhoCanHear(Target::Contact("Sam".into())));
    kim.wait(|e| {
        matches!(e, Event::Audience { hearers, .. }
            if hearers.iter().any(|h| h.bot && h.line().contains(", bot")))
    })
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn reactions_reach_the_sender_and_can_be_taken_back() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let to_sam = Target::Contact("Sam".into());
    let to_kim = Target::Contact("Kim".into());

    kim.send(Command::SendMessage {
        to: to_sam.clone(),
        text: "on my way :smile:".into(),
        reply_to: None,
    });
    let Event::Item { item, .. } = sam
        .wait(|e| matches!(e, Event::Item { live: true, .. }) && text_of(e).is_some())
        .await
    else {
        unreachable!()
    };
    // A desktop notification is offered, with the short code an emoji.
    sam.wait(|e| {
        *e == Event::Notify {
            title: "Kim".into(),
            body: "on my way 😄".into(),
        }
    })
    .await;

    // Sam reacts; Kim hears it, and Kim's item carries it.
    sam.send(Command::React {
        conversation: to_kim.clone(),
        id: item.id,
        emoji: ":thumbsup:".into(),
        on: true,
    });
    let Event::Item { item: own, .. } = sam
        .wait(|e| matches!(e, Event::Item { item, .. } if !item.reactions.is_empty()))
        .await
    else {
        unreachable!()
    };
    assert!(own.reactions[0].own);
    assert_eq!(own.reactions[0].name, "You");
    kim.wait_say("Sam reacted 👍 to your message: on my way 😄")
        .await;
    kim.wait(|e| matches!(e, Event::Notify { title, .. } if title == "Sam reacted 👍"))
        .await;
    // With a sound of its own, after the notification is offered.
    assert!(kim.played().iter().any(|p| p == "tone Reaction"));
    let Event::Item { item: theirs, .. } = kim
        .wait(|e| matches!(e, Event::Item { item, .. } if !item.reactions.is_empty()))
        .await
    else {
        unreachable!()
    };
    assert_eq!(theirs.reactions[0].from, "sam@example.org");
    assert!(
        theirs
            .line()
            .ends_with("on my way 😄. Reactions: 👍 from Sam"),
        "{}",
        theirs.line()
    );

    // Taken back: gone on both sides.
    sam.send(Command::React {
        conversation: to_kim,
        id: item.id,
        emoji: "👍".into(),
        on: false,
    });
    kim.wait(|e| matches!(e, Event::Item { item, .. } if item.id == theirs.id && item.reactions.is_empty()))
        .await;
    kim.send(Command::History(to_sam));
    let Event::History { items, .. } = kim.wait(|e| matches!(e, Event::History { .. })).await
    else {
        unreachable!()
    };
    assert!(items.iter().all(|i| i.reactions.is_empty()));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_idle_device_shows_away_unless_another_is_in_use() {
    use heimdall_proto::Availability::{Available, Away, Busy};
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut laptop = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut laptop).await;
    let sam_is = async |kim: &mut Client, want: heimdall_proto::Availability| {
        kim.wait_lists(|_, contacts| {
            contacts
                .iter()
                .any(|c| c.name == "Sam" && c.online && c.status.availability == want)
        })
        .await;
    };
    sam_is(&mut kim, Available).await;

    // Sam's laptop goes idle: Sam shows away.
    laptop.send(Command::SetIdle(true));
    sam_is(&mut kim, Away).await;

    // Sam's phone comes, in use: Sam shows available again.
    let mut phone = Client::start(&server, "Sam", PASSWORD);
    let Event::NeedsLink { code } = phone.wait(|e| matches!(e, Event::NeedsLink { .. })).await
    else {
        unreachable!()
    };
    laptop.wait(|e| *e == Event::LinkRequested).await;
    laptop.send(Command::LinkDevice(code));
    phone.wait(|e| *e == Event::Linked).await;
    sam_is(&mut kim, Available).await;

    // The phone goes: only the idle laptop is left.
    phone.send(Command::Quit);
    phone.wait(|e| matches!(e, Event::Closed(_))).await;
    sam_is(&mut kim, Away).await;

    // Busy is never turned into away.
    laptop.send(Command::SetStatus(Status {
        availability: Busy,
        message: String::new(),
    }));
    sam_is(&mut kim, Busy).await;

    // In use again, and available: available.
    laptop.send(Command::SetStatus(Status::default()));
    laptop.send(Command::SetIdle(false));
    sam_is(&mut kim, Available).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_phone_asks_for_pushes_and_watches_its_rooms_without_a_word() {
    let server =
        start_server_configured("example.org", false, false, "[push]\nenabled = true\n").await;
    let mut kim = Client::start_with(Login {
        server: server.to_string(),
        username: "Kim".into(),
        secret: Secret::Password(PASSWORD.into()),
        remember_as: Some("Phone".into()),
        key_store: None,
        keep_trying: false,
    });
    // Before logging in, as a phone does on starting. The key is P-256's
    // generator point: any valid public key does.
    let p256dh = hex::decode(
        "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5",
    )
    .unwrap();
    kim.send(Command::PushSubscribe(engine::PushTarget {
        endpoint: "https://push.example.net/up/kim".into(),
        p256dh: heimdall_proto::to_b64(&p256dh),
        auth: heimdall_proto::to_b64(&[9; 16]),
    }));
    let Event::PushKey(key) = kim.wait(|e| matches!(e, Event::PushKey(_))).await else {
        unreachable!()
    };
    assert!(key.is_some(), "the test server sends pushes");
    kim.wait(|e| matches!(e, Event::Connected { .. })).await;

    // A contact's room is watched as it opens.
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    sam.send(Command::SendMessage {
        to: Target::Contact("Kim".into()),
        text: "one".into(),
        reply_to: None,
    });
    kim.wait(|e| matches!(e, Event::Notify { body, .. } if body == "one"))
        .await;

    // And no more.
    kim.send(Command::PushUnsubscribe);
    sam.send(Command::SendMessage {
        to: Target::Contact("Kim".into()),
        text: "two".into(),
        reply_to: None,
    });
    kim.wait(|e| matches!(e, Event::Notify { body, .. } if body == "two"))
        .await;
    let said = kim
        .earlier()
        .iter()
        .filter(|e| e.starts_with("Say("))
        .map(|e| e.to_lowercase())
        .collect::<Vec<_>>()
        .join("\n");
    // Only turning them off is said.
    assert!(
        said.matches("push").count() == 1
            && said.contains("push notifications are off on this device")
            && !said.contains("error"),
        "nothing else said about pushes: {said}"
    );
}
