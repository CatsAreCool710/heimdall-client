//! The owners' Server settings dialog: what they change from the app.
//! The rest (the server's domain, addresses, storage, limits) is set in
//! its config file, on the server itself.

use heimdall_proto::{ChannelMakers, ServerSettings, SettingsChange, SignupMode};
use wxdragon::prelude::*;

use crate::account::{button_row, cancel_button, field, finish};

const SIGNUPS: [(SignupMode, &str); 3] = [
    (
        SignupMode::Closed,
        "Closed: only admins create accounts (invites still work)",
    ),
    (
        SignupMode::Approval,
        "By approval: anyone can ask, an admin approves",
    ),
    (SignupMode::Open, "Open: anyone can sign up"),
];

/// Who may make a kind of channel, as the choices read.
const MAKERS: [(ChannelMakers, &str); 3] = [
    (ChannelMakers::Everyone, "Everyone"),
    (
        ChannelMakers::Staff,
        "The server's staff: moderators, admins and owners",
    ),
    (ChannelMakers::Nobody, "Nobody"),
];

/// Longest turn choices, in seconds.
const TURNS: [u32; 8] = [15, 30, 60, 90, 120, 180, 300, 600];

/// A label, then its control, made in that order: screen readers name a
/// control by the text made just before it, so making the control first
/// gave each one the label of the field before.
fn labelled<W: WxWidget>(
    dialog: &Dialog,
    sizer: &BoxSizer,
    label: &str,
    make: impl FnOnce(&Dialog) -> W,
) -> W {
    let gap = dialog.from_dip_int(crate::GAP);
    let text = StaticText::builder(dialog).with_label(label).build();
    sizer.add(
        &text,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let control = make(dialog);
    sizer.add(&control, 0, SizerFlag::Expand | SizerFlag::All, gap);
    control
}

fn number(
    dialog: &Dialog,
    sizer: &BoxSizer,
    label: &str,
    value: u32,
    min: u32,
    max: u32,
) -> SpinCtrl {
    labelled(dialog, sizer, label, |d| {
        SpinCtrl::builder(d)
            .with_range(min as i32, max as i32)
            .with_initial_value(value.clamp(min, max) as i32)
            .build()
    })
}

/// Asks for the server's settings, starting from `now`; what changed, or
/// `None` if cancelled or nothing did.
pub fn ask(parent: &Frame, now: &ServerSettings) -> Option<SettingsChange> {
    let dialog = Dialog::builder(parent, "Server settings").build();
    let gap = dialog.from_dip_int(crate::GAP);
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let name = field(
        &dialog,
        &sizer,
        "Server &name, shown when people log in (empty for none)",
        TextCtrlStyle::empty(),
    );
    name.set_value(now.name.as_deref().unwrap_or_default());
    let signups = labelled(&dialog, &sizer, "Who can &sign up", |d| {
        Choice::builder(d)
            .with_choices(SIGNUPS.iter().map(|(_, l)| l.to_string()).collect())
            .with_selection(
                SIGNUPS
                    .iter()
                    .position(|(m, _)| *m == now.signups)
                    .map(|i| i as u32),
            )
            .build()
    });
    let mut turns = TURNS.to_vec();
    if !turns.contains(&now.talk_seconds) {
        turns.push(now.talk_seconds);
        turns.sort_unstable();
    }
    let turn = labelled(
        &dialog,
        &sizer,
        "Talk time &limit (channels can set a shorter one)",
        |d| {
            Choice::builder(d)
                .with_choices(
                    turns
                        .iter()
                        .map(|s| heimdall_proto::duration_words(*s))
                        .collect(),
                )
                .with_selection(
                    turns
                        .iter()
                        .position(|s| *s == now.talk_seconds)
                        .map(|i| i as u32),
                )
                .build()
        },
    );
    let h = now.history;
    let text_days = number(
        &dialog,
        &sizer,
        "Days &text messages are kept",
        h.text_days,
        0,
        heimdall_proto::MOST_TEXT_DAYS,
    );
    let text_count = number(
        &dialog,
        &sizer,
        "Maximum text messages per &conversation",
        h.text_count,
        0,
        heimdall_proto::MOST_TEXT_COUNT,
    );
    let voice_hours = number(
        &dialog,
        &sizer,
        "Hours &voice messages are kept",
        h.voice_hours,
        0,
        heimdall_proto::MOST_VOICE_HOURS,
    );
    let voice_count = number(
        &dialog,
        &sizer,
        "Maximum voice messa&ges per conversation",
        h.voice_count,
        0,
        heimdall_proto::MOST_VOICE_COUNT,
    );
    let members = CheckBox::builder(&dialog)
        .with_label("Any &member can create invites")
        .build();
    members.set_value(now.invites.members);
    sizer.add(&members, 0, SizerFlag::All, gap);
    let invite_days = number(
        &dialog,
        &sizer,
        "&Days an invite lasts",
        now.invites.days,
        1,
        heimdall_proto::MAX_INVITE_DAYS,
    );
    let per_member = number(
        &dialog,
        &sizer,
        "Unused &invites per member, at most",
        now.invites.per_member,
        0,
        1000,
    );
    let announcement_days = number(
        &dialog,
        &sizer,
        "Days &announcements are kept for offline people",
        now.announcement_days,
        1,
        365,
    );
    let rules = &now.channels;
    let makers = |label: &str, now: ChannelMakers| {
        labelled(&dialog, &sizer, label, |d| {
            Choice::builder(d)
                .with_choices(MAKERS.iter().map(|(_, l)| l.to_string()).collect())
                .with_selection(MAKERS.iter().position(|(m, _)| *m == now).map(|i| i as u32))
                .build()
        })
    };
    let public = makers("Who can create &public channels", rules.public);
    let private = makers("Who can create invite-&only channels", rules.private);
    let per_account = number(
        &dialog,
        &sizer,
        "Most c&hannels one account can create (0 for no limit; staff have none)",
        rules.per_account,
        0,
        heimdall_proto::MOST_CHANNEL_LIMIT,
    );
    let per_channel = number(
        &dialog,
        &sizer,
        "Most mem&bers per channel (0 for no limit)",
        rules.members,
        0,
        heimdall_proto::MOST_CHANNEL_LIMIT,
    );
    let auto_join = labelled(
        &dialog,
        &sizer,
        "Channels everyone &joins, one per line (optional; each joins once and can leave)",
        |d| {
            TextCtrl::builder(d)
                .with_style(TextCtrlStyle::MultiLine)
                .with_size(d.from_dip(Size::new(-1, 60)))
                .build()
        },
    );
    auto_join.set_value(&crate::staff::channel_names_text(&rules.auto_join));
    let row = button_row(&dialog, &sizer);
    let save = Button::builder(&dialog)
        .with_id(ID_OK)
        .with_label("Save")
        .build();
    row.add(&save, 0, SizerFlag::All, gap / 2);
    save.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    name.set_focus();
    let at = |c: &Choice| c.get_selection().map_or(0, |i| i as usize);
    let changed = |was: u32, now: u32| (was != now).then_some(now);
    let spun = |s: &SpinCtrl| s.value().max(0) as u32;
    let made = loop {
        if dialog.show_modal() != ID_OK {
            break None;
        }
        let typed = name.get_value();
        let named = match heimdall_proto::server_name(&typed) {
            Ok(n) => n,
            Err(problem) => {
                tell(&dialog, &problem);
                name.set_focus();
                continue;
            }
        };
        let change = SettingsChange {
            name: (named != now.name).then(|| named.unwrap_or_default()),
            signups: SIGNUPS
                .get(at(&signups))
                .map(|(m, _)| *m)
                .filter(|m| *m != now.signups),
            talk_seconds: turns
                .get(at(&turn))
                .copied()
                .filter(|s| *s != now.talk_seconds),
            text_days: changed(h.text_days, spun(&text_days)),
            text_count: changed(h.text_count, spun(&text_count)),
            voice_hours: changed(h.voice_hours, spun(&voice_hours)),
            voice_count: changed(h.voice_count, spun(&voice_count)),
            members_invite: (members.get_value() != now.invites.members)
                .then(|| members.get_value()),
            invite_days: changed(now.invites.days, spun(&invite_days)),
            invites_per_member: changed(now.invites.per_member, spun(&per_member)),
            announcement_days: changed(now.announcement_days, spun(&announcement_days)),
            public_channels: MAKERS
                .get(at(&public))
                .map(|(m, _)| *m)
                .filter(|m| *m != rules.public),
            private_channels: MAKERS
                .get(at(&private))
                .map(|(m, _)| *m)
                .filter(|m| *m != rules.private),
            channels_per_account: changed(rules.per_account, spun(&per_account)),
            members_per_channel: changed(rules.members, spun(&per_channel)),
            auto_join: Some(crate::staff::channel_names(&auto_join.get_value()))
                .filter(|names| *names != rules.auto_join),
        };
        let next = match now.changed(&change) {
            Ok(next) => next,
            Err(problem) => {
                let mut said = problem.clone();
                if let Some(first) = said.get(..1) {
                    said.replace_range(..1, &first.to_uppercase());
                }
                tell(&dialog, &format!("{said}."));
                continue;
            }
        };
        if next == *now {
            break None;
        }
        let less = |a: u32, b: u32| b < a;
        let nh = next.history;
        if (less(h.text_days, nh.text_days)
            || less(h.text_count, nh.text_count)
            || less(h.voice_hours, nh.voice_hours)
            || less(h.voice_count, nh.voice_count))
            && MessageDialog::builder(
                &dialog,
                "Keeping less history deletes what is older or over the new limits from the server, for everyone, within a minute. Save?",
                "Server settings",
            )
            .with_style(MessageDialogStyle::YesNo | MessageDialogStyle::NoDefault)
            .build()
            .show_modal()
                != ID_YES
        {
            continue;
        }
        break Some(change);
    };
    dialog.destroy();
    made
}

fn tell(dialog: &Dialog, text: &str) {
    MessageDialog::builder(dialog, text, "Server settings")
        .with_style(MessageDialogStyle::OK)
        .build()
        .show_modal();
}
