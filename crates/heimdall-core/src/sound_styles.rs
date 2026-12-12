//! Sound styles: the sets of built-in sounds there are to choose from.
//!
//! Each style has its own sounds for talking: a radio's talk permit, roger
//! beep and squelch tail, say. The radio styles use the soft style's sounds
//! for the rest (messages, contacts and the like), and classic plays the
//! beeps Heimdall first had. A sound pack (see [`crate::sounds`]) can still
//! change any sound; the style plays the ones it does not.
//!
//! The sounds are made, with how each is felt, by
//! `tools/sounds/render_sounds.py`, which writes them to `sounds/` and the
//! table that embeds them, `sound_styles/built_in.rs`.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;

use crate::audio::{Tone, make_tone, notes};

mod built_in;

/// The rate the built-in sounds are made at.
const RATE: u32 = 48_000;

/// A set of built-in sounds.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Default, strum::IntoStaticStr, strum::EnumString,
)]
#[strum(serialize_all = "snake_case", ascii_case_insensitive)]
pub enum SoundStyle {
    /// A business radio's: a talk permit, a bonk when busy, a call alert
    /// and a data burst as someone starts.
    #[default]
    Dispatch,
    /// A walkie-talkie's: a roger beep, a squelch tail and keypad beeps.
    Handheld,
    /// A digital radio's: chirps, and the warbled squawk of its data.
    Digital,
    /// Gentle plucks, tones and sweeps, with no radio in them.
    Soft,
    /// Plain beeps, as Heimdall first had.
    Classic,
}

impl SoundStyle {
    /// Every style, in the order they are listed to the user.
    pub const ALL: [SoundStyle; 5] = [
        SoundStyle::Dispatch,
        SoundStyle::Handheld,
        SoundStyle::Digital,
        SoundStyle::Soft,
        SoundStyle::Classic,
    ];

    /// How settings keep it.
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// Its name, for the user.
    pub fn label(self) -> &'static str {
        match self {
            SoundStyle::Dispatch => "Dispatch radio",
            SoundStyle::Handheld => "Handheld radio",
            SoundStyle::Digital => "Digital radio",
            SoundStyle::Soft => "Soft",
            SoundStyle::Classic => "Classic beeps",
        }
    }

    /// What it sounds like, for the user.
    pub fn describe(self) -> &'static str {
        match self {
            SoundStyle::Dispatch => {
                "A business radio: a quick high go-ahead tone, a low busy tone when someone else is talking, and a data burst as someone starts"
            }
            SoundStyle::Handheld => {
                "A walkie-talkie: a chirp to talk, a roger beep as you let go, and a squelch tail as others stop"
            }
            SoundStyle::Digital => {
                "A digital radio: short chirps, and a warbled squawk as others start and stop"
            }
            SoundStyle::Soft => "Gentle plucks and tones, with no radio sounds",
            SoundStyle::Classic => "Plain beeps, Heimdall's original sounds",
        }
    }

    /// A style by its name or the start of its label, any case.
    pub fn named(word: &str) -> Option<SoundStyle> {
        let word = word.trim().to_lowercase();
        if word.is_empty() {
            return None;
        }
        word.parse().ok().or_else(|| {
            SoundStyle::ALL
                .into_iter()
                .find(|s| s.label().to_lowercase().starts_with(&word))
        })
    }

    /// The style a sound comes from: a radio style's own, or soft's.
    fn source(self, tone: Tone) -> SoundStyle {
        match self {
            SoundStyle::Classic => SoundStyle::Classic,
            _ if built_in::file(self, tone).is_some() => self,
            _ => SoundStyle::Soft,
        }
    }
}

/// How a pulse of a vibration feels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Feel {
    /// A short, firm knock: a note.
    Thud,
    /// Quickly stronger: a note higher than the one before.
    Rise,
    /// Quickly weaker: a note lower than the one before.
    Fall,
    /// Slowly stronger: a long rising sweep.
    SlowRise,
    /// A buzz: noise, or a burst of data.
    Spin,
}

/// One pulse of a sound's vibration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pulse {
    /// When it starts, from the start of the sound.
    pub at_ms: u32,
    pub feel: Feel,
}

/// The style in use.
pub fn current() -> SoundStyle {
    SoundStyle::named(&crate::audio_settings::get().sound_style).unwrap_or_default()
}

/// Plays a style from now on, in every Heimdall app on this computer, and
/// plays its "You can talk" to hear it.
pub fn choose(style: SoundStyle) -> anyhow::Result<()> {
    crate::audio_settings::update(|s| {
        s.sound_style = if style == SoundStyle::default() {
            String::new()
        } else {
            style.name().to_string()
        }
    })?;
    crate::sounds::preview(Tone::Granted);
    Ok(())
}

/// How a built-in sound of the style in use is felt, so a phone can
/// vibrate with it. A pack's own file is felt as the sound it replaces.
pub fn feel(tone: Tone) -> Vec<Pulse> {
    feel_in(current(), tone)
}

/// How a sound of a style is felt.
pub fn feel_in(style: SoundStyle, tone: Tone) -> Vec<Pulse> {
    match style.source(tone) {
        SoundStyle::Classic => classic_feel(tone),
        source => built_in::feel(source, tone).to_vec(),
    }
}

/// Notes closer than this are felt as one.
const MERGE_MS: u32 = 40;
/// The most pulses a vibration has.
const MAX_PULSES: usize = 4;

/// A classic sound's vibration, from its notes: each note a thud, or a rise
/// or fall from the note before; as the generator does for the others.
fn classic_feel(tone: Tone) -> Vec<Pulse> {
    let mut out: Vec<Pulse> = Vec::new();
    let mut at = 0;
    let mut last: Option<f32> = None;
    for &(hz, ms) in notes(tone) {
        if hz > 0.0 {
            let feel = match last {
                Some(before) if hz > before * 1.02 => Feel::Rise,
                Some(before) if hz < before / 1.02 => Feel::Fall,
                _ => Feel::Thud,
            };
            last = Some(hz);
            if out.last().is_none_or(|p| at - p.at_ms >= MERGE_MS) && out.len() < MAX_PULSES {
                out.push(Pulse { at_ms: at, feel });
            }
        }
        at += ms;
    }
    out
}

/// Built-in sounds already decoded, at [`RATE`].
type Decoded = HashMap<(SoundStyle, Tone), Arc<Vec<f32>>>;
static DECODED: LazyLock<Mutex<Decoded>> = LazyLock::new(Default::default);

/// A built-in sound of the style in use, at `rate`.
pub(crate) fn samples(tone: Tone, rate: u32) -> Vec<f32> {
    samples_in(current(), tone, rate)
}

/// A built-in sound of a style, at `rate`.
pub(crate) fn samples_in(style: SoundStyle, tone: Tone, rate: u32) -> Vec<f32> {
    let source = style.source(tone);
    if source == SoundStyle::Classic {
        return make_tone(tone, rate);
    }
    let decoded = DECODED.lock().get(&(source, tone)).cloned();
    let decoded = match decoded {
        Some(d) => d,
        None => {
            let Some(bytes) = built_in::file(source, tone) else {
                return make_tone(tone, rate);
            };
            match crate::sounds::decode_built_in(bytes) {
                Ok((from, samples)) => {
                    let d = Arc::new(crate::audio::resample_all(from, RATE, &samples));
                    DECODED.lock().insert((source, tone), d.clone());
                    d
                }
                Err(e) => {
                    tracing::warn!(sound = tone.name(), "built-in sound would not load: {e:#}");
                    return make_tone(tone, rate);
                }
            }
        }
    };
    crate::audio::resample_all(RATE, rate, &decoded)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_style_is_listed_and_reads_back_from_its_word() {
        let every = [
            SoundStyle::Dispatch,
            SoundStyle::Handheld,
            SoundStyle::Digital,
            SoundStyle::Soft,
            SoundStyle::Classic,
        ];
        for style in every {
            // Every one is here, or this does not build.
            match style {
                SoundStyle::Dispatch
                | SoundStyle::Handheld
                | SoundStyle::Digital
                | SoundStyle::Soft
                | SoundStyle::Classic => {}
            }
            assert_eq!(
                SoundStyle::named(style.name()),
                Some(style),
                "{}",
                style.name()
            );
        }
        assert_eq!(SoundStyle::ALL, every);
    }

    #[test]
    fn every_sound_of_every_style_plays_and_is_felt() {
        for style in SoundStyle::ALL {
            for tone in Tone::ALL {
                let samples = samples_in(style, tone, RATE);
                let seconds = samples.len() as f32 / RATE as f32;
                assert!(
                    seconds > 0.01 && seconds <= 1.5,
                    "{style:?} {tone:?}: {seconds} s"
                );
                if style != SoundStyle::Classic {
                    assert!(
                        built_in::file(style.source(tone), tone).is_some(),
                        "{style:?} {tone:?} has no file"
                    );
                }
                let feel = feel_in(style, tone);
                assert!((1..=MAX_PULSES).contains(&feel.len()), "{style:?} {tone:?}");
            }
        }
    }

    /// How a vibration feels: its kinds of pulse, in order, and where it
    /// pauses, as the generator tells them apart.
    fn shape(pulses: &[Pulse]) -> Vec<Option<Feel>> {
        let mut out = Vec::new();
        for (i, p) in pulses.iter().enumerate() {
            if let Some(before) = i.checked_sub(1).map(|i| pulses[i]) {
                let lasts = match before.feel {
                    Feel::Thud => 90,
                    Feel::Rise | Feel::Fall => 50,
                    Feel::SlowRise => 120,
                    Feel::Spin => 60,
                };
                if p.at_ms.saturating_sub(before.at_ms + lasts) >= 150 {
                    out.push(None);
                }
            }
            out.push(Some(p.feel));
        }
        out
    }

    #[test]
    fn no_two_sounds_of_a_style_feel_alike() {
        for style in SoundStyle::ALL {
            if style == SoundStyle::Classic {
                // Its beeps came before vibrations followed sounds.
                continue;
            }
            let mut seen = HashMap::new();
            for tone in Tone::ALL {
                if let Some(other) = seen.insert(shape(&feel_in(style, tone)), tone) {
                    panic!("{style:?}: {tone:?} feels like {other:?}");
                }
            }
        }
    }

    #[test]
    fn a_talk_permit_is_quick() {
        for style in SoundStyle::ALL {
            let samples = samples_in(style, Tone::Granted, RATE);
            // Its reverb's tail may ring on a little.
            assert!(samples.len() <= RATE as usize / 2, "{style:?}");
        }
    }

    #[test]
    fn classic_sounds_are_felt_from_their_notes() {
        assert_eq!(
            classic_feel(Tone::IncomingStart),
            [
                Pulse {
                    at_ms: 0,
                    feel: Feel::Thud
                },
                Pulse {
                    at_ms: 50,
                    feel: Feel::Rise
                }
            ]
        );
        assert_eq!(classic_feel(Tone::Busy).len(), 2);
        assert!(classic_feel(Tone::Announcement).len() <= MAX_PULSES);
    }

    #[test]
    fn styles_are_found_by_name_or_label() {
        assert_eq!(SoundStyle::named("DIGITAL"), Some(SoundStyle::Digital));
        assert_eq!(SoundStyle::named("hand"), Some(SoundStyle::Handheld));
        assert_eq!(
            SoundStyle::named("classic beeps"),
            Some(SoundStyle::Classic)
        );
        assert_eq!(SoundStyle::named("loud"), None);
        assert_eq!(SoundStyle::named(""), None);
    }
}
