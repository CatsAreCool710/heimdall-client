//! Sound through AAudio on Android, for the lowest delay the phone gives:
//! low-latency, shared streams (an exclusive one would fight the screen
//! reader for the speaker), filled from the same mix as on the desktop by
//! AAudio's own callback, with no Java in between.
//!
//! Streams are open only while they are used. The microphone opens for a
//! talk turn and closes after it, so Android's microphone indicator shows
//! only while talking. The speakers open when there is something to play
//! and close after a moment of quiet, which saves the battery.
//!
//! The app routes the sound and takes audio focus ([`AndroidAudio`]): it
//! is told as each stream starts and stops, and says which output to use.

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, anyhow};
use heimdall_proto::SAMPLE_RATE;
use ndk::audio::{
    AudioCallbackResult, AudioContentType, AudioDirection, AudioError, AudioFormat,
    AudioInputPreset, AudioPerformanceMode, AudioSharingMode, AudioStream, AudioStreamBuilder,
    AudioUsage, SessionId,
};
use parking_lot::Mutex;

use super::{Chunk, MicBuf, Playout, TurnGate};

/// How long the speakers stay open after the last sound.
const QUIET_CLOSE: Duration = Duration::from_millis(1500);
/// How often the sound threads look at what to do: opening a stream
/// takes longer than this, so waking more often gains nothing.
const TICK: Duration = Duration::from_millis(10);
/// The speakers' buffer starts at two bursts, and grows a burst at a time
/// when it runs dry, up to this many.
const MAX_BURSTS: i32 = 4;

/// What incoming voice plays as, which decides its volume and whether
/// Do Not Disturb silences it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum VoiceUsage {
    /// Media speech: the fast path, not lowered under the screen reader.
    #[default]
    Media,
    /// A call (voice communication), as the earpiece needs on some
    /// phones; never silenced by Do Not Disturb.
    Call,
    /// An alarm: through Do Not Disturb unless it silences alarms too.
    Alarm,
    /// Accessibility, at the screen reader's volume; never silenced.
    Accessibility,
}

/// Where incoming voice plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OutputRoute {
    /// What it plays as.
    pub usage: VoiceUsage,
    /// An output device's id from Android's AudioManager, or 0 for the
    /// one Android picks.
    pub device_id: i32,
}

/// How the microphone is opened, which decides the path Android gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum InputPreset {
    /// As for a call: Android's own echo canceller and noise suppressor,
    /// and with a Bluetooth headset, its call-quality link.
    #[default]
    Communication,
    /// As for speech recognition: no call path, so a Bluetooth headset
    /// can stay on media quality, with the microphone on the phone or a
    /// wired one.
    Recognition,
    /// Plain capture.
    Generic,
}

/// Which microphone, and how it is opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputRoute {
    /// An input device's id from Android's AudioManager, or 0 for the one
    /// Android picks.
    pub device_id: i32,
    pub preset: InputPreset,
}

/// What the app does for sound: focus and routing.
pub trait AndroidAudio: Send + Sync {
    /// The speakers are about to open (`true`) or have closed (`false`).
    fn output_active(&self, active: bool);
    /// The microphone is about to open, or has closed.
    fn input_active(&self, active: bool);
    /// Your voice starts going out (`true`: a turn began, by the talk
    /// key or VOX) or stops. Listening alone, as VOX does while it
    /// waits, needs the microphone ([`AndroidAudio::input_active`]) but
    /// not audio focus or the call audio mode: take those only now.
    fn input_sending(&self, _sending: bool) {}
    /// Where to play, asked as the speakers open.
    fn output_route(&self) -> OutputRoute;
    /// Which microphone, and how, asked as it opens.
    fn input_route(&self) -> InputRoute {
        InputRoute::default()
    }
    /// The microphone stream's audio session, once open, so the app can
    /// turn Android's own effects (noise suppressor, echo canceller,
    /// automatic gain) on or off for it.
    fn input_session(&self, _session_id: i32) {}
    /// A sound is played, by [`super::Tone::name`], or would be if it were
    /// on: called for every one, so the app can vibrate for it.
    fn tone_played(&self, _name: &str) {}
}

/// Tells the app your voice started or stopped going out.
pub(super) fn input_sending(sending: bool) {
    if let Some(app) = app() {
        app.input_sending(sending);
    }
}

/// Tells the app of a sound, for its vibration.
pub(super) fn tone_played(tone: super::Tone) {
    if let Some(app) = app() {
        app.tone_played(tone.name());
    }
}

static APP: OnceLock<Arc<dyn AndroidAudio>> = OnceLock::new();

/// Gives the engine the app's side of sound. Once, before logging in.
pub fn use_android_audio(app: Arc<dyn AndroidAudio>) {
    let _ = APP.set(app);
}

fn app() -> Option<&'static Arc<dyn AndroidAudio>> {
    APP.get()
}

/// A sound thread; stopped and waited for when dropped.
pub(super) struct Worker {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn spawn(name: &str, body: impl FnOnce(&AtomicBool) + Send + 'static) -> anyhow::Result<Worker> {
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || body(&flag))
        .context("starting the sound thread")?;
    Ok(Worker {
        stop,
        thread: Some(thread),
    })
}

/// A stream's settings, for the diagnostic log: whether it got the fast
/// path is what decides the delay.
fn describe(s: &AudioStream) -> String {
    format!(
        "{:?}, {:?}, device {}, {} Hz, burst {}, buffer {}",
        s.performance_mode(),
        s.sharing_mode(),
        s.device_id(),
        s.sample_rate(),
        s.frames_per_burst(),
        s.buffer_size_in_frames(),
    )
}

fn builder(direction: AudioDirection) -> Result<AudioStreamBuilder, AudioError> {
    Ok(AudioStreamBuilder::new()?
        .direction(direction)
        .performance_mode(AudioPerformanceMode::LowLatency)
        .sharing_mode(AudioSharingMode::Shared)
        .format(AudioFormat::PCM_Float)
        .channel_count(1)
        .sample_rate(SAMPLE_RATE as i32))
}

/// The speakers, mono at 48 kHz, filled from the mix by AAudio's callback.
pub(super) fn playback(shared: Arc<Mutex<Playout>>) -> anyhow::Result<(Worker, String)> {
    let worker = spawn("aaudio-playback", move |stop| {
        let mut stream: Option<AudioStream> = None;
        let mut quiet_since: Option<Instant> = None;
        let mut xruns = 0;
        // Set by AAudio when the output went away (a headset unplugged):
        // the stream is opened again on the new one.
        let lost = Arc::new(AtomicBool::new(false));
        while !stop.load(Ordering::Relaxed) {
            let busy = shared.lock().busy();
            if lost.swap(false, Ordering::Relaxed) {
                stream = None;
            }
            match &stream {
                None if busy => {
                    if let Some(app) = app() {
                        app.output_active(true);
                    }
                    match open_output(&shared, &lost) {
                        Ok(s) => {
                            tracing::info!("speakers open: {}", describe(&s));
                            xruns = s.x_run_count();
                            stream = Some(s);
                            quiet_since = None;
                        }
                        Err(e) => {
                            tracing::warn!("the speakers would not open: {e:#}");
                            if let Some(app) = app() {
                                app.output_active(false);
                            }
                            // Not again at once: the sound waiting is dropped.
                            shared.lock().clear();
                        }
                    }
                }
                Some(s) => {
                    // Ran dry: a burst more of buffer, as far as it goes.
                    let now = s.x_run_count();
                    if now > xruns {
                        xruns = now;
                        let burst = s.frames_per_burst();
                        let size = s.buffer_size_in_frames();
                        if size < burst * MAX_BURSTS {
                            let _ = s.set_buffer_size_in_frames(size + burst);
                        }
                    }
                    if busy {
                        quiet_since = None;
                    } else if quiet_since.get_or_insert_with(Instant::now).elapsed() >= QUIET_CLOSE
                    {
                        let _ = s.request_stop();
                        stream = None;
                        if let Some(app) = app() {
                            app.output_active(false);
                        }
                    }
                }
                None => {}
            }
            std::thread::sleep(TICK);
        }
        if stream.take().is_some()
            && let Some(app) = app()
        {
            app.output_active(false);
        }
    })?;
    Ok((worker, "the phone's audio".into()))
}

fn open_output(
    shared: &Arc<Mutex<Playout>>,
    lost: &Arc<AtomicBool>,
) -> anyhow::Result<AudioStream> {
    let route = app().map(|a| a.output_route()).unwrap_or_default();
    let mix = shared.clone();
    let lost = lost.clone();
    let stream = builder(AudioDirection::Output)
        .map_err(|e| anyhow!("{e:?}"))?
        .usage(match route.usage {
            VoiceUsage::Media => AudioUsage::Media,
            VoiceUsage::Call => AudioUsage::VoiceCommunication,
            VoiceUsage::Alarm => AudioUsage::Alarm,
            VoiceUsage::Accessibility => AudioUsage::AssistanceAccessibility,
        })
        .content_type(AudioContentType::Speech)
        .device_id(route.device_id)
        .data_callback(Box::new(move |_, data: *mut c_void, frames: i32| {
            // SAFETY: AAudio hands a buffer of `frames` mono float samples,
            // as the stream was opened for, valid for this call.
            let out =
                unsafe { std::slice::from_raw_parts_mut(data.cast::<f32>(), frames as usize) };
            let mut p = mix.lock();
            for s in out.iter_mut() {
                *s = p.next_sample().clamp(-1.0, 1.0);
            }
            p.drop_finished();
            AudioCallbackResult::Continue
        }))
        .error_callback(Box::new(move |_, e| {
            tracing::info!("speakers: {e:?}");
            lost.store(true, Ordering::Relaxed);
        }))
        .open_stream()
        .map_err(|e| anyhow!("{e:?}"))?;
    let burst = stream.frames_per_burst();
    let _ = stream.set_buffer_size_in_frames(burst * 2);
    stream.request_start().map_err(|e| anyhow!("{e:?}"))?;
    Ok(stream)
}

/// The microphone, open only during a talk turn, with the phone's echo and
/// noise reduction for calls.
pub(super) fn capture(
    gate: Arc<TurnGate>,
    chunks: std_mpsc::SyncSender<Chunk>,
) -> anyhow::Result<(Worker, String)> {
    let worker = spawn("aaudio-capture", move |stop| {
        let mut stream: Option<AudioStream> = None;
        // Set by AAudio when the microphone went away (a headset
        // unplugged): opened again, on the one there is now.
        let lost = Arc::new(AtomicBool::new(false));
        while !stop.load(Ordering::Relaxed) {
            if lost.swap(false, Ordering::Relaxed) && stream.take().is_some() {
                tracing::info!("the microphone went away; opening it again");
            }
            let open = gate.wanted();
            if open && stream.is_none() {
                if let Some(app) = app() {
                    app.input_active(true);
                }
                match open_input(&gate, &chunks, &lost) {
                    Ok(s) => {
                        tracing::info!("microphone open: {}", describe(&s));
                        stream = Some(s);
                    }
                    Err(e) => {
                        tracing::warn!("the microphone would not open: {e:#}");
                        if let Some(app) = app() {
                            app.input_active(false);
                        }
                        // Not again until the next turn.
                        while gate.wanted() && !stop.load(Ordering::Relaxed) {
                            std::thread::sleep(TICK);
                        }
                    }
                }
            } else if !open && let Some(s) = stream.take() {
                let _ = s.request_stop();
                drop(s);
                if let Some(app) = app() {
                    app.input_active(false);
                }
            }
            std::thread::sleep(TICK);
        }
        if stream.take().is_some()
            && let Some(app) = app()
        {
            app.input_active(false);
        }
    })?;
    Ok((worker, "the phone's microphone".into()))
}

fn open_input(
    gate: &Arc<TurnGate>,
    chunks: &std_mpsc::SyncSender<Chunk>,
    lost: &Arc<AtomicBool>,
) -> anyhow::Result<AudioStream> {
    let gate = gate.clone();
    let chunks = chunks.clone();
    let lost = lost.clone();
    let route = app().map(|a| a.input_route()).unwrap_or_default();
    let mut builder = builder(AudioDirection::Input).map_err(|e| anyhow!("{e:?}"))?;
    if route.device_id != 0 {
        builder = builder.device_id(route.device_id);
    }
    let stream = builder
        .input_preset(match route.preset {
            InputPreset::Communication => AudioInputPreset::VoiceCommunication,
            InputPreset::Recognition => AudioInputPreset::VoiceRecognition,
            InputPreset::Generic => AudioInputPreset::Generic,
        })
        // An audio session of its own, for the app's effects on it.
        .session_id(None)
        .data_callback(Box::new(move |_, data: *mut c_void, frames: i32| {
            // SAFETY: AAudio hands `frames` mono float samples, valid for
            // this call.
            let pcm = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), frames as usize) };
            if gate.wanted() {
                let _ = chunks.try_send(Chunk::Samples(MicBuf::filled(pcm.iter().copied())));
            }
            AudioCallbackResult::Continue
        }))
        .error_callback(Box::new(move |_, e| {
            tracing::info!("microphone: {e:?}");
            lost.store(true, Ordering::Relaxed);
        }))
        .open_stream()
        .map_err(|e| anyhow!("{e:?}"))?;
    // The microphone's own session, which the app puts its echo and
    // noise effects on.
    if let (SessionId::Allocated(id), Some(app)) = (stream.session_id(), app()) {
        app.input_session(id.get());
    }
    stream.request_start().map_err(|e| anyhow!("{e:?}"))?;
    Ok(stream)
}
