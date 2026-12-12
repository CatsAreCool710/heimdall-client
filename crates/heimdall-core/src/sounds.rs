//! Sound packs: the sounds the app plays, from files the user can change.
//!
//! A pack is a folder in the `sounds` folder of the app's data folder
//! (`%APPDATA%\Heimdall\sounds` on Windows, `~/.local/share/heimdall/sounds`
//! on Linux, `data\sounds` beside a portable copy). It holds one file per
//! sound, named after it: `granted.wav`, `incoming_start.ogg` and so on
//! (see [`Tone::name`]). WAV, OGG Vorbis, FLAC and MP3 files are read, up to
//! three seconds of each. A sound the pack has no file for plays the
//! built-in one, so a pack can change only some.
//!
//! [`write_default_pack`] writes the built-in sounds out as a pack to start
//! from.

use std::collections::HashMap;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use anyhow::{Context, anyhow, bail};
use parking_lot::RwLock;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::audio::Tone;
use crate::sound_styles::SoundStyle;

/// The kinds of file a pack may hold, by extension.
pub const EXTENSIONS: [&str; 4] = ["wav", "ogg", "flac", "mp3"];
/// The longest a sound plays; the rest of a longer file is left out.
pub const MAX_SECONDS: u32 = 3;
/// Larger files are not read.
const MAX_FILE_BYTES: u64 = 16 * 1024 * 1024;
/// The rate the built-in sounds are written at.
const DEFAULT_RATE: u32 = 48_000;

/// One sound, decoded: mono samples at their file's rate.
struct Clip {
    rate: u32,
    samples: Vec<f32>,
}

/// A loaded pack.
#[derive(Default)]
pub struct SoundPack {
    name: String,
    clips: HashMap<Tone, Clip>,
}

impl SoundPack {
    /// Reads a pack's folder. Sounds that would not load are left to the
    /// built-in ones, and said in the problems returned.
    pub fn load(dir: &Path) -> anyhow::Result<(SoundPack, Vec<String>)> {
        let name = dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let entries = std::fs::read_dir(dir)
            .with_context(|| format!("reading the sound pack {}", dir.display()))?;
        // File names by lower-case stem, so case does not matter.
        let mut files: HashMap<String, PathBuf> = HashMap::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let (Some(stem), Some(ext)) = (path.file_stem(), path.extension()) else {
                continue;
            };
            let ext = ext.to_string_lossy().to_lowercase();
            if EXTENSIONS.contains(&ext.as_str()) && path.is_file() {
                files.insert(stem.to_string_lossy().to_lowercase(), path);
            }
        }
        let mut pack = SoundPack {
            name,
            clips: HashMap::new(),
        };
        let mut problems = Vec::new();
        for tone in Tone::ALL {
            let Some(path) = files.get(tone.name()) else {
                continue;
            };
            match decode(path) {
                Ok(clip) => {
                    pack.clips.insert(tone, clip);
                }
                Err(e) => {
                    let file = path.file_name().unwrap_or_default().to_string_lossy();
                    tracing::warn!(%file, "sound would not load: {e:#}");
                    problems.push(format!("{file}: {e:#}"));
                }
            }
        }
        Ok((pack, problems))
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// How many of the sounds the pack has its own file for.
    pub fn len(&self) -> usize {
        self.clips.len()
    }

    pub fn is_empty(&self) -> bool {
        self.clips.is_empty()
    }
}

/// The pack in use; none for the built-in sounds.
static PACK: LazyLock<RwLock<Option<Arc<SoundPack>>>> = LazyLock::new(|| RwLock::new(None));

/// The folder sound packs are in, if the app has a data folder.
pub fn sounds_dir() -> Option<PathBuf> {
    crate::links::data_dir().map(|d| d.join("sounds"))
}

/// The packs in [`sounds_dir`], by name.
pub fn packs() -> Vec<String> {
    let Some(entries) = sounds_dir().and_then(|d| std::fs::read_dir(d).ok()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_by_key(|n| n.to_lowercase());
    names
}

/// Plays a pack from now on, from its folder; `None` for the built-in
/// sounds. Returns the pack and the sounds that would not load.
pub fn use_pack_dir(dir: Option<&Path>) -> anyhow::Result<Vec<String>> {
    let Some(dir) = dir else {
        *PACK.write() = None;
        return Ok(Vec::new());
    };
    let (pack, problems) = SoundPack::load(dir)?;
    tracing::info!(pack = pack.name(), sounds = pack.len(), "sound pack");
    *PACK.write() = Some(Arc::new(pack));
    Ok(problems)
}

/// Plays a pack in [`sounds_dir`] by name from now on; `None` or an empty
/// name for the built-in sounds.
pub fn use_pack(name: Option<&str>) -> anyhow::Result<Vec<String>> {
    match name.filter(|n| !n.is_empty()) {
        None => use_pack_dir(None),
        Some(name) => {
            check_name(name)?;
            let dir = sounds_dir()
                .ok_or_else(|| anyhow!("there is no data folder for sound packs"))?
                .join(name);
            use_pack_dir(Some(&dir))
        }
    }
}

/// Where the chosen pack's name is kept, for every Heimdall app here.
const CHOICE_FILE: &str = "sound-pack.txt";

/// Plays a pack in [`sounds_dir`] from now on, and remembers it for next
/// time; `None` for the built-in sounds. Returns the sounds that would not
/// load.
pub fn choose(name: Option<&str>) -> anyhow::Result<Vec<String>> {
    let problems = use_pack(name)?;
    if let Some(dir) = crate::links::data_dir() {
        crate::links::write_private(&dir.join(CHOICE_FILE), name.unwrap_or_default())?;
    }
    Ok(problems)
}

/// Plays the pack chosen last time, if any. Returns what went wrong, to
/// tell the user.
pub fn restore() -> Vec<String> {
    let Some(name) = crate::links::data_dir()
        .and_then(|d| std::fs::read_to_string(d.join(CHOICE_FILE)).ok())
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
    else {
        return Vec::new();
    };
    match use_pack(Some(&name)) {
        Ok(problems) => problems,
        Err(e) => {
            tracing::warn!("sound pack {name}: {e:#}");
            vec![format!(
                "The sound pack {name} would not load, so the built-in sounds play: {e:#}"
            )]
        }
    }
}

/// Says what a pack choice did, for the user.
pub fn chosen_text(name: Option<&str>, problems: &[String]) -> String {
    let mut text = match name {
        None => format!("Sounds: {}.", crate::sound_styles::current().label()),
        Some(name) => {
            let own = PACK.read().as_ref().map_or(0, |p| p.len());
            format!(
                "Sounds: {name}, with {own} of its own out of {}; the rest are {}.",
                Tone::ALL.len(),
                crate::sound_styles::current().label()
            )
        }
    };
    if !problems.is_empty() {
        text.push_str(&format!(" These would not load: {}.", problems.join("; ")));
    }
    text
}

/// The `sounds` command of a text client: `sounds` lists the packs and
/// styles, `sounds style NAME` chooses a style of built-in sounds,
/// `sounds NAME` or `sounds built-in` chooses a pack, `sounds new NAME` makes
/// a pack from the built-in sounds, `sounds play` plays them all.
/// `sounds show` lists each sound; `sounds play N`, `on N`, `off N`,
/// `set N FILE` and `reset N` act on one, and `sounds on` and `sounds
/// off` on every one; `sounds volume [PERCENT]` says or sets how loud
/// they play.
pub fn command(arg: &str) -> String {
    let arg = arg.trim();
    let (word, rest) = match arg.split_once(char::is_whitespace) {
        Some((w, r)) => (w.to_lowercase(), r.trim()),
        None => (arg.to_lowercase(), ""),
    };
    let packs = packs();
    match word.as_str() {
        "style" | "styles" if rest.is_empty() => {
            let now = crate::sound_styles::current();
            let all: Vec<String> = SoundStyle::ALL
                .iter()
                .map(|s| format!("{}: {}.", s.label(), s.describe()))
                .collect();
            format!(
                "The built-in sounds are {}. sounds style NAME changes them. The styles:\n{}",
                now.label(),
                all.join("\n")
            )
        }
        "style" => match SoundStyle::named(rest) {
            Some(style) => match crate::sound_styles::choose(style) {
                Ok(()) => format!("The built-in sounds are {} now.", style.label()),
                Err(e) => format!("Could not change them: {e:#}."),
            },
            None => format!("There is no sound style {rest}. Type sounds style to list them."),
        },
        "" | "list" => {
            let style = crate::sound_styles::current().label();
            let current = current().map_or_else(
                || style.to_string(),
                |p| format!("{p}, and {style} for the rest"),
            );
            let folder = sounds_dir()
                .map(|d| format!(" Packs are folders in {}.", d.display()))
                .unwrap_or_default();
            let volume = crate::audio_settings::get().sounds_volume;
            let styles = " sounds style lists the styles of built-in sounds.";
            if packs.is_empty() {
                format!(
                    "Sounds: {current}, volume {volume}%.{styles} There are no sound packs yet: sounds new NAME makes one from the built-in sounds.{folder}"
                )
            } else {
                format!(
                    "Sounds: {current}, volume {volume}%.{styles} Packs: {}.{folder}",
                    packs.join(", ")
                )
            }
        }
        "show" | "each" => rows()
            .iter()
            .enumerate()
            .map(|(n, row)| format!("{}: {}.", n + 1, row.label()))
            .chain([
                "sounds play N plays one, sounds off N and sounds on N turn one off and on, sounds set N FILE gives it your own file, and sounds reset N puts the built-in one back.".to_string(),
            ])
            .collect::<Vec<_>>()
            .join("\n"),
        "play" | "test" if !rest.is_empty() => match tone_named(rest) {
            Some(tone) => {
                preview(tone);
                format!("Playing: {}.", tone.describe())
            }
            None => no_such_sound(rest),
        },
        "on" | "off" if rest.is_empty() => match set_all_on(word == "on") {
            Ok(()) if word == "on" => "Every sound is on.".into(),
            Ok(()) => "Every sound is off. sounds on turns them all on again.".into(),
            Err(e) => format!("Could not change them: {e:#}."),
        },
        "on" | "off" => match tone_named(rest) {
            Some(tone) => match set_on(tone, word == "on") {
                Ok(()) => format!("{}: {word}.", tone.describe()),
                Err(e) => format!("Could not change it: {e:#}."),
            },
            None => no_such_sound(rest),
        },
        "set" | "change" => {
            let (which, file) = match rest.split_once(char::is_whitespace) {
                Some((w, f)) => (w, f.trim()),
                None => (rest, ""),
            };
            match (tone_named(which), file) {
                (None, _) => no_such_sound(which),
                (Some(_), "") => "Type sounds set N followed by the sound file.".into(),
                (Some(tone), file) => match set_file(tone, Path::new(file)) {
                    Ok(()) => format!("{} plays your file now.", tone.describe()),
                    Err(e) => format!("Could not use it: {e:#}."),
                },
            }
        }
        "volume" if rest.is_empty() => format!(
            "Sounds play at {}%. sounds volume PERCENT changes it, 0 to {}.",
            crate::audio_settings::get().sounds_volume,
            crate::audio_settings::MAX_SOUNDS_VOLUME
        ),
        "volume" => {
            let word = rest.trim().trim_end_matches('%').to_lowercase();
            let percent = if matches!(word.as_str(), "default" | "reset") {
                Some(crate::audio_settings::DEFAULT_SOUNDS_VOLUME)
            } else {
                word.parse::<u16>()
                    .ok()
                    .filter(|v| *v <= crate::audio_settings::MAX_SOUNDS_VOLUME)
            };
            match percent {
                None => format!(
                    "Type sounds volume followed by a volume in percent, 0 to {}, or default ({}).",
                    crate::audio_settings::MAX_SOUNDS_VOLUME,
                    crate::audio_settings::DEFAULT_SOUNDS_VOLUME
                ),
                Some(p) => match set_volume(p) {
                    Ok(()) => format!("Sounds play at {p}% now."),
                    Err(e) => format!("Could not change it: {e:#}."),
                },
            }
        }
        "reset" => match tone_named(rest) {
            Some(tone) => match use_built_in(tone) {
                Ok(()) => format!("{}: built in again.", tone.describe()),
                Err(e) => format!("Could not change it: {e:#}."),
            },
            None => no_such_sound(rest),
        },
        "play" | "test" => {
            crate::audio::preview(Tone::ALL.to_vec());
            let names: Vec<&str> = Tone::ALL.iter().map(|t| t.describe()).collect();
            format!("Playing every sound, one after another: {}.", names.join("; "))
        }
        "new" if rest.is_empty() => "Type sounds new followed by the new pack's name.".into(),
        "new" => match write_default_pack(rest) {
            Ok(dir) => match choose(Some(rest)) {
                Ok(_) => format!(
                    "Created the sound pack {rest} in {}, and it is in use. Replace its files with your own sounds.",
                    dir.display()
                ),
                Err(e) => format!("Created {}, but it would not load: {e:#}", dir.display()),
            },
            Err(e) => format!("Could not create the sound pack: {e:#}."),
        },
        "built-in" | "builtin" | "default" if rest.is_empty() => match choose(None) {
            Ok(p) => chosen_text(None, &p),
            Err(e) => format!("Could not change the sounds: {e:#}."),
        },
        _ => {
            let Some(name) = packs.iter().find(|p| p.eq_ignore_ascii_case(arg)) else {
                return format!("There is no sound pack called {arg}. Type sounds to list them.");
            };
            match choose(Some(name)) {
                Ok(p) => chosen_text(Some(name), &p),
                Err(e) => format!("Could not use {name}: {e:#}."),
            }
        }
    }
}

/// Sets how loud sounds play, for every Heimdall app on this computer,
/// and plays one at that volume.
pub fn set_volume(percent: u16) -> anyhow::Result<()> {
    crate::audio_settings::update(|s| {
        s.sounds_volume = percent.min(crate::audio_settings::MAX_SOUNDS_VOLUME)
    })?;
    preview(Tone::Message);
    Ok(())
}

fn no_such_sound(word: &str) -> String {
    format!("There is no sound {word}. Type sounds show to list them, numbered.")
}

/// The name of the pack in use, if any.
pub fn current() -> Option<String> {
    PACK.read().as_ref().map(|p| p.name.clone())
}

/// A sound's samples at `rate`: from the pack in use, or built in.
pub(crate) fn samples(tone: Tone, rate: u32) -> Vec<f32> {
    let pack = PACK.read().clone();
    match pack.as_ref().and_then(|p| p.clips.get(&tone)) {
        Some(clip) => crate::audio::resample_all(clip.rate, rate, &clip.samples),
        None => crate::sound_styles::samples(tone, rate),
    }
}

/// Writes the built-in sounds as a new pack called `name`, as WAV files,
/// with a note saying which file plays when. Returns its folder.
pub fn write_default_pack(name: &str) -> anyhow::Result<PathBuf> {
    check_name(name)?;
    let dir = sounds_dir()
        .ok_or_else(|| anyhow!("there is no data folder for sound packs"))?
        .join(name);
    write_default_pack_to(&dir)?;
    Ok(dir)
}

/// [`write_default_pack`] into a folder of your choosing, which must not
/// exist yet.
pub fn write_default_pack_to(dir: &Path) -> anyhow::Result<()> {
    if dir.exists() {
        bail!("there is a sound pack called that already");
    }
    crate::links::create_private_dir(dir).with_context(|| format!("making {}", dir.display()))?;
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: DEFAULT_RATE,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut note = String::from(
        "Heimdall sound pack\r\n\
         ===================\r\n\r\n\
         Replace any of these files with your own sound: same name, as WAV,\r\n\
         OGG, FLAC or MP3 (for example granted.ogg). Up to three seconds of\r\n\
         each is played. Delete a file to use the built-in sound for it.\r\n\r\n",
    );
    for tone in Tone::ALL {
        let path = dir.join(format!("{}.wav", tone.name()));
        let mut w = hound::WavWriter::create(&path, spec)
            .with_context(|| format!("writing {}", path.display()))?;
        for s in crate::sound_styles::samples(tone, DEFAULT_RATE) {
            w.write_sample((s.clamp(-1.0, 1.0) * crate::audio::I16_SCALE) as i16)?;
        }
        w.finalize()?;
        note.push_str(&format!("{}.wav: {}.\r\n", tone.name(), tone.describe()));
    }
    std::fs::write(dir.join("README.txt"), note)?;
    Ok(())
}

/// One sound as a settings list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundRow {
    pub tone: Tone,
    /// It plays; otherwise it is turned off.
    pub on: bool,
    /// The pack in use has its own file for it; otherwise it is built in.
    pub own: bool,
}

impl SoundRow {
    /// "Someone starts talking: on, built in".
    pub fn label(&self) -> String {
        format!(
            "{}: {}, {}",
            self.tone.describe(),
            if self.on { "on" } else { "off" },
            if self.own {
                "the pack's own"
            } else {
                "built in"
            }
        )
    }
}

/// Every sound, in [`Tone::ALL`]'s order.
pub fn rows() -> Vec<SoundRow> {
    let settings = crate::audio_settings::get();
    let pack = PACK.read().clone();
    Tone::ALL
        .iter()
        .map(|&tone| SoundRow {
            tone,
            on: settings.sound_on(tone),
            own: pack.as_ref().is_some_and(|p| p.clips.contains_key(&tone)),
        })
        .collect()
}

/// A sound by its number in [`rows`] (from 1), its file name, or the
/// start of what it is for.
pub fn tone_named(word: &str) -> Option<Tone> {
    let word = word.trim().to_lowercase();
    if word.is_empty() {
        return None;
    }
    if let Ok(n) = word.parse::<usize>() {
        return n.checked_sub(1).and_then(|n| Tone::ALL.get(n)).copied();
    }
    word.parse().ok().or_else(|| {
        Tone::ALL
            .into_iter()
            .find(|t| t.describe().to_lowercase().starts_with(&word))
    })
}

/// Turns a sound on or off, for every Heimdall app on this computer.
pub fn set_on(tone: Tone, on: bool) -> anyhow::Result<()> {
    crate::audio_settings::update(|s| {
        if on {
            s.sounds_off.remove(tone.name());
        } else {
            s.sounds_off.insert(tone.name().to_string());
        }
    })
}

/// Turns every sound on or off, for every Heimdall app on this computer.
pub fn set_all_on(on: bool) -> anyhow::Result<()> {
    crate::audio_settings::update(|s| {
        s.sounds_off.clear();
        if !on {
            s.sounds_off
                .extend(Tone::ALL.iter().map(|t| t.name().to_string()));
        }
    })
}

/// Plays one sound, even if it is turned off, to hear what it is.
pub fn preview(tone: Tone) {
    crate::audio::preview(vec![tone]);
}

/// Plays every sound in turn, even those turned off.
pub fn preview_all() {
    crate::audio::preview(Tone::ALL.to_vec());
}

/// The folder of the pack in use.
fn current_dir() -> anyhow::Result<PathBuf> {
    let name = current().ok_or_else(|| {
        anyhow!("the built-in sounds are in use: create a sound pack first, to hold your own")
    })?;
    Ok(sounds_dir()
        .ok_or_else(|| anyhow!("there is no data folder for sound packs"))?
        .join(name))
}

/// The pack's files for a sound, whatever their kind.
fn files_for(dir: &Path, tone: Tone) -> Vec<PathBuf> {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    let stem = p.file_stem().map(|s| s.to_string_lossy().to_lowercase());
                    let ext = p.extension().map(|e| e.to_string_lossy().to_lowercase());
                    stem.as_deref() == Some(tone.name())
                        && ext.is_some_and(|e| EXTENSIONS.contains(&e.as_str()))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Makes `file` the pack's sound for `tone`: it is checked, then copied
/// in under the sound's name, in place of the one there was.
pub fn set_file(tone: Tone, file: &Path) -> anyhow::Result<()> {
    let dir = current_dir()?;
    let ext = file
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .filter(|e| EXTENSIONS.contains(&e.as_str()))
        .ok_or_else(|| anyhow!("a sound must be a WAV, OGG, FLAC or MP3 file"))?;
    decode(file).with_context(|| format!("{} would not play", file.display()))?;
    for old in files_for(&dir, tone) {
        std::fs::remove_file(&old).with_context(|| format!("removing {}", old.display()))?;
    }
    let to = dir.join(format!("{}.{ext}", tone.name()));
    std::fs::copy(file, &to).with_context(|| format!("copying to {}", to.display()))?;
    use_pack(current().as_deref())?;
    Ok(())
}

/// Takes the pack's own file for `tone` out, so the built-in sound plays.
pub fn use_built_in(tone: Tone) -> anyhow::Result<()> {
    let dir = current_dir()?;
    for old in files_for(&dir, tone) {
        std::fs::remove_file(&old).with_context(|| format!("removing {}", old.display()))?;
    }
    use_pack(current().as_deref())?;
    Ok(())
}

/// A pack name is one folder name.
fn check_name(name: &str) -> anyhow::Result<()> {
    let bad = name.trim().is_empty()
        || name != name.trim()
        || name == "."
        || name == ".."
        || name.chars().any(|c| {
            c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        });
    if bad {
        bail!("a sound pack's name cannot have / \\ : * ? \" < > | in it, or be blank");
    }
    Ok(())
}

/// Decodes a sound file to mono, up to [`MAX_SECONDS`].
fn decode(path: &Path) -> anyhow::Result<Clip> {
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_FILE_BYTES {
        bail!("larger than {} MB", MAX_FILE_BYTES / 1024 / 1024);
    }
    let mut hint = Hint::new();
    if let Some(ext) = path.extension() {
        hint.with_extension(&ext.to_string_lossy());
    }
    decode_from(Box::new(file), hint)
}

/// Decodes a built-in sound, as OGG Vorbis: its rate and mono samples.
pub(crate) fn decode_built_in(bytes: &'static [u8]) -> anyhow::Result<(u32, Vec<f32>)> {
    let mut hint = Hint::new();
    hint.with_extension("ogg");
    let clip = decode_from(Box::new(std::io::Cursor::new(bytes)), hint)?;
    Ok((clip.rate, clip.samples))
}

fn decode_from(
    source: Box<dyn symphonia::core::io::MediaSource>,
    hint: Hint,
) -> anyhow::Result<Clip> {
    let stream = MediaSourceStream::new(source, Default::default());
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            stream,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| anyhow!("not a sound file this app reads ({e})"))?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| anyhow!("no sound in it"))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|p| p.audio())
        .ok_or_else(|| anyhow!("no sound in it"))?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|e| anyhow!("its kind of sound is not supported ({e})"))?;
    let track_id = track.id;
    let mut rate = 0;
    let mut mono = Vec::new();
    let mut interleaved: Vec<f32> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(p)) => p,
            Ok(None) => break,
            Err(DecodeError::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                break;
            }
            Err(e) => return Err(e.into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        let buf = match decoder.decode(&packet) {
            Ok(b) => b,
            // A damaged packet: skip it.
            Err(DecodeError::DecodeError(_)) => continue,
            Err(e) => return Err(e.into()),
        };
        rate = buf.spec().rate();
        let channels = buf.spec().channels().count().max(1);
        interleaved.resize(buf.samples_interleaved(), 0.0);
        buf.copy_to_slice_interleaved(&mut interleaved);
        mono.extend(
            interleaved
                .chunks(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32),
        );
        if rate > 0 && mono.len() >= (rate * MAX_SECONDS) as usize {
            mono.truncate((rate * MAX_SECONDS) as usize);
            break;
        }
    }
    if mono.is_empty() || rate == 0 {
        bail!("no sound in it");
    }
    Ok(Clip {
        rate,
        samples: mono,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_pack_reads_back_as_written() {
        let dir = tempfile::tempdir().unwrap();
        let pack_dir = dir.path().join("Mine");
        write_default_pack_to(&pack_dir).unwrap();
        assert!(write_default_pack_to(&pack_dir).is_err(), "not over a pack");
        assert!(pack_dir.join("README.txt").exists());
        let (pack, problems) = SoundPack::load(&pack_dir).unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(pack.len(), Tone::ALL.len());
        assert_eq!(pack.name(), "Mine");
        let clip = &pack.clips[&Tone::Busy];
        let built_in = crate::sound_styles::samples(Tone::Busy, DEFAULT_RATE);
        assert_eq!(clip.rate, DEFAULT_RATE);
        assert_eq!(clip.samples.len(), built_in.len());
        let worst = clip
            .samples
            .iter()
            .zip(&built_in)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.001, "16-bit rounding only: {worst}");
    }

    #[test]
    fn a_pack_may_change_only_some_sounds_and_bad_files_are_said() {
        let dir = tempfile::tempdir().unwrap();
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: 22_050,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        // Ten seconds of stereo, upper-case name: read, made mono, cut short.
        let mut w = hound::WavWriter::create(dir.path().join("GRANTED.WAV"), spec).unwrap();
        for i in 0..22_050 * 10 {
            w.write_sample(if i % 2 == 0 { 1000i16 } else { 3000 })
                .unwrap();
            w.write_sample(1000i16).unwrap();
        }
        w.finalize().unwrap();
        std::fs::write(dir.path().join("busy.ogg"), b"not a sound").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"ignored").unwrap();
        let (pack, problems) = SoundPack::load(dir.path()).unwrap();
        assert_eq!(pack.len(), 1);
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert!(problems[0].starts_with("busy.ogg"), "{problems:?}");
        let clip = &pack.clips[&Tone::Granted];
        assert_eq!(clip.rate, 22_050);
        assert_eq!(clip.samples.len(), 22_050 * MAX_SECONDS as usize);
    }

    /// `sounds off` and `sounds on` with nothing after them turn every
    /// sound off and on; with a sound after them, that sound alone.
    #[test]
    fn sounds_off_and_on_turn_every_sound_off_and_on() {
        crate::audio_settings::in_memory_only();
        let on = || rows().iter().filter(|r| r.on).count();
        assert_eq!(
            command("off"),
            "Every sound is off. sounds on turns them all on again."
        );
        assert_eq!(on(), 0);
        // The pack in use stays.
        assert_eq!(current(), None);
        assert_eq!(command("on 1"), format!("{}: on.", Tone::ALL[0].describe()));
        assert_eq!(on(), 1);
        assert_eq!(command("ON"), "Every sound is on.");
        assert_eq!(on(), Tone::ALL.len());
    }

    #[test]
    fn pack_names_are_one_folder() {
        for bad in ["", " x", "..", "a/b", "a\\b", "c:", "x?"] {
            assert!(check_name(bad).is_err(), "{bad:?}");
        }
        for good in ["Mine", "Retro beeps", "Kim's pack"] {
            assert!(check_name(good).is_ok(), "{good:?}");
        }
    }
}
