//! What the user types in a terminal client, turned into what to do: the
//! line client, its one-shot commands and the terminal UI share it.

use crate::engine::{
    Command, ContactRequestInfo, Event, InvitationInfo, Moderate, ServerChannelAction, TalkMode,
    describe_status, volume_words,
};
use heimdall_proto::{
    AdminRequest, ChannelInfo, ClientMessage, ContactInfo, DeviceInfo, InviteInfo, InviteRequest,
    Retention, SecurityEvent, SecurityRequest, ServerRole, SignupMode, Status, Target, is_echo,
    moderation::Level,
};

/// A row of the conversation list.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Channel(ChannelInfo),
    Contact(ContactInfo),
}

impl Item {
    pub fn name(&self) -> &str {
        match self {
            Item::Channel(c) => &c.name,
            Item::Contact(c) => &c.name,
        }
    }

    pub fn target(&self) -> Target {
        match self {
            Item::Channel(c) => Target::Channel(c.name.clone()),
            Item::Contact(c) => Target::Contact(c.name.clone()),
        }
    }

    /// How the row reads, as in the desktop app's list.
    pub fn label(&self) -> String {
        match self {
            Item::Channel(c) => {
                let kind = if c.private {
                    "invite-only channel"
                } else {
                    "channel"
                };
                let muted = if c.muted { ", notifications muted" } else { "" };
                let staff = match c.level {
                    Some(level) => format!(", you are {}", level_article(level)),
                    None => String::new(),
                };
                format!(
                    "{}: {kind}{staff}, {}{muted}{}{}",
                    c.name,
                    crate::engine::describe_audience(c.can_hear, c.online),
                    if c.voice_muted { ", voice muted" } else { "" },
                    volume_words(c.volume, c.local_volume)
                ) + pin_words(c.pinned, c.local_pinned)
            }
            Item::Contact(c) if is_echo(&c.name) => {
                format!("{}: test contact, plays back what you say", c.name)
            }
            Item::Contact(c) => {
                let state = if !c.mutual {
                    "request pending".to_string()
                } else if !c.online {
                    "offline".to_string()
                } else if c.status == Status::default() {
                    "online".to_string()
                } else {
                    format!("online, {}", describe_status(&c.status))
                };
                let verified = if c.verified { ", verified" } else { "" };
                let muted = if c.muted { ", notifications muted" } else { "" };
                let strangers = if c.strangers.is_empty() {
                    ""
                } else {
                    ", someone else is in this conversation"
                };
                let address = if c.address.is_empty() {
                    &c.name
                } else {
                    &c.address
                };
                let name = match &c.display_name {
                    Some(shown) => format!("{shown} ({address})"),
                    None => address.clone(),
                };
                let name = if c.bot { format!("{name}, bot") } else { name };
                format!(
                    "{name}: contact, {state}{verified}{muted}{}{}{strangers}",
                    if c.voice_muted { ", voice muted" } else { "" },
                    volume_words(c.volume, c.local_volume)
                ) + pin_words(c.pinned, c.local_pinned)
            }
        }
    }
}

/// What the terminals say of an event whatever they show: the lines it
/// reads as. Events that change what a terminal shows, or that it says
/// in its own words, give none here. `attached`: the terminal works the
/// Heimdall running elsewhere on this computer.
pub fn event_lines(event: &Event, attached: bool) -> Vec<String> {
    match event {
        Event::Say(text) => vec![text.clone()],
        Event::Warning(text) => vec![format!("Warning: {text}")],
        Event::OwnStatus(status) => vec![format!("Your status: {}.", describe_status(status))],
        Event::Audience {
            conversation,
            hearers,
            online,
            strangers,
        } => vec![audience_lines(conversation, hearers, *online, strangers)],
        Event::ChannelLink {
            channel,
            link,
            private,
        } => vec![if *private {
            format!(
                "Link to {channel}: {link} Anyone with it can join until the channel's key changes."
            )
        } else {
            format!("Link to {channel}: {link}")
        }],
        Event::Retention {
            conversation,
            retention,
        } => vec![format!(
            "The server now keeps {} of {}.",
            crate::engine::describe_retention(retention),
            crate::engine::target_name(conversation)
        )],
        Event::RecoveryKey { words } => vec![
            "Your recovery key. Write these twelve words down and keep them private; they get your account back without another device:".into(),
            words.expose().to_string(),
        ],
        Event::LinkRequested if attached => vec![
            "A new device wants to be linked. Link it in the program running Heimdall, with the code the new device shows.".into(),
        ],
        Event::LinkRequested => vec![
            "A new device wants to be linked. Type account link followed by the code it shows."
                .into(),
        ],
        Event::SafetyWords { contact, words } => {
            let mut lines = vec![format!("Safety words with {contact}, in two rows.")];
            lines.extend(words.iter().map(|row| format!("{}.", row.line())));
            lines.push(format!(
                "Compare both rows with {contact}, who sees the same two rows in the same order. If they match, type contact verify {contact}."
            ));
            lines
        }
        Event::KeysChanged {
            contact,
            verified: true,
        } => vec![format!(
            "{contact}'s audio is held until you type contact accept {contact}, best after comparing safety words again with contact words {contact}."
        )],
        Event::Security(event) => vec![security_lines(event)],
        _ => Vec::new(),
    }
}

/// What a terminal says as the engine says talking is `on`, after it was
/// `was`. A turn is announced as it starts; its end only when this
/// terminal stopped it (`by_us`) or a script did, as the engine says why
/// itself otherwise. `script`: a script started or stopped it.
pub fn talking_said(
    was: bool,
    on: bool,
    by_us: bool,
    script: bool,
    to: Option<&Target>,
) -> Option<String> {
    let to = to.map_or("a conversation", crate::engine::target_name);
    match (was, on) {
        (false, true) if script => Some(format!("A script started talking to {to}.")),
        (false, true) => Some(format!("Talking to {to}.")),
        (true, false) if by_us || script => Some("Stopped talking.".into()),
        _ => None,
    }
}

/// What a terminal says at login to someone on the server's staff.
pub fn staff_greeting(role: ServerRole) -> &'static str {
    match role {
        ServerRole::Owner => {
            "You own this server: type server for its settings, accounts and reports, and help for the staff commands."
        }
        ServerRole::Admin => {
            "You are a server admin: type server for its accounts, sign-ups and reports, and help for the staff commands."
        }
        ServerRole::Moderator => {
            "You are a server moderator: type server reports for reports, server channels for its channels, and help for the staff commands."
        }
    }
}

/// "an owner", "an admin" or "a moderator", of a channel's staff.
pub fn level_article(level: Level) -> &'static str {
    match level {
        Level::Owner => "an owner",
        Level::Admin => "an admin",
        Level::Moderator => "a moderator",
    }
}

/// What a terminal says of the server's admin state ([`Event::Admin`]),
/// as far as `role` lets this account see it: news of who waits for an
/// account or a bot's mark and of new reports, each once (`seen` keeps
/// what was told), or all of it when the user asked (`show`). Nothing for
/// other events.
pub fn admin_lines(
    show: bool,
    seen: &mut std::collections::HashSet<String>,
    role: Option<ServerRole>,
    event: &Event,
) -> Vec<String> {
    let Event::Admin {
        pending,
        accounts,
        bots,
        settings,
        reports,
        blocked_names,
    } = event
    else {
        return Vec::new();
    };
    let admin = role >= Some(ServerRole::Admin);
    let mut lines = Vec::new();
    for p in pending.iter().filter(|_| admin) {
        if seen.insert(p.name.clone()) && !show {
            let note = if p.note.is_empty() {
                String::new()
            } else {
                format!(": {}", p.note)
            };
            lines.push(format!(
                "{} asks for an account{note}. Type server approve {} or server reject {}.",
                p.name, p.name, p.name
            ));
        }
    }
    for b in bots.iter().filter(|_| admin) {
        if seen.insert(format!("bot {}", b.name)) && !show {
            lines.push(bot_request_line(b));
        }
    }
    for r in reports {
        if seen.insert(format!("report {}", r.id)) && !show {
            lines.push(format!(
                "New report {}: {} reported {}{}. Type server reports to read it.",
                r.id,
                r.from,
                r.about,
                report_place(r)
            ));
        }
    }
    if show {
        if admin {
            lines.extend(settings_lines(settings));
            if pending.is_empty() {
                lines.push("No sign-up requests.".into());
            }
            for p in pending {
                let note = if p.note.is_empty() {
                    String::new()
                } else {
                    format!(", saying: {}", p.note)
                };
                lines.push(format!("Waiting: {}{note}.", p.name));
            }
            lines.extend(bots.iter().map(bot_request_line));
            lines.push(accounts_line(accounts));
            lines.push(if blocked_names.is_empty() {
                "No channel names are blocked.".into()
            } else {
                format!("Blocked channel names: {}.", blocked_names.join(", "))
            });
        }
        lines.extend(report_lines(reports));
    }
    lines
}

/// " in Lobby", " in an invite-only channel", or nothing: where what was
/// reported happened.
fn report_place(r: &heimdall_proto::Report) -> String {
    match (&r.channel, &r.room) {
        (Some(channel), _) => format!(" in {channel}"),
        (None, Some(_)) => " in a conversation".into(),
        (None, None) => String::new(),
    }
}

/// The reports waiting, a line each with its number, for server staff.
pub fn report_lines(reports: &[heimdall_proto::Report]) -> Vec<String> {
    if reports.is_empty() {
        return vec!["No reports are waiting.".into()];
    }
    let mut lines = vec![format!(
        "{} waiting. Quoted words are what the reporter copied, not proof of what was said.",
        match reports.len() {
            1 => "1 report".to_string(),
            n => format!("{n} reports"),
        }
    )];
    lines.extend(reports.iter().map(report_line));
    lines.push("Type server dismiss and a report's number once it is dealt with.".into());
    lines
}

/// One report: "Report 4, 14:02: Kim reported Sam in Lobby: spam. Quoted: ...".
pub fn report_line(r: &heimdall_proto::Report) -> String {
    let mut line = format!(
        "Report {}, {}: {} reported {}{}: {}",
        r.id,
        crate::history::when(r.at),
        r.from,
        r.about,
        report_place(r),
        r.reason.trim_end_matches('.')
    );
    line.push('.');
    if let Some(quoted) = &r.quoted {
        line.push_str(&format!(" Quoted: {quoted}"));
    }
    line
}

/// The server's channels, as staff see them: a line each.
pub fn server_channel_lines(channels: &[heimdall_proto::ServerChannel]) -> Vec<String> {
    if channels.is_empty() {
        return vec!["The server has no channels.".into()];
    }
    let mut lines = vec![match channels.len() {
        1 => "1 channel on the server:".to_string(),
        n => format!("{n} channels on the server:"),
    }];
    lines.extend(channels.iter().map(server_channel_line));
    lines.push(
        "Type server delete CHANNEL to delete one, server channel-remove NAME from CHANNEL to remove someone and stop them rejoining, or server channel-allow NAME in CHANNEL to let them back. An invite-only channel goes by its ID.".into(),
    );
    lines
}

/// One of the server's channels: "Lobby: owners Kim; 12 members, 3 online
/// now", or "Invite-only, ID ab12...: ...".
pub fn server_channel_line(c: &heimdall_proto::ServerChannel) -> String {
    let mut line = match &c.name {
        Some(name) => format!("{name}:"),
        None => format!("Invite-only, ID {}:", c.room),
    };
    if c.owners.is_empty() {
        line.push_str(" no owners;");
    } else {
        line.push_str(&format!(" owners {};", c.owners.join(", ")));
    }
    line.push_str(&format!(
        " {} member{}, {} online now",
        c.members,
        if c.members == 1 { "" } else { "s" },
        c.online
    ));
    if !c.removed.is_empty() {
        line.push_str(&format!("; removed: {}", c.removed.join(", ")));
    }
    line.push('.');
    line
}

/// The list of this account's devices, as a terminal shows it when asked.
pub fn devices_shown(devices: &[DeviceInfo]) -> Vec<String> {
    let mut lines = vec![device_lines(devices)];
    if devices.iter().any(|d| !d.this_device) {
        lines.push("To log one out, type account logout-device and its number.".into());
    }
    lines
}

/// The answer a command sent from a terminal asks for, for that terminal
/// to show when it comes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Devices,
    Invites,
}

pub fn asked(command: &Command) -> Option<Asked> {
    match command {
        Command::Send(
            ClientMessage::ListDevices | ClientMessage::ForgetDevice { device: Some(_) },
        ) => Some(Asked::Devices),
        Command::Send(ClientMessage::Invite { .. }) => Some(Asked::Invites),
        _ => None,
    }
}

/// How many voice messages wait to be played, where, one line each.
pub fn missed_lines(missed: &[(Target, u32)]) -> Vec<String> {
    if missed.is_empty() {
        return vec!["No missed voice messages.".into()];
    }
    missed
        .iter()
        .map(|(target, n)| {
            format!(
                "{}: {n} missed voice message{}.",
                crate::engine::printable(crate::engine::target_name(target)),
                if *n == 1 { "" } else { "s" }
            )
        })
        .collect()
}

/// Whether what comes in `conversation` is read out as it comes: not
/// for a muted conversation, nor one whose reading aloud is off.
pub fn shows_live(items: &[Item], conversation: &Target) -> bool {
    items
        .iter()
        .find(|i| &i.target() == conversation)
        .is_none_or(|i| match i {
            Item::Channel(c) => !c.muted && c.read_aloud != Some(false),
            Item::Contact(c) => !c.muted && c.read_aloud != Some(false),
        })
}

/// Whether a word is a whole address, such as name@example.org, rather
/// than a command.
pub fn is_address(word: &str) -> bool {
    !word.contains(|c: char| c.is_whitespace() || c == ':' || c == '/')
        && word.split_once('@').is_some_and(|(name, domain)| {
            !name.is_empty() && !domain.is_empty() && !domain.contains('@')
        })
}

/// The address for a new account: as typed, or a bare name on the domain
/// of the invitation. Says what is wrong otherwise.
pub fn complete_address(text: &str, domain: Option<&str>) -> Result<String, String> {
    let text = text.trim();
    let address = match domain {
        Some(domain) if !text.is_empty() && !text.contains('@') => format!("{text}@{domain}"),
        _ => text.to_string(),
    };
    if !is_address(&address) {
        return Err(match domain {
            Some(domain) => {
                format!("Type a name for your new account, or a full address ending in @{domain}.")
            }
            None => "Type the address to make, such as name@example.org.".to_string(),
        });
    }
    if let Some(domain) = domain
        && heimdall_proto::split_address(&address)
            .1
            .is_some_and(|d| !d.eq_ignore_ascii_case(domain))
    {
        return Err(format!(
            "The invite is for {domain}, so the address must end in @{domain}."
        ));
    }
    Ok(address)
}

/// What a line asks for.
#[derive(Debug)]
pub enum Input {
    /// Start talking to the chosen conversation, or stop if talking.
    Toggle,
    /// Choose a conversation and start talking to it.
    TalkTo(Target),
    Stop,
    Go(Target),
    List,
    Help,
    /// Straight to the engine.
    Engine(Command),
    /// To the engine once the user types yes to the question.
    Confirm(Command, String),
    /// Ask the server for its admin state and show it.
    AdminShow,
    /// Say how many turns wait to be played, where.
    Missed,
    Log(crate::logs::Level),
    /// The sounds command, with what followed it.
    Sounds(String),
    /// The invitations command, with what followed it.
    Invitations(String),
    /// The contact requests command, with what followed it.
    ContactRequests(String),
    /// The audio group, with what followed it: see [`audio`].
    Audio(String),
    /// The settings command (`settings list`, `get NAME`, `set NAME VALUE`).
    Settings(crate::settings::Ask),
    /// Answer an item of the history last shown (`history reply N TEXT`).
    Reply {
        item: Pick,
        text: String,
    },
    /// Show the message an item of the history last shown answers
    /// (`history original N`).
    Original(Pick),
    /// React to an item of the history last shown, or take the reaction
    /// back if it is there (`history react N EMOJI`).
    React {
        item: Pick,
        emoji: String,
    },
    /// Tell the server's moderators about whoever sent an item of the
    /// history last shown, quoting it (`history report N REASON`).
    ReportItem {
        item: Pick,
        reason: String,
    },
    /// Delete an item of the history last shown from this device, or with
    /// `everywhere` for everyone (`history delete N [everyone]`).
    DeleteItem {
        item: Pick,
        everywhere: bool,
    },
    /// Log out for good on this computer.
    Logout,
    /// Ask for the current and the new password, unseen, and change it.
    ChangePassword,
    /// Forget the device with this number in the last list of devices
    /// (`account devices`), after asking.
    ForgetDevice(usize),
    /// Ask for a link, unseen, and open it: a channel link adds the
    /// channel; a login link or invitation says what it is for.
    PasteLink,
    Login,
    Quit,
    /// Say whether talking is on, and where talking goes (`talk status`).
    TalkStatus,
    /// Something to tell the user instead.
    Say(String),
}

/// Talking as the engine last told it: for `talk status`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TalkState {
    /// The conversation of the turn on, if one is.
    pub talking_to: Option<Target>,
    pub mode: TalkMode,
    pub selected: Option<Target>,
    pub last_heard: Option<Target>,
}

impl TalkState {
    /// Takes in what an engine event says about talking.
    pub fn event(&mut self, event: &Event) {
        match event {
            Event::Talking { on, to, .. } => {
                self.talking_to = if *on { to.clone() } else { None };
            }
            Event::TalkTargets {
                mode,
                selected,
                last_heard,
            } => {
                self.mode = *mode;
                self.selected = selected.clone();
                self.last_heard = last_heard.clone();
            }
            Event::Reconnecting | Event::Closed(_) => self.talking_to = None,
            _ => {}
        }
    }

    /// One line each, `name: value`, for people and scripts alike.
    pub fn describe(&self, connected: bool) -> String {
        let name = |t: &Option<Target>| {
            t.as_ref().map_or("none".to_string(), |t| {
                crate::engine::target_name(t).to_string()
            })
        };
        format!(
            "connected: {}\ntalking: {}\nmode: {}\nselected: {}\nlast heard: {}",
            if connected { "yes" } else { "no" },
            self.talking_to
                .as_ref()
                .map_or("no".to_string(), |t| crate::engine::target_name(t)
                    .to_string()),
            match self.mode {
                TalkMode::Selected => "selected",
                TalkMode::LastHeard => "reply",
            },
            name(&self.selected),
            name(&self.last_heard),
        )
    }
}

/// Which item of the history `history reply` and `history original` mean.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    /// Its number in the history last shown, from 1.
    Number(usize),
    /// The newest message that came from someone else.
    Last,
}

impl Pick {
    /// The item meant, from the history last shown, oldest first: the
    /// numbers are those it was listed with.
    pub fn of<'a>(
        &self,
        shown: &'a [crate::history::HistoryItem],
    ) -> Result<&'a crate::history::HistoryItem, String> {
        if shown.is_empty() {
            return Err("Show the conversation's history first: type history.".into());
        }
        match self {
            Pick::Number(n) => n
                .checked_sub(1)
                .and_then(|i| shown.get(i))
                .ok_or_else(|| format!("The history shown has items 1 to {}.", shown.len())),
            Pick::Last => shown
                .iter()
                .rev()
                .find(|i| !i.own && matches!(i.kind, crate::history::ItemKind::Text { .. }))
                .ok_or_else(|| "No message from someone else is in the history shown.".into()),
        }
    }
}

/// `history reply N TEXT` and `history original N`.
fn history_item(sub: &str, args: &str) -> Input {
    let (which, text) = split_word(args);
    let pick = match which.as_str() {
        "last" => Some(Pick::Last),
        n => n.parse().ok().filter(|n| *n > 0).map(Pick::Number),
    };
    match (sub, pick) {
        ("reply", Some(item)) if !text.is_empty() => Input::Reply {
            item,
            text: text.to_string(),
        },
        ("reply", _) => Input::Say(
            "Type history reply, the number of the message in the history shown (or last), then your answer."
                .into(),
        ),
        ("react", Some(item)) if !text.is_empty() => Input::React {
            item,
            emoji: text.to_string(),
        },
        ("report", Some(item)) if !text.is_empty() => Input::ReportItem {
            item,
            reason: text.to_string(),
        },
        ("delete", Some(item)) if text.is_empty() => Input::DeleteItem {
            item,
            everywhere: false,
        },
        ("delete", Some(item))
            if matches!(
                text.to_lowercase().as_str(),
                "everyone" | "everywhere" | "for everyone" | "all"
            ) =>
        {
            Input::DeleteItem {
                item,
                everywhere: true,
            }
        }
        ("delete", _) => Input::Say(
            "Type history delete and the number of the item in the history shown (or last) to delete it from this device; add everyone to delete it for everyone."
                .into(),
        ),
        ("report", _) => Input::Say(
            "Type history report, the number of the item in the history shown (or last), then why you are reporting it. Its words are copied into the report."
                .into(),
        ),
        ("react", _) => Input::Say(
            "Type history react, the number of the item in the history shown (or last), then an emoji or a short word. The same again takes it back."
                .into(),
        ),
        (_, Some(item)) if text.is_empty() => Input::Original(item),
        _ => Input::Say(
            "Type history original and the number of the reply in the history shown (or last)."
                .into(),
        ),
    }
}

/// `history emoji WORDS`: the emoji whose names hold the words, each with
/// its short codes, to type in a message or a reaction.
pub fn emoji_lines(words: &str) -> String {
    if words.trim().is_empty() {
        return "Type history emoji and a word, such as history emoji heart. Short codes such as :thumbsup: become emoji in messages and reactions.".into();
    }
    let found = crate::emoji::search(words);
    if found.is_empty() {
        return format!("No emoji is called {}.", words.trim());
    }
    found
        .iter()
        .map(|e| {
            let codes: Vec<String> = e.shortcodes().map(|c| format!(":{c}:")).collect();
            if codes.is_empty() {
                crate::emoji::described(e)
            } else {
                format!("{} ({})", crate::emoji::described(e), codes.join(", "))
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// `history report N REASON`: the report of whoever sent item `found` of
/// the history of `to`, quoting the item's line as plain text (never the
/// signed message).
pub fn report_item(
    to: Option<Target>,
    found: Result<&crate::history::HistoryItem, String>,
    reason: &str,
) -> Result<Command, String> {
    let found = found?;
    let to = to.ok_or("Show the conversation's history first: type history.")?;
    if found.own {
        return Err("That one is yours.".into());
    }
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Say why you are reporting it.".into());
    }
    Ok(Command::Report {
        who: found.from.clone(),
        conversation: Some(to),
        reason: reason.to_string(),
        quoted: Some(found.line()),
    })
}

/// `history delete N [everyone]`: the command deleting item `found` of the
/// history of `to`. For everyone it is one's own, or anyone's for a
/// channel's staff (`staff`), and asked about first.
pub fn delete_item(
    to: Option<Target>,
    found: Result<&crate::history::HistoryItem, String>,
    everywhere: bool,
    staff: bool,
) -> Input {
    let found = match found {
        Ok(found) => found,
        Err(e) => return Input::Say(e),
    };
    let Some(conversation) = to else {
        return Input::Say("Show the conversation's history first: type history.".into());
    };
    let command = Command::DeleteItem {
        conversation: conversation.clone(),
        id: found.id,
        everywhere,
    };
    if !everywhere {
        return Input::Engine(command);
    }
    if !found.own && !(staff && matches!(conversation, Target::Channel(_))) {
        return Input::Say(
            "Only its sender, or a channel's staff, can delete it for everyone.".into(),
        );
    }
    Input::Confirm(
        command,
        "Delete this for everyone? The server deletes it, and others' devices stop showing it."
            .into(),
    )
}

/// `history react N EMOJI`: the command for item `found` of the history
/// of `to`, adding the reaction, or taking it back if it is there.
pub fn reaction(
    to: Option<Target>,
    found: Result<&crate::history::HistoryItem, String>,
    emoji: &str,
) -> Result<Command, String> {
    let found = found?;
    let to = to.ok_or("Show the conversation's history first: type history.")?;
    let emoji = emoji.trim().to_string();
    let on = !found.reactions.iter().any(|r| r.own && r.emoji == emoji);
    Ok(Command::React {
        conversation: to,
        id: found.id,
        emoji,
        on,
    })
}

/// What the terminal clients say of a new request to be marked as a bot.
pub fn bot_request_line(b: &heimdall_proto::PendingBot) -> String {
    format!(
        "{} asks for the bot label. What it does: {}. Type server approve-bot {} or server reject-bot {}.",
        b.name,
        b.about.trim_end_matches('.'),
        b.name,
        b.name
    )
}

/// The admin's account list in the terminal clients: "3 accounts: Bo,
/// Kim (admin), Sam (bot)".
/// The server's settings, a line each, for owners and admins.
pub fn settings_lines(s: &heimdall_proto::ServerSettings) -> Vec<String> {
    let h = s.history;
    let i = s.invites;
    vec![
        match &s.name {
            Some(name) => format!("Name: {name}."),
            None => "No name.".into(),
        },
        format!("Sign-ups: {}.", s.signups.as_str()),
        format!(
            "Talk time limit: {}.",
            heimdall_proto::duration_words(s.talk_seconds)
        ),
        format!(
            "History: text kept {} days, up to {} messages per conversation; voice kept {} hours, up to {} voice messages per conversation.",
            h.text_days, h.text_count, h.voice_hours, h.voice_count
        ),
        if i.members {
            format!(
                "Invites: any member can create them; they last {} days, up to {} unused per member.",
                i.days, i.per_member
            )
        } else {
            format!(
                "Invites: only admins can create them; they last {} days.",
                i.days
            )
        },
        format!(
            "Announcements are kept {} days for people who are offline.",
            s.announcement_days
        ),
        channel_rules_line(&s.channels),
    ]
}

/// The server's channel rules in a line.
pub fn channel_rules_line(c: &heimdall_proto::ChannelRules) -> String {
    let limit = |n: u32| {
        if n == 0 {
            "no limit".to_string()
        } else {
            n.to_string()
        }
    };
    format!(
        "Channels: public ones created by {}, invite-only ones by {}; channels per account: {}; members per channel: {}; {}.",
        c.public.name(),
        c.private.name(),
        limit(c.per_account),
        limit(c.members),
        if c.auto_join.is_empty() {
            "none that everyone joins".to_string()
        } else {
            format!("everyone joins {}", c.auto_join.join(", "))
        }
    )
}

/// What `server set NAME VALUE` changes, or why not.
fn settings_change(rest: &str) -> Result<heimdall_proto::SettingsChange, String> {
    use heimdall_proto::SettingsChange;
    let (key, value) = match rest.split_once(char::is_whitespace) {
        Some((k, v)) => (k.to_lowercase(), v.trim()),
        None => (rest.to_lowercase(), ""),
    };
    if value.is_empty() && key != "name" {
        return Err(format!(
            "Type server set {SETTING_NAMES} followed by its value."
        ));
    }
    let number = || {
        value
            .parse::<u32>()
            .map_err(|_| format!("{value} is not a whole number."))
    };
    let mut c = SettingsChange::default();
    match key.as_str() {
        "name" => {
            c.name = Some(if value.eq_ignore_ascii_case("off") {
                String::new()
            } else {
                value.to_string()
            })
        }
        "signups" => {
            c.signups = Some(
                SignupMode::parse(&value.to_lowercase())
                    .ok_or("Sign-ups are closed, approval or open.")?,
            )
        }
        "talk-limit" | "turn" => {
            c.talk_seconds =
                Some(turn_seconds(value).ok_or_else(|| {
                    format!("{value} is not a talk time limit: try 90s, 2m or 60.")
                })?)
        }
        "text-days" => c.text_days = Some(number()?),
        "text-count" => c.text_count = Some(number()?),
        "voice-hours" => c.voice_hours = Some(number()?),
        "voice-count" => c.voice_count = Some(number()?),
        "member-invites" => {
            c.members_invite = Some(match value.to_lowercase().as_str() {
                "on" | "yes" => true,
                "off" | "no" => false,
                _ => return Err("member-invites is on or off.".into()),
            })
        }
        "invite-days" => c.invite_days = Some(number()?),
        "invites-per-member" => c.invites_per_member = Some(number()?),
        "announcement-days" => c.announcement_days = Some(number()?),
        "public-channels" | "private-channels" => {
            let makers = heimdall_proto::ChannelMakers::named(value)
                .ok_or_else(|| format!("{key} is everyone, staff or nobody."))?;
            if key == "public-channels" {
                c.public_channels = Some(makers);
            } else {
                c.private_channels = Some(makers);
            }
        }
        "channels-per-account" => c.channels_per_account = Some(number()?),
        "members-per-channel" => c.members_per_channel = Some(number()?),
        "auto-join" => {
            c.auto_join = Some(if value.eq_ignore_ascii_case("none") {
                Vec::new()
            } else {
                value
                    .split(',')
                    .map(|n| n.trim().to_string())
                    .filter(|n| !n.is_empty())
                    .collect()
            })
        }
        _ => {
            return Err(format!(
                "No server setting {key}. They are {SETTING_NAMES}."
            ));
        }
    }
    Ok(c)
}

const SETTING_NAMES: &str = "name, signups, talk-limit, text-days, text-count, voice-hours, voice-count, member-invites, invite-days, invites-per-member, announcement-days, public-channels, private-channels, channels-per-account, members-per-channel or auto-join";

pub fn accounts_line(accounts: &[heimdall_proto::AccountInfo]) -> String {
    let names: Vec<String> = accounts
        .iter()
        .map(|a| {
            let mut n = a.name.clone();
            if let Some(role) = a.role {
                n.push_str(&format!(" ({})", role.name()));
            }
            for (on, word) in [(a.bot, " (bot)"), (a.disabled, " (disabled)")] {
                if on {
                    n.push_str(word);
                }
            }
            n
        })
        .collect();
    let count = match names.len() {
        1 => "1 account".to_string(),
        n => format!("{n} accounts"),
    };
    format!("{count}: {}.", names.join(", "))
}

/// How the history is listed in the terminal clients: each item with its
/// number, for `history reply` and `history original`.
pub fn history_lines(items: &[crate::history::HistoryItem]) -> Vec<String> {
    items
        .iter()
        .enumerate()
        .map(|(i, item)| format!("{}. {}", i + 1, item.line()))
        .collect()
}

/// Where in `shown` the message `item` answers is, if it is there.
pub fn original_at(
    item: &crate::history::HistoryItem,
    shown: &[crate::history::HistoryItem],
) -> Option<usize> {
    match &item.reply.as_ref()?.original {
        crate::history::Original::Known { id, .. } => shown.iter().position(|i| i.id == *id),
        _ => None,
    }
}

/// What `history original` says of an item: the message it answers.
pub fn original_line(
    item: &crate::history::HistoryItem,
    shown: &[crate::history::HistoryItem],
) -> String {
    use crate::history::Original;
    match item.reply.as_ref().map(|r| &r.original) {
        None => "That item does not answer another.".into(),
        Some(Original::Deleted) => "The message it answers was deleted.".into(),
        Some(Original::Unknown) => "The message it answers is not on this computer.".into(),
        Some(Original::Known { name, excerpt, .. }) => match original_at(item, shown) {
            Some(at) => format!("It answers {}. {}", at + 1, shown[at].line()),
            None => format!(
                "It answers a message from {name} that is not in the history shown: \"{excerpt}\""
            ),
        },
    }
}

/// The account commands about logging in safely: two-step verification, and
/// approving a browser's login. `sub` is the word after `account`.
fn account_security(sub: &str, args: &str) -> Input {
    let security = |request: SecurityRequest| {
        Input::Engine(Command::Send(ClientMessage::Security { request }))
    };
    let code: String = args.split_whitespace().collect::<Vec<_>>().join("");
    let (word, rest) = split_word(args);
    match sub {
        "code" if code.is_empty() => Input::Say(
            "Type account code followed by the code from your authenticator app, or a backup code."
                .into(),
        ),
        "code" => Input::Engine(Command::SecondFactor(code.into())),
        "security" | "passkeys" => security(SecurityRequest::Status),
        "totp" => match word.as_str() {
            "on" | "start" => security(SecurityRequest::TotpStart),
            "confirm" if !rest.trim().is_empty() => security(SecurityRequest::TotpConfirm {
                code: rest.split_whitespace().collect(),
            }),
            "off" if !rest.trim().is_empty() => security(SecurityRequest::TotpOff {
                code: rest.split_whitespace().collect(),
            }),
            "confirm" => Input::Say(
                "Type account totp confirm followed by the code your authenticator app shows."
                    .into(),
            ),
            "off" => Input::Say(
                "Type account totp off followed by a code from your authenticator app, or a backup code."
                    .into(),
            ),
            _ => Input::Say(
                "Type account totp on to set up an authenticator app, account totp confirm CODE to finish, or account totp off CODE to turn it off."
                    .into(),
            ),
        },
        "backup-codes" if code.is_empty() => Input::Say(
            "Type account backup-codes followed by a code from your authenticator app or a backup code: the new codes replace the old ones."
                .into(),
        ),
        "backup-codes" => security(SecurityRequest::NewBackupCodes { code }),
        "passkey" => match (word.as_str(), rest.trim().parse::<i64>()) {
            ("remove", Ok(id)) => Input::Confirm(
                Command::Send(ClientMessage::Security {
                    request: SecurityRequest::RemovePasskey { id },
                }),
                format!("Remove passkey {id}? It will no longer log you in."),
            ),
            _ => Input::Say(
                "Type account passkey remove followed by the passkey's number from account passkeys. Passkeys are added on the account web page."
                    .into(),
            ),
        },
        "approve" if code.is_empty() => Input::Say(
            "Type account approve followed by the code the browser's login page shows.".into(),
        ),
        _ => security(SecurityRequest::ApproveBrowser { code }),
    }
}

/// What an answer about the account's two-step verification says, for a terminal.
pub fn security_lines(event: &SecurityEvent) -> String {
    let domain_time = crate::history::when;
    match event {
        SecurityEvent::Status { status } => {
            let mut lines = vec![if status.totp {
                "Authenticator app: on. account totp off CODE turns it off.".to_string()
            } else {
                "Authenticator app: off. account totp on sets one up.".to_string()
            }];
            if status.passkeys.is_empty() {
                lines.push("Passkeys: none. Add one on the account web page.".into());
            } else {
                lines.push(format!("Passkeys: {}.", status.passkeys.len()));
                for p in &status.passkeys {
                    let used = p
                        .last_used_at
                        .map(|t| format!(", last used {}", domain_time(t)))
                        .unwrap_or_default();
                    lines.push(format!(
                        "  {}. {}, added {}{used}.",
                        p.id,
                        crate::engine::printable(&p.name),
                        domain_time(p.created_at)
                    ));
                }
                lines.push("account passkey remove N removes number N.".into());
            }
            if status.second_factor() {
                lines.push(format!(
                    "Backup codes left: {}. account backup-codes CODE creates new ones.",
                    status.backup_codes_left
                ));
            }
            lines.join("\n")
        }
        SecurityEvent::TotpSetup { secret, uri } => format!(
            "Add Heimdall to your authenticator app with this setup key (time-based, 6 digits, every 30 seconds):\n{}\nOr open this setup link with the app: {}\nThen type account totp confirm followed by the code the app shows. Until then nothing changes.",
            crate::engine::printable(secret),
            crate::engine::printable(uri)
        ),
        SecurityEvent::BackupCodes { codes } => format!(
            "Your backup codes. Each logs you in once if you lose your authenticator app or passkeys. Keep them somewhere safe and private; older ones no longer work:\n{}",
            codes
                .iter()
                .map(String::as_str)
                .map(crate::engine::printable)
                .collect::<Vec<_>>()
                .join("\n")
        ),
        SecurityEvent::BrowserApproved => "The browser is logged in as you.".into(),
    }
}

/// What a line is read against.
pub struct Context<'a> {
    pub items: &'a [Item],
    pub current: Option<&'a Target>,
}

pub const HELP: &str = "\
Talking: F1, or Enter on an empty line, starts talking to the selected conversation; press again to stop. stop also stops.
  talk NAME talks to a conversation; talk to NAME if it is called on, off or the like. talk on starts talking where talking goes; talk off stops; talk toggle does either. talk reply talks to whoever talked last. talk mode reply makes talking go to whoever talked last, talk mode selected to the selected conversation. talk status says whether you are talking and where talking goes.
Everyday: list (or l) numbers the conversations; go NAME or go NUMBER selects one, and a name can be shortened. msg TEXT writes to the selected conversation, msg NAME: TEXT to another. nudge [NAME] gets a contact's attention, or a whole channel's if you are on its staff.
  play [NAME] plays missed voice messages; play again repeats the last; play stop stops; missed says where they wait. solo [NAME] hears only that conversation; solo off hears them all. status available, away, busy or invisible, optionally followed by a status message. Invisible shows you offline to your contacts; the server still knows you are connected, and members of your conversations still see you in them.
Commands come in groups: channel, contact, history, account, server, audio, sounds, settings. Each acts on the selected conversation unless you name one.
Channels: channel create NAME creates an invite-only channel: only those invited can join, and the server does not know its name. channel create public NAME creates a public one, which anyone on the server can find by its name and join. channel join NAME or LINK. channel leave [CHANNEL].
  channel who, channel hear (who can hear, from the encryption, verified or not), channel info, channel share (its invite link), channel invite NAME. End with in CHANNEL for a channel other than the selected one, as in channel who in Lobby. ch is short for channel.
  channel mute and channel unmute mute or unmute its notifications (messages and nudges). channel voice off (or mute) mutes voice in it; channel voice on (or unmute) unmutes it. channel read on, off or default reads its messages aloud or not, whatever the app setting. channel volume PERCENT sets how loud it plays on every device of your account, 0 to 200, or default; a contact's own volume counts too. channel volume here PERCENT sets it for this computer only; channel volume here account follows the account's again. channel pin and channel unpin put it at the top of the lists or not, on every device; channel pin here and channel unpin here on this device only; channel pin here account follows the account's again.
  channel invites lists channel invites waiting; channel invites join N or decline N answers one; channel invites auto on joins those from verified contacts automatically, auto off has them wait.
Contacts: contact add ADDRESS, contact remove [NAME], contact words [NAME] shows the safety words, contact verify [NAME], contact unverify [NAME], contact accept [NAME] accepts their new keys. contact requests lists contact requests; contact requests accept N or decline N answers one. contact report NAME REASON tells the server's moderators about someone; channel report NAME REASON does it for someone in the selected channel. contact hear [NAME] says who can hear your conversation. contact mute [NAME] and contact unmute [NAME] mute or unmute their notifications (messages and nudges). contact voice off [NAME] mutes their voice everywhere, channels included; contact voice on [NAME] unmutes it. contact read on, off or default [NAME]. contact volume PERCENT [NAME] sets how loud they play, everywhere, channels too, on every device of your account: 0 to 200, or default. contact volume here PERCENT [NAME] sets it for this computer only; contact volume here account [NAME] follows the account's again. contact pin [NAME] and contact unpin [NAME] put them at the top of the lists or not, on every device; contact pin here [NAME] and contact unpin here [NAME] on this device only; contact pin here account [NAME] follows the account's again. settings set sort added, name, online or recent orders the lists on every device; settings set sort-here does it on this device only, or account to follow the account's.
History: history [NAME] shows what this device saved, each item with a number. history reply N TEXT answers item N of the history last shown, and history reply last TEXT the newest message from someone else in it; which message it answers is encrypted with the reply. history original N shows the message that item N answers. history react N EMOJI reacts to item N, and the same again removes the reaction. history report N REASON reports whoever sent item N to the server's moderators, with its words copied in as plain text. history delete N deletes item N from this device; history delete N everyone deletes it for everyone (your own, or anyone's in a channel where you are staff). history emoji WORDS finds emoji by name, with their short codes: a short code such as :thumbsup: becomes the emoji in messages and reactions. history clear [NAME], or history clear all, deletes it from this device. history keep [NAME] DAYS HOURS sets how long the server keeps a conversation's messages and voice; history keep [NAME] off keeps none.
Account: account devices lists your logged-in devices; account logout-device N (or forget-device N) logs out number N. account password changes your password and logs out your other devices. account paste asks for a Heimdall link (not shown) and opens it. account link CODE links a new device. account recovery creates a new recovery key. account recover WORDS restores keys on an unlinked device. account startover makes new keys on an unlinked device. account changekeys makes new keys and logs out every other device. account login after a disconnect. account logout forgets this computer's login and keys, after asking.
  account security shows your two-step verification. account totp on sets up an authenticator app; account totp confirm CODE finishes; account totp off CODE turns it off. account backup-codes CODE creates new backup codes. account passkeys lists passkeys; account passkey remove N removes one. account code CODE answers a login that asks for a code. account approve CODE logs in a browser that shows that code.
Channel staff: channel info lists the staff (owners, admins and moderators) and the rules. Moderators: channel kick NAME removes someone; they can rejoin. Each can end with in CHANNEL.
Channel admins: channel limit SECONDS sets the talk time limit; channel ban NAME, unban NAME, keep DAYS HOURS or keep off, quality LOWEST HIGHEST or quality any. channel mod NAME makes someone a moderator, channel unstaff NAME removes their role. Each can end with in CHANNEL. channel welcome TEXT or welcome off sets the selected channel's welcome message.
Channel owners: channel admin NAME and channel owner NAME, or channel staff NAME LEVEL (owner, admin, moderator or none), set someone's role. channel private makes it invite-only, channel public makes it public. channel delete (or close) deletes it for everyone: its history and settings are deleted on the server, and this cannot be undone.
Invites: server invite create creates a code that lets one person sign up, even when sign-ups are closed; admins can add the number of people and days, as in server invite create 5 30. server invite list lists unused invites; server invite revoke ID revokes one. Members can create them only if the server allows it.
Server: server motd says the server's message of the day again; it is said automatically when you log in only if it changed.
Server moderators: server shows what your role lets you see, with the reports waiting; server reports does too. server dismiss N deletes report N once it is dealt with. server channels lists the server's channels; server delete CHANNEL (or close) deletes one for everyone; server channel-remove NAME from CHANNEL removes someone from one and stops them rejoining, and server channel-allow NAME in CHANNEL lets them back. An invite-only channel goes by its ID from server channels.
Server admins: server shows the settings, sign-up requests and the accounts too. server signups closed, approval or open. server approve NAME, reject NAME, disable NAME, enable NAME. server approve-bot NAME and reject-bot NAME answer bot requests; reject-bot also removes the bot label. server announce TEXT sends an announcement to everyone. server motd TEXT sets the message of the day; server motd off clears it. server block NAME stops anyone creating a public channel by that name; server unblock NAME allows it again.
Server owners: server restart 5m REASON restarts the server in five minutes, warning everyone now and as it gets closer; the reason is optional. server restart off cancels it. server talk-limit 90s (or turn 90s) sets the talk time limit for the whole server, up to 10m. server set NAME VALUE changes any server setting: name (off for none), signups, talk-limit, text-days, text-count, voice-hours, voice-count, member-invites (on or off), invite-days, invites-per-member, announcement-days, public-channels and private-channels (everyone, staff or nobody), channels-per-account and members-per-channel (0 for no limit), auto-join (channels everyone joins once, separated by commas, or none). server staff NAME moderator, admin or none sets someone's role; owners are made on the server itself.
Audio: audio says the microphone and speakers in use, and whether you are deafened. audio devices lists them, numbered; audio microphone N and audio speakers N choose one, or default. audio deafen stops every voice playing, and again starts them; audio deafen on or off for one way. audio vox (or audio voice-activity) turns voice activity on or off: talking starts when you speak and stops when you go quiet. They hold for every Heimdall app on this computer.
Settings: settings list shows every setting, its value and what it does. settings get NAME; settings set NAME VALUE, as in settings set display-name Sam Jones or settings set say-listeners off.
  settings report FILE saves a diagnostic report to that file, to attach to a bug report: a zip file with the version, the system, this computer's settings, the log level, the last two log files and the newest crash report. Nothing is sent anywhere.
Sounds: sounds show lists each sound, numbered, on or off; sounds play N plays one, sounds off N and sounds on N turn it off and on, sounds set N FILE gives it your own file, sounds reset N the built-in one. sounds off and sounds on turn every sound off and on. sounds volume PERCENT sets how loud sounds play, 0 to 100, 50 by default. sounds style lists the styles of built-in sounds; sounds style NAME uses one. sounds lists the sound packs. sounds NAME uses one; sounds built-in goes back to the built-in sounds. sounds new NAME creates a pack from the built-in sounds, to change. sounds play plays them all.
Other: log off, normal, detailed or everything; everything is for hunting one bug, and goes back to normal when Heimdall next starts. quit, or F10.";

/// The help, with staff commands only for those who may use them: the
/// server's for its staff at `role` and above, channels' for those at
/// `level` (the highest this account has on any channel's staff) and
/// above.
pub fn help(role: Option<ServerRole>, level: Option<Level>) -> String {
    HELP.lines()
        .filter(|l| {
            let needs_level = [
                ("Channel staff:", Level::Moderator),
                ("Channel admins:", Level::Admin),
                ("Channel owners:", Level::Owner),
            ];
            let needs_role = [
                ("Server moderators:", ServerRole::Moderator),
                ("Server admins:", ServerRole::Admin),
                ("Server owners:", ServerRole::Owner),
            ];
            needs_level
                .iter()
                .all(|(head, needs)| !l.starts_with(head) || level >= Some(*needs))
                && needs_role
                    .iter()
                    .all(|(head, needs)| !l.starts_with(head) || role >= Some(*needs))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The highest level this account has on any channel's staff, for
/// [`help`].
pub fn highest_level(items: &[Item]) -> Option<Level> {
    items
        .iter()
        .filter_map(|i| match i {
            Item::Channel(c) => c.level,
            Item::Contact(_) => None,
        })
        .max()
}

/// Whether this account is on the staff of `to`, a channel in `items`.
pub fn staff_of(items: &[Item], to: Option<&Target>) -> bool {
    let Some(Target::Channel(name)) = to else {
        return false;
    };
    items
        .iter()
        .any(|i| matches!(i, Item::Channel(c) if c.name == *name && c.level.is_some()))
}

fn split_word(line: &str) -> (String, &str) {
    match line.split_once(char::is_whitespace) {
        Some((w, r)) => (w.to_lowercase(), r.trim()),
        None => (line.to_lowercase(), ""),
    }
}

/// Reads one line: an everyday command, or a group and its subcommand.
pub fn parse(line: &str, ctx: &Context) -> Input {
    let (word, rest) = split_word(line.trim());
    let (group, sub, args) = match word.as_str() {
        "channel" | "ch" | "channels" => return channel_command(rest, ctx),
        "contact" | "contacts" | "ct" => {
            let (sub, args) = split_word(rest);
            ("contact", sub, args)
        }
        "history" | "hist" => {
            let (sub, args) = split_word(rest);
            match sub.as_str() {
                "reply" | "original" | "react" | "report" | "delete" => {
                    return history_item(&sub, args);
                }
                "emoji" => return Input::Say(emoji_lines(args)),
                "clear" | "keep" | "show" => ("history", sub, args),
                // history NAME shows that conversation's.
                _ => ("history", "show".to_string(), rest),
            }
        }
        "account" | "acct" => {
            let (sub, args) = split_word(rest);
            ("account", sub, args)
        }
        "server" | "admin" => {
            let (sub, args) = split_word(rest);
            ("server", sub, args)
        }
        "audio" => return Input::Audio(rest.to_string()),
        "settings" | "setting" | "set" => {
            return match crate::settings::parse(rest) {
                Ok(ask) => Input::Settings(ask),
                Err(e) => Input::Say(e),
            };
        }
        "" | "talk" | "t" | "stop" | "s" | "list" | "l" | "ls" | "help" | "h" | "?" | "quit"
        | "exit" | "q" | "go" | "g" | "msg" | "m" | "nudge" | "play" | "missed" | "solo"
        | "status" | "back" | "sounds" | "sound" | "log" => {
            return command("", &word, rest, ctx);
        }
        _ => return Input::Say(format!("No command {word}. Type help for the list.")),
    };
    // What each group's subcommands are, as commands below.
    let inner = match (group, sub.as_str()) {
        (
            "contact",
            "add" | "remove" | "words" | "verify" | "unverify" | "accept" | "hear" | "mute"
            | "unmute" | "read" | "volume" | "voice" | "pin" | "unpin",
        ) => sub.as_str(),
        ("contact", "report") => return report(args, None),
        ("contact", "requests" | "request" | "req") => {
            return Input::ContactRequests(args.to_string());
        }
        ("history", "show") => "history",
        ("history", "clear" | "keep") => sub.as_str(),
        (
            "account",
            "link" | "recovery" | "recover" | "startover" | "changekeys" | "login" | "logout"
            | "password" | "devices" | "forget-device" | "logout-device" | "paste",
        ) => sub.as_str(),
        ("account", "passwd") => "password",
        (
            "account",
            "code" | "security" | "totp" | "backup-codes" | "passkeys" | "passkey" | "approve",
        ) => return account_security(&sub, args),
        ("account", "forget") => "forget-device",
        ("server", "invite" | "invites") => return server_invite(args),
        ("server", "" | "show" | "info") => "admin",
        (
            "server",
            "signups" | "approve" | "reject" | "approve-bot" | "reject-bot" | "disable" | "enable"
            | "announce" | "motd" | "restart" | "turn" | "talk-limit" | "set" | "make-admin"
            | "remove-admin" | "staff" | "channels" | "close" | "delete" | "channel-remove"
            | "channel-allow" | "block" | "unblock" | "reports" | "dismiss",
        ) => sub.as_str(),
        (_, "") => {
            return Input::Say(format!(
                "Type {group} followed by what to do. help lists the {group} commands."
            ));
        }
        _ => {
            return Input::Say(format!("No {group} command {sub}. Type help for the list."));
        }
    };
    command(group, inner, args, ctx)
}

/// One command, `word` as named here; `group` is what was typed before it,
/// for hints.
fn command(group: &str, word: &str, rest: &str, ctx: &Context) -> Input {
    let shown = if group.is_empty() {
        word.to_string()
    } else {
        format!("{group} {word}")
    };
    let need = |what: &str| Input::Say(format!("Type {shown} followed by {what}."));
    match word {
        "talk" | "t" if !rest.is_empty() => {
            let (sub, more) = split_word(rest);
            match sub.as_str() {
                "on" | "start" if more.is_empty() => Input::Engine(Command::Talk),
                "off" | "stop" if more.is_empty() => Input::Stop,
                "toggle" if more.is_empty() => Input::Engine(Command::TalkToggle),
                "reply" if more.is_empty() => Input::Engine(Command::TalkReply),
                "status" if more.is_empty() => Input::TalkStatus,
                "mode" => match more.to_lowercase().as_str() {
                    "" => Input::TalkStatus,
                    "selected" | "chosen" => Input::Engine(Command::SetTalkMode(TalkMode::Selected)),
                    "reply" | "last" | "last-heard" => {
                        Input::Engine(Command::SetTalkMode(TalkMode::LastHeard))
                    }
                    _ => Input::Say(
                        "Type talk mode selected, to talk to the selected conversation, or talk mode reply, to talk to whoever talked last."
                            .into(),
                    ),
                },
                "to" if !more.is_empty() => match find(more, ctx.items) {
                    Ok(item) => Input::TalkTo(item.target()),
                    Err(e) => Input::Say(e),
                },
                _ => match find(rest, ctx.items) {
                    Ok(item) => Input::TalkTo(item.target()),
                    Err(e) => Input::Say(e),
                },
            }
        }
        "" | "talk" | "t" => Input::Toggle,
        "stop" | "s" => Input::Stop,
        "list" | "l" | "ls" => Input::List,
        "help" | "h" | "?" => Input::Help,
        "quit" | "exit" | "q" => Input::Quit,
        "login" => Input::Login,
        "sounds" | "sound" => Input::Sounds(rest.to_string()),
        "logout" => Input::Logout,
        "password" => Input::ChangePassword,
        "devices" => Input::Engine(Command::Send(ClientMessage::ListDevices)),
        "forget-device" | "logout-device" => match rest.trim().parse::<usize>() {
            Ok(n) if n > 0 => Input::ForgetDevice(n),
            _ => need("the device's number from account devices"),
        },
        "paste" => Input::PasteLink,
        "go" | "g" => match find(rest, ctx.items) {
            Ok(item) => Input::Go(item.target()),
            Err(e) => Input::Say(e),
        },
        "add" if !rest.is_empty() => Input::Engine(Command::AddContact(rest.to_string())),
        "add" => need("their address"),
        "remove" => match chosen(rest, ctx) {
            Ok(Target::Contact(name)) if is_echo(&name) => Input::Confirm(
                Command::Remove(Target::Contact(name.clone())),
                format!("Remove {name}, the test contact? Adding a contact named echo brings it back."),
            ),
            Ok(Target::Contact(name)) => Input::Confirm(
                Command::Remove(Target::Contact(name.clone())),
                format!("Remove {name}? Your conversation is closed for both of you."),
            ),
            Ok(target) => Input::Engine(Command::Remove(target)),
            Err(e) => Input::Say(e),
        },
        "solo" if rest.eq_ignore_ascii_case("off") => Input::Engine(Command::Solo(None)),
        "solo" => match chosen(rest, ctx) {
            Ok(target) => Input::Engine(Command::Solo(Some(target))),
            Err(e) => Input::Say(e),
        },
        "status" | "back" => status(if word == "back" { "available" } else { rest }),
        "hear" => match chosen(rest, ctx) {
            Ok(target) => Input::Engine(Command::WhoCanHear(target)),
            Err(e) => Input::Say(e),
        },
        "mute" | "unmute" => match chosen(rest, ctx) {
            Ok(target) => Input::Engine(Command::SetMuted(target, word == "mute")),
            Err(e) => Input::Say(e),
        },
        "pin" | "unpin" => {
            let (pin, name) = pinning(word == "pin", rest);
            match chosen(name, ctx) {
                Ok(target) => Input::Engine(pin.command(target)),
                Err(e) => Input::Say(e),
            }
        }
        "voice" => {
            let (how, name) = split_word(rest);
            match (voice_muted(&how), chosen(name, ctx)) {
                (Some(muted), Ok(target)) => Input::Engine(Command::SetVoiceMuted(target, muted)),
                (None, _) => need("on or off"),
                (_, Err(e)) => Input::Say(e),
            }
        }
        "volume" => {
            let (level, name) = split_word(rest);
            if level.eq_ignore_ascii_case("here") {
                let (level, name) = split_word(name);
                return match (local_volume(&level), chosen(name, ctx)) {
                    (Some(level), Ok(target)) => {
                        Input::Engine(Command::SetLocalVolume(target, level))
                    }
                    (None, _) => need(LOCAL_VOLUME_NEEDED),
                    (_, Err(e)) => Input::Say(e),
                };
            }
            match (volume(&level), chosen(name, ctx)) {
                (Some(level), Ok(target)) => Input::Engine(Command::SetVolume(target, level)),
                (None, _) => need(VOLUME_NEEDED),
                (_, Err(e)) => Input::Say(e),
            }
        }
        "read" => {
            let (how, name) = split_word(rest);
            match (read_aloud(&how), chosen(name, ctx)) {
                (Some(read), Ok(target)) => Input::Engine(Command::SetReadAloud(target, read)),
                (None, _) => need("on, off or default"),
                (_, Err(e)) => Input::Say(e),
            }
        }
        "admin" | "reports" => Input::AdminShow,
        "words" | "verify" | "unverify" | "accept" => match contact(rest, ctx) {
            Ok(name) => Input::Engine(match word {
                "words" => Command::SafetyWords(name),
                "verify" => Command::SetVerified(name, true),
                "unverify" => Command::SetVerified(name, false),
                _ => Command::AcceptKeys(name),
            }),
            Err(e) => Input::Say(e),
        },
        "link" => {
            let code: String = rest.chars().filter(|c| !c.is_whitespace()).collect();
            if code.is_empty() {
                need("the code the new device shows")
            } else {
                Input::Engine(Command::LinkDevice(code))
            }
        }
        "recover" if !rest.is_empty() => Input::Engine(Command::Recover(
            rest.split_whitespace().collect::<Vec<_>>().join(" ").into(),
        )),
        "recover" => need("your twelve recovery words"),
        "recovery" => Input::Confirm(
            Command::SetUpRecovery,
            "Make a new recovery key? The old one stops working.".into(),
        ),
        "startover" => Input::Confirm(
            Command::StartOver,
            "Start over with new keys? Your other devices must be linked again, and your saved contacts and channels are lost.".into(),
        ),
        "changekeys" => Input::Confirm(
            Command::ChangeKeys,
            "Change keys? Every other device is logged out and must be linked again; your lists are kept.".into(),
        ),
        "msg" | "m" => message(rest, ctx),
        "nudge" => match chosen(rest, ctx) {
            Ok(target) => Input::Engine(Command::Nudge(target)),
            Err(e) => Input::Say(e),
        },
        "history" | "hist" => match chosen(rest, ctx) {
            Ok(target) => Input::Engine(Command::History(target)),
            Err(e) => Input::Say(e),
        },
        "missed" => Input::Missed,
        "play" => match rest.to_lowercase().as_str() {
            "again" => Input::Engine(Command::PlayAgain),
            "stop" => Input::Engine(Command::StopPlaying),
            _ => match chosen(rest, ctx) {
                Ok(target) => Input::Engine(Command::PlayMissed(target)),
                Err(e) => Input::Say(e),
            },
        },
        "clear" if rest.eq_ignore_ascii_case("all") => Input::Confirm(
            Command::ClearHistory(None),
            "Delete the history of every conversation from this computer?".into(),
        ),
        "clear" => match chosen(rest, ctx) {
            Ok(target) => Input::Confirm(
                Command::ClearHistory(Some(target.clone())),
                format!(
                    "Delete the history of {} from this computer?",
                    crate::engine::target_name(&target)
                ),
            ),
            Err(e) => Input::Say(e),
        },
        "keep" => keep(rest, ctx),
        "announce" if !rest.is_empty() => admin(AdminRequest::Announce {
            text: rest.to_string(),
        }),
        "announce" => need("the announcement"),
        "restart" => {
            let (wait, reason) = match rest.split_once(char::is_whitespace) {
                Some((w, r)) => (w, r.trim()),
                None => (rest, ""),
            };
            if matches!(wait.to_lowercase().as_str(), "off" | "cancel") {
                admin(AdminRequest::CancelRestart)
            } else if wait.is_empty() {
                need("how long until the restart, as in 5m, or off")
            } else {
                match wait_seconds(wait) {
                    Some(seconds) => admin(AdminRequest::PlanRestart {
                        seconds,
                        reason: (!reason.is_empty()).then(|| reason.to_string()),
                    }),
                    None => Input::Say(format!(
                        "{wait} is not a wait: try 5m, 1h30m or 90s, or off."
                    )),
                }
            }
        }
        "motd" if rest.eq_ignore_ascii_case("off") => admin(AdminRequest::SetMotd { motd: None }),
        "motd" if !rest.is_empty() => admin(AdminRequest::SetMotd {
            motd: Some(rest.to_string()),
        }),
        // On its own, it reads the message again: for everyone.
        "motd" => Input::Engine(Command::Motd),
        "set" => match settings_change(rest) {
            Ok(change) => admin(AdminRequest::SetSettings { change }),
            Err(e) => Input::Say(e),
        },
        // Short for server set signups and server set talk-limit.
        "signups" if !rest.is_empty() => match settings_change(&format!("signups {rest}")) {
            Ok(change) => admin(AdminRequest::SetSettings { change }),
            Err(e) => Input::Say(e),
        },
        "signups" => need("closed, approval or open"),
        "turn" | "talk-limit" if !rest.is_empty() => {
            match settings_change(&format!("talk-limit {rest}")) {
                Ok(change) => admin(AdminRequest::SetSettings { change }),
                Err(e) => Input::Say(e),
            }
        }
        "turn" | "talk-limit" => need("the talk time limit, as in 90s or 2m"),
        // Short for server staff NAME admin, and NAME none.
        "make-admin" | "remove-admin" if !rest.is_empty() => admin(AdminRequest::SetRole {
            name: rest.to_string(),
            role: (word == "make-admin").then_some(ServerRole::Admin),
        }),
        "make-admin" | "remove-admin" => need("the account's name"),
        "staff" => match rest.rsplit_once(char::is_whitespace) {
            Some((name, role)) => match role.to_lowercase().as_str() {
                "none" | "off" => admin(AdminRequest::SetRole {
                    name: name.trim().to_string(),
                    role: None,
                }),
                word => match ServerRole::named(word) {
                    Some(role) => admin(AdminRequest::SetRole {
                        name: name.trim().to_string(),
                        role: Some(role),
                    }),
                    None => need("the account's name and moderator, admin or none"),
                },
            },
            None => need("the account's name and moderator, admin or none"),
        },
        "channels" => admin(AdminRequest::Channels),
        "close" | "delete" if !rest.is_empty() => Input::Confirm(
            Command::ServerChannel(ServerChannelAction::Close, rest.to_string()),
            format!(
                "Delete {rest} for everyone? Its history and settings are deleted on the server, and this cannot be undone."
            ),
        ),
        "close" | "delete" => need("the channel's name, or its ID from server channels"),
        // server channel-remove NAME from CHANNEL, server channel-allow
        // NAME in CHANNEL.
        "channel-remove" | "channel-allow" => {
            let joiner = if word == "channel-remove" { " from " } else { " in " };
            let lower = rest.to_lowercase();
            match lower.rfind(joiner) {
                Some(at) if at > 0 => {
                    let name = rest[..at].trim().to_string();
                    let channel = rest[at + joiner.len()..].trim().to_string();
                    Input::Engine(Command::ServerChannel(
                        if word == "channel-remove" {
                            ServerChannelAction::Remove(name)
                        } else {
                            ServerChannelAction::Allow(name)
                        },
                        channel,
                    ))
                }
                _ => need(&format!("the account's name, then{joiner}the channel")),
            }
        }
        "block" | "unblock" if !rest.is_empty() => admin(if word == "block" {
            AdminRequest::BlockName {
                name: rest.to_string(),
            }
        } else {
            AdminRequest::UnblockName {
                name: rest.to_string(),
            }
        }),
        "block" | "unblock" => need("the channel name"),
        "dismiss" => match rest.parse::<i64>() {
            Ok(id) => admin(AdminRequest::DismissReport { id }),
            Err(_) => need("the report's number from server reports"),
        },
        "approve" | "reject" | "approve-bot" | "reject-bot" | "disable" | "enable"
            if !rest.is_empty() =>
        {
            let name = rest.to_string();
            admin(match word {
                "approve" => AdminRequest::Approve { name },
                "reject" => AdminRequest::Reject { name },
                "approve-bot" => AdminRequest::ApproveBot { name },
                "reject-bot" => AdminRequest::RejectBot { name },
                "disable" => AdminRequest::Disable { name },
                _ => AdminRequest::Enable { name },
            })
        }
        "approve" | "reject" | "approve-bot" | "reject-bot" | "disable" | "enable" => {
            need("the account's name")
        }
        "log" => {
            use crate::logs::Level;
            match rest.to_lowercase().as_str() {
                "off" => Input::Log(Level::Off),
                "normal" => Input::Log(Level::Normal),
                "detailed" => Input::Log(Level::Detailed),
                "everything" | "trace" => Input::Log(Level::Everything),
                _ => need("off, normal, detailed or everything"),
            }
        }
        _ => Input::Say(format!("No command {word}. Type help for the list.")),
    }
}

/// `server invite create [PEOPLE] [DAYS]`, `list` or `revoke ID`.
fn server_invite(args: &str) -> Input {
    let words: Vec<&str> = args.split_whitespace().collect();
    let number = |w: Option<&&str>| w.map(|w| w.parse::<u32>());
    let invite = |request| Input::Engine(Command::Send(ClientMessage::Invite { request }));
    match words.first().map(|w| w.to_lowercase()).as_deref() {
        Some("create" | "new" | "make") => match (number(words.get(1)), number(words.get(2))) {
            (Some(Err(_)), _) | (_, Some(Err(_))) => Input::Say(
                "Type server invite create, optionally followed by the number of people and days, as in server invite create 5 30.".into(),
            ),
            (uses, days) => invite(InviteRequest::Create {
                uses: uses.and_then(Result::ok),
                days: days.and_then(Result::ok),
            }),
        },
        None | Some("list") => invite(InviteRequest::List),
        Some("revoke" | "withdraw" | "remove") => {
            match words.get(1).and_then(|w| w.parse::<i64>().ok()) {
                Some(id) => invite(InviteRequest::Revoke { id }),
                None => Input::Say(
                    "Type server invite revoke followed by the invite's number from server invite list.".into(),
                ),
            }
        }
        Some(other) => Input::Say(format!(
            "No server invite command {other}. Type server invite create, list or revoke."
        )),
    }
}

/// The device numbered `n` (from 1) in the last list of devices: the
/// command that logs it out, and the question to ask first.
pub fn forget_device(n: usize, devices: &[DeviceInfo]) -> Result<(Command, String), String> {
    let Some(d) = n.checked_sub(1).and_then(|i| devices.get(i)) else {
        return Err(if devices.is_empty() {
            "Type account devices first to list them.".into()
        } else {
            format!("There is no device {n}. Type account devices to list them again.")
        });
    };
    if d.this_device {
        return Err("That is this device. To log it out, type account logout.".into());
    }
    Ok((
        Command::Send(ClientMessage::ForgetDevice { device: Some(d.id) }),
        format!(
            "Log out {}? It must log in again, and be linked again, to be used.",
            d.name
        ),
    ))
}

/// The devices, numbered for `account logout-device N`.
pub fn device_lines(devices: &[DeviceInfo]) -> String {
    if devices.is_empty() {
        return "No devices are logged in.".into();
    }
    devices
        .iter()
        .enumerate()
        .map(|(n, d)| format!("{}: {}.", n + 1, crate::engine::describe_device(d)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The server invites listed, one a line.
pub fn invite_lines(invites: &[InviteInfo]) -> String {
    if invites.is_empty() {
        return "No unused invites.".into();
    }
    invites
        .iter()
        .map(|i| format!("{}.", crate::engine::describe_invite(i)))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What to say of an invite just created: how to pass it on.
pub fn invite_made(invite: &InviteInfo, code: &str, link: &str) -> String {
    let people = if invite.uses_left == 1 {
        "one person".to_string()
    } else {
        format!("{} people", invite.uses_left)
    };
    format!(
        "Invite {}: {people} can sign up until {}. Give them the link, or the code with this server's address. It is shown only now.\nLink: {link}\nCode: {code}",
        invite.id,
        crate::history::when(invite.expires_at)
    )
}

/// A talk time limit: a bare number is seconds, or as in 90s or 2m.
fn turn_seconds(word: &str) -> Option<u32> {
    match word.parse::<u32>() {
        Ok(seconds) => Some(seconds),
        Err(_) => {
            let duration = word.parse::<jiff::SignedDuration>().ok()?;
            u32::try_from(duration.as_secs()).ok()
        }
    }
}

/// How long to wait, from a word: 5m, 1h30m, 90s (jiff's friendly
/// format), or a bare number of minutes.
pub fn wait_seconds(word: &str) -> Option<u32> {
    let duration = match word.parse::<u32>() {
        Ok(minutes) => jiff::SignedDuration::from_mins(i64::from(minutes)),
        Err(_) => word.parse::<jiff::SignedDuration>().ok()?,
    };
    u32::try_from(duration.as_secs()).ok()
}

fn admin(request: AdminRequest) -> Input {
    Input::Engine(Command::Send(ClientMessage::Admin(request)))
}

fn status(rest: &str) -> Input {
    let (word, message) = match rest.split_once(char::is_whitespace) {
        Some((w, m)) => (w, m.trim()),
        None => (rest, ""),
    };
    let Some(availability) = crate::settings::availability(word) else {
        return Input::Say(
            "Type status followed by available, away, busy or invisible, and a message if you like."
                .into(),
        );
    };
    Input::Engine(Command::SetStatus(Status {
        availability,
        message: message.to_string(),
    }))
}

/// `on`, `off` or `default`, for reading a conversation's messages aloud.
fn read_aloud(word: &str) -> Option<Option<bool>> {
    match word {
        "on" | "yes" => Some(Some(true)),
        "off" | "no" => Some(Some(false)),
        "default" | "app" | "auto" => Some(None),
        _ => None,
    }
}

/// Who can hear a conversation, one a line, as `channel hear` shows it.
pub fn audience_lines(
    conversation: &Target,
    hearers: &[crate::engine::Hearer],
    online: u32,
    strangers: &[String],
) -> String {
    let name = crate::engine::target_name(conversation);
    let mut lines = vec![format!(
        "{name}: {}.",
        crate::engine::describe_audience(hearers.len() as u32, online)
    )];
    lines.extend(
        hearers
            .iter()
            .map(|h| format!("  {}.", crate::engine::printable(&h.line()))),
    );
    if !strangers.is_empty() {
        lines.push(format!(
            "Besides you and {name}, this conversation has {}: nothing is sent or played until they are taken out.",
            strangers.join(", ")
        ));
    }
    lines.join("\n")
}

/// `msg TEXT` for the chosen conversation, or `msg NAME: TEXT`. The name
/// must be a conversation's whole name, or a contact's without its server,
/// so a message that starts "re:" does not go to someone called Rebecca.
fn message(rest: &str, ctx: &Context) -> Input {
    let named = rest.split_once(':').and_then(|(name, text)| {
        let item = ctx.items.iter().find(|i| {
            let whole = i.name();
            let local = heimdall_proto::split_address(whole).0;
            [whole, local]
                .iter()
                .any(|n| n.eq_ignore_ascii_case(name.trim()))
        })?;
        Some((Ok(item.target()), text.trim()))
    });
    let (to, text) = named.unwrap_or_else(|| (chosen("", ctx), rest));
    if text.is_empty() {
        return Input::Say("Type msg followed by the message.".into());
    }
    match to {
        Ok(to) => Input::Engine(Command::SendMessage {
            to,
            text: text.to_string(),
            reply_to: None,
        }),
        Err(e) => Input::Say(e),
    }
}

/// How long the server keeps history: `off`, or days of messages and
/// hours of voice.
fn retention(args: &[&str]) -> Result<Retention, String> {
    match args {
        [off] if off.eq_ignore_ascii_case("off") => Ok(Retention::NONE),
        [days, hours] => match (days.parse::<u32>(), hours.parse::<u32>()) {
            (Ok(text_days), Ok(voice_hours)) => Ok(Retention {
                text_days,
                voice_hours,
                ..Retention::ANY
            }),
            _ => Err("Give whole numbers: days of messages, then hours of voice.".into()),
        },
        _ => Err("Give days of messages and hours of voice, or off.".into()),
    }
}

/// `keep [NAME] DAYS HOURS` or `keep [NAME] off`.
fn keep(rest: &str, ctx: &Context) -> Input {
    let words: Vec<&str> = rest.split_whitespace().collect();
    let named = !words.is_empty()
        && words[0].parse::<u32>().is_err()
        && !words[0].eq_ignore_ascii_case("off");
    let (target, args) = if named {
        (chosen(words[0], ctx), &words[1..])
    } else {
        (chosen("", ctx), &words[..])
    };
    match (target, retention(args)) {
        (Ok(target), Ok(r)) => Input::Engine(Command::SetRetention(target, r)),
        (Err(e), _) | (_, Err(e)) => Input::Say(e),
    }
}

/// `channel SUBCOMMAND [ARGS] [in CHANNEL]`: everything to do with
/// channels. Subcommands act on the chosen channel, or on the one named
/// after a closing `in`.
fn channel_command(rest: &str, ctx: &Context) -> Input {
    let (sub, args) = match rest.split_once(char::is_whitespace) {
        Some((w, r)) => (w.to_lowercase(), r.trim()),
        None => (rest.to_lowercase(), ""),
    };
    let need = |what: &str| Input::Say(format!("Type channel {sub} followed by {what}."));
    match sub.as_str() {
        "" => Input::Say(
            "Type channel followed by create, join, who, hear, info, share, invite, invites, mute, voice or read; staff have more. help lists them."
                .into(),
        ),
        // Invite-only unless public is asked for.
        "create" | "new" => match args.split_once(char::is_whitespace) {
            Some((first, name)) if first.eq_ignore_ascii_case("public") => {
                Input::Engine(Command::CreateChannel(name.trim().to_string()))
            }
            Some((first, name)) if first.eq_ignore_ascii_case("private") => {
                Input::Engine(Command::CreatePrivateChannel(name.trim().to_string()))
            }
            _ if args.is_empty()
                || args.eq_ignore_ascii_case("private")
                || args.eq_ignore_ascii_case("public") =>
            {
                need("the channel's name")
            }
            _ => Input::Engine(Command::CreatePrivateChannel(args.to_string())),
        },
        "join" | "add" if args.to_lowercase().starts_with("heimdall:") => {
            Input::Engine(Command::JoinLink(args.to_string()))
        }
        "join" | "add" if !args.is_empty() => Input::Engine(Command::AddChannel(args.to_string())),
        "join" | "add" => need("the channel's name, or a link to it"),
        "invitations" | "invites" | "inv" => Input::Invitations(args.to_string()),
        "leave" => match channel(args, ctx) {
            Ok(name) if is_private(&name, ctx) => Input::Confirm(
                Command::Remove(Target::Channel(name.clone())),
                format!(
                    "Leave {name}? It is invite-only, so rejoining needs a new invite, and its history on this device is deleted."
                ),
            ),
            Ok(name) => Input::Engine(Command::Remove(Target::Channel(name))),
            Err(e) => Input::Say(e),
        },
        // Free text: for the chosen channel only.
        "welcome" => {
            let channel = match channel("", ctx) {
                Ok(c) => c,
                Err(e) => return Input::Say(e),
            };
            let what = if args.eq_ignore_ascii_case("off") {
                Moderate::Welcome(String::new())
            } else if !args.is_empty() {
                Moderate::Welcome(args.to_string())
            } else {
                return need("the message, or off");
            };
            Input::Engine(Command::Moderate { channel, what })
        }
        _ => {
            let (args, named) = in_channel(args, ctx);
            // A bare name works too where nothing else follows.
            let (args, named) = match (named, sub.as_str()) {
                (
                    None,
                    "who" | "hear" | "info" | "show" | "rules" | "share" | "link" | "private"
                    | "public" | "mute" | "unmute" | "close" | "delete",
                ) if !args.is_empty() => ("", Some(args)),
                (named, _) => (args, named),
            };
            let channel = match channel(named.unwrap_or(""), ctx) {
                Ok(c) => c,
                Err(e) => return Input::Say(e),
            };
            match sub.as_str() {
                "who" => Input::Engine(Command::Who(channel)),
                "hear" => Input::Engine(Command::WhoCanHear(Target::Channel(channel))),
                "mute" | "unmute" => {
                    Input::Engine(Command::SetMuted(Target::Channel(channel), sub == "mute"))
                }
                "pin" | "unpin" => match pinning(sub == "pin", args) {
                    (pin, "") => Input::Engine(pin.command(Target::Channel(channel))),
                    _ => need("nothing, here, or here account"),
                },
                "voice" => match voice_muted(args) {
                    Some(muted) => {
                        Input::Engine(Command::SetVoiceMuted(Target::Channel(channel), muted))
                    }
                    None => need("on or off"),
                },
                "volume" => match split_word(args) {
                    (here, level) if here.eq_ignore_ascii_case("here") => {
                        match local_volume(level) {
                            Some(level) => Input::Engine(Command::SetLocalVolume(
                                Target::Channel(channel),
                                level,
                            )),
                            None => need(LOCAL_VOLUME_NEEDED),
                        }
                    }
                    _ => match volume(args) {
                        Some(level) => {
                            Input::Engine(Command::SetVolume(Target::Channel(channel), level))
                        }
                        None => need(VOLUME_NEEDED),
                    },
                },
                "read" => match read_aloud(&args.to_lowercase()) {
                    Some(read) => {
                        Input::Engine(Command::SetReadAloud(Target::Channel(channel), read))
                    }
                    None => need("on, off or default"),
                },
                "share" | "link" => Input::Engine(Command::ChannelLink(channel)),
                "report" => report(args, Some(Target::Channel(channel))),
                "invite" if args.is_empty() => need("a contact's name"),
                "invite" => Input::Engine(Command::InviteToChannel {
                    channel,
                    who: args.to_string(),
                }),
                _ => match moderate(&sub, args) {
                    Ok(what) => match confirm_moderation(&channel, &what, ctx) {
                        Some(question) => {
                            Input::Confirm(Command::Moderate { channel, what }, question)
                        }
                        None => Input::Engine(Command::Moderate { channel, what }),
                    },
                    Err(e) => Input::Say(e),
                },
            }
        }
    }
}

/// `contact report NAME REASON` and `channel report NAME REASON`: tell the
/// server's moderators about someone, in `conversation` if one is named.
fn report(args: &str, conversation: Option<Target>) -> Input {
    let group = if conversation.is_some() {
        "channel"
    } else {
        "contact"
    };
    match args.split_once(char::is_whitespace) {
        Some((who, reason)) if !reason.trim().is_empty() => Input::Engine(Command::Report {
            who: who.to_string(),
            conversation,
            reason: reason.trim().to_string(),
            quoted: None,
        }),
        _ => Input::Say(format!(
            "Type {group} report, their name or address, then why you are reporting them. To quote something they said, use history report."
        )),
    }
}

/// Whether the channel `name` in the list is invite-only.
fn is_private(name: &str, ctx: &Context) -> bool {
    matches!(find(name, ctx.items), Ok(Item::Channel(c)) if c.private)
}

/// The question to ask before a moderation command that is hard to undo,
/// if it is one.
fn confirm_moderation(channel: &str, what: &Moderate, ctx: &Context) -> Option<String> {
    Some(match what {
        Moderate::MakePrivate => format!(
            "Make {channel} invite-only? The channel gets a new key, the server forgets its name, and anyone else then needs an invite to join."
        ),
        Moderate::MakePublic => format!(
            "Make {channel} public? The server learns its name, and anyone on the server can find and join it by name."
        ),
        Moderate::Ban(who) if is_private(channel, ctx) => format!(
            "Ban {who} from {channel}? They are removed and cannot rejoin, and the channel gets a new key."
        ),
        Moderate::Ban(who) => {
            format!("Ban {who} from {channel}? They are removed and cannot rejoin.")
        }
        Moderate::Close => format!(
            "Delete {channel} for everyone? Its history and settings are deleted on the server, and this cannot be undone."
        ),
        _ => return None,
    })
}

/// Splits a closing `in CHANNEL` off `args`, if it names a channel in the
/// list. `in` is matched in any case on `args` itself, so the split falls
/// where it was found whatever other letters change size when lowered.
fn in_channel<'a>(args: &'a str, ctx: &Context) -> (&'a str, Option<&'a str>) {
    let is_in = |at: usize, word: &str| {
        args.get(at..at + word.len())
            .is_some_and(|w| w.eq_ignore_ascii_case(word))
    };
    let at = if is_in(0, "in ") {
        Some(0)
    } else {
        args.char_indices()
            .map(|(i, _)| i)
            .rfind(|&i| is_in(i, " in "))
            .map(|at| at + 1)
    };
    match at {
        Some(at) => {
            let name = args[at + 3..].trim();
            if matches!(find(name, ctx.items), Ok(Item::Channel(_))) {
                (args[..at].trim(), Some(name))
            } else {
                (args, None)
            }
        }
        None => (args, None),
    }
}

const STAFF_NEEDED: &str =
    "Type channel staff followed by the person's address and owner, admin, moderator or none.";

/// Someone put on a channel's staff at `level`, or (`None`) off it.
fn who_level(what: &str, arg: &str, level: Option<Level>) -> Result<Moderate, String> {
    if arg.is_empty() {
        Err(format!(
            "Type channel {what} followed by the person's address."
        ))
    } else {
        Ok(Moderate::Staff(arg.to_string(), level))
    }
}

/// A channel staff subcommand, with what follows it.
fn moderate(what: &str, arg: &str) -> Result<Moderate, String> {
    let args: Vec<&str> = arg.split_whitespace().collect();
    let who = |make: fn(String) -> Moderate| {
        if arg.is_empty() {
            Err(format!(
                "Type channel {what} followed by the person's address."
            ))
        } else {
            Ok(make(arg.to_string()))
        }
    };
    match what {
        "info" | "show" | "rules" => Ok(Moderate::Show),
        "private" | "public" if !arg.is_empty() => Err(format!(
            "Type channel {what}, or channel {what} followed by the channel's name."
        )),
        "private" => Ok(Moderate::MakePrivate),
        "public" => Ok(Moderate::MakePublic),
        "limit" => arg.parse::<u32>().map(Moderate::TalkLimit).map_err(|_| {
            "Type channel limit followed by the talk time limit in seconds, or 0 for the server's."
                .into()
        }),
        "kick" => who(Moderate::Kick),
        "ban" => who(Moderate::Ban),
        "unban" => who(Moderate::Unban),
        "close" | "delete" if !arg.is_empty() => Err(format!(
            "Type channel {what}, or channel {what} followed by the channel's name."
        )),
        "close" | "delete" => Ok(Moderate::Close),
        // Short for channel staff NAME admin, and so on.
        "owner" | "admin" | "moderator" | "mod" => {
            let level = Level::named(if what == "mod" { "moderator" } else { what });
            who_level(what, arg, level)
        }
        "unadmin" | "unstaff" => who_level(what, arg, None),
        "staff" => match arg.rsplit_once(char::is_whitespace) {
            Some((name, level)) => match level.to_lowercase().as_str() {
                "none" | "off" | "member" => who_level(what, name.trim(), None),
                word => match Level::named(word) {
                    Some(level) => who_level(what, name.trim(), Some(level)),
                    None => Err(STAFF_NEEDED.into()),
                },
            },
            None => Err(STAFF_NEEDED.into()),
        },
        "keep" => retention(&args).map(Moderate::History),
        "quality" => channel_quality(arg),
        other => Err(format!(
            "No channel command {other}. Type help for the list."
        )),
    }
}

/// `channel quality LOWEST HIGHEST`, `channel quality ONLY`, or `channel
/// quality any`.
fn channel_quality(arg: &str) -> Result<Moderate, String> {
    use heimdall_proto::moderation::{QualityRange, VoiceQuality};
    let wrong = || {
        "Type channel quality followed by the lowest and highest quality allowed, from ultra-low, very-low, low, medium, standard and high, or one of them alone, or any.".to_string()
    };
    let words: Vec<&str> = arg.split_whitespace().filter(|w| *w != "to").collect();
    let quality = |w: &str| VoiceQuality::named(w).ok_or_else(wrong);
    match words.as_slice() {
        ["any"] => Ok(Moderate::Quality(None)),
        [only] => {
            let q = quality(only)?;
            Ok(Moderate::Quality(Some(QualityRange {
                lowest: q,
                highest: q,
            })))
        }
        [a, b] => {
            let (a, b) = (quality(a)?, quality(b)?);
            Ok(Moderate::Quality(Some(QualityRange {
                lowest: a.min(b),
                highest: a.max(b),
            })))
        }
        _ => Err(wrong()),
    }
}

/// The conversation `name` names, or the chosen one if it is empty.
fn chosen(name: &str, ctx: &Context) -> Result<Target, String> {
    if name.is_empty() {
        return ctx
            .current
            .cloned()
            .ok_or_else(|| "Choose a conversation first, with go, or name one.".to_string());
    }
    find(name, ctx.items).map(Item::target)
}

fn channel(name: &str, ctx: &Context) -> Result<String, String> {
    match chosen(name, ctx)? {
        Target::Channel(name) => Ok(name),
        Target::Contact(name) => Err(format!("{name} is a contact, not a channel.")),
    }
}

fn contact(name: &str, ctx: &Context) -> Result<String, String> {
    match chosen(name, ctx)? {
        Target::Contact(name) => Ok(name),
        Target::Channel(name) => Err(format!("{name} is a channel, not a contact.")),
    }
}

/// A conversation by its number in the list, its name, or the start of
/// its name if only one starts that way.
pub fn find<'a>(name: &str, items: &'a [Item]) -> Result<&'a Item, String> {
    let name = name.trim();
    if name.is_empty() {
        return Err("Name a conversation, or give its number from list.".into());
    }
    if let Ok(n) = name.parse::<usize>() {
        return n
            .checked_sub(1)
            .and_then(|i| items.get(i))
            .ok_or_else(|| format!("There is no number {n}; list has {}.", items.len()));
    }
    if let Some(item) = items.iter().find(|i| i.name().eq_ignore_ascii_case(name)) {
        return Ok(item);
    }
    let lower = name.to_lowercase();
    let starts: Vec<&Item> = items
        .iter()
        .filter(|i| i.name().to_lowercase().starts_with(&lower))
        .collect();
    match starts.as_slice() {
        [one] => Ok(one),
        [] => Err(format!(
            "No conversation called {name}. Type list to see them."
        )),
        many => Err(format!(
            "{name} could be {}. Type more of the name.",
            or_list(many.iter().map(|i| i.name()))
        )),
    }
}

fn or_list<'a>(names: impl Iterator<Item = &'a str>) -> String {
    let names: Vec<&str> = names.collect();
    match names.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => format!("{} or {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// The invitations command: lists them, answers one, or sets joining at
/// once. Gives the command to send, or what to say.
pub fn invitations(
    arg: &str,
    waiting: &[InvitationInfo],
    auto_join: bool,
) -> Result<Command, String> {
    let words: Vec<&str> = arg.split_whitespace().collect();
    let pick = |n: Option<&&str>| -> Result<String, String> {
        n.and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| waiting.get(n))
            .map(|i| i.id.clone())
            .ok_or_else(|| "Give the invite's number from channel invites.".to_string())
    };
    match words.first().map(|w| w.to_lowercase()).as_deref() {
        None | Some("list") => {
            let mut lines: Vec<String> = waiting
                .iter()
                .enumerate()
                .map(|(n, i)| {
                    let kind = if i.private {
                        "the invite-only channel "
                    } else {
                        ""
                    };
                    let stranger = if !i.contact {
                        " (not in your contacts)"
                    } else if i.verified {
                        " (verified)"
                    } else {
                        ""
                    };
                    format!(
                        "{}: {}{stranger} invites you to {kind}{}.",
                        n + 1,
                        i.from,
                        i.channel
                    )
                })
                .collect();
            if lines.is_empty() {
                lines.push("No channel invites waiting.".into());
            }
            lines.push(if auto_join {
                "Invites from verified contacts join automatically.".into()
            } else {
                "Invites wait for you to join or decline them.".into()
            });
            Err(lines.join("\n"))
        }
        Some("join" | "accept") => Ok(Command::AcceptInvitation(pick(words.get(1))?)),
        Some("decline" | "reject") => Ok(Command::DeclineInvitation(pick(words.get(1))?)),
        Some("auto") => match words.get(1).map(|w| w.to_lowercase()).as_deref() {
            Some("on") => Ok(Command::SetAutoJoin(true)),
            Some("off") => Ok(Command::SetAutoJoin(false)),
            _ => Err("Type channel invites auto on, or channel invites auto off.".into()),
        },
        _ => Err("Type channel invites, then join N, decline N, or auto on or off.".into()),
    }
}

/// voice on hears a conversation's voices; voice off mutes them.
/// What `pin` or `unpin` asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pin {
    /// On every device of the account.
    Account(bool),
    /// On this device only; `None` follows the account's again.
    Here(Option<bool>),
}

impl Pin {
    fn command(self, target: Target) -> Command {
        match self {
            Pin::Account(on) => Command::SetPinned(target, on),
            Pin::Here(on) => Command::SetLocalPinned(target, on),
        }
    }
}

/// Reads what follows `pin` or `unpin`: nothing for the account, `here`
/// for this device, `here account` to follow the account again; and what
/// is left, a name.
fn pinning(pin: bool, rest: &str) -> (Pin, &str) {
    let (word, after) = split_word(rest);
    if word != "here" {
        return (Pin::Account(pin), rest);
    }
    let (next, name) = split_word(after);
    if matches!(next.as_str(), "account" | "same") {
        (Pin::Here(None), name)
    } else {
        (Pin::Here(Some(pin)), after)
    }
}

/// Words for a list row's pin: ", pinned", ", pinned here", or
/// ", not pinned here" where the account's is pinned.
pub fn pin_words(pinned: bool, local: Option<bool>) -> &'static str {
    match (local, pinned) {
        (Some(true), _) => ", pinned here",
        (Some(false), true) => ", not pinned here",
        (None, true) => ", pinned",
        _ => "",
    }
}

fn voice_muted(word: &str) -> Option<bool> {
    match word.trim().to_lowercase().as_str() {
        "on" | "heard" | "unmute" => Some(false),
        "off" | "muted" | "mute" => Some(true),
        _ => None,
    }
}

/// The audio group: `audio` says what is in use, `audio devices` lists
/// the microphones and speakers, `audio microphone N` and `audio speakers
/// N` choose one (by number, name or default), `audio deafen` turns
/// deafening on or off (or `on` and `off` for one way). `deafened` is how
/// it stands now.
pub fn audio(arg: &str, deafened: bool) -> Result<Command, String> {
    let (word, rest) = split_word(arg);
    let chosen = crate::audio_settings::get();
    let pick = |all: Vec<String>, what: &str| -> Result<Option<String>, String> {
        let rest = rest.trim();
        if rest.is_empty() {
            return Err(format!(
                "Give the {what}'s number from audio devices, or default."
            ));
        }
        if rest.eq_ignore_ascii_case("default") {
            return Ok(None);
        }
        if let Some(name) = rest
            .parse::<usize>()
            .ok()
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| all.get(n))
        {
            return Ok(Some(name.clone()));
        }
        let lower = rest.to_lowercase();
        all.iter()
            .find(|d| d.to_lowercase().contains(&lower))
            .map(|d| Some(d.clone()))
            .ok_or_else(|| {
                format!("There is no {what} called {rest}. Type audio devices to list them.")
            })
    };
    let shown = |d: &Option<String>| d.clone().unwrap_or_else(|| "the default".into());
    match word.as_str() {
        "" | "show" => Err(format!(
            "Microphone: {}. Speakers: {}. {}",
            shown(&chosen.microphone),
            shown(&chosen.speakers),
            if deafened {
                "Deafened: nobody's voice plays."
            } else {
                "Not deafened."
            }
        )),
        "devices" | "list" => {
            let list = |all: Vec<String>| {
                if all.is_empty() {
                    "  none found".to_string()
                } else {
                    all.iter()
                        .enumerate()
                        .map(|(n, d)| format!("  {}: {d}", n + 1))
                        .collect::<Vec<_>>()
                        .join("\n")
                }
            };
            Err(format!(
                "Microphones:\n{}\nSpeakers:\n{}\nIn use: microphone {}, speakers {}.",
                list(crate::audio::input_devices()),
                list(crate::audio::output_devices()),
                shown(&chosen.microphone),
                shown(&chosen.speakers),
            ))
        }
        "microphone" | "mic" | "input" => Ok(Command::UseDevices {
            microphone: pick(crate::audio::input_devices(), "microphone")?,
            speakers: chosen.speakers,
        }),
        "speakers" | "speaker" | "output" => Ok(Command::UseDevices {
            microphone: chosen.microphone,
            speakers: pick(crate::audio::output_devices(), "speakers")?,
        }),
        "deafen" | "deaf" => match rest.trim().to_lowercase().as_str() {
            "" => Ok(Command::SetDeafened(!deafened)),
            "on" => Ok(Command::SetDeafened(true)),
            "off" => Ok(Command::SetDeafened(false)),
            _ => Err("Type audio deafen, or audio deafen on or off.".into()),
        },
        "undeafen" => Ok(Command::SetDeafened(false)),
        "vox" | "voice-activity" | "hands-free" | "handsfree" => {
            match rest.trim().to_lowercase().as_str() {
                "" => Ok(Command::SetVox(!crate::audio_settings::get().vox)),
                "on" => Ok(Command::SetVox(true)),
                "off" => Ok(Command::SetVox(false)),
                _ => Err(
                    "Type audio vox (voice activity), or audio vox on or off.".into(),
                ),
            }
        }
        _ => Err(
            "Type audio, audio devices, audio microphone N, audio speakers N, audio deafen or audio vox (voice activity)."
                .into(),
        ),
    }
}

const VOLUME_NEEDED: &str =
    "a volume in percent, 0 to 200, or default; or here and a volume for this computer only";
const LOCAL_VOLUME_NEEDED: &str =
    "a volume for this computer in percent, 0 to 200, or account to follow your account's";

/// This computer's own volume as typed: a volume, or account (or same)
/// to follow the account's again.
fn local_volume(word: &str) -> Option<Option<u16>> {
    match word.trim().to_lowercase().as_str() {
        "account" | "same" | "off" => Some(None),
        _ => volume(word).map(Some),
    }
}

/// A volume as typed: 150, 150%, or default (100).
fn volume(word: &str) -> Option<u16> {
    let word = word.trim().to_lowercase();
    if matches!(word.as_str(), "default" | "normal" | "reset") {
        return Some(100);
    }
    word.trim_end_matches('%')
        .parse::<u16>()
        .ok()
        .filter(|v| *v <= heimdall_proto::MAX_VOLUME)
}

/// The contact requests command: lists those who added you, or accepts
/// (adds back) or declines the one numbered.
pub fn contact_requests(arg: &str, waiting: &[ContactRequestInfo]) -> Result<Command, String> {
    let words: Vec<&str> = arg.split_whitespace().collect();
    let pick = |n: Option<&&str>| -> Result<String, String> {
        n.and_then(|n| n.parse::<usize>().ok())
            .and_then(|n| n.checked_sub(1))
            .and_then(|n| waiting.get(n))
            .map(|r| r.address.clone())
            .ok_or_else(|| "Give the request's number from contact requests.".to_string())
    };
    match words.first().map(|w| w.to_lowercase()).as_deref() {
        None | Some("list") => {
            let mut lines: Vec<String> = waiting
                .iter()
                .enumerate()
                .map(|(n, r)| format!("{}: {} wants to add you as a contact.", n + 1, r.who()))
                .collect();
            if lines.is_empty() {
                lines.push("No contact requests waiting.".into());
            } else {
                lines.push(
                    "Accept with contact requests accept N, or decline with contact requests decline N. Declining does not tell them.".into(),
                );
            }
            Err(lines.join("\n"))
        }
        Some("accept" | "add" | "yes") => Ok(Command::AddContact(pick(words.get(1))?)),
        Some("decline" | "reject" | "no") => Ok(Command::DeclineContact(pick(words.get(1))?)),
        _ => Err("Type contact requests, then accept N or decline N.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heimdall_proto::Availability;

    #[test]
    fn voices_are_muted_and_audio_is_chosen() {
        let current = Target::Channel("Lobby".into());
        let muted = |line| match run(line, Some(&current)) {
            Input::Engine(Command::SetVoiceMuted(t, m)) => Some((t, m)),
            _ => None,
        };
        assert_eq!(muted("channel voice off"), Some((current.clone(), true)));
        assert_eq!(muted("channel voice on"), Some((current.clone(), false)));
        assert_eq!(
            muted("contact voice off Sam"),
            Some((Target::Contact("Sam@example.org".into()), true))
        );
        assert!(matches!(run("audio deafen", None), Input::Audio(a) if a == "deafen"));
        assert_eq!(audio("deafen", false), Ok(Command::SetDeafened(true)));
        assert_eq!(audio("deafen", true), Ok(Command::SetDeafened(false)));
        assert_eq!(audio("deafen off", false), Ok(Command::SetDeafened(false)));
        assert_eq!(audio("vox on", false), Ok(Command::SetVox(true)));
        assert_eq!(audio("hands-free off", false), Ok(Command::SetVox(false)));
        assert_eq!(audio("voice-activity on", false), Ok(Command::SetVox(true)));
        assert!(audio("microphone", false).is_err());
        assert!(audio("loud", false).is_err());
    }

    #[test]
    fn conversations_are_pinned_on_the_account_or_here() {
        let current = Target::Channel("Lobby".into());
        let sam = Target::Contact("Sam@example.org".into());
        let got = |line| match run(line, Some(&current)) {
            Input::Engine(c) => Some(c),
            _ => None,
        };
        assert_eq!(
            got("channel pin"),
            Some(Command::SetPinned(current.clone(), true))
        );
        assert_eq!(
            got("channel unpin"),
            Some(Command::SetPinned(current.clone(), false))
        );
        assert_eq!(
            got("channel pin here"),
            Some(Command::SetLocalPinned(current.clone(), Some(true)))
        );
        assert_eq!(
            got("channel unpin here"),
            Some(Command::SetLocalPinned(current.clone(), Some(false)))
        );
        assert_eq!(
            got("channel pin here account"),
            Some(Command::SetLocalPinned(current.clone(), None))
        );
        assert_eq!(
            got("contact pin Sam"),
            Some(Command::SetPinned(sam.clone(), true))
        );
        assert_eq!(
            got("contact unpin here Sam"),
            Some(Command::SetLocalPinned(sam.clone(), Some(false)))
        );
        assert_eq!(
            got("contact pin here account Sam"),
            Some(Command::SetLocalPinned(sam, None))
        );
        assert_eq!(pin_words(true, None), ", pinned");
        assert_eq!(pin_words(true, Some(false)), ", not pinned here");
        assert_eq!(pin_words(false, Some(true)), ", pinned here");
        assert_eq!(pin_words(false, None), "");
    }

    #[test]
    fn volumes_are_set_for_contacts_and_channels() {
        let current = Target::Channel("Lobby".into());
        let set = |line| match run(line, Some(&current)) {
            Input::Engine(Command::SetVolume(t, v)) => Some((t, v)),
            _ => None,
        };
        assert_eq!(set("channel volume 50"), Some((current.clone(), 50)));
        assert_eq!(set("channel volume 150%"), Some((current.clone(), 150)));
        assert_eq!(set("channel volume default"), Some((current.clone(), 100)));
        assert_eq!(set("channel volume 250"), None);
        assert_eq!(
            set("contact volume 120 Sam"),
            Some((Target::Contact("Sam@example.org".into()), 120))
        );
        let here = |line| match run(line, Some(&current)) {
            Input::Engine(Command::SetLocalVolume(t, v)) => Some((t, v)),
            _ => None,
        };
        assert_eq!(
            here("channel volume here 60"),
            Some((current.clone(), Some(60)))
        );
        assert_eq!(
            here("channel volume here account"),
            Some((current.clone(), None))
        );
        assert_eq!(here("channel volume here loud"), None);
        assert_eq!(
            here("contact volume here 150% Sam"),
            Some((Target::Contact("Sam@example.org".into()), Some(150)))
        );
        assert_eq!(
            here("contact volume here same Sam"),
            Some((Target::Contact("Sam@example.org".into()), None))
        );
    }

    #[test]
    fn contact_requests_are_listed_and_answered() {
        let waiting = vec![
            ContactRequestInfo {
                name: "kim".into(),
                address: "kim@example.org".into(),
                display_name: None,
                since: 1,
            },
            ContactRequestInfo {
                name: "lee@example.net".into(),
                address: "lee@example.net".into(),
                display_name: Some("Lee Park".into()),
                since: 2,
            },
        ];
        let list = contact_requests("", &waiting).unwrap_err();
        assert!(list.contains("1: kim@example.org wants to add you as a contact."));
        assert!(list.contains("2: Lee Park (lee@example.net) wants"));
        assert_eq!(
            contact_requests("accept 2", &waiting),
            Ok(Command::AddContact("lee@example.net".into()))
        );
        assert_eq!(
            contact_requests("decline 1", &waiting),
            Ok(Command::DeclineContact("kim@example.org".into()))
        );
        assert!(contact_requests("accept 3", &waiting).is_err());
        assert_eq!(
            contact_requests("", &[]).unwrap_err(),
            "No contact requests waiting."
        );
        assert!(matches!(
            run("contact requests accept 1", None),
            Input::ContactRequests(a) if a == "accept 1"
        ));
    }

    #[test]
    fn help_shows_staff_commands_only_to_those_who_may_use_them() {
        let heads = |text: &str| -> Vec<String> {
            text.lines()
                .filter_map(|l| l.split_once(':').map(|(h, _)| h.to_string()))
                .filter(|h| h.starts_with("Channel ") || h.starts_with("Server "))
                .collect()
        };
        let plain = help(None, None);
        assert!(plain.contains("Talking:") && plain.contains("Other:"));
        assert!(plain.contains("history report N REASON"));
        assert!(heads(&plain).is_empty(), "{:?}", heads(&plain));
        assert_eq!(
            heads(&help(None, Some(Level::Moderator))),
            ["Channel staff"]
        );
        assert_eq!(
            heads(&help(None, Some(Level::Admin))),
            ["Channel staff", "Channel admins"]
        );
        assert_eq!(
            heads(&help(None, Some(Level::Owner))),
            ["Channel staff", "Channel admins", "Channel owners"]
        );
        assert_eq!(
            heads(&help(Some(ServerRole::Moderator), None)),
            ["Server moderators"]
        );
        assert_eq!(
            heads(&help(Some(ServerRole::Admin), None)),
            ["Server moderators", "Server admins"]
        );
        let owner = help(Some(ServerRole::Owner), Some(Level::Owner));
        assert_eq!(heads(&owner).len(), 6);
        assert!(owner.contains("server staff NAME"));
        // The level that counts is the highest on any channel.
        let mut items = items();
        assert_eq!(highest_level(&items), None);
        for (i, level) in [Level::Moderator, Level::Admin].into_iter().enumerate() {
            items.push(Item::Channel(ChannelInfo {
                name: format!("Staffed{i}"),
                level: Some(level),
                ..Default::default()
            }));
        }
        assert_eq!(highest_level(&items), Some(Level::Admin));
    }

    #[test]
    fn reports_name_someone_and_say_why() {
        let lobby = Target::Channel("Lobby".into());
        assert!(matches!(
            run("contact report sam@example.org spam links", None),
            Input::Engine(Command::Report { who, conversation: None, reason, quoted: None })
                if who == "sam@example.org" && reason == "spam links"
        ));
        assert!(matches!(
            run("channel report Sam shouting", Some(&lobby)),
            Input::Engine(Command::Report { who, conversation: Some(c), reason, quoted: None })
                if who == "Sam" && c == lobby && reason == "shouting"
        ));
        assert!(matches!(
            run("ch report Sam shouting in Lobby", None),
            Input::Engine(Command::Report { conversation: Some(c), reason, .. })
                if c == lobby && reason == "shouting"
        ));
        assert!(matches!(
            run("history report 2 threats", None),
            Input::ReportItem { item: Pick::Number(2), reason } if reason == "threats"
        ));
        assert!(matches!(
            run("history report last spam", None),
            Input::ReportItem {
                item: Pick::Last,
                ..
            }
        ));
        // Who, and why, are both needed.
        for line in [
            "contact report",
            "contact report Sam",
            "channel report Sam",
            "history report",
            "history report 2",
            "history report two spam",
        ] {
            assert!(matches!(run(line, Some(&lobby)), Input::Say(_)), "{line}");
        }

        use crate::history::{HistoryItem, ItemKind};
        let item = |own: bool| HistoryItem {
            id: 7,
            room: "r".into(),
            seq: 3,
            uid: "u".into(),
            at: 0,
            from: "sam@example.org".into(),
            name: "Sam".into(),
            own,
            kind: ItemKind::Text {
                text: "you will regret it".into(),
            },
            reply: None,
            reactions: Vec::new(),
        };
        let theirs = item(false);
        // The item's words, as a line: never the signed message.
        assert_eq!(
            report_item(Some(lobby.clone()), Ok(&theirs), " threats "),
            Ok(Command::Report {
                who: "sam@example.org".into(),
                conversation: Some(lobby.clone()),
                reason: "threats".into(),
                quoted: Some(theirs.line()),
            })
        );
        assert!(theirs.line().contains("you will regret it"));
        assert!(report_item(Some(lobby.clone()), Ok(&item(true)), "x").is_err());
        assert!(report_item(Some(lobby.clone()), Ok(&theirs), " ").is_err());
        assert!(report_item(None, Ok(&theirs), "threats").is_err());

        // Deleting: from this device anything; for everyone one's own, or
        // anyone's in a channel for its staff, asked about first.
        assert!(matches!(
            run("history delete 2", None),
            Input::DeleteItem {
                item: Pick::Number(2),
                everywhere: false
            }
        ));
        assert!(matches!(
            run("history delete last everyone", None),
            Input::DeleteItem {
                item: Pick::Last,
                everywhere: true
            }
        ));
        for line in ["history delete", "history delete 2 later"] {
            assert!(matches!(run(line, None), Input::Say(_)), "{line}");
        }
        let sam = Target::Contact("Sam".into());
        assert!(matches!(
            delete_item(Some(sam.clone()), Ok(&theirs), false, false),
            Input::Engine(Command::DeleteItem {
                id: 7,
                everywhere: false,
                ..
            })
        ));
        assert!(matches!(
            delete_item(Some(sam), Ok(&theirs), true, true),
            Input::Say(_)
        ));
        assert!(matches!(
            delete_item(Some(lobby.clone()), Ok(&theirs), true, false),
            Input::Say(_)
        ));
        assert!(matches!(
            delete_item(Some(lobby.clone()), Ok(&theirs), true, true),
            Input::Confirm(
                Command::DeleteItem {
                    everywhere: true,
                    ..
                },
                _
            )
        ));
        assert!(matches!(
            delete_item(Some(lobby.clone()), Ok(&item(true)), true, false),
            Input::Confirm(
                Command::DeleteItem {
                    everywhere: true,
                    ..
                },
                _
            )
        ));
        assert!(matches!(
            delete_item(None, Ok(&theirs), false, false),
            Input::Say(_)
        ));
    }

    #[test]
    fn staff_commands_reach_the_engine() {
        let lobby = Target::Channel("Lobby".into());
        let server = |line: &str| match run(line, None) {
            Input::Engine(Command::Send(ClientMessage::Admin(r))) => Some(r),
            _ => None,
        };
        assert_eq!(
            server("server staff Sam moderator"),
            Some(AdminRequest::SetRole {
                name: "Sam".into(),
                role: Some(ServerRole::Moderator)
            })
        );
        assert_eq!(
            server("server staff Sam none"),
            Some(AdminRequest::SetRole {
                name: "Sam".into(),
                role: None
            })
        );
        assert_eq!(
            server("server staff Sam owner").map(|r| r.needs()),
            Some(ServerRole::Owner)
        );
        assert_eq!(server("server channels"), Some(AdminRequest::Channels));
        assert_eq!(
            server("server dismiss 4"),
            Some(AdminRequest::DismissReport { id: 4 })
        );
        assert_eq!(
            server("server block Help"),
            Some(AdminRequest::BlockName {
                name: "Help".into()
            })
        );
        assert_eq!(
            server("server unblock Help"),
            Some(AdminRequest::UnblockName {
                name: "Help".into()
            })
        );
        assert!(matches!(run("server reports", None), Input::AdminShow));
        for line in ["server close Lobby", "server delete Lobby"] {
            assert!(
                matches!(
                    run(line, None),
                    Input::Confirm(Command::ServerChannel(ServerChannelAction::Close, c), q)
                        if c == "Lobby" && q.starts_with("Delete Lobby")
                ),
                "{line}"
            );
        }
        assert!(matches!(
            run("server channel-remove Sam from Lobby", None),
            Input::Engine(Command::ServerChannel(ServerChannelAction::Remove(n), c))
                if n == "Sam" && c == "Lobby"
        ));
        assert!(matches!(
            run("server channel-allow Sam in Lobby", None),
            Input::Engine(Command::ServerChannel(ServerChannelAction::Allow(n), c))
                if n == "Sam" && c == "Lobby"
        ));
        assert!(matches!(run("server dismiss x", None), Input::Say(_)));
        // A channel's own staff.
        assert!(matches!(
            run("channel mod Sam", Some(&lobby)),
            Input::Engine(Command::Moderate { what: Moderate::Staff(n, Some(Level::Moderator)), .. }) if n == "Sam"
        ));
        assert!(matches!(
            run("channel staff Sam none", Some(&lobby)),
            Input::Engine(Command::Moderate { what: Moderate::Staff(n, None), .. }) if n == "Sam"
        ));
        for line in [
            "channel close",
            "channel close Lobby",
            "channel delete",
            "channel delete Lobby",
        ] {
            assert!(
                matches!(
                    run(line, Some(&lobby)),
                    Input::Confirm(Command::Moderate { channel, what: Moderate::Close }, _) if channel == "Lobby"
                ),
                "{line}"
            );
        }
        assert_eq!(Moderate::Kick("Sam".into()).needs(), Level::Moderator);
        assert_eq!(Moderate::Staff("Sam".into(), None).needs(), Level::Admin);
        assert_eq!(Moderate::Close.needs(), Level::Owner);
    }

    #[test]
    fn admin_state_shows_what_the_role_sees() {
        let settings: heimdall_proto::ServerSettings = serde_json::from_value(serde_json::json!({
            "signups": "approval",
            "talk_seconds": 90,
            "history": {"text_days": 7, "text_count": 500, "voice_hours": 24, "voice_count": 100},
            "invites": {"members": false, "days": 7, "per_member": 0},
            "announcement_days": 7,
            "channels": {"public": "everyone", "private": "staff", "per_account": 5, "members": 0, "auto_join": ["Lobby"]}
        }))
        .unwrap();
        let report = heimdall_proto::Report {
            id: 4,
            from: "kim@example.org".into(),
            about: "sam@example.org".into(),
            room: Some("r".into()),
            channel: Some("Lobby".into()),
            reason: "spam".into(),
            quoted: Some("Sam, 14:02: buy now".into()),
            at: 0,
        };
        let event = Event::Admin {
            pending: vec![heimdall_proto::PendingSignup {
                name: "ana".into(),
                note: String::new(),
                requested_at: 0,
            }],
            accounts: Vec::new(),
            bots: Vec::new(),
            settings,
            reports: vec![report],
            blocked_names: vec!["Help".into()],
        };
        let mut seen = std::collections::HashSet::new();
        // A moderator hears of the report once, not of the sign-up.
        let news = admin_lines(false, &mut seen, Some(ServerRole::Moderator), &event);
        assert_eq!(news.len(), 1, "{news:?}");
        assert!(
            news[0].starts_with("New report 4: kim@example.org reported sam@example.org in Lobby.")
        );
        assert!(admin_lines(false, &mut seen, Some(ServerRole::Moderator), &event).is_empty());
        let shown = admin_lines(true, &mut seen, Some(ServerRole::Moderator), &event);
        assert!(shown.iter().any(|l| l.starts_with("Report 4, ") && l.contains(": kim@example.org reported sam@example.org in Lobby: spam. Quoted: Sam, 14:02: buy now")), "{shown:?}");
        assert!(shown.iter().any(|l| l.contains("not proof")));
        assert!(
            !shown
                .iter()
                .any(|l| l.contains("Blocked") || l.contains("Waiting"))
        );
        // An admin sees the rest: sign-ups, settings and blocked names.
        let mut seen = std::collections::HashSet::new();
        let news = admin_lines(false, &mut seen, Some(ServerRole::Admin), &event);
        assert_eq!(news.len(), 2, "{news:?}");
        let shown = admin_lines(true, &mut seen, Some(ServerRole::Admin), &event);
        assert!(shown.contains(&"Blocked channel names: Help.".to_string()));
        assert!(shown.contains(&"Waiting: ana.".to_string()));
        assert!(shown.contains(&"Channels: public ones created by everyone, invite-only ones by staff; channels per account: 5; members per channel: no limit; everyone joins Lobby.".to_string()), "{shown:?}");
        assert!(admin_lines(true, &mut seen, None, &Event::Say("x".into())).is_empty());
        assert_eq!(report_lines(&[]), ["No reports are waiting."]);
    }

    #[test]
    fn server_channels_read_as_a_line_each() {
        let lobby = heimdall_proto::ServerChannel {
            room: "r1".into(),
            name: Some("Lobby".into()),
            created_at: 0,
            owners: vec!["kim@example.org".into()],
            members: 12,
            online: 3,
            removed: vec!["sam@example.org".into()],
        };
        let hidden = heimdall_proto::ServerChannel {
            room: "ab12".into(),
            name: None,
            created_at: 0,
            owners: Vec::new(),
            members: 1,
            online: 0,
            removed: Vec::new(),
        };
        let lines = server_channel_lines(&[lobby, hidden]);
        assert_eq!(lines[0], "2 channels on the server:");
        assert_eq!(
            lines[1],
            "Lobby: owners kim@example.org; 12 members, 3 online now; removed: sam@example.org."
        );
        assert_eq!(
            lines[2],
            "Invite-only, ID ab12: no owners; 1 member, 0 online now."
        );
        assert_eq!(server_channel_lines(&[]), ["The server has no channels."]);
    }

    #[test]
    fn channel_rows_say_the_staff_level() {
        let row = |level| {
            Item::Channel(ChannelInfo {
                name: "Lobby".into(),
                level,
                ..Default::default()
            })
            .label()
        };
        assert!(row(Some(Level::Admin)).starts_with("Lobby: channel, you are an admin, "));
        assert!(row(Some(Level::Owner)).contains("you are an owner"));
        assert!(!row(None).contains("you are"));
    }

    fn items() -> Vec<Item> {
        vec![
            Item::Channel(ChannelInfo {
                name: "Lobby".into(),
                online: 2,
                can_hear: 3,
                ..Default::default()
            }),
            Item::Channel(ChannelInfo {
                name: "Lab".into(),
                private: true,
                muted: true,
                ..Default::default()
            }),
            Item::Contact(ContactInfo {
                name: "Echo".into(),
                online: true,
                mutual: true,
                ..Default::default()
            }),
            Item::Contact(ContactInfo {
                name: "Sam@example.org".into(),
                display_name: Some("Sam Jones".into()),
                online: true,
                mutual: true,
                status: Status {
                    availability: Availability::Away,
                    message: "walking".into(),
                },
                verified: true,
                can_hear: true,
                ..Default::default()
            }),
        ]
    }

    fn run(line: &str, current: Option<&Target>) -> Input {
        let items = items();
        parse(
            line,
            &Context {
                items: &items,
                current,
            },
        )
    }

    #[test]
    fn history_reply_and_original_pick_items_of_the_history_shown() {
        use crate::history::{HistoryItem, ItemKind, Original, Reply};
        let lobby = Target::Channel("Lobby".into());
        assert!(matches!(
            run("history reply 2 on my way", Some(&lobby)),
            Input::Reply { item: Pick::Number(2), text } if text == "on my way"
        ));
        assert!(matches!(
            run("hist reply last yes", None),
            Input::Reply { item: Pick::Last, text } if text == "yes"
        ));
        assert!(matches!(
            run("history original 3", None),
            Input::Original(Pick::Number(3))
        ));
        assert!(matches!(
            run("history react 2 👍", None),
            Input::React { item: Pick::Number(2), emoji } if emoji == "👍"
        ));
        assert!(matches!(run("history react 2", None), Input::Say(_)));
        assert!(matches!(
            run("history emoji thumbs up", None),
            Input::Say(text) if text.contains("👍 thumbs up (:+1:") || text.contains("👍 thumbs up (:thumbsup:")
        ));
        // No number, no text, or a number that is none: told how.
        for line in [
            "history reply",
            "history reply 2",
            "history reply 0 hello",
            "history reply two hello",
            "history original",
            "history original 2 extra",
        ] {
            assert!(matches!(run(line, None), Input::Say(_)), "{line}");
        }
        // history NAME still shows a conversation.
        assert!(matches!(
            run("history Lobby", None),
            Input::Engine(Command::History(t)) if t == lobby
        ));

        let item = |id: i64, own: bool, text: &str, reply: Option<Reply>| HistoryItem {
            id,
            room: "r".into(),
            seq: 0,
            uid: format!("uid-{id}"),
            at: 0,
            from: "sam@example.org".into(),
            name: if own { "You".into() } else { "Sam".into() },
            own,
            kind: ItemKind::Text { text: text.into() },
            reply,
            reactions: Vec::new(),
        };
        let answers = |original| {
            Some(Reply {
                uid: "uid-7".into(),
                original,
            })
        };
        let shown = vec![
            item(7, false, "where are you", None),
            item(
                8,
                true,
                "on my way",
                answers(Original::Known {
                    id: 7,
                    from: "sam@example.org".into(),
                    name: "Sam".into(),
                    own: false,
                    excerpt: "where are you".into(),
                }),
            ),
            item(9, true, "hello", answers(Original::Deleted)),
            item(10, true, "again", answers(Original::Unknown)),
        ];
        assert_eq!(Pick::Number(2).of(&shown).unwrap().id, 8);
        assert_eq!(Pick::Last.of(&shown).unwrap().id, 7);
        assert!(Pick::Number(5).of(&shown).is_err());
        assert!(Pick::Number(1).of(&[]).is_err());
        assert!(Pick::Last.of(&shown[1..]).is_err());
        let lines = history_lines(&shown);
        assert!(lines[0].starts_with("1. Sam, "));
        assert!(lines[1].starts_with("2. You, "));
        assert!(lines[1].ends_with(", replying to Sam, \"where are you\": on my way"));
        assert!(original_line(&shown[1], &shown).starts_with("It answers 1. Sam, "));
        // The original is kept but not in the list shown.
        assert_eq!(
            original_line(&shown[1], &shown[1..]),
            "It answers a message from Sam that is not in the history shown: \"where are you\""
        );
        assert_eq!(
            original_line(&shown[2], &shown),
            "The message it answers was deleted."
        );
        assert_eq!(
            original_line(&shown[3], &shown),
            "The message it answers is not on this computer."
        );
        assert_eq!(
            original_line(&shown[0], &shown),
            "That item does not answer another."
        );
    }

    #[test]
    fn messages_go_to_the_chosen_or_named_conversation() {
        let current = Target::Channel("Lobby".into());
        match run("msg on my way: soon", Some(&current)) {
            Input::Engine(Command::SendMessage { to, text, .. }) => {
                assert_eq!(to, current);
                assert_eq!(text, "on my way: soon");
            }
            other => panic!("{other:?}"),
        }
        match run("msg sam: hello", Some(&current)) {
            Input::Engine(Command::SendMessage { to, text, .. }) => {
                assert_eq!(to, Target::Contact("Sam@example.org".into()));
                assert_eq!(text, "hello");
            }
            other => panic!("{other:?}"),
        }
        // Not a shortened name: that is part of the message.
        match run("msg s: hi", Some(&current)) {
            Input::Engine(Command::SendMessage { to, text, .. }) => {
                assert_eq!(to, current);
                assert_eq!(text, "s: hi");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(run("msg", Some(&current)), Input::Say(_)));
    }

    #[test]
    fn keeping_history_and_playing_missed_turns() {
        let current = Target::Contact("Sam@example.org".into());
        match run("history keep 7 24", Some(&current)) {
            Input::Engine(Command::SetRetention(to, r)) => {
                assert_eq!(to, current);
                assert_eq!((r.text_days, r.voice_hours), (7, 24));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            run("history keep lobby off", Some(&current)),
            Input::Engine(Command::SetRetention(Target::Channel(_), Retention::NONE))
        ));
        assert!(matches!(
            run("channel keep 1 2 in lobby", None),
            Input::Engine(Command::Moderate {
                what: Moderate::History(_),
                ..
            })
        ));
        assert!(matches!(
            run("play again", None),
            Input::Engine(Command::PlayAgain)
        ));
        assert!(matches!(
            run("play", Some(&current)),
            Input::Engine(Command::PlayMissed(_))
        ));
        assert!(matches!(
            run("history clear all", None),
            Input::Confirm(Command::ClearHistory(None), _)
        ));
    }

    #[test]
    fn empty_line_and_talk_toggle() {
        assert!(matches!(run("", None), Input::Toggle));
        assert!(matches!(run("  talk ", None), Input::Toggle));
        assert!(matches!(run("stop", None), Input::Stop));
    }

    #[test]
    fn talk_subcommands() {
        assert!(matches!(run("talk on", None), Input::Engine(Command::Talk)));
        assert!(matches!(run("talk off", None), Input::Stop));
        assert!(matches!(
            run("talk toggle", None),
            Input::Engine(Command::TalkToggle)
        ));
        assert!(matches!(
            run("talk reply", None),
            Input::Engine(Command::TalkReply)
        ));
        assert!(matches!(run("talk status", None), Input::TalkStatus));
        assert!(matches!(
            run("talk mode reply", None),
            Input::Engine(Command::SetTalkMode(TalkMode::LastHeard))
        ));
        assert!(matches!(
            run("talk mode selected", None),
            Input::Engine(Command::SetTalkMode(TalkMode::Selected))
        ));
        assert!(matches!(run("talk mode sideways", None), Input::Say(_)));
        assert!(
            matches!(run("talk lobby", None), Input::TalkTo(Target::Channel(n)) if n == "Lobby")
        );
        assert!(
            matches!(run("talk to lobby", None), Input::TalkTo(Target::Channel(n)) if n == "Lobby")
        );
    }

    #[test]
    fn talk_status_lines() {
        let mut t = TalkState::default();
        t.event(&Event::TalkTargets {
            mode: TalkMode::LastHeard,
            selected: Some(Target::Channel("Lobby".into())),
            last_heard: Some(Target::Contact("kim@example.org".into())),
        });
        t.event(&Event::Talking {
            on: true,
            to: Some(Target::Channel("Lobby".into())),
            scripted: false,
        });
        assert_eq!(
            t.describe(true),
            "connected: yes\ntalking: Lobby\nmode: reply\nselected: Lobby\nlast heard: kim@example.org"
        );
        t.event(&Event::Reconnecting);
        assert!(t.describe(false).contains("talking: no"));
    }

    #[test]
    fn conversations_by_number_name_or_prefix() {
        let items = items();
        assert_eq!(find("1", &items).unwrap().name(), "Lobby");
        assert_eq!(find("lobby", &items).unwrap().name(), "Lobby");
        assert_eq!(find("sa", &items).unwrap().name(), "Sam@example.org");
        assert_eq!(find("Lab", &items).unwrap().name(), "Lab");
        let e = find("l", &items).unwrap_err();
        assert!(e.contains("Lobby or Lab"), "{e}");
        assert!(find("9", &items).is_err());
        assert!(find("0", &items).is_err());
        assert!(find("zed", &items).is_err());
        assert!(matches!(run("go ech", None), Input::Go(Target::Contact(n)) if n == "Echo"));
    }

    #[test]
    fn removing_a_contact_asks_first() {
        let current = Target::Contact("Sam@example.org".into());
        assert!(matches!(
            run("contact remove", Some(&current)),
            Input::Confirm(Command::Remove(_), _)
        ));
        assert!(matches!(
            run("channel leave lobby", None),
            Input::Engine(Command::Remove(Target::Channel(n))) if n == "Lobby"
        ));
        // An invite-only channel takes a new invitation to come back.
        assert!(matches!(
            run("channel leave lab", None),
            Input::Confirm(Command::Remove(Target::Channel(n)), _) if n == "Lab"
        ));
        assert!(matches!(run("contact remove", None), Input::Say(_)));
    }

    #[test]
    fn status_with_a_message() {
        match run("status away out for lunch", None) {
            Input::Engine(Command::SetStatus(s)) => {
                assert_eq!(s.availability, Availability::Away);
                assert_eq!(s.message, "out for lunch");
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            run("back", None),
            Input::Engine(Command::SetStatus(s)) if s == Status::default()
        ));
        assert!(matches!(run("status sleepy", None), Input::Say(_)));
    }

    #[test]
    fn moderation_on_the_chosen_or_named_channel() {
        let lobby = Target::Channel("Lobby".into());
        assert!(matches!(
            run("channel ban kim@example.net", Some(&lobby)),
            Input::Confirm(Command::Moderate { channel, what: Moderate::Ban(a) }, _)
                if channel == "Lobby" && a == "kim@example.net"
        ));
        // Letters that grow when lowered before "in" do not shift the split.
        assert!(matches!(
            run("channel ban \u{130}\u{130}\u{130}\u{130} in lab", Some(&lobby)),
            Input::Confirm(Command::Moderate { channel, what: Moderate::Ban(a) }, q)
                if channel == "Lab" && a == "\u{130}\u{130}\u{130}\u{130}" && q.contains("new key")
        ));
        assert!(matches!(
            run("channel kick \u{130}\u{130}\u{130}\u{130} IN Lab", Some(&lobby)),
            Input::Engine(Command::Moderate { channel, what: Moderate::Kick(a) })
                if channel == "Lab" && a == "\u{130}\u{130}\u{130}\u{130}"
        ));
        assert!(matches!(
            run("ch limit 30 in lab", Some(&lobby)),
            Input::Engine(Command::Moderate { channel, what: Moderate::TalkLimit(30) })
                if channel == "Lab"
        ));
        assert!(matches!(run("channel info", None), Input::Say(_)));
        let sam = Target::Contact("Sam@example.org".into());
        assert!(
            matches!(run("channel info", Some(&sam)), Input::Say(e) if e.contains("not a channel"))
        );
        // A welcome is free text: "in" stays in it.
        assert!(matches!(
            run("channel welcome Join in Lab", Some(&lobby)),
            Input::Engine(Command::Moderate { channel, what: Moderate::Welcome(t) })
                if channel == "Lobby" && t == "Join in Lab"
        ));
        assert!(matches!(
            run("channel private in Lab", Some(&lobby)),
            Input::Confirm(Command::Moderate { channel, what: Moderate::MakePrivate }, _)
                if channel == "Lab"
        ));
        // A bare name says which channel; anything else is not taken.
        assert!(matches!(
            run("channel public Lab", Some(&lobby)),
            Input::Confirm(Command::Moderate { channel, what: Moderate::MakePublic }, _)
                if channel == "Lab"
        ));
        assert!(matches!(
            run("channel private nonsense", Some(&lobby)),
            Input::Say(_)
        ));
    }

    #[test]
    fn channel_subcommands() {
        let lobby = Target::Channel("Lobby".into());
        assert!(matches!(
            run("channel create private Book club", None),
            Input::Engine(Command::CreatePrivateChannel(n)) if n == "Book club"
        ));
        // Invite-only unless public is asked for.
        assert!(matches!(
            run("ch create Book club", None),
            Input::Engine(Command::CreatePrivateChannel(n)) if n == "Book club"
        ));
        assert!(matches!(
            run("channel create public Book club", None),
            Input::Engine(Command::CreateChannel(n)) if n == "Book club"
        ));
        assert!(matches!(run("channel create public", None), Input::Say(_)));
        assert!(matches!(
            run("channel join heimdall://channel/example.org/Lab", None),
            Input::Engine(Command::JoinLink(_))
        ));
        assert!(matches!(
            run("channel join Lab", None),
            Input::Engine(Command::AddChannel(n)) if n == "Lab"
        ));
        assert!(matches!(
            run("channel who lab", Some(&lobby)),
            Input::Engine(Command::Who(n)) if n == "Lab"
        ));
        assert!(matches!(
            run("channel share", Some(&lobby)),
            Input::Engine(Command::ChannelLink(n)) if n == "Lobby"
        ));
        assert!(matches!(
            run("channel invite Sam in Lab", Some(&lobby)),
            Input::Engine(Command::InviteToChannel { channel, who })
                if channel == "Lab" && who == "Sam"
        ));
        assert!(matches!(
            run("channel invitations join 1", None),
            Input::Invitations(a) if a == "join 1"
        ));
    }

    #[test]
    fn keys_and_devices() {
        assert!(matches!(
            run("account link 1234 5678", None),
            Input::Engine(Command::LinkDevice(c)) if c == "12345678"
        ));
        assert!(matches!(
            run("account recover  one two\tthree", None),
            Input::Engine(Command::Recover(w)) if w.expose() == "one two three"
        ));
        assert!(matches!(
            run("account startover", None),
            Input::Confirm(Command::StartOver, _)
        ));
        assert!(
            matches!(run("contact words sam", None), Input::Engine(Command::SafetyWords(n)) if n == "Sam@example.org")
        );
        assert!(matches!(run("contact verify lobby", None), Input::Say(_)));
    }

    #[test]
    fn account_and_invitation_commands() {
        let ctx = Context {
            items: &[],
            current: None,
        };
        let parse = |line: &str| parse(line, &ctx);
        assert!(matches!(parse("account password"), Input::ChangePassword));
        assert!(matches!(parse("account paste"), Input::PasteLink));
        assert!(matches!(
            parse("account devices"),
            Input::Engine(Command::Send(ClientMessage::ListDevices))
        ));
        assert!(matches!(
            parse("account forget-device 2"),
            Input::ForgetDevice(2)
        ));
        assert!(matches!(parse("account forget-device x"), Input::Say(_)));
        assert!(matches!(
            parse("account logout-device 3"),
            Input::ForgetDevice(3)
        ));
        let security = |line: &str| match parse(line) {
            Input::Engine(Command::Send(ClientMessage::Security { request })) => Some(request),
            Input::Confirm(Command::Send(ClientMessage::Security { request }), _) => Some(request),
            _ => None,
        };
        assert_eq!(security("account security"), Some(SecurityRequest::Status));
        assert_eq!(
            security("account totp on"),
            Some(SecurityRequest::TotpStart)
        );
        assert_eq!(
            security("account totp confirm 123 456"),
            Some(SecurityRequest::TotpConfirm {
                code: "123456".into()
            })
        );
        assert_eq!(
            security("account totp off abcd-efgh"),
            Some(SecurityRequest::TotpOff {
                code: "abcd-efgh".into()
            })
        );
        assert!(matches!(parse("account totp off"), Input::Say(_)));
        assert_eq!(
            security("account backup-codes 123456"),
            Some(SecurityRequest::NewBackupCodes {
                code: "123456".into()
            })
        );
        assert_eq!(
            security("account passkey remove 3"),
            Some(SecurityRequest::RemovePasskey { id: 3 })
        );
        assert!(matches!(parse("account passkey remove x"), Input::Say(_)));
        assert_eq!(
            security("account approve bcdf-ghjk"),
            Some(SecurityRequest::ApproveBrowser {
                code: "bcdf-ghjk".into()
            })
        );
        assert!(matches!(
            parse("account code 123 456"),
            Input::Engine(Command::SecondFactor(c)) if c.expose() == "123456"
        ));
        assert!(matches!(parse("account code"), Input::Say(_)));
        let invite = |line: &str| match parse(line) {
            Input::Engine(Command::Send(ClientMessage::Invite { request })) => Some(request),
            _ => None,
        };
        assert_eq!(
            invite("server invite create"),
            Some(InviteRequest::Create {
                uses: None,
                days: None
            })
        );
        assert_eq!(
            invite("server invite create 5 30"),
            Some(InviteRequest::Create {
                uses: Some(5),
                days: Some(30)
            })
        );
        assert_eq!(invite("server invite list"), Some(InviteRequest::List));
        assert_eq!(invite("server invites"), Some(InviteRequest::List));
        assert_eq!(
            invite("server invite revoke 3"),
            Some(InviteRequest::Revoke { id: 3 })
        );
        assert_eq!(invite("server invite revoke"), None);
        assert_eq!(invite("server invite create lots"), None);

        let devices = [
            DeviceInfo {
                id: 7,
                name: "Phone".into(),
                created_at: 0,
                last_seen: None,
                this_device: false,
            },
            DeviceInfo {
                id: 3,
                name: "Laptop".into(),
                created_at: 0,
                last_seen: Some(5),
                this_device: true,
            },
        ];
        let (command, question) = forget_device(1, &devices).unwrap();
        assert!(matches!(
            command,
            Command::Send(ClientMessage::ForgetDevice { device: Some(7) })
        ));
        assert!(question.contains("Phone"));
        assert!(
            forget_device(2, &devices)
                .unwrap_err()
                .contains("account logout")
        );
        assert!(forget_device(3, &devices).is_err());
        let lines = device_lines(&devices);
        assert!(lines.starts_with("1: Phone, logged in"), "{lines}");
        assert!(lines.contains("2: Laptop (this device)"), "{lines}");
    }

    #[test]
    fn admin_requests() {
        assert!(matches!(
            run("server signups approval", None),
            Input::Engine(Command::Send(ClientMessage::Admin(
                AdminRequest::SetSettings { change }
            ))) if change.signups == Some(SignupMode::Approval)
        ));
        let set = |line| match run(line, None) {
            Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::SetSettings {
                change,
            }))) => Some(change),
            _ => None,
        };
        assert_eq!(
            set("server set name Hilltop Radio")
                .unwrap()
                .name
                .as_deref(),
            Some("Hilltop Radio")
        );
        assert_eq!(
            set("server set name off").unwrap().name.as_deref(),
            Some("")
        );
        assert_eq!(set("server set turn 10m").unwrap().talk_seconds, Some(600));
        assert_eq!(
            set("server set voice-hours 48").unwrap().voice_hours,
            Some(48)
        );
        assert_eq!(
            set("server set member-invites off").unwrap().members_invite,
            Some(false)
        );
        assert_eq!(set("server set colour blue"), None);
        assert_eq!(set("server set text-days lots"), None);
        assert!(matches!(
            run("server approve ana", None),
            Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::Approve { name }))) if name == "ana"
        ));
        assert!(matches!(run("server approve", None), Input::Say(_)));
    }

    #[test]
    fn planning_a_restart() {
        let plan = |line| match run(line, None) {
            Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::PlanRestart {
                seconds,
                reason,
            }))) => Some((seconds, reason)),
            _ => None,
        };
        assert_eq!(plan("server restart 5m"), Some((300, None)));
        assert_eq!(
            plan("server restart 1h30m Updating the server."),
            Some((5_400, Some("Updating the server.".into())))
        );
        assert_eq!(plan("server restart 10"), Some((600, None)), "minutes");
        assert!(matches!(
            run("server restart off", None),
            Input::Engine(Command::Send(ClientMessage::Admin(
                AdminRequest::CancelRestart
            )))
        ));
        assert!(matches!(run("server restart soon", None), Input::Say(_)));
        for (typed, want) in [
            ("server turn 90s", 90),
            ("server turn 2m", 120),
            ("server turn 45", 45),
            ("server talk-limit 90s", 90),
            ("server set talk-limit 2m", 120),
            ("server set turn 30", 30),
        ] {
            assert!(
                matches!(
                    run(typed, None),
                    Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::SetSettings { change }))) if change.talk_seconds == Some(want)
                ),
                "{typed}"
            );
        }
        assert!(matches!(
            run("server make-admin Sam", None),
            Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::SetRole { name, role: Some(ServerRole::Admin) }))) if name == "Sam"
        ));
        assert!(matches!(
            run("server remove-admin Sam", None),
            Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::SetRole {
                role: None,
                ..
            })))
        ));
        assert!(matches!(run("server restart", None), Input::Say(_)));
    }

    #[test]
    fn labels_read_like_the_desktop_app() {
        let items = items();
        assert_eq!(items[0].label(), "Lobby: channel, 3 can hear, 2 online");
        assert_eq!(
            items[1].label(),
            "Lab: invite-only channel, nobody else can hear, nobody online, notifications muted"
        );
        assert_eq!(
            items[2].label(),
            "Echo: test contact, plays back what you say"
        );
        assert!(
            items[3]
                .label()
                .starts_with("Sam Jones (Sam@example.org): contact, online, away")
        );
        assert!(items[3].label().ends_with(", verified"));
    }

    #[test]
    fn who_can_hear_mute_read_aloud_and_settings() {
        let lobby = Target::Channel("Lobby".into());
        let sam = Target::Contact("Sam@example.org".into());
        assert!(matches!(
            run("channel hear", Some(&lobby)),
            Input::Engine(Command::WhoCanHear(t)) if t == lobby
        ));
        assert!(matches!(
            run("ch hear Lobby", None),
            Input::Engine(Command::WhoCanHear(t)) if t == lobby
        ));
        assert!(matches!(
            run("contact hear sam", None),
            Input::Engine(Command::WhoCanHear(t)) if t == sam
        ));
        assert!(matches!(
            run("channel mute in Lobby", None),
            Input::Engine(Command::SetMuted(t, true)) if t == lobby
        ));
        assert!(matches!(
            run("contact unmute", Some(&sam)),
            Input::Engine(Command::SetMuted(t, false)) if t == sam
        ));
        assert!(matches!(
            run("channel read off in Lobby", None),
            Input::Engine(Command::SetReadAloud(t, Some(false))) if t == lobby
        ));
        assert!(matches!(
            run("contact read default sam", None),
            Input::Engine(Command::SetReadAloud(t, None)) if t == sam
        ));
        assert!(matches!(
            run("contact read loudly", Some(&sam)),
            Input::Say(_)
        ));
        assert!(matches!(
            run("status invisible", None),
            Input::Engine(Command::SetStatus(s)) if s.availability == Availability::Invisible
        ));
        assert!(matches!(
            run("settings set say-listeners off", None),
            Input::Settings(crate::settings::Ask::Set(n, v)) if n == "say-listeners" && v == "off"
        ));
        assert!(matches!(
            run("settings", None),
            Input::Settings(crate::settings::Ask::List)
        ));
    }

    #[test]
    fn unknown_words_point_to_help() {
        assert!(matches!(run("frobnicate", None), Input::Say(e) if e.contains("help")));
    }
}
