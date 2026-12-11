//! Staff tools: a channel's settings, as far as one's level on its staff
//! allows, and the server's tools for its moderators, admins and owners:
//! reports, channels, blocked channel names and staff. Also reporting
//! someone, which anyone may.

use std::collections::HashSet;

use heimdall_core::commands::{self, Item};
use heimdall_core::engine::{Command, Moderate, ServerChannelAction, StaffMember};
use heimdall_core::history::HistoryItem;
use heimdall_proto::moderation::Level;
use heimdall_proto::{
    AccountInfo, AdminRequest, ClientMessage, Report, ServerChannel, ServerRole, Target,
};
use wxdragon::prelude::*;

use crate::account::{button, button_row, cancel_button, finish, tell, text};
use crate::{App, Shared, ask, choose, confirm, with_app};

/// How wide the staff tools' lists are, in DIPs.
const LIST_WIDTH: i32 = 520;

// ---------------------------------------------------------------------
// Words, without windows.

/// What `level` lets someone do in `channel`, in words.
pub(crate) fn level_words(channel: &str, level: Level) -> String {
    match level {
        Level::Moderator => format!(
            "You are a moderator of {channel}: you can kick people, delete messages and interrupt whoever is talking. Its admins and owners do the rest."
        ),
        Level::Admin => format!(
            "You are an admin of {channel}: you can also ban people, change its settings and choose its moderators. Only its owners choose admins and owners, make it invite-only or public, or delete it."
        ),
        Level::Owner => format!(
            "You are an owner of {channel}: you can do everything, including choosing its admins and owners, making it invite-only or public, and deleting it."
        ),
    }
}

/// The levels someone at `mine` may give, `None` taking someone off the
/// staff: an owner any, an admin only moderator.
pub(crate) fn levels_to_give(mine: Level) -> Vec<Option<Level>> {
    match mine {
        Level::Owner => vec![
            Some(Level::Owner),
            Some(Level::Admin),
            Some(Level::Moderator),
            None,
        ],
        Level::Admin => vec![Some(Level::Moderator), None],
        Level::Moderator => Vec::new(),
    }
}

/// Whether someone at `mine` may change the level of someone at `theirs`.
pub(crate) fn may_change(mine: Level, theirs: Level) -> bool {
    mine == Level::Owner || (mine == Level::Admin && theirs == Level::Moderator)
}

/// A level as a choice reads.
fn level_choice(level: Option<Level>) -> &'static str {
    match level {
        Some(Level::Owner) => "Owner: everything, including deleting the channel",
        Some(Level::Admin) => "Admin: bans, settings and moderators",
        Some(Level::Moderator) => "Moderator: kicks people, deletes messages",
        None => "Not on the staff",
    }
}

/// A row of a channel's staff: "Kim (kim@example.org): owner".
pub(crate) fn staff_row(m: &StaffMember) -> String {
    if m.name == m.address {
        format!("{}: {}", m.address, m.level.name())
    } else {
        format!("{} ({}): {}", m.name, m.address, m.level.name())
    }
}

/// The server roles an owner gives from the app, `None` taking the role:
/// owners are made on the server itself.
pub(crate) const ROLES_TO_GIVE: [Option<ServerRole>; 3] =
    [Some(ServerRole::Moderator), Some(ServerRole::Admin), None];

/// A server role as a choice reads.
fn role_choice(role: Option<ServerRole>) -> &'static str {
    match role {
        Some(ServerRole::Moderator) => {
            "Moderator: reports, the server's channels, blocking someone from one"
        }
        Some(ServerRole::Admin) => {
            "Admin: that, and accounts, sign-ups, bots, announcements and blocked channel names"
        }
        Some(ServerRole::Owner) => "Owner",
        None => "None: not on the server's staff",
    }
}

/// An account as the server's lists show it: "Sam, admin, bot".
pub(crate) fn account_row(a: &AccountInfo) -> String {
    let mut row = a.name.clone();
    if let Some(role) = a.role {
        row += ", ";
        row += role.name();
    }
    if a.bot {
        row += ", bot";
    }
    if a.disabled {
        row += ", disabled";
    }
    row
}

/// What the app says of reports it had not seen: nothing when there are
/// none.
pub(crate) fn new_reports_words(new: usize) -> Option<String> {
    match new {
        0 => None,
        1 => {
            Some("A new report is waiting for the server's moderators: see Admin, Reports.".into())
        }
        n => Some(format!(
            "{n} new reports are waiting for the server's moderators: see Admin, Reports."
        )),
    }
}

/// What to say of sign-ups (`people`) and bots asking to be let in that
/// were not told of before.
pub(crate) fn new_requests_words(people: &[String], bots: &[String]) -> Vec<String> {
    let mut said = Vec::new();
    match people {
        [] => {}
        [one] => said.push(format!(
            "{one} asks for an account: see Admin, Sign-up requests."
        )),
        many => said.push(format!(
            "{} people ask for an account: see Admin, Sign-up requests.",
            many.len()
        )),
    }
    match bots {
        [] => {}
        [one] => said.push(format!(
            "The bot {one} asks to be approved: see Admin, Bot requests."
        )),
        many => said.push(format!(
            "{} bots ask to be approved: see Admin, Bot requests.",
            many.len()
        )),
    }
    said
}

/// The names in a list of channel names, typed one a line or separated
/// by commas, each once.
pub(crate) fn channel_names(typed: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for name in typed.split([',', '\n', '\r']).map(str::trim) {
        if !name.is_empty()
            && !names
                .iter()
                .any(|n| heimdall_proto::channel_key(n) == heimdall_proto::channel_key(name))
        {
            names.push(name.to_string());
        }
    }
    names
}

// ---------------------------------------------------------------------
// Building the dialogs.

/// A label, then its list, made in that order so screen readers name the
/// list by the label.
fn labelled_list(dialog: &Dialog, sizer: &BoxSizer, label: &str, height: i32) -> ListBox {
    let border = dialog.from_dip_int(crate::GAP);
    let label = StaticText::builder(dialog).with_label(label).build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        border,
    );
    let list = ListBox::builder(dialog)
        .with_size(dialog.from_dip(Size::new(LIST_WIDTH, height)))
        .build();
    sizer.add(&list, 1, SizerFlag::Expand | SizerFlag::All, border);
    list
}

/// Puts `rows` in `list`, or `empty` for none, keeping the selection where
/// it was as far as it can.
fn fill(list: &ListBox, rows: &[String], empty: &str) {
    let keep = list.get_selection();
    list.clear();
    if rows.is_empty() {
        list.append(empty);
    }
    for row in rows {
        list.append(row);
    }
    let last = rows.len().max(1) as u32 - 1;
    list.set_selection(keep.unwrap_or(0).min(last), true);
}

/// The row selected in `list`, if it is one of `rows` (not the line saying
/// there are none).
fn picked<'a, T>(list: &ListBox, rows: &'a [T]) -> Option<&'a T> {
    list.get_selection().and_then(|i| rows.get(i as usize))
}

// ---------------------------------------------------------------------
// Reporting.

/// Asks why, and reports `who` to the server's moderators, about what
/// happened in `conversation` if it is known.
pub(crate) fn report_person(app: &Shared, who: &str, conversation: Option<Target>) {
    let frame = app.borrow().w.frame;
    let question =
        format!("Why are you reporting {who}? The server's moderators read it, with who you are.");
    let Some(reason) = ask(&frame, &question, "Report") else {
        return;
    };
    app.borrow().send(Command::Report {
        who: who.to_string(),
        conversation,
        reason,
        quoted: None,
    });
}

/// Asks why, and reports whoever sent `item` of `conversation`, with the
/// item's words copied out as plain text: never the signed message.
pub(crate) fn report_item(app: &Shared, item: &HistoryItem, conversation: Target) {
    let frame = app.borrow().w.frame;
    if item.own {
        app.borrow_mut().say("That one is yours.");
        return;
    }
    let question = format!(
        "Why are you reporting this from {}? Its words are copied into the report as plain text: the moderators see what you copied, which is not proof of what was said.",
        item.name
    );
    let Some(reason) = ask(&frame, &question, "Report") else {
        return;
    };
    app.borrow().send(Command::Report {
        who: item.from.clone(),
        conversation: Some(conversation),
        reason,
        quoted: Some(item.line()),
    });
}

/// Reports someone from the selected conversation: the contact itself, or
/// someone in the channel, asked for.
pub(crate) fn report_from_selection(app: &Shared) {
    let (frame, selected) = {
        let a = app.borrow();
        (a.w.frame, a.selected().cloned())
    };
    match selected {
        Some(Item::Contact(c)) if !heimdall_proto::is_echo(&c.name) => {
            report_person(app, &c.name, Some(Target::Contact(c.name.clone())));
        }
        Some(Item::Channel(c)) => {
            let Some(who) = ask(
                &frame,
                &format!("Who in {} to report? Their name, or name@server.", c.name),
                "Report",
            ) else {
                return;
            };
            report_person(app, &who, Some(Target::Channel(c.name)));
        }
        _ => app.borrow_mut().say("Select a contact or a channel first."),
    }
}

// ---------------------------------------------------------------------
// Channel settings.

/// The Channel settings dialog, while it is open.
#[derive(Clone)]
pub(crate) struct ChannelView {
    channel: String,
    mine: Level,
    summary: TextCtrl,
    list: ListBox,
    staff: Vec<StaffMember>,
    /// Change level and Remove from staff, for admins and owners.
    change: Option<(Button, Button)>,
}

impl ChannelView {
    fn selected(&self) -> Option<&StaffMember> {
        picked(&self.list, &self.staff)
    }

    /// Only someone this level may change can be changed.
    fn update_buttons(&self) {
        if let Some((change, remove)) = &self.change {
            let ok = self
                .selected()
                .is_some_and(|m| may_change(self.mine, m.level));
            change.enable(ok);
            remove.enable(ok);
        }
    }
}

impl App {
    /// A channel's staff came: for the Channel settings dialog, if it is
    /// open on that channel.
    pub(crate) fn channel_staff_came(
        &mut self,
        channel: String,
        staff: Vec<StaffMember>,
        summary: String,
    ) {
        let Some(view) = &mut self.channel_view else {
            return;
        };
        if heimdall_proto::channel_key(&view.channel) != heimdall_proto::channel_key(&channel) {
            return;
        }
        view.summary.change_value(&summary);
        let rows: Vec<String> = staff.iter().map(staff_row).collect();
        fill(&view.list, &rows, "Nobody is on the staff.");
        view.staff = staff;
        view.update_buttons();
    }
}

/// Channel, Channel settings: what the selected channel's staff may do,
/// each only as far as this account's level allows. The rest is not
/// shown.
pub(crate) fn channel_settings_dialog(app: &Shared) {
    let (frame, selected) = {
        let a = app.borrow();
        (a.w.frame, a.selected().cloned())
    };
    let Some(Item::Channel(c)) = selected else {
        app.borrow_mut().say("Select a channel first.");
        return;
    };
    let Some(mine) = c.level else {
        app.borrow_mut().say(&format!(
            "You are not on the staff of {}. Channel info says who is.",
            c.name
        ));
        return;
    };
    let channel = c.name.clone();
    let dialog = Dialog::builder(&frame, &format!("Channel settings: {channel}")).build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    let border = dialog.from_dip_int(crate::GAP);
    text(&dialog, &sizer, &level_words(&channel, mine));
    let label = StaticText::builder(&dialog).with_label("&Summary").build();
    sizer.add(
        &label,
        0,
        SizerFlag::Left | SizerFlag::Right | SizerFlag::Top,
        border,
    );
    let summary = TextCtrl::builder(&dialog)
        .with_style(TextCtrlStyle::MultiLine | TextCtrlStyle::ReadOnly)
        .with_size(dialog.from_dip(Size::new(LIST_WIDTH, 90)))
        .build();
    sizer.add(&summary, 0, SizerFlag::Expand | SizerFlag::All, border);
    let list = labelled_list(&dialog, &sizer, "S&taff", 110);
    let mut change = None;
    let mut add = None;
    if mine >= Level::Admin {
        let row = button_row(&dialog, &sizer);
        add = Some(button(&dialog, &row, "&Add to staff..."));
        change = Some((
            button(&dialog, &row, "Change le&vel..."),
            button(&dialog, &row, "&Remove from staff..."),
        ));
    }
    // Each action, as the Channel menu's commands had them.
    let mut actions: Vec<(Button, i32)> = Vec::new();
    let row = button_row(&dialog, &sizer);
    actions.push((button(&dialog, &row, "&Kick someone..."), crate::ID_CH_KICK));
    if mine >= Level::Admin {
        actions.push((button(&dialog, &row, "&Ban someone..."), crate::ID_CH_BAN));
        actions.push((
            button(&dialog, &row, "&Unban someone..."),
            crate::ID_CH_UNBAN,
        ));
        let row = button_row(&dialog, &sizer);
        actions.push((
            button(&dialog, &row, "Talk time li&mit..."),
            crate::ID_CH_LIMIT,
        ));
        actions.push((
            button(&dialog, &row, "Server &history..."),
            crate::ID_CH_KEEP,
        ));
        actions.push((
            button(&dialog, &row, "Voice &quality..."),
            crate::ID_CH_QUALITY,
        ));
        actions.push((
            button(&dialog, &row, "&Welcome message..."),
            crate::ID_CH_WELCOME,
        ));
    }
    if mine == Level::Owner {
        let row = button_row(&dialog, &sizer);
        actions.push(if c.private {
            (
                button(&dialog, &row, "Make &public..."),
                crate::ID_CH_PUBLIC,
            )
        } else {
            (
                button(&dialog, &row, "Make &invite-only..."),
                crate::ID_CH_PRIVATE,
            )
        });
        actions.push((
            button(&dialog, &row, "&Delete channel..."),
            crate::ID_CH_CLOSE,
        ));
    }
    let row = button_row(&dialog, &sizer);
    cancel_button(&dialog, &row, "Done");
    finish(&dialog, sizer);

    let view = ChannelView {
        channel: channel.clone(),
        mine,
        summary,
        list,
        staff: Vec::new(),
        change,
    };
    view.update_buttons();
    app.borrow_mut().channel_view = Some(view);
    {
        let app = app.clone();
        list.on_selection_changed(move |_| {
            with_app(&app, |a| {
                if let Some(view) = &a.channel_view {
                    view.update_buttons();
                }
            });
        });
    }
    for (b, id) in actions {
        let app = app.clone();
        let channel = channel.clone();
        b.on_click(move |_| crate::moderate_command(&app, &dialog, &channel, id));
    }
    if let Some(add) = add {
        let app = app.clone();
        let channel = channel.clone();
        add.on_click(move |_| {
            let Some(who) = ask(
                &dialog,
                &format!("Who to add to the staff of {channel}? Their name, or name@server."),
                "Add to staff",
            ) else {
                return;
            };
            let levels: Vec<Option<Level>> = levels_to_give(mine)
                .into_iter()
                .flatten()
                .map(Some)
                .collect();
            let rows: Vec<String> = levels.iter().map(|l| level_choice(*l).into()).collect();
            let Some(i) = choose(
                &dialog,
                &format!("What {who} can do in {channel}:"),
                "Add to staff",
                &rows,
                rows.len() - 1,
            ) else {
                return;
            };
            app.borrow().send(Command::Moderate {
                channel: channel.clone(),
                what: Moderate::Staff(who, levels[i]),
            });
        });
    }
    if let Some((change, remove)) = change {
        {
            let app = app.clone();
            let channel = channel.clone();
            change.on_click(move |_| {
                let member = app
                    .borrow()
                    .channel_view
                    .as_ref()
                    .and_then(|v| v.selected().cloned());
                let Some(member) = member.filter(|m| may_change(mine, m.level)) else {
                    tell(&app, "Select someone on the staff you can change.", false);
                    return;
                };
                let levels = levels_to_give(mine);
                let rows: Vec<String> = levels.iter().map(|l| level_choice(*l).into()).collect();
                let now = levels
                    .iter()
                    .position(|l| *l == Some(member.level))
                    .unwrap_or(0);
                let Some(i) = choose(
                    &dialog,
                    &format!("What {} can do in {channel}:", member.name),
                    "Change level",
                    &rows,
                    now,
                ) else {
                    return;
                };
                if i != now {
                    app.borrow().send(Command::Moderate {
                        channel: channel.clone(),
                        what: Moderate::Staff(member.address, levels[i]),
                    });
                }
            });
        }
        let app = app.clone();
        let channel = channel.clone();
        remove.on_click(move |_| {
            let member = app
                .borrow()
                .channel_view
                .as_ref()
                .and_then(|v| v.selected().cloned());
            let Some(member) = member.filter(|m| may_change(mine, m.level)) else {
                tell(&app, "Select someone on the staff you can change.", false);
                return;
            };
            if confirm(
                &dialog,
                &format!(
                    "Remove {} from the staff of {channel}? They stay a member.",
                    member.name
                ),
                "Remove from staff",
            ) {
                app.borrow().send(Command::Moderate {
                    channel: channel.clone(),
                    what: Moderate::Staff(member.address, None),
                });
            }
        });
    }
    app.borrow().send(Command::ChannelStaff(channel));
    summary.set_focus();
    dialog.show_modal();
    app.borrow_mut().channel_view = None;
    dialog.destroy();
}

// ---------------------------------------------------------------------
// The server's tools.

/// A server tool's list while its dialog is open: reports, channels or
/// blocked names.
#[derive(Clone)]
pub(crate) struct ToolView {
    list: ListBox,
}

impl App {
    /// The admin state changed: open tools show it, and reports not seen
    /// before are told of.
    pub(crate) fn admin_changed(&mut self) {
        let Some(admin) = &self.admin else {
            return;
        };
        let ids: Vec<i64> = admin.reports.iter().map(|r| r.id).collect();
        let new = told(&mut self.reports_seen, &ids);
        if let Some(view) = &self.reports_view {
            let rows: Vec<String> = admin.reports.iter().map(commands::report_line).collect();
            fill(&view.list, &rows, "No reports are waiting.");
        }
        if let Some(view) = &self.blocked_view {
            fill(
                &view.list,
                &admin.blocked_names,
                "No channel names are blocked.",
            );
        }
        let mut said = Vec::new();
        if let Some(words) = new_reports_words(new)
            && self.reports_view.is_none()
        {
            said.push(words);
        }
        // Sign-ups and bots wait for admins and owners.
        if self.role >= Some(ServerRole::Admin) {
            let people: Vec<String> = admin
                .pending
                .iter()
                .map(|p| p.name.clone())
                .filter(|n| self.requests_seen.insert(n.clone()))
                .collect();
            let bots: Vec<String> = admin
                .bots
                .iter()
                .map(|b| b.name.clone())
                .filter(|n| self.requests_seen.insert(format!("bot {n}")))
                .collect();
            said.extend(new_requests_words(&people, &bots));
        }
        for said in said {
            self.say(&said);
        }
    }

    /// The server's channels came: for the Channels dialog, if it is open.
    pub(crate) fn server_channels_came(&mut self, channels: Vec<ServerChannel>) {
        let rows: Vec<String> = channels.iter().map(commands::server_channel_line).collect();
        if let Some(view) = &self.channels_view {
            fill(&view.list, &rows, "The server has no channels.");
        }
        self.server_channels = channels;
    }
}

/// Admin, Reports: what people told the server's moderators, to dismiss
/// once dealt with.
pub(crate) fn reports_dialog(app: &Shared) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Reports").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "What people told the server's moderators, oldest first. Quoted words are what the reporter copied out, not proof of what was said: messages are end-to-end encrypted, so the server never saw them.",
    );
    let list = labelled_list(&dialog, &sizer, "&Reports", 180);
    let row = button_row(&dialog, &sizer);
    let dismiss = button(&dialog, &row, "&Dismiss...");
    cancel_button(&dialog, &row, "Done");
    finish(&dialog, sizer);
    app.borrow_mut().reports_view = Some(ToolView { list });
    app.borrow_mut().admin_changed();
    {
        let app = app.clone();
        dismiss.on_click(move |_| {
            let report: Option<Report> = {
                let a = app.borrow();
                a.admin
                    .as_ref()
                    .and_then(|s| picked(&list, &s.reports).cloned())
            };
            let Some(report) = report else {
                tell(&app, "Select a report first.", false);
                return;
            };
            if confirm(
                &dialog,
                &format!(
                    "Dismiss report {}, from {} about {}? It is deleted.",
                    report.id, report.from, report.about
                ),
                "Dismiss",
            ) {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::DismissReport {
                        id: report.id,
                    }));
            }
        });
    }
    app.borrow()
        .send_msg(ClientMessage::Admin(AdminRequest::State));
    list.set_focus();
    dialog.show_modal();
    app.borrow_mut().reports_view = None;
    dialog.destroy();
}

/// Admin, Channels: the server's channels, to close one or keep someone
/// out of one. Never what is said in them.
pub(crate) fn channels_dialog(app: &Shared) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Channels on this server").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Each channel's name (the server does not know the names of invite-only ones), owners, members, who is in it now, and who is blocked. What is said in them stays end-to-end encrypted.",
    );
    let list = labelled_list(&dialog, &sizer, "&Channels", 180);
    let row = button_row(&dialog, &sizer);
    let close = button(&dialog, &row, "&Delete channel...");
    let remove = button(&dialog, &row, "&Block someone...");
    let allow = button(&dialog, &row, "&Unblock someone...");
    let refresh = button(&dialog, &row, "R&efresh");
    cancel_button(&dialog, &row, "Done");
    finish(&dialog, sizer);
    fill(&list, &[], "Loading...");
    app.borrow_mut().channels_view = Some(ToolView { list });

    let ask_channels = |app: &Shared| {
        app.borrow()
            .send_msg(ClientMessage::Admin(AdminRequest::Channels));
    };
    let selected = move |app: &Shared| -> Option<ServerChannel> {
        let found = picked(&list, &app.borrow().server_channels).cloned();
        if found.is_none() {
            tell(app, "Select a channel first.", false);
        }
        found
    };
    let shown = |c: &ServerChannel| {
        c.name
            .clone()
            .unwrap_or_else(|| "this invite-only channel".into())
    };
    {
        let app = app.clone();
        close.on_click(move |_| {
            let Some(c) = selected(&app) else {
                return;
            };
            if confirm(
                &dialog,
                &format!(
                    "Delete {} for everyone? Its history and settings are deleted on the server, and this cannot be undone.",
                    shown(&c)
                ),
                "Delete channel",
            ) {
                app.borrow()
                    .send(Command::ServerChannel(ServerChannelAction::Close, c.room));
                ask_channels(&app);
            }
        });
    }
    {
        let app = app.clone();
        remove.on_click(move |_| {
            let Some(c) = selected(&app) else {
                return;
            };
            let Some(name) = ask(
                &dialog,
                &format!(
                    "Who to block from {}? Their account's name. They are removed now and cannot open it again until unblocked.",
                    shown(&c)
                ),
                "Block someone",
            ) else {
                return;
            };
            app.borrow().send(Command::ServerChannel(
                ServerChannelAction::Remove(name),
                c.room,
            ));
            ask_channels(&app);
        });
    }
    {
        let app = app.clone();
        allow.on_click(move |_| {
            let Some(c) = selected(&app) else {
                return;
            };
            let name = if c.removed.is_empty() {
                ask(
                    &dialog,
                    &format!("Who to unblock from {}? Their account's name.", shown(&c)),
                    "Unblock someone",
                )
            } else {
                choose(
                    &dialog,
                    &format!("Who to unblock from {}:", shown(&c)),
                    "Unblock someone",
                    &c.removed,
                    0,
                )
                .map(|i| c.removed[i].clone())
            };
            if let Some(name) = name {
                app.borrow().send(Command::ServerChannel(
                    ServerChannelAction::Allow(name),
                    c.room,
                ));
                ask_channels(&app);
            }
        });
    }
    {
        let app = app.clone();
        refresh.on_click(move |_| ask_channels(&app));
    }
    ask_channels(app);
    list.set_focus();
    dialog.show_modal();
    app.borrow_mut().channels_view = None;
    dialog.destroy();
}

/// Admin, Blocked channel names: public channel names nobody may make.
pub(crate) fn blocked_dialog(app: &Shared) {
    let frame = app.borrow().w.frame;
    let dialog = Dialog::builder(&frame, "Blocked channel names").build();
    let sizer = BoxSizer::builder(Orientation::Vertical).build();
    text(
        &dialog,
        &sizer,
        "Nobody can create a public channel with one of these names. A channel that already has one stays until it is deleted.",
    );
    let list = labelled_list(&dialog, &sizer, "&Blocked names", 140);
    let row = button_row(&dialog, &sizer);
    let add = button(&dialog, &row, "&Add...");
    let remove = button(&dialog, &row, "&Remove");
    cancel_button(&dialog, &row, "Done");
    finish(&dialog, sizer);
    app.borrow_mut().blocked_view = Some(ToolView { list });
    app.borrow_mut().admin_changed();
    {
        let app = app.clone();
        add.on_click(move |_| {
            if let Some(name) = ask(&dialog, "Channel name to block:", "Block a name") {
                app.borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::BlockName { name }));
            }
        });
    }
    {
        let app = app.clone();
        remove.on_click(move |_| {
            let name = {
                let a = app.borrow();
                a.admin
                    .as_ref()
                    .and_then(|s| picked(&list, &s.blocked_names).cloned())
            };
            match name {
                Some(name) => app
                    .borrow()
                    .send_msg(ClientMessage::Admin(AdminRequest::UnblockName { name })),
                None => tell(&app, "Select a name first.", false),
            }
        });
    }
    list.set_focus();
    dialog.show_modal();
    app.borrow_mut().blocked_view = None;
    dialog.destroy();
}

/// Admin, Staff: an owner chooses an account's role on the server's
/// staff. Owners are made on the server itself, so they are not listed.
pub(crate) fn staff_dialog(app: &Shared, accounts: &[AccountInfo], me: &str) {
    let frame = app.borrow().w.frame;
    let others: Vec<&AccountInfo> = accounts
        .iter()
        .filter(|a| a.role != Some(ServerRole::Owner) && !a.bot && !a.name.eq_ignore_ascii_case(me))
        .collect();
    if others.is_empty() {
        app.borrow_mut()
            .say("There are no other accounts to put on the staff.");
        return;
    }
    let rows: Vec<String> = others.iter().map(|a| account_row(a)).collect();
    let Some(i) = choose(
        &frame,
        "The server's staff: moderators handle reports and channels; admins also handle accounts and announcements. Owners are made on the server itself. Choose an account:",
        "Staff",
        &rows,
        0,
    ) else {
        return;
    };
    let account = others[i];
    let choices: Vec<String> = ROLES_TO_GIVE
        .iter()
        .map(|r| role_choice(*r).to_string())
        .collect();
    let now = ROLES_TO_GIVE
        .iter()
        .position(|r| *r == account.role)
        .unwrap_or(ROLES_TO_GIVE.len() - 1);
    let Some(chosen) = choose(
        &frame,
        &format!("{}'s role on the server's staff:", account.name),
        "Staff",
        &choices,
        now,
    ) else {
        return;
    };
    if chosen != now {
        app.borrow()
            .send_msg(ClientMessage::Admin(AdminRequest::SetRole {
                name: account.name.clone(),
                role: ROLES_TO_GIVE[chosen],
            }));
    }
}

/// What a channel's name reads as in the Server settings dialog's box of
/// channels everyone joins: one a line.
pub(crate) fn channel_names_text(names: &[String]) -> String {
    names.join("\n")
}

/// How many of the reports `ids` were not told of before; they are now.
fn told(seen: &mut HashSet<i64>, ids: &[i64]) -> usize {
    ids.iter().filter(|id| seen.insert(**id)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_level_gives_only_what_it_may() {
        assert_eq!(levels_to_give(Level::Moderator), Vec::new());
        assert_eq!(levels_to_give(Level::Admin), [Some(Level::Moderator), None]);
        assert_eq!(levels_to_give(Level::Owner).len(), 4);
        assert!(may_change(Level::Admin, Level::Moderator));
        assert!(!may_change(Level::Admin, Level::Admin));
        assert!(!may_change(Level::Admin, Level::Owner));
        assert!(!may_change(Level::Moderator, Level::Moderator));
        assert!(may_change(Level::Owner, Level::Owner));
        for level in Level::ALL {
            assert!(level_words("Lobby", level).contains(level.name()));
        }
    }

    #[test]
    fn rows_read_with_the_important_part_first() {
        let kim = StaffMember {
            address: "kim@example.org".into(),
            name: "Kim".into(),
            level: Level::Owner,
        };
        assert_eq!(staff_row(&kim), "Kim (kim@example.org): owner");
        let sam = StaffMember {
            name: "sam@example.org".into(),
            address: "sam@example.org".into(),
            level: Level::Moderator,
        };
        assert_eq!(staff_row(&sam), "sam@example.org: moderator");
        let account = AccountInfo {
            name: "ana".into(),
            role: Some(ServerRole::Admin),
            disabled: true,
            bot: false,
        };
        assert_eq!(account_row(&account), "ana, admin, disabled");
        // Owners are made on the server: never offered.
        assert!(!ROLES_TO_GIVE.contains(&Some(ServerRole::Owner)));
    }

    #[test]
    fn new_reports_are_told_once() {
        let mut seen = HashSet::new();
        assert_eq!(told(&mut seen, &[1, 2]), 2);
        assert_eq!(told(&mut seen, &[1, 2, 3]), 1);
        assert_eq!(new_reports_words(0), None);
        assert!(new_requests_words(&[], &[]).is_empty());
        let sam = ["Sam".to_string()];
        assert_eq!(
            new_requests_words(&sam, &[]),
            ["Sam asks for an account: see Admin, Sign-up requests."]
        );
        let two = ["Sam".to_string(), "Kim".to_string()];
        let said = new_requests_words(&two, &sam);
        assert!(said[0].starts_with("2 people ask"));
        assert!(said[1].starts_with("The bot Sam asks"));
        assert!(new_reports_words(1).unwrap().starts_with("A new report"));
        assert!(new_reports_words(3).unwrap().starts_with("3 new reports"));
    }

    #[test]
    fn channel_names_are_one_a_line_or_separated_by_commas() {
        assert_eq!(
            channel_names(" Lobby, News\nlobby\n\n Help "),
            ["Lobby", "News", "Help"]
        );
        assert!(channel_names("  ").is_empty());
        assert_eq!(
            channel_names(&channel_names_text(&["A".into(), "B".into()])),
            ["A", "B"]
        );
    }
}
