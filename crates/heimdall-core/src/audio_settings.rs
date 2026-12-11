//! This computer's audio choices, shared by every Heimdall app on it: the
//! microphone and speakers to use, whether you are deafened, and which
//! sounds are turned off. Kept in `audio.json` in the app's data folder;
//! without a data folder they last until the app closes.

use std::collections::BTreeSet;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::audio::Tone;

const FILE: &str = "audio.json";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioSettings {
    /// The microphone by name, as [`crate::audio::input_devices`] lists
    /// it; `None` for the system's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub microphone: Option<String>,
    /// The speakers by name; `None` for the system's default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speakers: Option<String>,
    /// Nobody's voice plays, and nor do the sounds of turns starting and
    /// ending, until it is turned off again.
    #[serde(default)]
    pub deafened: bool,
    /// Sounds that do not play, by [`Tone::name`].
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub sounds_off: BTreeSet<String>,
}

impl AudioSettings {
    /// Whether a sound plays.
    pub fn sound_on(&self, tone: Tone) -> bool {
        !self.sounds_off.contains(tone.name())
    }
}

static CURRENT: LazyLock<RwLock<AudioSettings>> = LazyLock::new(|| RwLock::new(load()));
/// Nothing is read from or written to the data folder.
static IN_MEMORY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Keeps the choices in memory only, starting from the defaults, for
/// tests and tools that must not touch the user's own. Call it before
/// anything else here.
pub fn in_memory_only() {
    IN_MEMORY.store(true, Ordering::Relaxed);
}
/// Counts changes to the devices, so open ones know to reopen.
static DEVICES_CHANGED: AtomicU64 = AtomicU64::new(0);

fn load() -> AudioSettings {
    if IN_MEMORY.load(Ordering::Relaxed) {
        return AudioSettings::default();
    }
    let Some(path) = crate::links::data_dir().map(|d| d.join(FILE)) else {
        return AudioSettings::default();
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            tracing::warn!("{FILE} would not read, so audio is as it comes: {e}");
            AudioSettings::default()
        }),
        Err(_) => AudioSettings::default(),
    }
}

/// The choices as they stand.
pub fn get() -> AudioSettings {
    CURRENT.read().clone()
}

/// Changes the choices and keeps them for next time.
pub fn update(change: impl FnOnce(&mut AudioSettings)) -> anyhow::Result<()> {
    let saved = {
        let mut now = CURRENT.write();
        let devices = (now.microphone.clone(), now.speakers.clone());
        change(&mut now);
        if devices != (now.microphone.clone(), now.speakers.clone()) {
            DEVICES_CHANGED.fetch_add(1, Ordering::Relaxed);
        }
        now.clone()
    };
    if IN_MEMORY.load(Ordering::Relaxed) {
        return Ok(());
    }
    if let Some(dir) = crate::links::data_dir() {
        crate::links::create_private_dir(&dir)?;
        std::fs::write(dir.join(FILE), serde_json::to_vec_pretty(&saved)?)?;
    }
    Ok(())
}

/// How many times the devices have changed since the app started.
pub fn devices_changed() -> u64 {
    DEVICES_CHANGED.load(Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_it_writes_and_leaves_out_defaults() {
        let mut s = AudioSettings::default();
        assert_eq!(serde_json::to_string(&s).unwrap(), r#"{"deafened":false}"#);
        s.speakers = Some("Headset".into());
        s.sounds_off.insert(Tone::Message.name().into());
        let text = serde_json::to_string(&s).unwrap();
        assert_eq!(serde_json::from_str::<AudioSettings>(&text).unwrap(), s);
        assert!(!s.sound_on(Tone::Message));
        assert!(s.sound_on(Tone::Nudge));
        // Something unknown in the file does not lose the rest.
        let old: AudioSettings = serde_json::from_str(r#"{"deafened":true,"later":1}"#).unwrap();
        assert!(old.deafened);
    }
}
