//! Voice mute and deafening. Deafening is this computer's, shared by
//! every session in the process, so these run in their own process: a
//! deafened session would leave the others in `engine.rs` hearing nothing.

mod common;

use std::time::Duration;

use common::*;
use heimdall_core::engine::{Command, Event};
use heimdall_proto::Target;

#[tokio::test(flavor = "multi_thread")]
async fn muted_voices_and_deafening_are_not_heard() {
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let general = share_channel(&mut kim, &mut sam, "General").await;
    let frames = |c: &Client| c.played().iter().filter(|p| p.starts_with("frame")).count();

    // Kim's voice muted: not heard in the channel, and not said.
    sam.send(Command::SetVoiceMuted(Target::Contact("Kim".into()), true));
    sam.wait_say("voice muted").await;
    kim.send(Command::TalkStart(general.clone()));
    kim.wait(is_talking).await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    kim.send(Command::TalkStop);
    kim.wait(is_talking).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(frames(&sam), 0, "{:?}", sam.played());

    // Deafened: said, but not heard.
    sam.send(Command::SetVoiceMuted(Target::Contact("Kim".into()), false));
    sam.wait_say("voice heard").await;
    sam.send(Command::SetDeafened(true));
    sam.wait(|e| matches!(e, Event::Deafened(true))).await;
    kim.send(Command::TalkStart(general.clone()));
    sam.wait_say("Kim talking in General, not heard: you are deafened")
        .await;
    tokio::time::sleep(Duration::from_millis(600)).await;
    kim.send(Command::TalkStop);
    kim.wait(is_talking).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(frames(&sam), 0, "{:?}", sam.played());

    // Back again: heard.
    sam.send(Command::SetDeafened(false));
    sam.wait(|e| matches!(e, Event::Deafened(false))).await;
    kim.send(Command::TalkStart(general));
    sam.wait_say("Kim talking in General").await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    assert!(frames(&sam) > 0, "{:?}", sam.played());
}
