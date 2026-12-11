//! What the terminal clients (the line client and the terminal UI) keep
//! between runs, in the data folder. No secrets: the login token is in the
//! system keyring, or a private file where there is none.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::links;

/// The last address used, the server each address got in at, and the
/// diagnostic log's level. Shared by both terminal clients, so one picks up
/// where the other left off.
#[derive(Debug, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub address: String,
    /// The server each address last got in at.
    #[serde(default)]
    pub servers: BTreeMap<String, String>,
    #[serde(default)]
    pub log: String,
    /// Say how many can hear as a turn starts.
    #[serde(default = "yes")]
    pub say_listeners: bool,
    /// How much this computer keeps of its conversations' history.
    #[serde(default)]
    pub history: crate::history::Limits,
}

fn yes() -> bool {
    true
}

impl Default for Saved {
    fn default() -> Saved {
        Saved {
            address: String::new(),
            servers: BTreeMap::new(),
            log: String::new(),
            say_listeners: true,
            history: crate::history::Limits::default(),
        }
    }
}

impl Saved {
    /// What the settings are, as far as this computer keeps them; the
    /// account's own come from the engine.
    pub fn settings(&self) -> crate::settings::Values {
        crate::settings::Values {
            say_listeners: self.say_listeners,
            history: self.history,
            log: self.log_level(),
            sounds: crate::sounds::current(),
            ..crate::settings::Values::default()
        }
    }

    /// The diagnostic log's level to start with. The level for
    /// everything is for one session: after it, normal again.
    pub fn log_level(&self) -> crate::logs::Level {
        crate::logs::Level::from_name(&self.log).at_start()
    }

    /// Keeps this computer's settings from `values`.
    pub fn keep_settings(&mut self, values: &crate::settings::Values) {
        self.say_listeners = values.say_listeners;
        self.history = values.history;
        self.log = values.log.name().to_string();
    }

    /// The commands that give the engine this computer's settings, for a
    /// session's start.
    pub fn engine_settings(&self) -> Vec<crate::engine::Command> {
        vec![
            crate::engine::Command::SayListeners(self.say_listeners),
            crate::engine::Command::HistoryLimits(self.history),
        ]
    }
}

impl Saved {
    fn path() -> Option<PathBuf> {
        links::data_dir().map(|d| d.join("cli.json"))
    }

    pub fn load() -> Saved {
        Saved::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    /// Changes what is kept as it is in the file now, not as this program
    /// read it at its start: another program (the daemon, the other
    /// terminal client) may have changed it since. Gives what is kept now.
    pub fn update(change: impl FnOnce(&mut Saved)) -> Saved {
        let mut saved = Saved::load();
        change(&mut saved);
        saved.store();
        saved
    }

    pub fn store(&self) {
        let Some(path) = Saved::path() else { return };
        if let Ok(text) = serde_json::to_string_pretty(self) {
            let _ = links::write_private(&path, &text);
        }
    }
}
