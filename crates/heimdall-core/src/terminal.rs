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
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default)]
    pub address: String,
    /// The server each address last got in at.
    #[serde(default)]
    pub servers: BTreeMap<String, String>,
    #[serde(default)]
    pub log: String,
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
