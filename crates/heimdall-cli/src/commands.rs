//! What the user types, turned into what to do. Kept apart from the
//! terminal so it can be tested anywhere.

use heimdall_core::engine::{Command, Moderate, describe_status};
use heimdall_proto::moderation::Domains;
use heimdall_proto::{
    AdminRequest, Availability, ChannelInfo, ClientMessage, ContactInfo, Retention, SignupMode,
    Status, Target, is_echo,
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
                let online = match c.online {
                    0 => "nobody online".to_string(),
                    1 => "1 online".to_string(),
                    n => format!("{n} online"),
                };
                let kind = if c.private {
                    "invite-only channel"
                } else {
                    "channel"
                };
                format!("{}: {kind}, {online}", c.name)
            }
            Item::Contact(c) if is_echo(&c.name) => {
                format!("{}: test contact, plays back what you say", c.name)
            }
            Item::Contact(c) => {
                let state = if !c.mutual {
                    "has not added you back".to_string()
                } else if !c.online {
                    "offline".to_string()
                } else if c.status == Status::default() {
                    "online".to_string()
                } else {
                    format!("online, {}", describe_status(&c.status))
                };
                let verified = if c.verified { ", verified" } else { "" };
                format!("{}: contact, {state}{verified}", c.name)
            }
        }
    }
}

/// What a line asks for.
#[derive(Debug)]
pub enum Input {
    /// Start talking to the chosen conversation, or stop if talking.
    Toggle,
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
    Log(heimdall_core::logs::Level),
    /// The sounds command, with what followed it.
    Sounds(String),
    /// Log out for good on this computer.
    Logout,
    Login,
    Quit,
    /// Something to tell the user instead.
    Say(String),
}

/// What a line is read against.
pub struct Context<'a> {
    pub items: &'a [Item],
    pub current: Option<&'a Target>,
}

pub const HELP: &str = "\
Talking: F1, or Enter on an empty line, starts talking to the chosen conversation; press again to stop. stop also stops.
Conversations: list (or l) numbers them. go NAME or go NUMBER chooses one; a name can be shortened.
  join CHANNEL, create CHANNEL, add CONTACT, remove [NAME], who [CHANNEL].
  create private CHANNEL makes an invite-only channel. invite NAME [to CHANNEL] invites a contact to one.
  solo [NAME] hears only that conversation; solo off hears them all.
Messages: msg TEXT writes to the chosen conversation; msg NAME: TEXT to another. nudge [NAME] gets a contact's attention, or a channel's for its admins.
History: history [NAME] shows what this device kept. missed says where turns wait. play [NAME] plays the missed turns; play again repeats the last; play stop stops.
  clear [NAME] or clear all deletes history from this device. keep [NAME] DAYS HOURS sets how long the server keeps a contact's messages and voice; keep [NAME] off keeps none.
Status: status available, status away [message], status busy [message].
Contacts: words NAME shows the safety words; verify NAME, unverify NAME; accept NAME takes their new keys.
Devices and keys: link CODE links a new device. recovery makes a new recovery key. recover WORDS restores keys on an unlinked device. startover makes new keys on an unlinked device. changekeys shuts out every other device.
Channel admins: mod [CHANNEL] show, limit SECONDS, kick NAME, ban NAME, unban NAME, admin NAME, unadmin NAME, servers open, servers allow DOMAIN..., servers block DOMAIN..., keep DAYS HOURS or keep off, welcome TEXT or welcome off. keep CHANNEL DAYS HOURS works too.
Server admins: admin shows sign-ups and accounts. signups closed, approval or open. approve NAME, reject NAME, disable NAME, enable NAME. announce TEXT tells everyone. motd TEXT sets the message of the day; motd off clears it.
Sounds: sounds lists the sound packs. sounds NAME uses one; sounds built-in goes back to the built-in sounds. sounds new NAME makes a pack from the built-in sounds, to change. sounds play plays them all.
Other: log off, normal or detailed. login after a disconnect. logout forgets this computer's login and its keys for the account, after asking. quit, or F10.";

/// The help, with the admin commands only for those who may use them: the
/// server's for its admins, channels' for admins of at least one.
pub fn help(server_admin: bool, channel_admin: bool) -> String {
    HELP.lines()
        .filter(|l| channel_admin || !l.starts_with("Channel admins:"))
        .filter(|l| server_admin || !l.starts_with("Server admins:"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Reads one line.
pub fn parse(line: &str, ctx: &Context) -> Input {
    let line = line.trim();
    let (word, rest) = match line.split_once(char::is_whitespace) {
        Some((w, r)) => (w, r.trim()),
        None => (line, ""),
    };
    let word = word.to_lowercase();
    let need = |what: &str| Input::Say(format!("Type {word} followed by {what}."));
    match word.as_str() {
        "" | "talk" | "t" => Input::Toggle,
        "stop" | "s" => Input::Stop,
        "list" | "l" | "ls" => Input::List,
        "help" | "h" | "?" => Input::Help,
        "quit" | "exit" | "q" => Input::Quit,
        "login" => Input::Login,
        "sounds" | "sound" => Input::Sounds(rest.to_string()),
        "logout" => Input::Logout,
        "go" | "g" => match find(rest, ctx.items) {
            Ok(item) => Input::Go(item.target()),
            Err(e) => Input::Say(e),
        },
        "join" if !rest.is_empty() => Input::Engine(Command::AddChannel(rest.to_string())),
        "create" if rest.to_lowercase().starts_with("private ") => Input::Engine(
            Command::CreatePrivateChannel(rest["private ".len()..].trim().to_string()),
        ),
        "create" if !rest.is_empty() => Input::Engine(Command::CreateChannel(rest.to_string())),
        "invite" if !rest.is_empty() => {
            let (who, to) = match rest.to_lowercase().rfind(" to ") {
                Some(at) => (rest[..at].trim(), rest[at + 4..].trim()),
                None => (rest, ""),
            };
            match channel(to, ctx) {
                Ok(channel) => Input::Engine(Command::InviteToChannel {
                    channel,
                    who: who.to_string(),
                }),
                Err(e) => Input::Say(e),
            }
        }
        "invite" => need("a contact's name, and to CHANNEL unless a channel is chosen"),
        "add" if !rest.is_empty() => Input::Engine(Command::AddContact(rest.to_string())),
        "join" | "create" => need("the channel's name"),
        "add" => need("their address"),
        "remove" => match chosen(rest, ctx) {
            Ok(Target::Contact(name)) => Input::Confirm(
                Command::Remove(Target::Contact(name.clone())),
                format!("Remove {name}? Your conversation is closed for both of you."),
            ),
            Ok(target) => Input::Engine(Command::Remove(target)),
            Err(e) => Input::Say(e),
        },
        "who" => match channel(rest, ctx) {
            Ok(name) => Input::Engine(Command::Who(name)),
            Err(e) => Input::Say(e),
        },
        "solo" if rest.eq_ignore_ascii_case("off") => Input::Engine(Command::Solo(None)),
        "solo" => match chosen(rest, ctx) {
            Ok(target) => Input::Engine(Command::Solo(Some(target))),
            Err(e) => Input::Say(e),
        },
        "status" | "back" => status(if word == "back" { "available" } else { rest }),
        "words" | "verify" | "unverify" | "accept" => match contact(rest, ctx) {
            Ok(name) => Input::Engine(match word.as_str() {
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
            rest.split_whitespace().collect::<Vec<_>>().join(" "),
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
        "mod" => moderate(rest, ctx),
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
                    heimdall_core::engine::target_name(&target)
                ),
            ),
            Err(e) => Input::Say(e),
        },
        "keep" => keep(rest, ctx),
        "announce" if !rest.is_empty() => admin(AdminRequest::Announce {
            text: rest.to_string(),
        }),
        "announce" => need("the announcement"),
        "motd" if rest.eq_ignore_ascii_case("off") => admin(AdminRequest::SetMotd { motd: None }),
        "motd" if !rest.is_empty() => admin(AdminRequest::SetMotd {
            motd: Some(rest.to_string()),
        }),
        "motd" => need("the message of the day, or off"),
        "admin" => Input::AdminShow,
        "signups" => match SignupMode::parse(&rest.to_lowercase()) {
            Some(mode) => admin(AdminRequest::SetSignups { mode }),
            None => need("closed, approval or open"),
        },
        "approve" | "reject" | "disable" | "enable" if !rest.is_empty() => {
            let name = rest.to_string();
            admin(match word.as_str() {
                "approve" => AdminRequest::Approve { name },
                "reject" => AdminRequest::Reject { name },
                "disable" => AdminRequest::Disable { name },
                _ => AdminRequest::Enable { name },
            })
        }
        "approve" | "reject" | "disable" | "enable" => need("the account's name"),
        "log" => {
            use heimdall_core::logs::Level;
            match rest.to_lowercase().as_str() {
                "off" => Input::Log(Level::Off),
                "normal" => Input::Log(Level::Normal),
                "detailed" => Input::Log(Level::Detailed),
                _ => need("off, normal or detailed"),
            }
        }
        _ => Input::Say(format!("No command {word}. Type help for the list.")),
    }
}

fn admin(request: AdminRequest) -> Input {
    Input::Engine(Command::Send(ClientMessage::Admin(request)))
}

fn status(rest: &str) -> Input {
    let (word, message) = match rest.split_once(char::is_whitespace) {
        Some((w, m)) => (w, m.trim()),
        None => (rest, ""),
    };
    let availability = match word.to_lowercase().as_str() {
        "available" | "online" | "here" => Availability::Available,
        "away" => Availability::Away,
        "busy" | "dnd" => Availability::Busy,
        _ => {
            return Input::Say(
                "Type status followed by available, away or busy, and a message if you like."
                    .into(),
            );
        }
    };
    Input::Engine(Command::SetStatus(Status {
        availability,
        message: message.to_string(),
    }))
}

/// `msg TEXT` for the chosen conversation, or `msg NAME: TEXT`. The name
/// must be a conversation's whole name, or a contact's without its server,
/// so a message that starts "re:" does not go to someone called Rebecca.
fn message(rest: &str, ctx: &Context) -> Input {
    let named = rest.split_once(':').and_then(|(name, text)| {
        let item = ctx.items.iter().find(|i| {
            let whole = i.name();
            let local = whole.split('@').next().unwrap_or(whole);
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
        _ => Err("Type keep followed by days of messages and hours of voice, or off.".into()),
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

/// A channel admin's command: `mod [CHANNEL] WHAT [ARGS]`.
fn moderate(rest: &str, ctx: &Context) -> Input {
    const WHATS: [&str; 11] = [
        "show", "limit", "kick", "ban", "unban", "admin", "unadmin", "servers", "rules", "keep",
        "welcome",
    ];
    let words: Vec<&str> = rest.split_whitespace().collect();
    // The channel can be left out for the chosen one.
    let (channel_name, args) = match words.first() {
        Some(w) if WHATS.contains(&w.to_lowercase().as_str()) => (None, &words[..]),
        Some(w) => (Some(*w), &words[1..]),
        None => (None, &words[..]),
    };
    let channel = match channel(channel_name.unwrap_or(""), ctx) {
        Ok(c) => c,
        Err(e) => return Input::Say(e),
    };
    let Some(what) = args.first().map(|w| w.to_lowercase()) else {
        return Input::Say("Type mod, the channel if it is not the chosen one, and what to do: show, limit, kick, ban, unban, admin, unadmin or servers.".into());
    };
    let arg = args[1..].join(" ");
    let who = |make: fn(String) -> Moderate| {
        if arg.is_empty() {
            Err(format!("Type mod {what} followed by the person's address."))
        } else {
            Ok(make(arg.clone()))
        }
    };
    let what = match what.as_str() {
        "show" | "rules" => Ok(Moderate::Show),
        "limit" => match arg.parse::<u32>() {
            Ok(seconds) => Ok(Moderate::TalkLimit(seconds)),
            Err(_) => Err(
                "Type mod limit followed by the longest turn in seconds, or 0 for the server's."
                    .into(),
            ),
        },
        "kick" => who(Moderate::Kick),
        "ban" => who(Moderate::Ban),
        "unban" => who(Moderate::Unban),
        "admin" => who(Moderate::MakeAdmin),
        "unadmin" => who(Moderate::RemoveAdmin),
        "keep" => retention(&args[1..]).map(Moderate::History),
        "welcome" if arg.eq_ignore_ascii_case("off") => Ok(Moderate::Welcome(String::new())),
        "welcome" if !arg.is_empty() => Ok(Moderate::Welcome(arg.clone())),
        "welcome" => Err("Type mod welcome followed by the message, or off.".into()),
        "servers" => {
            let domains: Vec<String> = args[2.min(args.len())..]
                .iter()
                .map(|d| d.to_lowercase())
                .collect();
            match args.get(1).map(|w| w.to_lowercase()).as_deref() {
                Some("open") => Ok(Moderate::Servers(Domains::Open)),
                Some("allow") if !domains.is_empty() => {
                    Ok(Moderate::Servers(Domains::Allow(domains)))
                }
                Some("block") if !domains.is_empty() => {
                    Ok(Moderate::Servers(Domains::Block(domains)))
                }
                _ => Err("Type mod servers open, mod servers allow followed by domains, or mod servers block followed by domains.".into()),
            }
        }
        other => Err(format!(
            "No channel command {other}. Type help for the list."
        )),
    };
    match what {
        Ok(what) => Input::Engine(Command::Moderate { channel, what }),
        Err(e) => Input::Say(e),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn help_shows_admin_commands_only_to_admins() {
        let plain = help(false, false);
        assert!(!plain.contains("Server admins:") && !plain.contains("Channel admins:"));
        assert!(plain.contains("Talking:") && plain.contains("Other:"));
        assert!(help(false, true).contains("Channel admins:"));
        assert!(!help(false, true).contains("Server admins:"));
        assert!(help(true, false).contains("Server admins:"));
    }

    fn items() -> Vec<Item> {
        vec![
            Item::Channel(ChannelInfo {
                name: "Lobby".into(),
                online: 2,
                admin: false,
                private: false,
            }),
            Item::Channel(ChannelInfo {
                name: "Lab".into(),
                online: 0,
                admin: false,
                private: true,
            }),
            Item::Contact(ContactInfo {
                name: "Echo".into(),
                online: true,
                mutual: true,
                status: Status::default(),
                verified: false,
            }),
            Item::Contact(ContactInfo {
                name: "Sam@example.org".into(),
                online: true,
                mutual: true,
                status: Status {
                    availability: Availability::Away,
                    message: "walking".into(),
                },
                verified: true,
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
    fn messages_go_to_the_chosen_or_named_conversation() {
        let current = Target::Channel("Lobby".into());
        match run("msg on my way: soon", Some(&current)) {
            Input::Engine(Command::SendMessage { to, text }) => {
                assert_eq!(to, current);
                assert_eq!(text, "on my way: soon");
            }
            other => panic!("{other:?}"),
        }
        match run("msg sam: hello", Some(&current)) {
            Input::Engine(Command::SendMessage { to, text }) => {
                assert_eq!(to, Target::Contact("Sam@example.org".into()));
                assert_eq!(text, "hello");
            }
            other => panic!("{other:?}"),
        }
        // Not a shortened name: that is part of the message.
        match run("msg s: hi", Some(&current)) {
            Input::Engine(Command::SendMessage { to, text }) => {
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
        match run("keep 7 24", Some(&current)) {
            Input::Engine(Command::SetRetention(to, r)) => {
                assert_eq!(to, current);
                assert_eq!((r.text_days, r.voice_hours), (7, 24));
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            run("keep lobby off", Some(&current)),
            Input::Engine(Command::SetRetention(Target::Channel(_), Retention::NONE))
        ));
        assert!(matches!(
            run("mod lobby keep 1 2", None),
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
            run("clear all", None),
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
            run("remove", Some(&current)),
            Input::Confirm(Command::Remove(_), _)
        ));
        assert!(matches!(
            run("remove lobby", None),
            Input::Engine(Command::Remove(Target::Channel(n))) if n == "Lobby"
        ));
        assert!(matches!(run("remove", None), Input::Say(_)));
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
            run("mod ban kim@example.net", Some(&lobby)),
            Input::Engine(Command::Moderate { channel, what: Moderate::Ban(a) })
                if channel == "Lobby" && a == "kim@example.net"
        ));
        assert!(matches!(
            run("mod lab limit 30", Some(&lobby)),
            Input::Engine(Command::Moderate { channel, what: Moderate::TalkLimit(30) })
                if channel == "Lab"
        ));
        assert!(matches!(
            run("mod servers allow Example.org example.net", Some(&lobby)),
            Input::Engine(Command::Moderate { what: Moderate::Servers(Domains::Allow(d)), .. })
                if d == ["example.org", "example.net"]
        ));
        assert!(matches!(run("mod show", None), Input::Say(_)));
        let sam = Target::Contact("Sam@example.org".into());
        assert!(
            matches!(run("mod show", Some(&sam)), Input::Say(e) if e.contains("not a channel"))
        );
    }

    #[test]
    fn keys_and_devices() {
        assert!(matches!(
            run("link 1234 5678", None),
            Input::Engine(Command::LinkDevice(c)) if c == "12345678"
        ));
        assert!(matches!(
            run("recover  one two\tthree", None),
            Input::Engine(Command::Recover(w)) if w == "one two three"
        ));
        assert!(matches!(
            run("startover", None),
            Input::Confirm(Command::StartOver, _)
        ));
        assert!(
            matches!(run("words sam", None), Input::Engine(Command::SafetyWords(n)) if n == "Sam@example.org")
        );
        assert!(matches!(run("verify lobby", None), Input::Say(_)));
    }

    #[test]
    fn admin_requests() {
        assert!(matches!(
            run("signups approval", None),
            Input::Engine(Command::Send(ClientMessage::Admin(
                AdminRequest::SetSignups {
                    mode: SignupMode::Approval
                }
            )))
        ));
        assert!(matches!(
            run("approve ana", None),
            Input::Engine(Command::Send(ClientMessage::Admin(AdminRequest::Approve { name }))) if name == "ana"
        ));
        assert!(matches!(run("approve", None), Input::Say(_)));
    }

    #[test]
    fn labels_read_like_the_desktop_app() {
        let items = items();
        assert_eq!(items[0].label(), "Lobby: channel, 2 online");
        assert_eq!(items[1].label(), "Lab: invite-only channel, nobody online");
        assert_eq!(
            items[2].label(),
            "Echo: test contact, plays back what you say"
        );
        assert!(
            items[3]
                .label()
                .starts_with("Sam@example.org: contact, online, away")
        );
        assert!(items[3].label().ends_with(", verified"));
    }

    #[test]
    fn unknown_words_point_to_help() {
        assert!(matches!(run("frobnicate", None), Input::Say(e) if e.contains("help")));
    }
}
