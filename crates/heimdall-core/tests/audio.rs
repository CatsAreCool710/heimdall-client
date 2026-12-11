//! Voice mute, deafening and this computer's own volumes. Deafening and
//! the volumes are this computer's, shared by every session in the
//! process, so these run in their own process, one test at a time: a
//! deafened session would leave the others hearing nothing.

mod common;

use std::time::Duration;

use common::*;
use heimdall_core::engine::{Command, Event};
use heimdall_proto::Target;

/// Held by each test, so one test's deafening or volumes are not another's.
static ONE_AT_A_TIME: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test(flavor = "multi_thread")]
async fn muted_voices_and_deafening_are_not_heard() {
    let _turn = ONE_AT_A_TIME.lock().await;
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

#[tokio::test(flavor = "multi_thread")]
async fn this_computer_s_own_volume_counts_over_the_account_s() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut kim, &mut sam).await;
    let kim_here = Target::Contact("Kim".into());
    let kim_local_is = |want: Option<u16>| {
        move |_: &[heimdall_proto::ChannelInfo], contacts: &[heimdall_proto::ContactInfo]| {
            contacts
                .iter()
                .any(|c| c.name == "Kim" && c.local_volume == want)
        }
    };

    // The account says 150%, this computer 50%: 50% plays.
    sam.send(Command::SetVolume(kim_here.clone(), 150));
    sam.wait_say("volume 150%").await;
    sam.send(Command::SetLocalVolume(kim_here.clone(), Some(50)));
    sam.wait_say("Kim: volume 50% on this computer, whatever your account says (150%).")
        .await;
    sam.wait_lists(kim_local_is(Some(50))).await;
    let turn = |kim: &mut Client| {
        kim.send(Command::TalkStart(Target::Contact("Sam".into())));
    };
    turn(&mut kim);
    kim.wait(is_talking).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    kim.send(Command::TalkStop);
    sam.wait_say("Kim done").await;
    assert!(
        sam.played().iter().any(|p| p == "gain 0.5"),
        "{:?}",
        sam.played()
    );

    // Following the account again: 150%.
    sam.send(Command::SetLocalVolume(kim_here, None));
    sam.wait_say("Kim: volume as your account says, 150%.")
        .await;
    sam.wait_lists(kim_local_is(None)).await;
    turn(&mut kim);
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
async fn your_other_device_says_your_turn_but_does_not_play_it() {
    let _turn = ONE_AT_A_TIME.lock().await;
    let server = start_server().await;
    let mut laptop = Client::logged_in(&server, "Kim").await;
    let mut sam = Client::logged_in(&server, "Sam").await;
    befriend(&mut laptop, &mut sam).await;
    let general = share_channel(&mut laptop, &mut sam, "General").await;
    let mut phone = Client::start(&server, "Kim", PASSWORD);
    let Event::NeedsLink { code } = phone.wait(|e| matches!(e, Event::NeedsLink { .. })).await
    else {
        unreachable!()
    };
    laptop.wait(|e| *e == Event::LinkRequested).await;
    laptop.send(Command::LinkDevice(code));
    phone.wait(|e| *e == Event::Linked).await;
    phone.wait(|e| *e == Event::Secured(general.clone())).await;
    phone.wait_online("General", 1).await;
    let frames = |c: &Client| c.played().iter().filter(|p| p.starts_with("frame")).count();
    let talk = async |laptop: &mut Client| {
        laptop.send(Command::TalkStart(general.clone()));
        laptop.wait(is_talking).await;
        tokio::time::sleep(Duration::from_millis(600)).await;
        laptop.send(Command::TalkStop);
        laptop.wait(is_talking).await;
        tokio::time::sleep(Duration::from_millis(800)).await;
    };

    // At first: the phone says it, and does not play it; Sam hears it.
    talk(&mut laptop).await;
    phone
        .wait_say("You're talking in General from another device.")
        .await;
    assert_eq!(frames(&phone), 0, "{:?}", phone.played());
    assert!(frames(&sam) > 0, "{:?}", sam.played());

    // Hearing yourself on: the phone plays it.
    heimdall_core::audio_settings::update(|s| s.hear_yourself = true).unwrap();
    talk(&mut laptop).await;
    phone.wait_say("Kim talking in General.").await;
    let heard = frames(&phone);
    heimdall_core::audio_settings::update(|s| s.hear_yourself = false).unwrap();
    assert!(heard > 0, "{:?}", phone.played());
}

#[tokio::test(flavor = "multi_thread")]
async fn other_voices_are_lowered_or_silent_while_you_talk() {
    use heimdall_core::audio_settings::{Duplex, WhileTalking};
    let _turn = ONE_AT_A_TIME.lock().await;
    let server = start_server().await;
    let mut kim = Client::logged_in(&server, "Kim").await;
    let echo = Target::Contact("Echo".into());
    let ducks = |c: &Client| {
        c.played()
            .into_iter()
            .filter(|p| p.starts_with("duck"))
            .collect::<Vec<_>>()
    };
    let talk = async |kim: &mut Client| {
        kim.send(Command::TalkStart(echo.clone()));
        kim.wait(is_talking).await;
        kim.send(Command::TalkStop);
        kim.wait(is_talking).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
    };

    // Quieter at first, and back as usual once the turn is over.
    talk(&mut kim).await;
    assert_eq!(ducks(&kim), ["duck 0.25", "duck off"]);
    for (setting, then) in [(WhileTalking::Silent, "duck 0"), (WhileTalking::Play, "")] {
        heimdall_core::audio_settings::update(|s| s.while_talking = setting).unwrap();
        let before = ducks(&kim).len();
        talk(&mut kim).await;
        let now = ducks(&kim)[before..].to_vec();
        let want: Vec<&str> = [then, "duck off"]
            .into_iter()
            .filter(|d| !d.is_empty())
            .collect();
        assert_eq!(now, want, "{setting:?}");
    }
    heimdall_core::audio_settings::update(|s| s.while_talking = WhileTalking::default()).unwrap();

    // Half duplex: nothing plays while you talk, whatever while-talking
    // says, and all is back once the turn is over.
    heimdall_core::audio_settings::update(|s| s.duplex = Duplex::Half).unwrap();
    let before = kim.played().len();
    talk(&mut kim).await;
    let now: Vec<String> = kim.played()[before..]
        .iter()
        .filter(|p| p.starts_with("duck") || p.starts_with("hush"))
        .cloned()
        .collect();
    assert_eq!(now, ["duck 0", "hush true", "duck off", "hush false"]);
    heimdall_core::audio_settings::update(|s| s.duplex = Duplex::default()).unwrap();
}
