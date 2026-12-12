//! The New channel dialog: its name, who can join, and how it starts.

use heimdall_core::engine::{Moderate, NewChannel};
use wxdragon::prelude::*;

use crate::account::{button_row, cancel_button, field, finish};

/// Longest turn choices, in seconds; 0 follows the server's limit.
const TURNS: [(&str, u32); 6] = [
    ("The server's limit", 0),
    ("15 seconds", 15),
    ("30 seconds", 30),
    ("1 minute", 60),
    ("2 minutes", 120),
    ("5 minutes", 300),
];

/// A label, then its choice, so screen readers pair them.
fn choice(dialog: &Dialog, sizer: &BoxSizer, label: &str, choices: &[&str]) -> Choice {
    let gap = dialog.from_dip_int(crate::GAP);
    let text = StaticText::builder(dialog).with_label(label).build();
    sizer.add(
        &text,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        gap,
    );
    let control = Choice::builder(dialog)
        .with_choices(choices.iter().map(|c| c.to_string()).collect())
        .with_selection(Some(0))
        .build();
    sizer.add(&control, 0, SizerFlag::Expand | SizerFlag::All, gap);
    control
}

/// Asks how the new channel is to be. `contacts` are those it can invite
/// straight away. `None` if cancelled.
pub fn ask(parent: &Frame, contacts: &[String]) -> Option<NewChannel> {
    let dialog = Dialog::builder(parent, "New channel").build();
    let gap = dialog.from_dip_int(crate::GAP);
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let name = field(&dialog, &sizer, "&Name", TextCtrlStyle::empty());
    let who = choice(
        &dialog,
        &sizer,
        "&Who can join",
        &[
            "Anyone on the server: they find it by its name",
            "Only people with an invite: the server does not know its name",
        ],
    );
    // Invite-only to start with: a channel is public only when chosen.
    who.set_selection(1);
    let turns: Vec<&str> = TURNS.iter().map(|(l, _)| *l).collect();
    let turn = choice(&dialog, &sizer, "&Talk time limit", &turns);
    let presets = crate::retention_presets();
    let mut kept: Vec<&str> = vec!["The server's default"];
    kept.extend(presets.iter().map(|(l, _)| *l));
    let history = choice(
        &dialog,
        &sizer,
        "&History kept on the server for offline members",
        &kept,
    );
    let welcome = field(
        &dialog,
        &sizer,
        "Welcome &message for people who join, if any",
        TextCtrlStyle::empty(),
    );
    let invite = (!contacts.is_empty()).then(|| {
        let text = StaticText::builder(&dialog)
            .with_label("&Invite these contacts")
            .build();
        sizer.add(
            &text,
            0,
            SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
            gap,
        );
        let list = CheckListBox::builder(&dialog).build();
        for c in contacts {
            list.append(c);
        }
        sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, gap);
        list
    });
    let row = button_row(&dialog, &sizer);
    let create = Button::builder(&dialog)
        .with_id(ID_OK)
        .with_label("&Create")
        .build();
    row.add(&create, 0, SizerFlag::All, gap / 2);
    create.set_default();
    cancel_button(&dialog, &row, "Cancel");
    finish(&dialog, sizer);
    name.set_focus();
    let made = loop {
        if dialog.show_modal() != ID_OK {
            break None;
        }
        let chosen = name.get_value().trim().to_string();
        if chosen.is_empty() {
            MessageDialog::builder(&dialog, "Give the channel a name.", "New channel")
                .with_style(MessageDialogStyle::OK)
                .build()
                .show_modal();
            name.set_focus();
            continue;
        }
        let mut rules = Vec::new();
        let at = |c: &Choice| c.get_selection().map_or(0, |i| i as usize);
        if let Some((_, seconds)) = TURNS.get(at(&turn)).filter(|(_, s)| *s != 0) {
            rules.push(Moderate::TalkLimit(*seconds));
        }
        if let Some((_, r)) = at(&history).checked_sub(1).and_then(|i| presets.get(i)) {
            rules.push(Moderate::History(*r));
        }
        let text = welcome.get_value().trim().to_string();
        if !text.is_empty() {
            rules.push(Moderate::Welcome(text));
        }
        let invite = invite
            .as_ref()
            .map(|list| {
                (0..list.get_count())
                    .filter(|&i| list.is_checked(i))
                    .filter_map(|i| list.get_string(i as usize))
                    .collect()
            })
            .unwrap_or_default();
        break Some(NewChannel {
            name: chosen,
            invite_only: at(&who) == 1,
            rules,
            invite,
        });
    };
    dialog.destroy();
    made
}
