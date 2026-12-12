//! This computer's audio choices, shared by every Heimdall app on it: the
//! microphone and speakers to use, whether you are deafened, noise
//! suppression, and which sounds are turned off; and how long it is idle
//! before you show as away. Kept in `audio.json` in the app's data folder;
//! without a data folder they last until the app closes.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU32, Ordering};

use parking_lot::RwLock;
use serde::{Deserialize, Serialize};

use crate::audio::Tone;

const FILE: &str = "audio.json";

/// How loud sounds play at first, in percent.
pub const DEFAULT_SOUNDS_VOLUME: u16 = 50;
/// The loudest sounds play: as the sound file is.
pub const MAX_SOUNDS_VOLUME: u16 = 100;

/// The loudest the microphone can be turned up, in percent.
pub const MAX_MIC_VOLUME: u16 = 200;
/// The loudest everything Heimdall plays can be, in percent: as it comes.
pub const MAX_OUTPUT_VOLUME: u16 = 100;

/// Minutes idle before you show as away, unless changed.
pub const DEFAULT_AWAY_MINUTES: u32 = 10;

/// The choices offered for it: 0 is never.
pub const AWAY_MINUTES: [u32; 6] = [0, 5, 10, 15, 30, 60];

/// How fast stored turns can play, in percent.
pub const REPLAY_SPEEDS: [u16; 5] = [100, 125, 150, 175, 200];

/// How a replay speed reads.
pub fn replay_speed_words(percent: u16) -> String {
    match percent {
        100 => "Normal speed".into(),
        n => format!("{} times as fast", f32::from(n) / 100.0),
    }
}

/// How a choice of [`AWAY_MINUTES`] reads.
pub fn away_words(minutes: u32) -> String {
    match minutes {
        0 => "Never".into(),
        1 => "After 1 minute".into(),
        n => format!("After {n} minutes"),
    }
}

/// For serde: a setting is kept only when it is not the default.
fn is_default<T: Default + PartialEq>(v: &T) -> bool {
    *v == T::default()
}

/// For serde: a number is kept only when it is not `N`, its default.
fn is_u16<const N: u16>(v: &u16) -> bool {
    *v == N
}

/// For serde: as [`is_u16`].
fn is_u32<const N: u32>(v: &u32) -> bool {
    *v == N
}

/// For serde: a setting that is on by default is kept only when off.
fn is_yes(v: &bool) -> bool {
    *v
}

/// How much background noise is taken out of your microphone before your
/// voice is sent: with RNNoise, a neural network made for speech.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(strum::IntoStaticStr, strum::EnumString)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum NoiseSuppression {
    /// As the microphone hears it.
    #[default]
    Off,
    /// Some noise taken out, with some of the room kept so voices sound
    /// natural.
    Low,
    /// As much noise as RNNoise takes out.
    Medium,
    /// That, and silence between words.
    High,
}

impl NoiseSuppression {
    pub const ALL: [NoiseSuppression; 4] = [
        NoiseSuppression::Off,
        NoiseSuppression::Low,
        NoiseSuppression::Medium,
        NoiseSuppression::High,
    ];

    /// The word the terminal clients take.
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// For a list of choices.
    pub fn describe(self) -> &'static str {
        match self {
            NoiseSuppression::Off => "Off",
            NoiseSuppression::Low => "Low: removes some noise, keeps room sound",
            NoiseSuppression::Medium => "Medium: removes as much noise as it can",
            NoiseSuppression::High => "High: also silences gaps between words",
        }
    }

    /// By its word, in any case.
    pub fn named(word: &str) -> Option<Self> {
        word.trim().parse().ok()
    }
}

/// How your voice is sent: the more data, the clearer. See
/// [`crate::audio`] for each one's codec and packets.
pub use heimdall_proto::moderation::VoiceQuality as Quality;

/// The quality chosen: automatic, or one kept to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum QualityChoice {
    /// Standard at first; on a connection that could not keep up, a step
    /// lower, down to ultra low, and back up once turns go smoothly. Never
    /// above standard: high is only ever chosen.
    #[default]
    Auto,
    UltraLow,
    VeryLow,
    Low,
    Medium,
    Standard,
    High,
}

impl QualityChoice {
    pub const ALL: [QualityChoice; 7] = [
        QualityChoice::Auto,
        QualityChoice::UltraLow,
        QualityChoice::VeryLow,
        QualityChoice::Low,
        QualityChoice::Medium,
        QualityChoice::Standard,
        QualityChoice::High,
    ];

    /// Where automatic quality starts, and the most it goes up to.
    pub const AUTO_START: Quality = Quality::Standard;

    /// The quality kept to; none when automatic.
    pub fn fixed(self) -> Option<Quality> {
        match self {
            QualityChoice::Auto => None,
            QualityChoice::UltraLow => Some(Quality::UltraLow),
            QualityChoice::VeryLow => Some(Quality::VeryLow),
            QualityChoice::Low => Some(Quality::Low),
            QualityChoice::Medium => Some(Quality::Medium),
            QualityChoice::Standard => Some(Quality::Standard),
            QualityChoice::High => Some(Quality::High),
        }
    }

    pub fn name(self) -> &'static str {
        match self.fixed() {
            None => "auto",
            Some(q) => q.name(),
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        if name.trim().eq_ignore_ascii_case("auto") {
            return Some(QualityChoice::Auto);
        }
        let q = Quality::named(name)?;
        Self::ALL.into_iter().find(|c| c.fixed() == Some(q))
    }

    /// How it reads in a list of choices.
    pub fn describe(self) -> &'static str {
        match self.fixed() {
            None => "Auto: standard, lowered automatically on a poor connection",
            Some(q) => quality_words(q),
        }
    }
}

/// How a quality reads in a list of choices: about what it sends,
/// headers and all.
pub fn quality_words(quality: Quality) -> &'static str {
    match quality {
        Quality::UltraLow => "Ultra low: about 10 kbit/s, robotic, for the worst connections",
        Quality::VeryLow => "Very low: about 22 kbit/s, telephone sound",
        Quality::Low => "Low: about 26 kbit/s, a little less clear",
        Quality::Medium => "Medium: about 37 kbit/s",
        Quality::Standard => "Standard: about 67 kbit/s",
        Quality::High => "High: about 91 kbit/s, clearest",
    }
}

/// What happens when this device cannot keep up with the microphone's own
/// processing (echo cancellation, automatic gain, noise suppression):
/// what it falls behind by would make your voice ever later in the turn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(strum::IntoStaticStr, strum::EnumString)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum WhenTooSlow {
    /// Off for the rest of that turn, and said once; on again the next.
    #[default]
    TurnOff,
    /// Left on, and said once: your voice may come late.
    Warn,
    /// Left on, unsaid; only kept in the log.
    Nothing,
}

impl WhenTooSlow {
    pub const ALL: [WhenTooSlow; 3] = [
        WhenTooSlow::TurnOff,
        WhenTooSlow::Warn,
        WhenTooSlow::Nothing,
    ];

    pub fn name(self) -> &'static str {
        self.into()
    }

    pub fn describe(self) -> &'static str {
        match self {
            WhenTooSlow::TurnOff => "Turn them off until I stop talking, and tell me",
            WhenTooSlow::Warn => "Keep them on, and warn that my voice may lag",
            WhenTooSlow::Nothing => "Keep them on silently",
        }
    }

    /// By its word, in any case, with spaces for hyphens.
    pub fn named(word: &str) -> Option<Self> {
        word.trim().replace(' ', "-").parse().ok()
    }
}

/// How sure VOX must be that it hears speech before it talks for you.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(strum::IntoStaticStr, strum::EnumString)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum VoxSensitivity {
    /// Only clear, steady speech: for a loud room.
    Lowest,
    VeryLow,
    /// Clear speech: for a noisy room.
    Low,
    #[default]
    Medium,
    High,
    /// Quiet speech too: for a quiet room or a soft voice.
    VeryHigh,
}

impl VoxSensitivity {
    pub const ALL: [VoxSensitivity; 6] = [
        VoxSensitivity::Lowest,
        VoxSensitivity::VeryLow,
        VoxSensitivity::Low,
        VoxSensitivity::Medium,
        VoxSensitivity::High,
        VoxSensitivity::VeryHigh,
    ];

    pub fn name(self) -> &'static str {
        self.into()
    }

    pub fn describe(self) -> &'static str {
        match self {
            VoxSensitivity::Lowest => "Lowest: only clear, steady speech, for a loud room",
            VoxSensitivity::VeryLow => "Very low",
            VoxSensitivity::Low => "Low: clear speech, for a noisy room",
            VoxSensitivity::Medium => "Medium",
            VoxSensitivity::High => "High",
            VoxSensitivity::VeryHigh => "Very high: quiet speech too, for a quiet room",
        }
    }

    /// By its word, in any case, with spaces for hyphens.
    pub fn named(word: &str) -> Option<Self> {
        word.trim().replace(' ', "-").parse().ok()
    }

    /// How likely speech must be, by RNNoise's reckoning, for VOX to
    /// count it.
    pub fn speech(self) -> f32 {
        match self {
            VoxSensitivity::Lowest => 0.98,
            VoxSensitivity::VeryLow => 0.95,
            VoxSensitivity::Low => 0.9,
            VoxSensitivity::Medium => 0.8,
            VoxSensitivity::High => 0.65,
            VoxSensitivity::VeryHigh => 0.5,
        }
    }

    /// How long speech must go on, in ms, before VOX opens: longer at the
    /// low end, so a cough, a laugh or a knock does not. The pre-roll
    /// (300 ms) still sends what came before.
    pub fn start_ms(self) -> u16 {
        match self {
            VoxSensitivity::Lowest => 150,
            VoxSensitivity::VeryLow => 100,
            VoxSensitivity::Low => 60,
            VoxSensitivity::Medium => 40,
            VoxSensitivity::High | VoxSensitivity::VeryHigh => 30,
        }
    }
}

/// How long VOX waits after you stop speaking before your turn ends, in
/// ms.
pub const VOX_HANGS: [u16; 5] = [500, 1000, 1500, 2000, 3000];

/// How a VOX wait reads.
pub fn vox_hang_words(ms: u16) -> String {
    crate::engine::span_words(&jiff::Span::new().milliseconds(ms))
}

/// Whether VOX listens for you to speak: read by the microphone as it
/// runs, so it is quick.
pub fn vox_on() -> bool {
    CURRENT.read().vox
}

/// Whether anything plays while you talk.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(strum::IntoStaticStr, strum::EnumString)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum Duplex {
    /// Others' voices play as [`WhileTalking`] says, and sounds play.
    #[default]
    Full,
    /// Nothing plays while you talk but your own turn's sounds: every
    /// other voice and sound is cut off until you are done.
    Half,
}

impl Duplex {
    pub const ALL: [Duplex; 2] = [Duplex::Full, Duplex::Half];

    /// The word the terminal clients take.
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// For a list of choices.
    pub fn describe(self) -> &'static str {
        match self {
            Duplex::Full => "Full duplex: hear others and sounds while you talk",
            Duplex::Half => "Half duplex: hear nothing while you talk",
        }
    }

    /// By its word, in any case.
    pub fn named(word: &str) -> Option<Self> {
        word.trim().parse().ok()
    }
}

/// What other conversations' voices do while you talk, so speakers do not
/// carry them into your microphone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[derive(strum::IntoStaticStr, strum::EnumString)]
#[strum(serialize_all = "kebab-case", ascii_case_insensitive)]
pub enum WhileTalking {
    /// They play as usual.
    Play,
    /// They play quieter.
    #[default]
    Quieter,
    /// They do not play until you let go; what they said meanwhile is
    /// not played afterwards.
    Silent,
}

impl WhileTalking {
    pub const ALL: [WhileTalking; 3] = [
        WhileTalking::Play,
        WhileTalking::Quieter,
        WhileTalking::Silent,
    ];

    /// The word the terminal clients take.
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// For a list of choices.
    pub fn describe(self) -> &'static str {
        match self {
            WhileTalking::Play => "Play as usual",
            WhileTalking::Quieter => "Play quieter",
            WhileTalking::Silent => "Silent",
        }
    }

    /// By its word, in any case.
    pub fn named(word: &str) -> Option<Self> {
        word.trim().parse().ok()
    }

    /// What voices are multiplied by while you talk.
    pub fn gain(self) -> f32 {
        match self {
            WhileTalking::Play => 1.0,
            // About 12 dB down: still heard, too quiet to carry.
            WhileTalking::Quieter => 0.25,
            WhileTalking::Silent => 0.0,
        }
    }
}

/// Each setting not kept takes its default, as [`AudioSettings::default`]
/// gives it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AudioSettings {
    /// The microphone by name, as [`crate::audio::input_devices`] lists
    /// it; `None` for the system's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub microphone: Option<String>,
    /// The speakers by name; `None` for the system's default.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speakers: Option<String>,
    /// Nobody's voice plays, and nor do the sounds of turns starting and
    /// ending, until it is turned off again.
    pub deafened: bool,
    /// Your own voice plays here when you talk from another device of
    /// your account; off, that device's turns are only said.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hear_yourself: bool,
    /// How much noise is taken out of the microphone.
    #[serde(skip_serializing_if = "is_default")]
    pub noise_suppression: NoiseSuppression,
    /// How loud the microphone is taken, in percent, 0 to
    /// [`MAX_MIC_VOLUME`]: before echo cancellation, noise suppression
    /// and gain.
    #[serde(skip_serializing_if = "is_u16::<100>")]
    pub mic_volume: u16,
    /// How loud everything Heimdall plays is, voices and sounds, in
    /// percent, 0 to [`MAX_OUTPUT_VOLUME`].
    #[serde(skip_serializing_if = "is_u16::<100>")]
    pub output_volume: u16,
    /// Takes what the speakers play out of the microphone (WebRTC's
    /// echo canceller), for talking without headphones while others'
    /// voices play.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub echo_cancellation: bool,
    /// Evens out how loud your voice is sent (WebRTC's automatic gain
    /// control), for a quiet microphone or a voice near and far.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub auto_gain: bool,
    /// What other conversations' voices do while you talk.
    #[serde(skip_serializing_if = "is_default")]
    pub while_talking: WhileTalking,
    /// How fast stored turns play, in percent, one of [`REPLAY_SPEEDS`];
    /// live voice always plays as it comes.
    #[serde(skip_serializing_if = "is_u16::<100>")]
    pub replay_speed: u16,
    /// What happens when this device cannot keep up with the
    /// microphone's own processing.
    #[serde(skip_serializing_if = "is_default")]
    pub when_too_slow: WhenTooSlow,
    /// Hands-free: a turn starts when you speak and ends once you stop.
    /// While on, the microphone listens on this computer all the time;
    /// nothing is sent until you speak.
    #[serde(skip_serializing_if = "is_default")]
    pub vox: bool,
    #[serde(skip_serializing_if = "is_default")]
    pub vox_sensitivity: VoxSensitivity,
    /// How long VOX waits after you stop, in ms, one of [`VOX_HANGS`].
    #[serde(skip_serializing_if = "is_u16::<1000>")]
    pub vox_hang_ms: u16,
    /// Half duplex cuts off every voice and sound while you talk.
    #[serde(skip_serializing_if = "is_default")]
    pub duplex: Duplex,
    /// Sounds that do not play, by [`Tone::name`].
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub sounds_off: BTreeSet<String>,
    /// How loud sounds play, in percent of the sound file, 0 to
    /// [`MAX_SOUNDS_VOLUME`]; voices are not changed by it.
    #[serde(skip_serializing_if = "is_u16::<DEFAULT_SOUNDS_VOLUME>")]
    pub sounds_volume: u16,
    /// This computer's own volume for conversations, in percent, by
    /// account address and then conversation; where none is set, the
    /// account's counts.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub volumes: BTreeMap<String, BTreeMap<String, u16>>,
    /// Minutes nobody uses the computer before you show as away, while
    /// your status is available; 0 for never.
    #[serde(skip_serializing_if = "is_u32::<DEFAULT_AWAY_MINUTES>")]
    pub away_minutes: u32,
    /// Conversations' volumes follow the account, on every device of it,
    /// unless this computer has its own; off, only this computer's count
    /// here, and a volume set here stays here.
    #[serde(skip_serializing_if = "is_yes")]
    pub sync_volumes: bool,
    /// How clearly your voice is sent: automatic, or one quality.
    #[serde(skip_serializing_if = "is_default")]
    pub quality: QualityChoice,
    /// The built-in sounds' style, by [`SoundStyle::name`]; empty, or one
    /// this version does not know, for the default.
    ///
    /// [`SoundStyle::name`]: crate::sound_styles::SoundStyle::name
    #[serde(skip_serializing_if = "String::is_empty")]
    pub sound_style: String,
}

impl Default for AudioSettings {
    fn default() -> Self {
        AudioSettings {
            microphone: None,
            speakers: None,
            deafened: false,
            hear_yourself: false,
            noise_suppression: NoiseSuppression::default(),
            echo_cancellation: false,
            auto_gain: false,
            while_talking: WhileTalking::default(),
            duplex: Duplex::default(),
            replay_speed: 100,
            when_too_slow: WhenTooSlow::default(),
            vox: false,
            vox_sensitivity: VoxSensitivity::default(),
            vox_hang_ms: 1000,
            sounds_off: BTreeSet::new(),
            sounds_volume: DEFAULT_SOUNDS_VOLUME,
            mic_volume: 100,
            output_volume: 100,
            volumes: BTreeMap::new(),
            away_minutes: DEFAULT_AWAY_MINUTES,
            sync_volumes: true,
            quality: QualityChoice::default(),
            sound_style: String::new(),
        }
    }
}

impl AudioSettings {
    /// What sound samples are multiplied by.
    pub fn sounds_gain(&self) -> f32 {
        f32::from(self.sounds_volume.min(MAX_SOUNDS_VOLUME)) / 100.0
    }

    /// Whether a sound plays.
    pub fn sound_on(&self, tone: Tone) -> bool {
        !self.sounds_off.contains(tone.name())
    }

    /// This computer's own volume for a conversation of an account.
    pub fn volume(&self, account: &str, conversation: &str) -> Option<u16> {
        self.volumes
            .get(&account.to_lowercase())?
            .get(conversation)
            .copied()
    }

    /// Sets or, with `None`, clears this computer's own volume for a
    /// conversation of an account.
    pub fn set_volume(&mut self, account: &str, conversation: &str, percent: Option<u16>) {
        let account = account.to_lowercase();
        let of_account = self.volumes.entry(account.clone()).or_default();
        match percent {
            Some(p) => {
                of_account.insert(conversation.to_string(), p);
            }
            None => {
                of_account.remove(conversation);
            }
        }
        if of_account.is_empty() {
            self.volumes.remove(&account);
        }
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

fn load() -> AudioSettings {
    if IN_MEMORY.load(Ordering::Relaxed) {
        return AudioSettings::default();
    }
    let Some(path) = crate::links::data_dir().map(|d| d.join(FILE)) else {
        return AudioSettings::default();
    };
    match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice::<AudioSettings>(&bytes)
            .map(AudioSettings::checked)
            .unwrap_or_else(|e| {
                tracing::warn!("{FILE} would not read, so audio is as it comes: {e}");
                AudioSettings::default()
            }),
        Err(_) => AudioSettings::default(),
    }
}

/// The two volumes, for the audio threads, which must not wait on the
/// settings' lock: percent, or `u32::MAX` until first read.
static MIC_VOLUME: AtomicU32 = AtomicU32::new(u32::MAX);
static OUTPUT_VOLUME: AtomicU32 = AtomicU32::new(u32::MAX);

fn volume(cell: &AtomicU32, read: impl FnOnce(&AudioSettings) -> u16, most: u16) -> f32 {
    let mut v = cell.load(Ordering::Relaxed);
    if v == u32::MAX {
        v = u32::from(read(&get()).min(most));
        cell.store(v, Ordering::Relaxed);
    }
    v as f32 / 100.0
}

/// What the microphone is multiplied by.
pub(crate) fn mic_gain() -> f32 {
    volume(&MIC_VOLUME, |s| s.mic_volume, MAX_MIC_VOLUME)
}

/// What everything played is multiplied by.
pub(crate) fn output_gain() -> f32 {
    volume(&OUTPUT_VOLUME, |s| s.output_volume, MAX_OUTPUT_VOLUME)
}

/// The choices as they stand.
pub fn get() -> AudioSettings {
    CURRENT.read().clone()
}

/// Changes the choices and keeps them for next time.
pub fn update(change: impl FnOnce(&mut AudioSettings)) -> anyhow::Result<()> {
    let saved = {
        let mut now = CURRENT.write();
        change(&mut now);
        *now = std::mem::take(&mut *now).checked();
        MIC_VOLUME.store(
            u32::from(now.mic_volume.min(MAX_MIC_VOLUME)),
            Ordering::Relaxed,
        );
        OUTPUT_VOLUME.store(
            u32::from(now.output_volume.min(MAX_OUTPUT_VOLUME)),
            Ordering::Relaxed,
        );
        now.clone()
    };
    if IN_MEMORY.load(Ordering::Relaxed) {
        return Ok(());
    }
    if let Some(dir) = crate::links::data_dir() {
        crate::links::write_private(&dir.join(FILE), &serde_json::to_string_pretty(&saved)?)?;
    }
    Ok(())
}

impl AudioSettings {
    /// The choices with any out of bounds (a file edited by hand, or
    /// written by another version) back to where they start: a step
    /// that is not one of the steps offered, or a volume past the most.
    pub fn checked(mut self) -> AudioSettings {
        let start = AudioSettings::default();
        if !REPLAY_SPEEDS.contains(&self.replay_speed) {
            self.replay_speed = start.replay_speed;
        }
        if !VOX_HANGS.contains(&self.vox_hang_ms) {
            self.vox_hang_ms = start.vox_hang_ms;
        }
        self.mic_volume = self.mic_volume.min(MAX_MIC_VOLUME);
        self.output_volume = self.output_volume.min(MAX_OUTPUT_VOLUME);
        self.sounds_volume = self.sounds_volume.min(MAX_SOUNDS_VOLUME);
        self
    }
}

#[cfg(test)]
mod tests {
    /// Every variant of `$t`, named here: a new one does not build until
    /// it is listed. `ALL` must be the same list in the same order, and
    /// each must read back from its word, in any case, and through serde.
    macro_rules! reads_back {
        ($t:ident: $($v:ident),+ $(,)?) => {{
            let every = [$($t::$v),+];
            for x in every {
                match x {
                    $($t::$v)|+ => {}
                }
                assert_eq!($t::named(x.name()), Some(x), "{}", x.name());
                assert_eq!($t::named(&x.name().to_uppercase()), Some(x));
                let json = serde_json::to_string(&x).unwrap();
                assert_eq!(serde_json::from_str::<$t>(&json).unwrap(), x);
            }
            assert_eq!($t::ALL, every);
        }};
    }

    #[test]
    fn every_choice_is_listed_and_reads_back_from_its_word() {
        reads_back!(NoiseSuppression: Off, Low, Medium, High);
        reads_back!(QualityChoice: Auto, UltraLow, VeryLow, Low, Medium, Standard, High);
        reads_back!(WhenTooSlow: TurnOff, Warn, Nothing);
        reads_back!(VoxSensitivity: Lowest, VeryLow, Low, Medium, High, VeryHigh);
        reads_back!(Duplex: Full, Half);
        reads_back!(WhileTalking: Play, Quieter, Silent);
    }

    #[test]
    fn choices_out_of_bounds_go_back_to_where_they_start() {
        let read: AudioSettings = serde_json::from_str(
            r#"{"replay_speed":0,"vox_hang_ms":3,"mic_volume":900,"output_volume":101}"#,
        )
        .unwrap();
        let read = read.checked();
        let start = AudioSettings::default();
        assert_eq!(read.replay_speed, start.replay_speed);
        assert_eq!(read.vox_hang_ms, start.vox_hang_ms);
        assert_eq!(read.mic_volume, MAX_MIC_VOLUME);
        assert_eq!(read.output_volume, MAX_OUTPUT_VOLUME);
        // Choices that are fine stay.
        let fine = AudioSettings {
            replay_speed: 150,
            vox_hang_ms: 2000,
            ..AudioSettings::default()
        };
        assert_eq!(fine.clone().checked(), fine);
    }

    #[test]
    fn quality_is_one_choice_auto_first() {
        assert_eq!(QualityChoice::default(), QualityChoice::Auto);
        assert_eq!(QualityChoice::named("Auto"), Some(QualityChoice::Auto));
        assert_eq!(
            QualityChoice::named("very low"),
            Some(QualityChoice::VeryLow)
        );
        assert_eq!(QualityChoice::High.fixed(), Some(Quality::High));
        let json = |q| {
            serde_json::to_string(&AudioSettings {
                quality: q,
                ..Default::default()
            })
            .unwrap()
        };
        assert!(!json(QualityChoice::Auto).contains("quality"));
        assert!(json(QualityChoice::VeryLow).contains(r#""quality":"very_low""#));
    }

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
        assert_eq!(old.sounds_volume, DEFAULT_SOUNDS_VOLUME);
        assert_eq!(old.sounds_gain(), 0.5);
        // A computer's own volumes, per account; clearing the last one
        // leaves nothing behind.
        s.set_volume("Kim@Example.org", "contact:sam@example.org", Some(80));
        assert_eq!(
            s.volume("kim@example.org", "contact:sam@example.org"),
            Some(80)
        );
        assert_eq!(s.volume("sam@example.org", "contact:sam@example.org"), None);
        s.set_volume("kim@example.org", "contact:sam@example.org", None);
        assert!(s.volumes.is_empty());
    }
}
