//! The settings the terminal clients list, read and change by name
//! (`settings list`, `settings get NAME`, `settings set NAME VALUE`).
//!
//! Some belong to the account and go to every device through its sealed
//! vault (the display name, the status, joining invitations at once); the
//! rest are this computer's, kept with the terminal clients' other state
//! ([`crate::terminal::Saved`]). The desktop app shows the same ones in its
//! Account and Settings dialogs.

use heimdall_proto::{Availability, MAX_DISPLAY_NAME, MAX_STATUS_MESSAGE, SortOrder, Status};

use crate::engine::Command;
use crate::history::Limits;
use crate::logs::Level;

/// One setting, as listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Setting {
    pub name: &'static str,
    /// What it does, in one sentence.
    pub about: &'static str,
    /// What it takes.
    pub values: &'static str,
    /// It belongs to the account, on every device; otherwise to this
    /// computer.
    pub account: bool,
}

/// Every setting, in the order listed.
pub const SETTINGS: &[Setting] = &[
    Setting {
        name: "display-name",
        about: "The name people see instead of your address. Encrypted: the server cannot read it.",
        values: "a name of up to 64 characters, or none",
        account: true,
    },
    Setting {
        name: "status",
        about: "How available you are. Invisible shows you offline to your contacts; the server still knows you are connected, and members of your conversations still see you in them and count you among those who can hear.",
        values: "available, away, busy or invisible",
        account: true,
    },
    Setting {
        name: "status-message",
        about: "A short message for your contacts, such as driving. Encrypted like your display name.",
        values: "up to 100 characters, or none",
        account: true,
    },
    Setting {
        name: "auto-join",
        about: "Join channels automatically when a verified contact invites you, instead of waiting for you.",
        values: "on or off",
        account: true,
    },
    Setting {
        name: "sort",
        about: "How the conversation lists are ordered after the pinned ones, on every device.",
        values: "added, name, online or recent",
        account: true,
    },
    Setting {
        name: "sort-here",
        about: "How the conversation lists are ordered on this device, whatever the account says.",
        values: "added, name, online or recent, or account to follow the account's",
        account: false,
    },
    Setting {
        name: "say-listeners",
        about: "Announce how many can hear when you start talking, as in To Testers, 4 can hear.",
        values: "on or off",
        account: false,
    },
    Setting {
        name: "noise-suppression",
        about: "How much background noise is removed from your microphone.",
        values: "off, low, medium or high",
        account: false,
    },
    Setting {
        name: "echo-cancellation",
        about: "Stops your speakers being heard through your microphone, for talking without headphones while others' voices play.",
        values: "on or off",
        account: false,
    },
    Setting {
        name: "auto-gain",
        about: "Even out how loud your voice is sent, for a quiet microphone or a voice near and far.",
        values: "on or off",
        account: false,
    },
    Setting {
        name: "duplex",
        about: "Whether you hear others while talking. Half: while you talk, every voice and sound is silenced except your own talk sounds. Full: they play, as set by while-talking.",
        values: "full or half",
        account: false,
    },
    Setting {
        name: "when-too-slow",
        about: "When this device cannot keep up with echo cancellation, automatic gain and noise suppression (your voice would lag more and more): turn them off until you stop talking and say so, keep them on and warn, or keep them on silently.",
        values: "turn-off, warn or nothing",
        account: false,
    },
    Setting {
        name: "vox",
        about: "Voice activity: talking starts when you speak and stops when you go quiet. While on, the microphone listens on this computer; nothing is sent until you speak.",
        values: "on or off",
        account: false,
    },
    Setting {
        name: "vox-sensitivity",
        about: "How sure voice activity must be that you are speaking, and for how long, before it talks for you: lowest only for clear, steady speech, in a loud room; very high for quiet speech too.",
        values: "lowest, very-low, low, medium, high or very-high",
        account: false,
    },
    Setting {
        name: "vox-hang",
        about: "How long voice activity waits after you stop speaking before it stops talking, in milliseconds.",
        values: "500, 1000, 1500, 2000 or 3000",
        account: false,
    },
    Setting {
        name: "mic-volume",
        about: "How loud your microphone is taken, in percent: 100 unchanged, up to 200 for a quiet one.",
        values: "0 to 200",
        account: false,
    },
    Setting {
        name: "output-volume",
        about: "How loud everything Heimdall plays is, voices and sounds, in percent of what the system plays.",
        values: "0 to 100",
        account: false,
    },
    Setting {
        name: "sound-style",
        about: "How the built-in sounds sound; sounds style lists them with what each is like.",
        values: "a style's name, as sounds style lists them",
        account: false,
    },
    Setting {
        name: "sounds-volume",
        about: "How loud sounds play, in percent; voices are not changed by it.",
        values: "0 to 100",
        account: false,
    },
    Setting {
        name: "replay-speed",
        about: "How fast missed voice messages play, in percent, at the same pitch; live voice always plays at normal speed.",
        values: "100, 125, 150, 175 or 200",
        account: false,
    },
    Setting {
        name: "while-talking",
        about: "What other conversations' voices do while you talk.",
        values: "play, quieter or silent",
        account: false,
    },
    Setting {
        name: "hear-yourself",
        about: "Play your own voice here when you talk from another device of your account.",
        values: "on or off",
        account: false,
    },
    Setting {
        name: "sync-volumes",
        about: "Conversations' volumes follow your account on every device, unless this device has its own. When off, volumes set here stay here, and the account's do not count here.",
        values: "on or off",
        account: false,
    },
    Setting {
        name: "quality",
        about: "How clearly your voice is sent, and so how much data it takes: ultra low is about 10 kbit/s and robotic, very low 22, low 26, medium 37, standard 67, high 91. Auto is standard, lowered automatically on a poor connection.",
        values: "auto, ultra-low, very-low, low, medium, standard or high",
        account: false,
    },
    Setting {
        name: "sounds",
        about: "The sound pack in use.",
        values: "a pack's name, or built-in",
        account: false,
    },
    Setting {
        name: "history-messages",
        about: "Most messages this computer keeps per conversation.",
        values: "a number",
        account: false,
    },
    Setting {
        name: "history-turns",
        about: "Most voice messages this computer keeps per conversation.",
        values: "a number",
        account: false,
    },
    Setting {
        name: "history-megabytes",
        about: "Most space this computer's history takes in all, in megabytes.",
        values: "a number",
        account: false,
    },
    Setting {
        name: "log",
        about: "The diagnostic log, saved on this computer only. Everything is for hunting one bug: it goes back to normal when Heimdall next starts.",
        values: "off, normal, detailed or everything",
        account: false,
    },
];

/// What every setting is now.
#[derive(Debug, Clone, PartialEq)]
pub struct Values {
    pub display_name: String,
    pub status: Status,
    pub auto_join: bool,
    pub sort: SortOrder,
    pub sort_here: Option<SortOrder>,
    pub say_listeners: bool,
    pub sounds: Option<String>,
    pub history: Limits,
    pub log: Level,
}

impl Default for Values {
    fn default() -> Values {
        Values {
            display_name: String::new(),
            status: Status::default(),
            auto_join: false,
            sort: SortOrder::default(),
            sort_here: None,
            say_listeners: true,
            sounds: None,
            history: Limits::default(),
            log: Level::Normal,
        }
    }
}

/// What changing a setting does.
#[derive(Debug, PartialEq)]
pub enum Change {
    /// Tell the engine.
    Engine(Command),
    /// This computer's setting, kept with the terminal clients' state; for
    /// some, the engine is told too.
    Local(Option<Command>),
    /// Choose a sound pack (`sounds NAME`).
    Sounds(String),
    /// Set the diagnostic log's level.
    Log(Level),
}

fn find(name: &str) -> Result<&'static Setting, String> {
    let name = name.trim().to_lowercase().replace('_', "-");
    SETTINGS
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("There is no setting {name}. Type settings list to see them."))
}

fn on_off(value: &str) -> Option<bool> {
    match value.trim().to_lowercase().as_str() {
        "on" | "yes" | "true" | "1" => Some(true),
        "off" | "no" | "false" | "0" => Some(false),
        _ => None,
    }
}

fn shown(on: bool) -> &'static str {
    if on { "on" } else { "off" }
}

/// Free text, where `none` (or nothing) clears it.
fn text_or_none(value: &str) -> String {
    let value = value.trim();
    if value.eq_ignore_ascii_case("none") {
        String::new()
    } else {
        value.to_string()
    }
}

/// An availability by name.
pub fn availability(word: &str) -> Option<Availability> {
    Some(match word.trim().to_lowercase().as_str() {
        "available" | "online" | "here" => Availability::Available,
        "away" => Availability::Away,
        "busy" | "dnd" => Availability::Busy,
        "invisible" | "hidden" | "offline" => Availability::Invisible,
        _ => return None,
    })
}

/// What a `settings` line asks.
#[derive(Debug, PartialEq, Eq)]
pub enum Ask {
    List,
    Get(String),
    Set(String, String),
    /// `settings report FILE`: save a diagnostic report
    /// ([`crate::report`]) to that file.
    Report(String),
}

/// Reads what follows `settings`.
pub fn parse(args: &str) -> Result<Ask, String> {
    let args = args.trim();
    let (word, rest) = match args.split_once(char::is_whitespace) {
        Some((w, r)) => (w.to_lowercase(), r.trim()),
        None => (args.to_lowercase(), ""),
    };
    match word.as_str() {
        "" | "list" | "ls" | "show" => Ok(Ask::List),
        "get" if !rest.is_empty() => Ok(Ask::Get(rest.to_string())),
        "set" => match rest.split_once(char::is_whitespace) {
            Some((name, value)) => Ok(Ask::Set(name.to_string(), value.trim().to_string())),
            // A setting that takes free text may be cleared with none.
            None if !rest.is_empty() => Err(format!(
                "Type settings set {rest} followed by its value; settings list says what each takes."
            )),
            None => Err("Type settings set NAME VALUE.".into()),
        },
        "report" if !rest.is_empty() => Ok(Ask::Report(rest.to_string())),
        "report" => Err(
            "Type settings report FILE, as in settings report heimdall-report.zip.".into(),
        ),
        _ => Err(
            "Type settings list, settings get NAME, settings set NAME VALUE, or settings report FILE."
                .into(),
        ),
    }
}

impl Values {
    /// A setting's value, as typed back.
    pub fn get(&self, name: &str) -> Result<String, String> {
        let setting = find(name)?;
        let none = |s: &str| {
            if s.is_empty() {
                "none".to_string()
            } else {
                s.to_string()
            }
        };
        Ok(match setting.name {
            "display-name" => none(&self.display_name),
            "status" => self.status.availability.label().to_string(),
            "status-message" => none(&self.status.message),
            "auto-join" => shown(self.auto_join).into(),
            "sort" => self.sort.name().into(),
            "sort-here" => self.sort_here.map_or("account", SortOrder::name).into(),
            "say-listeners" => shown(self.say_listeners).into(),
            "hear-yourself" => shown(crate::audio_settings::get().hear_yourself).into(),
            "noise-suppression" => crate::audio_settings::get().noise_suppression.name().into(),
            "while-talking" => crate::audio_settings::get().while_talking.name().into(),
            "sync-volumes" => shown(crate::audio_settings::get().sync_volumes).into(),
            "quality" => crate::audio_settings::get().quality.name().into(),
            "duplex" => crate::audio_settings::get().duplex.name().into(),
            "replay-speed" => crate::audio_settings::get().replay_speed.to_string(),
            "mic-volume" => crate::audio_settings::get().mic_volume.to_string(),
            "sound-style" => crate::sound_styles::current().name().into(),
            "sounds-volume" => crate::audio_settings::get().sounds_volume.to_string(),
            "output-volume" => crate::audio_settings::get().output_volume.to_string(),
            "vox" => shown(crate::audio_settings::get().vox).into(),
            "when-too-slow" => crate::audio_settings::get().when_too_slow.name().into(),
            "vox-sensitivity" => crate::audio_settings::get().vox_sensitivity.name().into(),
            "vox-hang" => crate::audio_settings::get().vox_hang_ms.to_string(),
            "echo-cancellation" => shown(crate::audio_settings::get().echo_cancellation).into(),
            "auto-gain" => shown(crate::audio_settings::get().auto_gain).into(),
            "sounds" => self.sounds.clone().unwrap_or_else(|| "built-in".into()),
            "history-messages" => self.history.texts.to_string(),
            "history-turns" => self.history.turns.to_string(),
            "history-megabytes" => (self.history.total_bytes >> 20).to_string(),
            _ => self.log.name().to_string(),
        })
    }

    /// This computer's settings as name and value pairs, for a
    /// diagnostic report: none of the account's, which are personal.
    pub fn for_report(&self) -> Vec<(String, String)> {
        SETTINGS
            .iter()
            .filter(|s| !s.account)
            .map(|s| (s.name.to_string(), self.get(s.name).unwrap_or_default()))
            .collect()
    }

    /// Every setting, one a line: its name, value, whose it is and what
    /// it does.
    pub fn list(&self) -> String {
        SETTINGS
            .iter()
            .map(|s| {
                format!(
                    "{} = {} ({}). {} Takes {}.",
                    s.name,
                    self.get(s.name).unwrap_or_default(),
                    if s.account {
                        "account, every device"
                    } else {
                        "this computer"
                    },
                    s.about,
                    s.values
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// Changes a setting here and says what else to do for it, or why it
    /// cannot be set so.
    pub fn set(&mut self, name: &str, value: &str) -> Result<Change, String> {
        let setting = find(name)?;
        let bad = || {
            format!(
                "{} takes {}. Type settings list to see them all.",
                setting.name, setting.values
            )
        };
        let number = || value.trim().parse::<u64>().map_err(|_| bad());
        Ok(match setting.name {
            "display-name" => {
                let name = text_or_none(value);
                if name.chars().count() > MAX_DISPLAY_NAME {
                    return Err(bad());
                }
                self.display_name = name.clone();
                Change::Engine(Command::SetDisplayName(name))
            }
            "status" => {
                self.status.availability = availability(value).ok_or_else(bad)?;
                Change::Engine(Command::SetStatus(self.status.clone()))
            }
            "status-message" => {
                let message = text_or_none(value);
                if message.chars().count() > MAX_STATUS_MESSAGE {
                    return Err(bad());
                }
                self.status.message = message;
                Change::Engine(Command::SetStatus(self.status.clone()))
            }
            "auto-join" => {
                self.auto_join = on_off(value).ok_or_else(bad)?;
                Change::Engine(Command::SetAutoJoin(self.auto_join))
            }
            "sort" => {
                self.sort = SortOrder::named(value).ok_or_else(bad)?;
                Change::Engine(Command::SetSort(self.sort))
            }
            "sort-here" => {
                self.sort_here =
                    if matches!(value.trim().to_lowercase().as_str(), "account" | "same") {
                        None
                    } else {
                        Some(SortOrder::named(value).ok_or_else(bad)?)
                    };
                Change::Engine(Command::SetLocalSort(self.sort_here))
            }
            "noise-suppression" => {
                let level =
                    crate::audio_settings::NoiseSuppression::named(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.noise_suppression = level)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "while-talking" => {
                let what = crate::audio_settings::WhileTalking::named(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.while_talking = what)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "hear-yourself" => {
                let on = on_off(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.hear_yourself = on)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "sync-volumes" => {
                let on = on_off(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.sync_volumes = on)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "quality" => {
                let quality = crate::audio_settings::QualityChoice::named(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.quality = quality)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "echo-cancellation" => {
                let on = on_off(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.echo_cancellation = on)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "auto-gain" => {
                let on = on_off(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.auto_gain = on).map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "vox" => {
                let on = on_off(value).ok_or_else(bad)?;
                Change::Engine(Command::SetVox(on))
            }
            "when-too-slow" => {
                let when = crate::audio_settings::WhenTooSlow::named(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.when_too_slow = when)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "vox-sensitivity" => {
                let level = crate::audio_settings::VoxSensitivity::named(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.vox_sensitivity = level)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "vox-hang" => {
                let ms = value
                    .trim()
                    .trim_end_matches("ms")
                    .trim()
                    .parse::<u16>()
                    .ok()
                    .filter(|s| crate::audio_settings::VOX_HANGS.contains(s))
                    .ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.vox_hang_ms = ms).map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "sound-style" => {
                let style = crate::sound_styles::SoundStyle::named(value).ok_or_else(bad)?;
                crate::sound_styles::choose(style).map_err(|e| format!("{e:#}"))?;
                Change::Local(None)
            }
            "sounds-volume" => {
                let percent = value
                    .trim()
                    .trim_end_matches('%')
                    .parse::<u16>()
                    .ok()
                    .filter(|v| *v <= crate::audio_settings::MAX_SOUNDS_VOLUME)
                    .ok_or_else(bad)?;
                crate::sounds::set_volume(percent).map_err(|e| format!("{e:#}"))?;
                Change::Local(None)
            }
            "mic-volume" | "output-volume" => {
                let most = if setting.name == "mic-volume" {
                    crate::audio_settings::MAX_MIC_VOLUME
                } else {
                    crate::audio_settings::MAX_OUTPUT_VOLUME
                };
                let percent = value
                    .trim()
                    .trim_end_matches('%')
                    .parse::<u16>()
                    .ok()
                    .filter(|v| *v <= most)
                    .ok_or_else(bad)?;
                crate::audio_settings::update(|s| {
                    if setting.name == "mic-volume" {
                        s.mic_volume = percent;
                    } else {
                        s.output_volume = percent;
                    }
                })
                .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "replay-speed" => {
                let speed = value
                    .trim()
                    .trim_end_matches('%')
                    .parse::<u16>()
                    .ok()
                    .filter(|s| crate::audio_settings::REPLAY_SPEEDS.contains(s))
                    .ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.replay_speed = speed)
                    .map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "duplex" => {
                let duplex = crate::audio_settings::Duplex::named(value).ok_or_else(bad)?;
                crate::audio_settings::update(|s| s.duplex = duplex).map_err(|e| e.to_string())?;
                Change::Local(None)
            }
            "say-listeners" => {
                self.say_listeners = on_off(value).ok_or_else(bad)?;
                Change::Local(Some(Command::SayListeners(self.say_listeners)))
            }
            "sounds" => {
                let pack = value.trim();
                if pack.is_empty() {
                    return Err(bad());
                }
                Change::Sounds(pack.to_string())
            }
            "history-messages" | "history-turns" | "history-megabytes" => {
                let n = number()?;
                let n32 = u32::try_from(n).map_err(|_| bad())?;
                match setting.name {
                    "history-messages" => self.history.texts = n32,
                    "history-turns" => self.history.turns = n32,
                    _ => self.history.total_bytes = n.checked_mul(1 << 20).ok_or_else(bad)?,
                }
                Change::Local(Some(Command::HistoryLimits(self.history)))
            }
            _ => {
                let level = match value.trim().to_lowercase().as_str() {
                    "off" => Level::Off,
                    "normal" => Level::Normal,
                    "detailed" => Level::Detailed,
                    "everything" | "trace" => Level::Everything,
                    _ => return Err(bad()),
                };
                self.log = level;
                Change::Log(level)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_read_back_what_was_set() {
        let mut v = Values::default();
        assert_eq!(v.get("display-name").unwrap(), "none");
        assert_eq!(
            v.set("display-name", "Sam Jones").unwrap(),
            Change::Engine(Command::SetDisplayName("Sam Jones".into()))
        );
        assert_eq!(v.get("Display_Name").unwrap(), "Sam Jones");
        assert_eq!(
            v.set("display-name", "none").unwrap(),
            Change::Engine(Command::SetDisplayName(String::new()))
        );

        v.set("status-message", "driving").unwrap();
        let Change::Engine(Command::SetStatus(status)) = v.set("status", "invisible").unwrap()
        else {
            panic!()
        };
        assert_eq!(status.availability, Availability::Invisible);
        assert_eq!(status.message, "driving");
        assert_eq!(v.get("status").unwrap(), "invisible");

        assert_eq!(
            v.set("say-listeners", "off").unwrap(),
            Change::Local(Some(Command::SayListeners(false)))
        );
        assert_eq!(v.get("say-listeners").unwrap(), "off");
        // Other tests play and record meanwhile: set only what they expect.
        crate::audio_settings::in_memory_only();
        v.set("mic-volume", "100%").unwrap();
        assert_eq!(v.get("mic-volume").unwrap(), "100");
        assert!(v.set("mic-volume", "250").is_err());
        assert!(v.set("output-volume", "101").is_err());
        assert!(v.set("output-volume", "loud").is_err());
        v.set("output-volume", "100").unwrap();
        assert_eq!(crate::audio_settings::output_gain(), 1.0);
        assert_eq!(
            v.set("sort", "Name").unwrap(),
            Change::Engine(Command::SetSort(SortOrder::Name))
        );
        assert_eq!(v.get("sort").unwrap(), "name");
        assert_eq!(v.get("sort-here").unwrap(), "account");
        assert_eq!(
            v.set("sort-here", "recent").unwrap(),
            Change::Engine(Command::SetLocalSort(Some(SortOrder::Recent)))
        );
        assert_eq!(
            v.set("sort-here", "account").unwrap(),
            Change::Engine(Command::SetLocalSort(None))
        );
        assert!(v.set("sort", "loud").is_err());
        v.set("history-megabytes", "50").unwrap();
        assert_eq!(v.history.total_bytes, 50 << 20);
        assert_eq!(v.get("history-megabytes").unwrap(), "50");
        assert_eq!(
            v.set("history-messages", "20").unwrap(),
            Change::Local(Some(Command::HistoryLimits(Limits {
                texts: 20,
                ..v.history
            })))
        );
        assert_eq!(
            v.set("log", "detailed").unwrap(),
            Change::Log(Level::Detailed)
        );
        assert_eq!(v.get("log").unwrap(), "detailed");
        assert_eq!(
            v.set("log", "everything").unwrap(),
            Change::Log(Level::Everything)
        );
        assert_eq!(
            parse("report heimdall-report.zip"),
            Ok(Ask::Report("heimdall-report.zip".into()))
        );
        assert!(parse("report").is_err());
        // A report holds this computer's settings only.
        v.display_name = "Kim Example".into();
        let report = v.for_report();
        assert!(report.iter().any(|(n, v)| n == "log" && v == "everything"));
        assert!(!report.iter().any(|(_, v)| v.contains("Kim")), "{report:?}");
        assert!(
            !report
                .iter()
                .any(|(n, _)| n == "display-name" || n == "status-message")
        );
    }

    #[test]
    fn settings_lines_are_read() {
        assert_eq!(parse("").unwrap(), Ask::List);
        assert_eq!(parse("get log").unwrap(), Ask::Get("log".into()));
        assert_eq!(
            parse("set status-message out for lunch").unwrap(),
            Ask::Set("status-message".into(), "out for lunch".into())
        );
        assert!(parse("set log").is_err());
        assert!(parse("frob").is_err());
    }

    #[test]
    fn bad_names_and_values_say_what_to_type() {
        let mut v = Values::default();
        assert!(
            v.set("colour", "red")
                .unwrap_err()
                .contains("settings list")
        );
        assert!(
            v.set("auto-join", "maybe")
                .unwrap_err()
                .contains("on or off")
        );
        assert!(
            v.set("history-turns", "lots")
                .unwrap_err()
                .contains("number")
        );
        let long = "x".repeat(MAX_DISPLAY_NAME + 1);
        assert!(v.set("display-name", &long).is_err());
        let list = v.list();
        assert_eq!(list.lines().count(), SETTINGS.len());
        assert!(list.contains("status = available (account, every device)"));
    }
}
