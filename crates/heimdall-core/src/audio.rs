//! Microphone capture, speaker playback, Opus coding and the little
//! transmission tones.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc as std_mpsc};

// No lock poisoning: a panic on the audio thread must not stop the engine.
use parking_lot::Mutex;

use anyhow::Context;
#[cfg(not(target_os = "android"))]
use anyhow::anyhow;
#[cfg(not(target_os = "android"))]
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
#[cfg(not(target_os = "android"))]
use cpal::{FromSample, Sample, SampleFormat, SizedSample, StreamConfig};
use heimdall_proto::{FRAME_SAMPLES, SAMPLE_RATE};

pub use crate::audio_settings::Quality;
use opusic_c::{Application, Bitrate, Channels, Decoder, Encoder, InbandFec, SampleRate, Signal};

/// What a turn's voice is encoded with. Named in the turn's sealed and
/// signed talk note, so listeners know and the server does not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Codec {
    /// Opus, for every quality but the lowest.
    #[default]
    Opus,
    /// Codec2 at 1,600 bit/s, 8 kHz, for [`Quality::UltraLow`].
    #[serde(rename = "codec2_1600")]
    Codec2,
}

/// What a quality is encoded with.
pub fn codec_of(quality: Quality) -> Codec {
    match quality {
        Quality::UltraLow => Codec::Codec2,
        _ => Codec::Opus,
    }
}

/// Opus's bitrate for a quality. Constant bitrate on purpose: with
/// variable bitrate the size of each packet follows the speech, which
/// leaks words even when encrypted.
fn bitrate(quality: Quality) -> u32 {
    match quality {
        Quality::UltraLow | Quality::VeryLow => 8_000,
        Quality::Low => 12_000,
        Quality::Medium => 16_000,
        Quality::Standard => 24_000,
        Quality::High => 48_000,
    }
}

/// Samples at 48 kHz in each packet. Every packet carries some 107
/// bytes besides the voice (sealing, and the network's headers), so
/// the less voice a packet holds, the longer it is made: 120 ms at
/// ultra low, 60 at very low and low, 40 at medium, 20 above.
fn packet_samples(quality: Quality) -> usize {
    match quality {
        Quality::UltraLow => FRAME_SAMPLES * 6,
        Quality::VeryLow | Quality::Low => FRAME_SAMPLES * 3,
        Quality::Medium => FRAME_SAMPLES * 2,
        Quality::Standard | Quality::High => FRAME_SAMPLES,
    }
}

/// Codec2's rate, mode and frames: 1,600 bit/s, 40 ms frames of 8 bytes,
/// three to a packet of 120 ms. Each packet also carries the one before's frames,
/// so one packet lost is played from the next: Codec2 has no loss
/// concealment of its own, and this costs 24 bytes a packet.
const CODEC2_RATE: u32 = 8_000;
const CODEC2_MODE: codec2::Codec2Mode = codec2::Codec2Mode::MODE_1600;
const CODEC2_FRAME_SAMPLES: usize = 320;
const CODEC2_FRAME_BYTES: usize = 8;
const CODEC2_FRAMES: usize = 3;
const CODEC2_PACKET_BYTES: usize = CODEC2_FRAME_BYTES * CODEC2_FRAMES;
/// Scales 16-bit samples to and from ours: Codec2's, OpenAL's output and
/// saved sounds.
pub(crate) const I16_SCALE: f32 = 32_767.0;
/// Scales 16-bit-range samples to and from ours where the full range
/// counts: RNNoise's and OpenAL's capture.
pub(crate) const PCM_SCALE: f32 = 32_768.0;

/// The loss Opus prepares for: each packet carries a rough copy of the
/// one before (in-band FEC), so one lost is rebuilt from the next.
const EXPECTED_LOSS_PERCENT: u8 = 10;

/// Longest Opus packet, 120 ms: no believable packet decodes to more.
const MAX_PACKET_SAMPLES: usize = FRAME_SAMPLES * 6;

/// How much incoming audio to collect before starting playback, to ride out
/// network jitter, at first. It grows when a voice runs dry, up to
/// [`MOST_PREBUFFER_MS`], and comes back down, to [`LEAST_PREBUFFER_MS`],
/// over turns that play smoothly.
const PREBUFFER_MS: u32 = 200;
const LEAST_PREBUFFER_MS: u32 = 120;
const MOST_PREBUFFER_MS: u32 = 800;
/// How much the wait shrinks after a smooth turn.
const PREBUFFER_STEP_MS: u32 = 20;

/// How long a packet plays: an Opus packet says, 20 to 60 ms; Codec2's
/// are always 120.
pub fn packet_duration(codec: Codec, packet: &[u8]) -> std::time::Duration {
    let samples = match codec {
        Codec::Opus => opusic_c::utils::get_nb_samples(packet, SampleRate::Hz48000)
            .unwrap_or(FRAME_SAMPLES)
            .min(MAX_PACKET_SAMPLES),
        Codec::Codec2 => {
            CODEC2_FRAME_SAMPLES * CODEC2_FRAMES * (SAMPLE_RATE / CODEC2_RATE) as usize
        }
    };
    std::time::Duration::from_micros(samples as u64 * 1_000_000 / u64::from(SAMPLE_RATE))
}

/// How long the microphone stays on after the talk key comes up, so the
/// last word is not clipped.
const HANG_MS: u64 = 200;

/// Volume of the transmission tones, 0 to 1.
const TONE_VOLUME: f32 = 0.2;

// ---------------------------------------------------------------------------
// Resampling
// ---------------------------------------------------------------------------

/// A streaming resampler for a fixed pair of rates: rubato's FFT
/// resampler, fed in 10 ms chunks, the rest kept for the next call.
pub struct Resampler {
    inner: Option<rubato::Fft<f32>>,
    pending: Vec<f32>,
    chunk: Vec<f32>,
}

impl Resampler {
    pub fn new(from: u32, to: u32) -> Self {
        let inner = (from != to && from > 0 && to > 0)
            .then(|| {
                rubato::Fft::<f32>::new(
                    from as usize,
                    to as usize,
                    (from as usize / 100).max(64),
                    1,
                    rubato::FixedSync::Input,
                )
            })
            .and_then(|r| {
                r.map_err(|e| tracing::warn!("no resampler from {from} to {to} Hz: {e}"))
                    .ok()
            });
        Resampler {
            inner,
            pending: Vec::new(),
            chunk: Vec::new(),
        }
    }

    pub fn process(&mut self, input: &[f32], out: &mut Vec<f32>) {
        use rubato::Resampler as _;
        use rubato::audioadapter_buffers::direct::InterleavedSlice;
        let Some(r) = self.inner.as_mut() else {
            out.extend_from_slice(input);
            return;
        };
        self.pending.extend_from_slice(input);
        loop {
            let need = r.input_frames_next();
            if self.pending.len() < need {
                break;
            }
            let room = r.output_frames_next();
            self.chunk.resize(room, 0.0);
            let done = InterleavedSlice::new(&self.pending[..need], 1, need)
                .map_err(|e| e.to_string())
                .and_then(|input| {
                    let mut output = InterleavedSlice::new_mut(&mut self.chunk, 1, room)
                        .map_err(|e| e.to_string())?;
                    r.process_into_buffer(&input, &mut output, None)
                        .map_err(|e| e.to_string())
                });
            match done {
                Ok((used, made)) => {
                    out.extend_from_slice(&self.chunk[..made]);
                    self.pending.drain(..used.max(1).min(self.pending.len()));
                }
                Err(e) => {
                    tracing::warn!("resampling failed: {e}");
                    self.pending.clear();
                    break;
                }
            }
        }
    }
}

/// A whole clip at another rate, with nothing held back.
pub fn resample_all(from: u32, to: u32, input: &[f32]) -> Vec<f32> {
    use rubato::Resampler as _;
    use rubato::audioadapter_buffers::direct::InterleavedSlice;
    if from == to || input.is_empty() {
        return input.to_vec();
    }
    let result = (|| -> anyhow::Result<Vec<f32>> {
        let mut r = rubato::Fft::<f32>::new(
            from as usize,
            to as usize,
            1024,
            1,
            rubato::FixedSync::Input,
        )?;
        let len = r.process_all_needed_output_len(input.len());
        let mut out = vec![0.0; len];
        let source = InterleavedSlice::new(input, 1, input.len())?;
        let mut target = InterleavedSlice::new_mut(&mut out, 1, len)?;
        let (_, made) = r.process_all_into_buffer(&source, &mut target, input.len(), None)?;
        out.truncate(made);
        Ok(out)
    })();
    result.unwrap_or_else(|e| {
        // Heard at the wrong pitch rather than not at all.
        tracing::warn!("could not resample a sound: {e:#}");
        input.to_vec()
    })
}

// ---------------------------------------------------------------------------
// Capture and encoding
// ---------------------------------------------------------------------------

enum Chunk {
    /// Mono samples at the device rate.
    Samples(MicBuf),
    /// Talk turn n begins, at this quality: drop anything left over.
    Reset(u64, Quality),
    /// Talk turn n ended: encode what is left, then send the end marker.
    /// Ignored when another turn has begun since.
    Flush(u64),
}

/// Which talk turn the microphone sends, kept in one atomic so the
/// microphone, the engine and the hang-time thread always agree: a late end
/// of one turn can never switch off the turn after it.
#[derive(Default)]
struct TurnGate {
    /// The last turn number handed out.
    last: AtomicU64,
    /// The turn being sent, or 0 for none.
    active: AtomicU64,
}

impl TurnGate {
    /// A new turn's number; it is not sent until [`TurnGate::open`].
    fn next(&self) -> u64 {
        self.last.fetch_add(1, Ordering::SeqCst) + 1
    }

    fn open(&self, turn: u64) {
        self.active.store(turn, Ordering::SeqCst);
    }

    fn current(&self) -> u64 {
        self.active.load(Ordering::SeqCst)
    }

    fn is_open(&self) -> bool {
        self.active.load(Ordering::Relaxed) != 0
    }

    /// Whether the microphone's sound is wanted: in a turn, or while VOX
    /// listens for you to speak. Kept on this computer either way.
    fn wanted(&self) -> bool {
        self.is_open() || crate::audio_settings::vox_on()
    }

    /// Ends `turn` if it is still the one being sent.
    fn close(&self, turn: u64) -> bool {
        turn != 0
            && self
                .active
                .compare_exchange(turn, 0, Ordering::SeqCst, Ordering::SeqCst)
                .is_ok()
    }
}

#[cfg(target_os = "linux")]
#[path = "audio_openal.rs"]
mod openal;

#[cfg(target_os = "android")]
#[path = "audio_aaudio.rs"]
mod aaudio;
#[cfg(target_os = "android")]
pub use aaudio::{
    AndroidAudio, InputPreset, InputRoute, OutputRoute, VoiceUsage, use_android_audio,
};

/// Tells the app a sound is played, or would be if it were on, so a phone
/// can vibrate for it.
fn told(tone: Tone) {
    #[cfg(target_os = "android")]
    aaudio::tone_played(tone);
    #[cfg(not(target_os = "android"))]
    let _ = tone;
}

/// What keeps sound going: a cpal stream, on Linux an OpenAL thread, or on
/// Android an AAudio one.
enum Running {
    #[cfg_attr(target_os = "android", allow(dead_code))]
    Cpal(#[allow(dead_code)] cpal::Stream),
    #[cfg(target_os = "linux")]
    OpenAl(#[allow(dead_code)] openal::Worker),
    #[cfg(target_os = "android")]
    AAudio(#[allow(dead_code)] aaudio::Worker),
}

/// Whether to use OpenAL Soft: on Linux unless `HEIMDALL_AUDIO=alsa` (or
/// `cpal`) says to use ALSA through cpal.
#[cfg(target_os = "linux")]
fn use_openal() -> bool {
    !matches!(
        std::env::var("HEIMDALL_AUDIO").as_deref(),
        Ok("alsa" | "cpal")
    )
}

/// Gets OpenAL Soft ready for a terminal program: it is kept from
/// printing its own warnings over the screen, unless `ALSOFT_LOGLEVEL`
/// asks for them, and `driver` (`pipewire`, `pulse`, `alsa`, `oss`)
/// chooses its sound system. Call it first thing, before any other thread
/// starts.
#[cfg(target_os = "linux")]
pub fn prepare_openal(driver: Option<&str>) {
    // SAFETY: called before other threads exist, as documented above.
    unsafe {
        if std::env::var_os("ALSOFT_LOGLEVEL").is_none() {
            std::env::set_var("ALSOFT_LOGLEVEL", "0");
        }
        if let Some(driver) = driver.filter(|d| !d.trim().is_empty()) {
            std::env::set_var("ALSOFT_DRIVERS", driver.trim());
        }
    }
}

/// Rung when a microphone or speakers in use went away (unplugged, or
/// turned off), so the engine opens what there is now.
static DEVICE_GONE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Waits until a device in use goes away.
pub(crate) async fn device_gone() {
    DEVICE_GONE.notified().await;
}

#[cfg(not(target_os = "android"))]
fn gone(err: &cpal::Error) {
    if matches!(
        err.kind(),
        cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::DeviceChanged
    ) {
        DEVICE_GONE.notify_one();
    }
}

/// Buffers for microphone sound, used again and again: the device's
/// callback, which must not wait, takes one here instead of asking for
/// memory, and the buffer comes back once the encoder is done with it.
static SPARE: std::sync::LazyLock<crossbeam_queue::ArrayQueue<Vec<f32>>> =
    std::sync::LazyLock::new(|| crossbeam_queue::ArrayQueue::new(MIC_QUEUE + 8));

/// A piece of microphone sound, in a buffer that goes back to [`SPARE`]
/// when it is dropped, wherever that is.
struct MicBuf(Vec<f32>);

impl MicBuf {
    /// A spare buffer, filled with `samples`.
    fn filled(samples: impl Iterator<Item = f32>) -> MicBuf {
        let mut buf = SPARE.pop().unwrap_or_default();
        buf.clear();
        buf.extend(samples);
        MicBuf(buf)
    }
}

impl From<Vec<f32>> for MicBuf {
    fn from(samples: Vec<f32>) -> MicBuf {
        MicBuf(samples)
    }
}

impl std::ops::Deref for MicBuf {
    type Target = [f32];
    fn deref(&self) -> &[f32] {
        &self.0
    }
}

impl Drop for MicBuf {
    fn drop(&mut self) {
        let buf = std::mem::take(&mut self.0);
        if buf.capacity() > 0 {
            // A full pool lets it go.
            let _ = SPARE.push(buf);
        }
    }
}

/// How many pieces of microphone sound may wait for the encoder: a few
/// seconds' worth. Past that, while the encoder is stuck, sound is
/// dropped rather than kept without end.
const MIC_QUEUE: usize = 256;

/// Microphone input. Audio is only encoded while a talk turn is active.
pub struct Capture {
    _running: Running,
    gate: Arc<TurnGate>,
    chunks: std_mpsc::SyncSender<Chunk>,
    pub device_name: String,
    voice: VoiceHook,
}

/// What the microphone has to tell the engine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicNews {
    /// VOX heard you start speaking (true), or stop (false).
    Speaking(bool),
    /// This device could not keep up with the microphone's own
    /// processing (echo cancellation, automatic gain, noise suppression):
    /// true when it was turned off for the rest of the turn, as
    /// [`crate::audio_settings::WhenTooSlow`] says.
    TooSlow { turned_off: bool },
}

/// Where [`MicNews`] goes.
type VoiceHook = Arc<Mutex<Option<Box<dyn Fn(MicNews) + Send>>>>;

impl Capture {
    /// Starts the default microphone. Each encoded 20 ms Opus packet is sent
    /// on `packets`; an empty packet marks the end of a talk turn.
    #[cfg(target_os = "android")]
    pub fn start(packets: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) -> anyhow::Result<Self> {
        let gate = Arc::new(TurnGate::default());
        let (chunks_tx, chunks_rx) = std_mpsc::sync_channel(MIC_QUEUE);
        let voice = VoiceHook::default();
        std::thread::Builder::new()
            .name("opus-encoder".into())
            .spawn({
                let voice = voice.clone();
                move || encoder_thread(SAMPLE_RATE, chunks_rx, packets, voice)
            })
            .context("starting encoder thread")?;
        let (worker, device_name) = aaudio::capture(gate.clone(), chunks_tx.clone())?;
        Ok(Capture {
            _running: Running::AAudio(worker),
            gate,
            chunks: chunks_tx,
            device_name,
            voice,
        })
    }

    #[cfg(not(target_os = "android"))]
    pub fn start(packets: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) -> anyhow::Result<Self> {
        #[cfg(target_os = "linux")]
        if use_openal() {
            let gate = Arc::new(TurnGate::default());
            let (chunks_tx, chunks_rx) = std_mpsc::sync_channel(MIC_QUEUE);
            let voice = VoiceHook::default();
            let wanted = crate::audio_settings::get().microphone;
            match openal::capture(gate.clone(), chunks_tx.clone(), wanted) {
                Ok((worker, device_name)) => {
                    std::thread::Builder::new()
                        .name("opus-encoder".into())
                        .spawn({
                            let voice = voice.clone();
                            move || encoder_thread(SAMPLE_RATE, chunks_rx, packets, voice)
                        })
                        .context("starting encoder thread")?;
                    return Ok(Capture {
                        _running: Running::OpenAl(worker),
                        gate,
                        chunks: chunks_tx,
                        device_name,
                        voice,
                    });
                }
                Err(e) => tracing::info!("microphone through OpenAL: {e:#}; trying ALSA"),
            }
        }
        let host = cpal::default_host();
        let wanted = crate::audio_settings::get().microphone;
        let chosen = wanted.as_deref().and_then(|name| {
            let found = host.input_devices().ok()?.find(|d| device_label(d) == name);
            if found.is_none() {
                tracing::info!("the chosen microphone is not here; using the default");
            }
            found
        });
        let device = chosen
            .or_else(|| host.default_input_device())
            .ok_or_else(|| anyhow!("no microphone found"))?;
        let device_name = device_label(&device);
        let supported = device
            .default_input_config()
            .context("reading microphone settings")?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let rate = config.sample_rate;
        let channels = config.channels as usize;

        let gate = Arc::new(TurnGate::default());
        let (chunks_tx, chunks_rx) = std_mpsc::sync_channel(MIC_QUEUE);
        let voice = VoiceHook::default();

        std::thread::Builder::new()
            .name("opus-encoder".into())
            .spawn({
                let voice = voice.clone();
                move || encoder_thread(rate, chunks_rx, packets, voice)
            })
            .context("starting encoder thread")?;

        let stream = match format {
            SampleFormat::F32 => build_input::<f32>(&device, config, channels, &gate, &chunks_tx),
            SampleFormat::I16 => build_input::<i16>(&device, config, channels, &gate, &chunks_tx),
            SampleFormat::I32 => build_input::<i32>(&device, config, channels, &gate, &chunks_tx),
            SampleFormat::U16 => build_input::<u16>(&device, config, channels, &gate, &chunks_tx),
            other => return Err(anyhow!("microphone sample format {other} is not supported")),
        }?;
        stream.play().context("starting microphone")?;

        Ok(Capture {
            _running: Running::Cpal(stream),
            gate,
            chunks: chunks_tx,
            device_name,
            voice,
        })
    }

    /// With VOX on, `heard` is told when you start speaking and when you
    /// stop: the engine starts and ends a turn on it.
    pub fn on_voice(&self, heard: impl Fn(bool) + Send + 'static) {
        self.on_news(move |news| {
            if let MicNews::Speaking(on) = news {
                heard(on);
            }
        });
    }

    /// Everything the microphone has to tell: what [`Capture::on_voice`]
    /// is told, and that this device could not keep up.
    pub fn on_news(&self, news: impl Fn(MicNews) + Send + 'static) {
        *self.voice.lock() = Some(Box::new(news));
    }

    /// Starts a turn, sent at `quality`.
    pub fn begin_turn(&self, quality: Quality) {
        let turn = self.gate.next();
        // The encoder hears of the turn before any of its samples.
        let _ = self.chunks.send(Chunk::Reset(turn, quality));
        self.gate.open(turn);
    }

    /// Ends the turn after a short hang time; the end marker follows the
    /// last frame.
    pub fn end_turn(&self) {
        let turn = self.gate.current();
        if turn == 0 {
            return;
        }
        let (gate, chunks) = (self.gate.clone(), self.chunks.clone());
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(HANG_MS));
            // A new turn began meanwhile: it carries on, and this one's end
            // marker is not sent.
            if gate.close(turn) {
                let _ = chunks.send(Chunk::Flush(turn));
            }
        });
    }
}

#[cfg(not(target_os = "android"))]
fn build_input<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    gate: &Arc<TurnGate>,
    chunks: &std_mpsc::SyncSender<Chunk>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + Send + 'static,
    f32: FromSample<T>,
{
    let gate = gate.clone();
    let chunks = chunks.clone();
    let stream = device.build_input_stream(
        config,
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            if !gate.wanted() {
                return;
            }
            let mono = MicBuf::filled(data.chunks(channels).map(|frame| {
                frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32
            }));
            let _ = chunks.try_send(Chunk::Samples(mono));
        },
        |err| {
            tracing::warn!("microphone error: {err}");
            gone(&err);
        },
        None,
    )?;
    Ok(stream)
}

fn new_opus_encoder(quality: Quality) -> Encoder {
    let mut enc =
        Encoder::new(Channels::Mono, SampleRate::Hz48000, Application::Voip).expect("opus encoder");
    // Very low keeps to the telephone's band, to 4 kHz, so its few bits
    // go to the voice; medium to 8 kHz; high to all that was heard, 20.
    let band = match quality {
        Quality::VeryLow => Some(opusic_c::Bandwidth::Narrow),
        Quality::Medium => Some(opusic_c::Bandwidth::Wide),
        Quality::High => Some(opusic_c::Bandwidth::Full),
        _ => None,
    };
    if let Some(band) = band {
        enc.set_bandwidth(band).expect("set bandwidth");
    }
    enc.set_bitrate(Bitrate::Value(bitrate(quality)))
        .expect("set bitrate");
    enc.set_vbr(false).expect("set cbr");
    enc.set_signal(Signal::Voice).expect("set signal");
    enc.set_inband_fec(InbandFec::Mode1).expect("set fec");
    enc.set_packet_loss(EXPECTED_LOSS_PERCENT)
        .expect("set expected loss");
    enc
}

/// The codec a turn is encoded with.
enum VoiceEncoder {
    Opus(Encoder),
    Codec2(Box<Codec2Encoder>),
}

/// Codec2's encoder, with what it keeps between packets.
struct Codec2Encoder {
    codec: codec2::Codec2,
    /// From 48 kHz to Codec2's 8.
    down: Resampler,
    /// Samples at 8 kHz not yet a whole packet.
    low: Vec<f32>,
    /// The packet before's frames, sent again with the next.
    last: Vec<u8>,
}

impl VoiceEncoder {
    fn new(quality: Quality) -> Self {
        match codec_of(quality) {
            Codec::Opus => VoiceEncoder::Opus(new_opus_encoder(quality)),
            Codec::Codec2 => VoiceEncoder::Codec2(Box::new(Codec2Encoder {
                codec: codec2::Codec2::new(CODEC2_MODE),
                down: Resampler::new(SAMPLE_RATE, CODEC2_RATE),
                low: Vec::with_capacity(CODEC2_FRAME_SAMPLES * CODEC2_FRAMES * 2),
                last: Vec::new(),
            })),
        }
    }

    /// Encodes a packet's worth of samples at 48 kHz into `out`: one
    /// packet, or for Codec2 as many as its resampler has made whole.
    fn encode(&mut self, samples: &[f32], out: &mut Vec<Vec<u8>>) {
        match self {
            VoiceEncoder::Opus(encoder) => {
                let mut packet = Vec::with_capacity(1275);
                match encoder.encode_float_to_vec(samples, &mut packet) {
                    Ok(_) => out.push(packet),
                    Err(e) => tracing::warn!("opus encode error: {e:?}"),
                }
            }
            VoiceEncoder::Codec2(c) => {
                c.down.process(samples, &mut c.low);
                c.packets(false, out);
            }
        }
    }

    /// The end of a turn: Codec2's last part packet, padded with silence.
    fn finish(&mut self, out: &mut Vec<Vec<u8>>) {
        if let VoiceEncoder::Codec2(c) = self {
            c.packets(true, out);
        }
    }
}

impl Codec2Encoder {
    /// The whole packets waiting; at the end of a turn (`end`), the rest
    /// too, padded with silence.
    fn packets(&mut self, end: bool, out: &mut Vec<Vec<u8>>) {
        const PACKET: usize = CODEC2_FRAME_SAMPLES * CODEC2_FRAMES;
        if end && !self.low.is_empty() {
            let whole = self.low.len().div_ceil(PACKET) * PACKET;
            self.low.resize(whole, 0.0);
        }
        let mut speech = [0i16; CODEC2_FRAME_SAMPLES];
        while self.low.len() >= PACKET {
            let mut packet = vec![0u8; CODEC2_PACKET_BYTES];
            let (frames, _) = self.low[..PACKET].as_chunks::<CODEC2_FRAME_SAMPLES>();
            let (bits, _) = packet.as_chunks_mut::<CODEC2_FRAME_BYTES>();
            for (frame, bits) in frames.iter().zip(bits) {
                for (s, f) in speech.iter_mut().zip(frame) {
                    *s = (f.clamp(-1.0, 1.0) * I16_SCALE) as i16;
                }
                self.codec.encode(bits, &speech);
            }
            self.low.drain(..PACKET);
            let this = packet.clone();
            packet.extend_from_slice(&self.last);
            self.last = this;
            out.push(packet);
        }
    }
}

/// Turns microphone samples into the packets a turn sends: resampled to
/// 48 kHz, cleaned up as the settings say, and encoded at the quality
/// asked for, at a constant bitrate. For the desktop's own capture, and
/// for apps that capture the microphone themselves (Android, through
/// heimdall-mobile).
pub struct MicEncoder {
    encoder: VoiceEncoder,
    /// Samples at 48 kHz a packet holds.
    frame: usize,
    quality: Quality,
    input_rate: u32,
    /// What the microphone's sound goes through before it is encoded.
    chain: MicChain,
    pending: Vec<f32>,
}

impl MicEncoder {
    /// For samples at `input_rate` Hz, mono, at the quality the settings
    /// say.
    pub fn new(input_rate: u32) -> Self {
        Self::with_quality(
            input_rate,
            crate::audio_settings::get()
                .quality
                .fixed()
                .unwrap_or(crate::audio_settings::QualityChoice::AUTO_START),
        )
    }

    /// As [`MicEncoder::new`], at the quality given. High needs a
    /// microphone that records at 44.1 or 48 kHz: from a slower one it
    /// would only send more of the same, so it is sent at standard.
    pub fn with_quality(input_rate: u32, quality: Quality) -> Self {
        let quality = if quality == Quality::High && input_rate < 44_100 {
            Quality::Standard
        } else {
            quality
        };
        MicEncoder {
            encoder: VoiceEncoder::new(quality),
            frame: packet_samples(quality),
            quality,
            input_rate,
            chain: MicChain::new(input_rate, ChainConfig::now(false)),
            pending: Vec::with_capacity(FRAME_SAMPLES * 4),
        }
    }

    /// The quality it encodes at.
    pub fn quality(&self) -> Quality {
        self.quality
    }

    /// Takes samples; returns the packets now complete, in order.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<u8>> {
        let mut clean = Vec::with_capacity(samples.len() * 3);
        self.chain.push(samples, &mut clean, &mut Vec::new());
        self.encode(&clean)
    }

    /// Encodes sound already through the chain, at 48 kHz.
    fn encode(&mut self, clean: &[f32]) -> Vec<Vec<u8>> {
        self.pending.extend_from_slice(clean);
        let mut packets = Vec::new();
        while self.pending.len() >= self.frame {
            self.encoder
                .encode(&self.pending[..self.frame], &mut packets);
            self.pending.drain(..self.frame);
        }
        packets
    }

    /// Ends a turn: what is left, padded with silence to whole packets.
    /// Usually one packet or none; two when the denoiser held some back.
    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        self.chain.drain(&mut self.pending);
        let mut packets = Vec::new();
        while !self.pending.is_empty() {
            if self.pending.len() < self.frame {
                self.pending.resize(self.frame, 0.0);
            }
            self.encoder
                .encode(&self.pending[..self.frame], &mut packets);
            self.pending.drain(..self.frame);
        }
        self.encoder.finish(&mut packets);
        packets
    }

    /// Starts afresh for a new turn at `quality`. The chain carries on,
    /// so echo cancellation stays settled, unless the settings changed or
    /// it was lightened for the turn before.
    pub fn reset(&mut self, quality: Quality) {
        let quality = if quality == Quality::High && self.input_rate < 44_100 {
            Quality::Standard
        } else {
            quality
        };
        self.encoder = VoiceEncoder::new(quality);
        self.frame = packet_samples(quality);
        self.quality = quality;
        self.pending.clear();
        let wanted = ChainConfig::now(self.chain.config.vox);
        if self.chain.lightened || self.chain.config != wanted {
            self.chain = MicChain::new(self.input_rate, wanted);
        }
    }

    /// Builds the chain again if the settings or VOX changed: between
    /// turns only.
    fn follow_settings(&mut self, vox: bool) {
        let wanted = ChainConfig::now(vox);
        if self.chain.config != wanted {
            self.chain = MicChain::new(self.input_rate, wanted);
        }
    }

    /// Whether any of the microphone's own processing is on.
    fn processing(&self) -> bool {
        self.chain.processing()
    }

    /// Drops the microphone's own processing for the rest of the turn,
    /// on a device that cannot keep up with it.
    fn lighten(&mut self) {
        self.chain.lighten(&mut self.pending);
    }
}

/// Which parts of the chain are on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ChainConfig {
    echo: bool,
    noise: crate::audio_settings::NoiseSuppression,
    gain: bool,
    /// VOX listens: RNNoise runs for its reckoning of speech even with
    /// noise suppression off.
    vox: bool,
}

impl ChainConfig {
    fn now(vox: bool) -> Self {
        let s = crate::audio_settings::get();
        ChainConfig {
            echo: s.echo_cancellation,
            noise: s.noise_suppression,
            gain: s.auto_gain,
            vox,
        }
    }
}

/// What the microphone goes through, in order: to 48 kHz at the
/// microphone volume, echo taken
/// out, then noise (RNNoise, whose reckoning of speech VOX uses, so it
/// judges the cleaned sound, not the speakers or the room), then gain,
/// which comes last so it does not lift the noise for the rest to fight.
struct MicChain {
    config: ChainConfig,
    resampler: Resampler,
    echo: Option<Processor>,
    denoiser: Option<Denoiser>,
    gain: Option<Processor>,
    /// Its processing was dropped for a turn on a device too slow for it.
    lightened: bool,
}

impl MicChain {
    fn new(input_rate: u32, config: ChainConfig) -> Self {
        use crate::audio_settings::NoiseSuppression;
        let denoiser = if config.noise != NoiseSuppression::Off {
            Denoiser::new(config.noise)
        } else if config.vox {
            Some(Denoiser::measuring())
        } else {
            None
        };
        MicChain {
            config,
            resampler: Resampler::new(input_rate, SAMPLE_RATE),
            echo: Processor::with(config.echo, false),
            denoiser,
            gain: Processor::with(false, config.gain),
            lightened: false,
        }
    }

    /// The microphone's samples through the chain into `out`, and how
    /// likely each 10 ms was speech into `speech` (when RNNoise runs).
    fn push(&mut self, samples: &[f32], out: &mut Vec<f32>, speech: &mut Vec<f32>) {
        let mut fresh = Vec::with_capacity(samples.len() * 3);
        self.resampler.process(samples, &mut fresh);
        let gain = crate::audio_settings::mic_gain();
        if gain != 1.0 {
            for s in &mut fresh {
                *s = (*s * gain).clamp(-1.0, 1.0);
            }
        }
        if let Some(p) = &mut self.echo {
            fresh = p.run(&fresh);
        }
        if let Some(d) = &mut self.denoiser {
            d.raw.extend_from_slice(&fresh);
            fresh.clear();
            d.run(&mut fresh);
            speech.append(&mut d.heard);
        }
        match &mut self.gain {
            Some(p) => out.extend(p.run(&fresh)),
            None => out.extend_from_slice(&fresh),
        }
    }

    /// What the denoiser held back, at a turn's end, into `out`.
    fn drain(&mut self, out: &mut Vec<f32>) {
        if let Some(d) = &mut self.denoiser {
            let mut held = Vec::new();
            d.drain(&mut held);
            d.heard.clear();
            match &mut self.gain {
                Some(p) => out.extend(p.run(&held)),
                None => out.extend(held),
            }
        }
    }

    fn processing(&self) -> bool {
        use crate::audio_settings::NoiseSuppression;
        self.echo.is_some()
            || self.gain.is_some()
            || self
                .denoiser
                .as_ref()
                .is_some_and(|d| d.level != NoiseSuppression::Off)
    }

    /// Drops echo cancellation, noise suppression and gain until the next
    /// turn; VOX keeps its reckoning of speech. What the denoiser held
    /// back goes into `out`.
    fn lighten(&mut self, out: &mut Vec<f32>) {
        self.drain(out);
        self.echo = None;
        self.gain = None;
        self.denoiser = self.config.vox.then(Denoiser::measuring);
        self.lightened = true;
    }
}

/// Whether encoding keeps up with the microphone: the time it takes
/// against the time the sound lasts, over a couple of seconds at a time.
#[derive(Default)]
struct Pace {
    audio: std::time::Duration,
    work: std::time::Duration,
}

impl Pace {
    /// Judged over this much sound.
    const WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
    /// Busier than this, it cannot keep up for long: what it falls behind
    /// by would wait in the queue, and the turn lag ever more.
    const MOST: f64 = 0.85;

    /// One piece of sound, and how long it took; true once a window was
    /// too busy.
    fn took(&mut self, audio: std::time::Duration, work: std::time::Duration) -> bool {
        self.audio += audio;
        self.work += work;
        if self.audio < Self::WINDOW {
            return false;
        }
        let slow = self.work.as_secs_f64() > self.audio.as_secs_f64() * Self::MOST;
        *self = Pace::default();
        slow
    }
}

/// How many echo cancellers want what the speakers play: while any do,
/// the mixer hands it over.
static ECHO_REFERENCE: AtomicUsize = AtomicUsize::new(0);

/// What the speakers played lately, at their rate, for echo cancellation
/// to take out of the microphone: handed over by the mixer once a buffer,
/// taken by the encoder.
static FAR_END: Mutex<FarEnd> = Mutex::new(FarEnd {
    rate: 0,
    samples: std::collections::VecDeque::new(),
});

struct FarEnd {
    rate: u32,
    samples: std::collections::VecDeque<f32>,
}

/// At most this much of what the speakers played waits, in ms: older is
/// too far from the microphone's sound to cancel.
const FAR_END_MS: usize = 300;

/// Echo cancellation and automatic gain, from WebRTC's audio processing
/// (the sonora crate), on 10 ms of 48 kHz microphone at a time.
struct Processor {
    apm: sonora::AudioProcessing,
    echo: bool,
    /// Microphone not yet a whole 10 ms.
    raw: Vec<f32>,
    /// What the speakers played, not yet a whole 10 ms, and their rate.
    far: Vec<f32>,
    far_rate: u32,
}

impl Processor {
    const FRAME: usize = SAMPLE_RATE as usize / 100;

    #[cfg(test)]
    fn new(settings: &crate::audio_settings::AudioSettings) -> Option<Self> {
        Self::with(settings.echo_cancellation, settings.auto_gain)
    }

    /// Echo cancellation, automatic gain, both or (`None`) neither.
    fn with(echo: bool, gain: bool) -> Option<Self> {
        use sonora::config::{EchoCanceller, GainController2};
        if !echo && !gain {
            return None;
        }
        let config = sonora::Config {
            echo_canceller: echo.then(EchoCanceller::default),
            gain_controller2: gain.then(|| GainController2 {
                adaptive_digital: Some(Default::default()),
                ..Default::default()
            }),
            ..Default::default()
        };
        let apm = sonora::AudioProcessing::builder()
            .config(config)
            .capture_config(sonora::StreamConfig::new(SAMPLE_RATE, 1))
            .render_config(sonora::StreamConfig::new(SAMPLE_RATE, 1))
            .build();
        // Only what is played from now on counts.
        FAR_END.lock().samples.clear();
        if echo {
            ECHO_REFERENCE.fetch_add(1, Ordering::Relaxed);
        }
        Some(Processor {
            apm,
            echo,
            raw: Vec::with_capacity(Self::FRAME * 4),
            far: Vec::new(),
            far_rate: 0,
        })
    }

    /// Takes 48 kHz microphone samples; returns those processed, a whole
    /// 10 ms at a time.
    fn run(&mut self, input: &[f32]) -> Vec<f32> {
        self.raw.extend_from_slice(input);
        let mut out = Vec::with_capacity(self.raw.len());
        let mut frame = [0.0f32; Self::FRAME];
        while self.raw.len() >= Self::FRAME {
            if self.echo {
                self.render();
            }
            let done = self
                .apm
                .process_capture_f32(&[&self.raw[..Self::FRAME]], &mut [&mut frame[..]]);
            match done {
                Ok(()) => out.extend_from_slice(&frame),
                Err(e) => {
                    tracing::debug!("audio processing: {e:?}");
                    out.extend_from_slice(&self.raw[..Self::FRAME]);
                }
            }
            self.raw.drain(..Self::FRAME);
        }
        out
    }

    /// Gives the echo canceller what the speakers played since last time.
    fn render(&mut self) {
        {
            let mut far = FAR_END.lock();
            if far.rate != self.far_rate {
                self.far_rate = far.rate;
                self.far.clear();
            }
            self.far.extend(far.samples.drain(..));
        }
        if self.far_rate == 0 {
            return;
        }
        let n = self.far_rate as usize / 100;
        let config = sonora::StreamConfig::new(self.far_rate, 1);
        let mut dest = vec![0.0f32; n];
        while self.far.len() >= n {
            let _ = self.apm.process_render_f32_with_config(
                &[&self.far[..n]],
                &config,
                &config,
                &mut [&mut dest[..]],
            );
            self.far.drain(..n);
        }
    }
}

impl Drop for Processor {
    fn drop(&mut self) {
        if self.echo {
            ECHO_REFERENCE.fetch_sub(1, Ordering::Relaxed);
        }
    }
}

/// How much of the moment before VOX heard you goes at the start of its
/// turn, in ms.
const VOX_PREROLL_MS: usize = 300;

/// When VOX opens and closes, from how likely each 10 ms is speech: open
/// after a few likely frames in a row, closed once it has been quiet for
/// the hang time.
struct VoxGate {
    threshold: f32,
    /// Frames of likely speech in a row before VOX opens, so a click or
    /// a cough does not.
    start_frames: u32,
    hang_frames: u32,
    likely: u32,
    quiet: u32,
    speaking: bool,
    /// The settings it was made with: sensitivity and hang.
    config: (crate::audio_settings::VoxSensitivity, u16),
}

impl VoxGate {
    fn from_settings(sensitivity: crate::audio_settings::VoxSensitivity, hang_ms: u16) -> Self {
        VoxGate {
            config: (sensitivity, hang_ms),
            ..Self::new(sensitivity.speech(), sensitivity.start_ms(), hang_ms)
        }
    }

    fn new(threshold: f32, start_ms: u16, hang_ms: u16) -> Self {
        VoxGate {
            config: Default::default(),
            threshold,
            start_frames: (u32::from(start_ms) / 10).max(1),
            hang_frames: (u32::from(hang_ms) / 10).max(1),
            likely: 0,
            quiet: 0,
            speaking: false,
        }
    }

    /// One frame's chance of speech; a change, if there is one.
    fn frame(&mut self, speech: f32) -> Option<bool> {
        let likely = speech >= self.threshold;
        if likely {
            self.likely += 1;
            self.quiet = 0;
        } else {
            self.likely = 0;
            self.quiet += 1;
        }
        if !self.speaking && self.likely >= self.start_frames {
            self.speaking = true;
            return Some(true);
        }
        if self.speaking && self.quiet >= self.hang_frames {
            self.speaking = false;
            return Some(false);
        }
        None
    }
}

/// Takes noise out of the microphone with RNNoise, 10 ms at a time. Its
/// output comes one frame (10 ms) after its input.
struct Denoiser {
    level: crate::audio_settings::NoiseSuppression,
    state: Box<nnnoiseless::DenoiseState<'static>>,
    /// Resampled input not yet a whole frame.
    raw: Vec<f32>,
    /// The frame before, as it came: what Low mixes back in, in step
    /// with the denoised output.
    dry: Vec<f32>,
    /// How much of the voice High lets through now, 0 to 1; it eases
    /// between frames so the gate does not click.
    open: f32,
    /// Frames since High last heard speech.
    quiet_frames: u32,
    /// Whether any sound came in: if none did, there is nothing held back.
    fed: bool,
    /// How likely each frame run was speech, by RNNoise's reckoning, for
    /// VOX: taken by the chain.
    heard: Vec<f32>,
}

impl Denoiser {
    /// Speech this likely, by RNNoise's reckoning, opens High's gate.
    const SPEECH: f32 = 0.5;
    /// High keeps its gate open this many frames (300 ms) after speech,
    /// so the ends of words are not cut.
    const HANG_FRAMES: u32 = 30;
    /// How much of the original sound Low mixes back in.
    const LOW_DRY: f32 = 0.3;

    fn new(level: crate::audio_settings::NoiseSuppression) -> Option<Self> {
        use crate::audio_settings::NoiseSuppression;
        if level == NoiseSuppression::Off {
            return None;
        }
        Some(Denoiser {
            level,
            state: nnnoiseless::DenoiseState::new(),
            raw: Vec::with_capacity(nnnoiseless::DenoiseState::FRAME_SIZE * 4),
            dry: vec![0.0; nnnoiseless::DenoiseState::FRAME_SIZE],
            open: 0.0,
            quiet_frames: Self::HANG_FRAMES,
            fed: false,
            heard: Vec::new(),
        })
    }

    /// Only RNNoise's reckoning of speech, for VOX: the sound passes
    /// through as it came, one frame late like the rest.
    fn measuring() -> Self {
        Denoiser {
            level: crate::audio_settings::NoiseSuppression::Off,
            state: nnnoiseless::DenoiseState::new(),
            raw: Vec::with_capacity(nnnoiseless::DenoiseState::FRAME_SIZE * 4),
            dry: vec![0.0; nnnoiseless::DenoiseState::FRAME_SIZE],
            open: 0.0,
            quiet_frames: Self::HANG_FRAMES,
            fed: false,
            heard: Vec::new(),
        }
    }

    /// Denoises every whole frame in `raw` into `out`.
    fn run(&mut self, out: &mut Vec<f32>) {
        use crate::audio_settings::NoiseSuppression;
        const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
        let mut input = [0.0f32; N];
        let mut output = [0.0f32; N];
        while self.raw.len() >= N {
            self.fed = true;
            for (i, s) in input.iter_mut().zip(self.raw.drain(..N)) {
                *i = s * PCM_SCALE;
            }
            let speech = self.state.process_frame(&mut output, &input);
            self.heard.push(speech);
            let start = out.len();
            if self.level == NoiseSuppression::Off {
                out.extend_from_slice(&self.dry);
            } else {
                out.extend(output.iter().map(|s| s / PCM_SCALE));
            }
            match self.level {
                NoiseSuppression::Low => {
                    for (o, d) in out[start..].iter_mut().zip(&self.dry) {
                        *o = *o * (1.0 - Self::LOW_DRY) + d * Self::LOW_DRY;
                    }
                }
                NoiseSuppression::High => {
                    if speech >= Self::SPEECH {
                        self.quiet_frames = 0;
                    } else {
                        self.quiet_frames = self.quiet_frames.saturating_add(1);
                    }
                    let target = if self.quiet_frames <= Self::HANG_FRAMES {
                        1.0
                    } else {
                        0.0
                    };
                    let from = self.open;
                    for (k, o) in out[start..].iter_mut().enumerate() {
                        let t = (k + 1) as f32 / N as f32;
                        *o *= from + (target - from) * t;
                    }
                    self.open = target;
                }
                _ => {}
            }
            // The frame just in, for Low to mix with the next output.
            for (d, i) in self.dry.iter_mut().zip(&input) {
                *d = i / PCM_SCALE;
            }
        }
    }

    /// The end of a turn: the last part frame, padded with silence, and
    /// the frame held back, into `out`.
    fn drain(&mut self, out: &mut Vec<f32>) {
        const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
        let rest = self.raw.len();
        if rest == 0 && !self.fed {
            return;
        }
        if rest > 0 {
            self.raw.resize(N, 0.0);
        }
        // One more frame of silence brings out the one held back.
        self.raw.resize(self.raw.len() + N, 0.0);
        self.run(out);
        // Only what came in, and what was held back, goes out: not the
        // padding.
        let padding = if rest > 0 { N - rest } else { 0 };
        out.truncate(out.len() - padding);
        // Nothing is held back now, until more comes.
        self.fed = false;
    }
}

fn encoder_thread(
    device_rate: u32,
    chunks: std_mpsc::Receiver<Chunk>,
    packets: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
    voice: VoiceHook,
) {
    let mut encoder = MicEncoder::new(device_rate);
    let mut turn = 0;
    // Whether a turn's sound is being encoded.
    let mut sending = false;
    let mut vox: Option<VoxGate> = None;
    let mut vox_checked: Option<std::time::Instant> = None;
    // The moment before VOX heard you, through the chain at 48 kHz, sent
    // at the start of its turn so the first word is whole. Never sent for
    // a turn VOX did not start.
    let preroll_most = SAMPLE_RATE as usize * VOX_PREROLL_MS / 1000;
    let mut preroll: std::collections::VecDeque<f32> = std::collections::VecDeque::new();
    let tell = |news: MicNews| {
        if let Some(heard) = &*voice.lock() {
            heard(news);
        }
    };
    let mut pace = Pace::default();
    // Lightened this turn already.
    let mut lightened = false;
    let mut clean = Vec::new();
    let mut speech = Vec::new();

    while let Ok(chunk) = chunks.recv() {
        match chunk {
            Chunk::Reset(new, quality) => {
                // The turn before was not flushed: its end marker goes
                // out now, so what came of it is not taken as this one's.
                if sending && packets.send(Vec::new()).is_err() {
                    return;
                }
                turn = new;
                sending = true;
                sending_changed(true);
                encoder.reset(quality);
                pace = Pace::default();
                lightened = false;
                let heard = vox.as_ref().is_some_and(|v| v.speaking);
                let early: Vec<f32> = preroll.drain(..).collect();
                if heard {
                    for frame in encoder.encode(&early) {
                        if packets.send(frame).is_err() {
                            return;
                        }
                    }
                }
            }
            Chunk::Samples(samples) => {
                // VOX's settings are looked at about once a second; the
                // chain's too, between turns.
                if vox_checked.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)) {
                    vox_checked = Some(std::time::Instant::now());
                    let settings = crate::audio_settings::get();
                    let wanted = settings
                        .vox
                        .then_some((settings.vox_sensitivity, settings.vox_hang_ms));
                    if vox.as_ref().map(|v| v.config) != wanted {
                        if vox.take().is_some_and(|v| v.speaking) {
                            tell(MicNews::Speaking(false));
                        }
                        vox = wanted.map(|(s, h)| VoxGate::from_settings(s, h));
                    }
                    if !sending {
                        encoder.follow_settings(vox.is_some());
                    }
                }
                // Not talking and not listening: nothing to do.
                if !sending && vox.is_none() {
                    continue;
                }
                let started = std::time::Instant::now();
                clean.clear();
                speech.clear();
                encoder.chain.push(&samples, &mut clean, &mut speech);
                if let Some(v) = &mut vox {
                    for &p in &speech {
                        if let Some(heard) = v.frame(p) {
                            tell(MicNews::Speaking(heard));
                        }
                    }
                }
                if !sending {
                    preroll.extend(&clean);
                    let over = preroll.len().saturating_sub(preroll_most);
                    preroll.drain(..over);
                    continue;
                }
                let frames = encoder.encode(&clean);
                let audio = std::time::Duration::from_secs_f64(
                    samples.len() as f64 / f64::from(device_rate),
                );
                if pace.took(audio, started.elapsed()) && !lightened && encoder.processing() {
                    use crate::audio_settings::WhenTooSlow;
                    lightened = true;
                    match crate::audio_settings::get().when_too_slow {
                        WhenTooSlow::TurnOff => {
                            encoder.lighten();
                            tracing::warn!(
                                "the device could not keep up: microphone processing off for this turn"
                            );
                            tell(MicNews::TooSlow { turned_off: true });
                        }
                        WhenTooSlow::Warn => {
                            tracing::warn!(
                                "the device could not keep up with the microphone's processing"
                            );
                            tell(MicNews::TooSlow { turned_off: false });
                        }
                        WhenTooSlow::Nothing => {
                            tracing::warn!(
                                "the device could not keep up with the microphone's processing"
                            );
                        }
                    }
                }
                for frame in frames {
                    if packets.send(frame).is_err() {
                        return;
                    }
                }
            }
            Chunk::Flush(ended) if ended != turn => {}
            Chunk::Flush(_) => {
                sending = false;
                sending_changed(false);
                for frame in encoder.flush() {
                    if packets.send(frame).is_err() {
                        return;
                    }
                }
                if packets.send(Vec::new()).is_err() {
                    return;
                }
            }
        }
    }
    if sending {
        sending_changed(false);
    }
}

/// Tells the app your voice started or stopped going out: on Android,
/// for audio focus and the call audio mode, which listening alone (VOX
/// waiting) does not need.
fn sending_changed(sending: bool) {
    #[cfg(target_os = "android")]
    aaudio::input_sending(sending);
    #[cfg(not(target_os = "android"))]
    let _ = sending;
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// The codec an incoming turn is decoded with, and its resampler to the
/// speakers' rate.
enum VoiceDecoder {
    Opus(Decoder),
    Codec2(Box<codec2::Codec2>),
}

/// Decodes one incoming talk turn and converts it to the speaker's rate.
pub struct StreamDecoder {
    decoder: VoiceDecoder,
    resampler: Resampler,
    next_seq: u32,
    /// Packets that came before one sent ahead of them, by number: held
    /// a moment for the one missing, as the network can reorder them.
    early: std::collections::BTreeMap<u32, Vec<u8>>,
    /// How long the last packet was, in samples: what a lost one is
    /// taken to have been.
    last: usize,
}

impl StreamDecoder {
    pub fn new(output_rate: u32, codec: Codec) -> Self {
        let (decoder, rate) = match codec {
            Codec::Opus => (
                VoiceDecoder::Opus(
                    Decoder::new(Channels::Mono, SampleRate::Hz48000).expect("opus decoder"),
                ),
                SAMPLE_RATE,
            ),
            Codec::Codec2 => (
                VoiceDecoder::Codec2(Box::new(codec2::Codec2::new(CODEC2_MODE))),
                CODEC2_RATE,
            ),
        };
        StreamDecoder {
            decoder,
            resampler: Resampler::new(rate, output_rate),
            next_seq: 0,
            early: std::collections::BTreeMap::new(),
            last: FRAME_SAMPLES,
        }
    }

    /// How long packets are held for one missing before they are played
    /// without it, in ms: well inside the wait before a voice plays. One
    /// packet is always held, however long.
    const REORDER_HOLD_MS: usize = 40;

    /// A gap in the numbers this long or longer, in packets (ten seconds
    /// at 20 ms), is not filled in: the turn carries on from the packet
    /// after it, as after a connection that was down.
    const LONG_GAP: u32 = 500;

    /// How long one packet plays, in ms.
    fn packet_ms(&self) -> usize {
        match self.decoder {
            VoiceDecoder::Opus(_) => self.last * 1000 / SAMPLE_RATE as usize,
            VoiceDecoder::Codec2(_) => {
                CODEC2_FRAME_SAMPLES * CODEC2_FRAMES * 1000 / CODEC2_RATE as usize
            }
        }
    }

    /// Takes a packet as it came. One in its place is decoded at once,
    /// with any held after it; one ahead of a missing one is held, up to
    /// [`Self::REORDER_HOLD_MS`], then played with what is missing filled
    /// in.
    pub fn decode(&mut self, seq: u32, packet: &[u8]) -> Vec<f32> {
        if seq < self.next_seq || self.early.contains_key(&seq) {
            return Vec::new(); // too late, or twice; dropped
        }
        let mut out = Vec::new();
        if seq - self.next_seq >= Self::LONG_GAP {
            // What was held is from before the gap: played first.
            out = self.flush();
            out.extend(self.decode_now(seq, packet));
        } else if seq == self.next_seq {
            out = self.decode_now(seq, packet);
        } else {
            self.early.insert(seq, packet.to_vec());
            let held = self.early.len();
            if held <= 1 || held * self.packet_ms() <= Self::REORDER_HOLD_MS {
                return out;
            }
            self.release(&mut out, true);
        }
        self.release(&mut out, false);
        out
    }

    /// The end of the turn: every packet held, played.
    pub fn flush(&mut self) -> Vec<f32> {
        let mut out = Vec::new();
        while !self.early.is_empty() {
            self.release(&mut out, true);
        }
        out
    }

    /// Plays the held packets now in their place; with `give_up`, the
    /// first one held even though one before it is missing.
    fn release(&mut self, out: &mut Vec<f32>, mut give_up: bool) {
        while let Some(entry) = self.early.first_entry() {
            if *entry.key() != self.next_seq && !give_up {
                break;
            }
            give_up = false;
            let (seq, packet) = entry.remove_entry();
            out.extend(self.decode_now(seq, &packet));
        }
    }

    /// Decodes a packet, filling in up to a few lost packets before it:
    /// the one just before from the copy this one carries (Opus's in-band
    /// FEC, or Codec2's packet before), any others by Opus's loss
    /// concealment, or silence for Codec2.
    fn decode_now(&mut self, seq: u32, packet: &[u8]) -> Vec<f32> {
        if seq < self.next_seq {
            return Vec::new(); // duplicate or out of order; drop it
        }
        // After a long gap nothing is filled in: the numbers are the
        // talker's own, sealed, so the gap is real, and the turn carries on.
        let missing = match seq - self.next_seq {
            gap if gap >= Self::LONG_GAP => 0,
            gap => gap.min(5),
        };
        let pcm = match &mut self.decoder {
            VoiceDecoder::Opus(decoder) => {
                let this = opusic_c::utils::get_nb_samples(packet, SampleRate::Hz48000)
                    .unwrap_or(self.last)
                    .clamp(1, MAX_PACKET_SAMPLES);
                let mut pcm = Vec::with_capacity(this * 2);
                for n in 0..missing {
                    let rebuilt = n + 1 == missing
                        && decoder
                            .decode_float_to_vec(packet, &mut pcm, self.last, true)
                            .is_ok();
                    if !rebuilt {
                        let _ = decoder.decode_float_to_vec(&[], &mut pcm, self.last, false);
                    }
                }
                if let Err(e) =
                    decoder.decode_float_to_vec(packet, &mut pcm, MAX_PACKET_SAMPLES, false)
                {
                    tracing::debug!("opus decode error: {e:?}");
                }
                self.last = this;
                pcm
            }
            VoiceDecoder::Codec2(codec) => {
                if packet.len() != CODEC2_PACKET_BYTES && packet.len() != CODEC2_PACKET_BYTES * 2 {
                    tracing::debug!(len = packet.len(), "not a Codec2 packet");
                    return Vec::new();
                }
                const PACKET: usize = CODEC2_FRAME_SAMPLES * CODEC2_FRAMES;
                let mut pcm = Vec::with_capacity(PACKET * (missing as usize + 1));
                let (this, before) = packet.split_at(CODEC2_PACKET_BYTES);
                for n in 0..missing {
                    if n + 1 == missing && !before.is_empty() {
                        codec2_decode(codec, before, &mut pcm);
                    } else {
                        pcm.resize(pcm.len() + PACKET, 0.0);
                    }
                }
                codec2_decode(codec, this, &mut pcm);
                pcm
            }
        };
        self.next_seq = seq.saturating_add(1);

        let mut out = Vec::with_capacity(pcm.len() * 6);
        self.resampler.process(&pcm, &mut out);
        out
    }
}

/// Decodes one packet's Codec2 frames into `pcm`.
fn codec2_decode(codec: &mut codec2::Codec2, bits: &[u8], pcm: &mut Vec<f32>) {
    let mut speech = [0i16; CODEC2_FRAME_SAMPLES];
    for frame in bits.as_chunks::<CODEC2_FRAME_BYTES>().0 {
        codec.decode(&mut speech, frame);
        pcm.extend(speech.iter().map(|s| f32::from(*s) / I16_SCALE));
    }
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

/// A sound the app plays for something that happened. Each can come from
/// a sound pack (see [`crate::sounds`]); the built-in ones are in the
/// chosen style (see [`crate::sound_styles`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, strum::IntoStaticStr, strum::EnumString)]
#[strum(serialize_all = "snake_case")]
pub enum Tone {
    /// Someone else started talking.
    IncomingStart,
    /// Someone else stopped talking.
    IncomingEnd,
    /// You got the floor.
    Granted,
    /// You let go.
    OwnEnd,
    /// Someone else has the floor.
    Busy,
    /// Logged in and connected.
    Connected,
    /// The connection was lost, or the server ended the session.
    ConnectionLost,
    /// One or more contacts came online.
    ContactOnline,
    /// One or more contacts went offline.
    ContactOffline,
    /// The server ended your turn: its time limit, an admin taking over,
    /// or the conversation going away.
    CutOff,
    /// A few seconds of your turn are left.
    TimeWarning,
    /// Someone invited you to a channel.
    Invitation,
    /// Someone asked to add you as a contact.
    ContactRequest,
    /// A contact's keys changed.
    KeysChanged,
    /// A text message came.
    Message,
    /// A message answering one of yours came.
    Reply,
    /// Someone reacted to one of your messages.
    Reaction,
    /// Your text message went out.
    MessageSent,
    /// Someone nudged you.
    Nudge,
    /// Turns you missed wait to be played.
    Missed,
    /// An announcement from the server's admins.
    Announcement,
    /// You deafened this device.
    Deafened,
    /// You undeafened it.
    Undeafened,
    /// The conversation you talk to changed, as a radio's channel does.
    ChannelChanged,
}

impl Tone {
    /// A sound of your own turn, which plays even in half duplex: you got
    /// the floor or not, a few seconds left, cut off, and let go.
    pub fn own_turn(self) -> bool {
        matches!(
            self,
            Tone::Granted | Tone::OwnEnd | Tone::Busy | Tone::TimeWarning | Tone::CutOff
        )
    }

    /// Every sound, in the order they are listed to the user.
    pub const ALL: [Tone; 24] = [
        Tone::Granted,
        Tone::OwnEnd,
        Tone::Busy,
        Tone::CutOff,
        Tone::TimeWarning,
        Tone::Deafened,
        Tone::Undeafened,
        Tone::ChannelChanged,
        Tone::IncomingStart,
        Tone::IncomingEnd,
        Tone::Connected,
        Tone::ConnectionLost,
        Tone::ContactOnline,
        Tone::ContactOffline,
        Tone::Invitation,
        Tone::ContactRequest,
        Tone::KeysChanged,
        Tone::Message,
        Tone::Reply,
        Tone::Reaction,
        Tone::MessageSent,
        Tone::Nudge,
        Tone::Missed,
        Tone::Announcement,
    ];

    /// Its file name in a sound pack, without the extension.
    pub fn name(self) -> &'static str {
        self.into()
    }

    /// When it plays, for the user.
    pub fn describe(self) -> &'static str {
        match self {
            Tone::IncomingStart => "Someone starts talking",
            Tone::IncomingEnd => "Someone stops talking",
            Tone::Granted => "You can talk",
            Tone::OwnEnd => "You stop talking",
            Tone::Busy => "You cannot talk: someone else is, or it was refused",
            Tone::Connected => "Logged in",
            Tone::ConnectionLost => "The connection is lost or the session ends",
            Tone::ContactOnline => "A contact comes online",
            Tone::ContactOffline => "A contact goes offline",
            Tone::CutOff => {
                "You are cut off: talk time limit, an admin interrupts, or the conversation closes"
            }
            Tone::TimeWarning => "Five seconds of talk time left",
            Tone::Invitation => "Someone invites you to a channel",
            Tone::ContactRequest => "Someone asks to add you as a contact",
            Tone::Reply => "Someone answers one of your messages",
            Tone::Reaction => "Someone reacts to one of your messages",
            Tone::Deafened => "You deafen",
            Tone::Undeafened => "You undeafen",
            Tone::ChannelChanged => "You select another conversation to talk to",
            Tone::KeysChanged => "A contact's keys changed",
            Tone::Message => "A text message arrives",
            Tone::MessageSent => "Your text message is sent",
            Tone::Nudge => "Someone nudges you",
            Tone::Missed => "Missed voice messages are waiting",
            Tone::Announcement => "An announcement from the server's admins",
        }
    }
}

/// Plays sounds one after another on speakers of their own, to try out a
/// sound pack. Returns at once.
pub fn preview(tones: Vec<Tone>) {
    let spawned = std::thread::Builder::new()
        .name("sound preview".into())
        .spawn(move || {
            let playback = match Playback::start() {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!("no speakers to preview sounds: {e:#}");
                    return;
                }
            };
            for tone in tones {
                // Played even when turned off, to hear what it is.
                let samples = crate::sounds::samples(tone, playback.rate);
                let len = samples.len() as u64;
                playback.play(samples);
                let ms = len * 1000 / u64::from(playback.rate.max(1));
                std::thread::sleep(std::time::Duration::from_millis(ms + 400));
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("could not preview sounds: {e}");
    }
}

/// The most sound waiting to play, in seconds.
const MAX_TONES_SECONDS: usize = 4;

/// One incoming talk turn's audio.
struct VoiceStream {
    samples: VecDeque<f32>,
    /// Holding playback until enough has arrived to ride out jitter.
    buffering: bool,
    /// It ran dry while playing: the network is slower than the wait.
    starved: bool,
    /// The turn is over; drop the stream once it has played out.
    ended: bool,
    /// How loud its voice plays: 1.0 as it comes.
    gain: f32,
}

#[derive(Default)]
struct Playout {
    /// Incoming turns by stream id. Several can play at once (a channel and
    /// a contact talking together); they are mixed.
    voices: HashMap<u32, VoiceStream>,
    /// Samples to collect before a voice plays; see [`PREBUFFER_MS`].
    prebuffer: usize,
    /// Samples a millisecond, at the speakers' rate.
    per_ms: usize,
    tones: VecDeque<f32>,
    /// While you talk, what every voice is multiplied by, so speakers do
    /// not carry them into your microphone; `None` when you are not.
    ducked: Option<f32>,
    /// Half duplex, while you talk: no sound but your own turn's.
    hushed: bool,
    /// What was played this buffer, for echo cancellation.
    played: Vec<f32>,
    /// How much the output volume takes off, 0 (at full volume) to 1:
    /// read once a buffer.
    output_cut: f32,
}

impl Playout {
    fn new(rate: u32) -> Self {
        let per_ms = (rate / 1000).max(1) as usize;
        Playout {
            prebuffer: per_ms * PREBUFFER_MS as usize,
            per_ms,
            output_cut: 1.0 - crate::audio_settings::output_gain(),
            ..Default::default()
        }
    }

    /// Next output sample: tones plus every playing voice.
    fn next_sample(&mut self) -> f32 {
        let mut voices = 0.0;
        let mut starved = false;
        for v in self.voices.values_mut() {
            if v.buffering && (v.samples.len() >= self.prebuffer || v.ended) {
                v.buffering = false;
            }
            if !v.buffering {
                match v.samples.pop_front() {
                    Some(s) => voices += s,
                    // Ran dry mid-turn: wait for more, and longer from now.
                    None if !v.ended => {
                        v.buffering = true;
                        v.starved = true;
                        starved = true;
                    }
                    None => {}
                }
            }
        }
        if starved {
            self.prebuffer = (self.prebuffer * 3 / 2).min(self.per_ms * MOST_PREBUFFER_MS as usize);
        }
        let sample = (self.tones.pop_front().unwrap_or(0.0) + voices * self.ducked.unwrap_or(1.0))
            * (1.0 - self.output_cut);
        if ECHO_REFERENCE.load(Ordering::Relaxed) > 0 {
            self.played.push(sample);
        }
        sample
    }

    /// Once a buffer: what was played goes to echo cancellation, and the
    /// output volume is read again.
    fn hand_over_played(&mut self) {
        // A changed output volume counts from the next buffer.
        self.output_cut = 1.0 - crate::audio_settings::output_gain();
        if self.played.is_empty() {
            return;
        }
        let rate = (self.per_ms * 1000) as u32;
        let mut far = FAR_END.lock();
        if far.rate != rate {
            far.rate = rate;
            far.samples.clear();
        }
        far.samples.extend(self.played.drain(..));
        let most = self.per_ms * FAR_END_MS;
        let over = far.samples.len().saturating_sub(most);
        far.samples.drain(..over);
    }

    /// Once a buffer: voices that are over go, and what was played goes
    /// to echo cancellation.
    fn drop_finished(&mut self) {
        self.hand_over_played();
        let (least, step) = (
            self.per_ms * LEAST_PREBUFFER_MS as usize,
            self.per_ms * PREBUFFER_STEP_MS as usize,
        );
        let mut smooth = 0;
        self.voices.retain(|_, v| {
            let done = v.ended && v.samples.is_empty();
            if done && !v.starved {
                smooth += 1;
            }
            !done
        });
        for _ in 0..smooth {
            self.prebuffer = self.prebuffer.saturating_sub(step).max(least);
        }
    }

    /// Whether there is anything to play, or about to be.
    #[cfg(target_os = "android")]
    fn busy(&self) -> bool {
        !self.tones.is_empty() || !self.voices.is_empty()
    }

    /// Drops everything waiting, as when the speakers cannot play it.
    #[cfg(target_os = "android")]
    fn clear(&mut self) {
        self.tones.clear();
        self.voices.clear();
    }
}

/// Speaker output: a voice queue per incoming turn, plus tones mixed on top.
pub struct Playback {
    _running: Running,
    shared: Arc<Mutex<Playout>>,
    pub rate: u32,
    pub device_name: String,
}

impl Playback {
    #[cfg(target_os = "android")]
    pub fn start() -> anyhow::Result<Self> {
        let rate = SAMPLE_RATE;
        let shared = Arc::new(Mutex::new(Playout::new(rate)));
        let (worker, device_name) = aaudio::playback(shared.clone())?;
        Ok(Playback {
            _running: Running::AAudio(worker),
            shared,
            rate,
            device_name,
        })
    }

    #[cfg(not(target_os = "android"))]
    pub fn start() -> anyhow::Result<Self> {
        #[cfg(target_os = "linux")]
        if use_openal() {
            let rate = SAMPLE_RATE;
            let shared = Arc::new(Mutex::new(Playout::new(rate)));
            let wanted = crate::audio_settings::get().speakers;
            match openal::playback(shared.clone(), wanted) {
                Ok((worker, device_name)) => {
                    return Ok(Playback {
                        _running: Running::OpenAl(worker),
                        shared,
                        rate,
                        device_name,
                    });
                }
                Err(e) => tracing::info!("speakers through OpenAL: {e:#}; trying ALSA"),
            }
        }
        let host = cpal::default_host();
        let wanted = crate::audio_settings::get().speakers;
        let chosen = wanted.as_deref().and_then(|name| {
            let found = host
                .output_devices()
                .ok()?
                .find(|d| device_label(d) == name);
            if found.is_none() {
                tracing::info!("the chosen speakers are not here; using the default");
            }
            found
        });
        let device = chosen
            .or_else(|| host.default_output_device())
            .ok_or_else(|| anyhow!("no speakers found"))?;
        let device_name = device_label(&device);
        let supported = device
            .default_output_config()
            .context("reading speaker settings")?;
        let format = supported.sample_format();
        let config: StreamConfig = supported.into();
        let rate = config.sample_rate;
        let channels = config.channels as usize;

        let shared = Arc::new(Mutex::new(Playout::new(rate)));

        let stream = match format {
            SampleFormat::F32 => build_output::<f32>(&device, config, channels, &shared),
            SampleFormat::I16 => build_output::<i16>(&device, config, channels, &shared),
            SampleFormat::I32 => build_output::<i32>(&device, config, channels, &shared),
            SampleFormat::U16 => build_output::<u16>(&device, config, channels, &shared),
            other => return Err(anyhow!("speaker sample format {other} is not supported")),
        }?;
        stream.play().context("starting speakers")?;

        Ok(Playback {
            _running: Running::Cpal(stream),
            shared,
            rate,
            device_name,
        })
    }

    /// A new incoming talk turn: start buffering it.
    pub fn voice_started(&self, stream: u32) {
        let mut p = self.shared.lock();
        p.voices.insert(
            stream,
            VoiceStream {
                samples: VecDeque::new(),
                buffering: true,
                starved: false,
                ended: false,
                gain: 1.0,
            },
        );
    }

    pub fn push_voice(&self, stream: u32, samples: &[f32]) {
        let mut p = self.shared.lock();
        let Some(v) = p.voices.get_mut(&stream) else {
            return;
        };
        let gain = v.gain;
        v.samples.extend(samples.iter().map(|s| s * gain));
        // Cap at a few seconds so a stalled speaker cannot grow without bound.
        let cap = self.rate as usize * 5;
        while v.samples.len() > cap {
            v.samples.pop_front();
        }
    }

    /// How loud the turn's voice plays from now on; its tones stay as
    /// they are.
    pub fn set_gain(&self, stream: u32, gain: f32) {
        if let Some(v) = self.shared.lock().voices.get_mut(&stream) {
            v.gain = gain.max(0.0);
        }
    }

    /// While you talk, every voice plays at `gain`; `None` when you stop.
    /// A gain of 0 drops what they say meanwhile.
    pub fn duck(&self, gain: Option<f32>) {
        self.shared.lock().ducked = gain.map(|g| g.clamp(0.0, 1.0));
    }

    /// The incoming talk turn ended: play what is left, then the end tone.
    pub fn voice_ended(&self, stream: u32) {
        told(Tone::IncomingEnd);
        let settings = crate::audio_settings::get();
        let tone = if settings.sound_on(Tone::IncomingEnd) {
            let gain = settings.sounds_gain();
            crate::sounds::samples(Tone::IncomingEnd, self.rate)
                .into_iter()
                .map(|s| s * gain)
                .collect()
        } else {
            Vec::new()
        };
        let mut p = self.shared.lock();
        if let Some(v) = p.voices.get_mut(&stream) {
            v.samples.extend(tone);
            v.ended = true;
        }
    }

    /// The incoming turn stops now: what is waiting of it is dropped,
    /// with no end tone.
    pub fn voice_cut(&self, stream: u32) {
        self.shared.lock().voices.remove(&stream);
    }

    /// Half duplex: while you talk (`on`), only your own turn's sounds
    /// play; any other sound waiting is dropped.
    pub fn hush(&self, on: bool) {
        let mut p = self.shared.lock();
        p.hushed = on;
        if on {
            p.tones.clear();
        }
    }

    /// Plays a tone right away, mixed over any voice; nothing if it is
    /// turned off, or if it is not your own turn's while hushed.
    pub fn tone(&self, tone: Tone) {
        told(tone);
        if self.shared.lock().hushed && !tone.own_turn() {
            return;
        }
        if crate::audio_settings::get().sound_on(tone) {
            self.play(crate::sounds::samples(tone, self.rate));
        }
    }

    /// Plays sound samples at the speakers' rate right away, mixed over
    /// any voice, as loud as the sounds volume says.
    fn play(&self, samples: Vec<f32>) {
        let gain = crate::audio_settings::get().sounds_gain();
        let mut p = self.shared.lock();
        // A flood of turns starting cannot queue tones without end: past
        // a couple of seconds of them, more are skipped.
        if p.tones.len() < self.rate as usize * MAX_TONES_SECONDS {
            p.tones.extend(samples.into_iter().map(|s| s * gain));
        }
    }
}

/// What a stretcher has ready from what it was given.
fn stretched(stretch: &mut wsola::TimeStretch) -> Vec<f32> {
    let mut out = Vec::new();
    let mut buf = vec![0.0f32; stretch.min_output_buff_size() * 8];
    while let Ok(n) = stretch.pull(&mut buf) {
        out.extend_from_slice(&buf[..n]);
        if n < buf.len() {
            break;
        }
    }
    out
}

/// The speakers as the engine sees them: decodes each incoming stream and
/// plays them mixed.
pub struct Speakers {
    playback: Playback,
    decoders: HashMap<u32, StreamDecoder>,
    /// Streams played faster, pitch kept (WSOLA).
    stretched: HashMap<u32, wsola::TimeStretch>,
}

impl Speakers {
    /// Plays a stream's decoded sound, stretched if it plays faster.
    fn play(&mut self, stream: u32, pcm: &[f32]) {
        match self.stretched.get_mut(&stream) {
            Some(stretch) => {
                stretch.push(pcm);
                let out = stretched(stretch);
                self.playback.push_voice(stream, &out);
            }
            None => self.playback.push_voice(stream, pcm),
        }
    }

    pub fn start() -> anyhow::Result<Self> {
        Ok(Speakers {
            playback: Playback::start()?,
            decoders: HashMap::new(),
            stretched: HashMap::new(),
        })
    }

    pub fn device_name(&self) -> &str {
        &self.playback.device_name
    }
}

impl crate::engine::Speaker for Speakers {
    fn voice_started(&mut self, stream: u32, codec: Codec) {
        self.decoders
            .insert(stream, StreamDecoder::new(self.playback.rate, codec));
        self.playback.voice_started(stream);
    }

    fn voice_frame(&mut self, stream: u32, seq: u32, payload: &[u8]) {
        if let Some(dec) = self.decoders.get_mut(&stream) {
            let pcm = dec.decode(seq, payload);
            self.play(stream, &pcm);
        }
    }

    fn voice_cut(&mut self, stream: u32) {
        self.decoders.remove(&stream);
        self.stretched.remove(&stream);
        self.playback.voice_cut(stream);
    }

    fn voice_ended(&mut self, stream: u32) {
        if let Some(mut dec) = self.decoders.remove(&stream) {
            let pcm = dec.flush();
            if !pcm.is_empty() {
                self.play(stream, &pcm);
            }
        }
        if let Some(mut stretch) = self.stretched.remove(&stream) {
            stretch.set_draining();
            let out = stretched(&mut stretch);
            self.playback.push_voice(stream, &out);
        }
        self.playback.voice_ended(stream);
    }

    fn voice_speed(&mut self, stream: u32, speed: f32) {
        let made = std::num::NonZeroU32::new(self.playback.rate)
            .and_then(|rate| wsola::TimeStretch::new(rate, std::num::NonZeroU16::MIN).ok());
        if let Some(mut stretch) = made {
            stretch.set_tempo(speed);
            self.stretched.insert(stream, stretch);
        }
    }

    fn tone(&mut self, tone: Tone) {
        self.playback.tone(tone);
    }

    fn voice_gain(&mut self, stream: u32, gain: f32) {
        self.playback.set_gain(stream, gain);
    }

    fn duck(&mut self, gain: Option<f32>) {
        self.playback.duck(gain);
    }

    fn hush(&mut self, on: bool) {
        self.playback.hush(on);
    }
}

#[cfg(not(target_os = "android"))]
fn build_output<T>(
    device: &cpal::Device,
    config: StreamConfig,
    channels: usize,
    shared: &Arc<Mutex<Playout>>,
) -> anyhow::Result<cpal::Stream>
where
    T: SizedSample + FromSample<f32> + Send + 'static,
{
    let shared = shared.clone();
    let stream = device.build_output_stream(
        config,
        move |data: &mut [T], _: &cpal::OutputCallbackInfo| {
            let mut p = shared.lock();
            for frame in data.chunks_mut(channels) {
                let s = p.next_sample();
                frame.fill(T::from_sample(s.clamp(-1.0, 1.0)));
            }
            p.drop_finished();
        },
        |err| {
            tracing::warn!("speaker error: {err}");
            gone(&err);
        },
        None,
    )?;
    Ok(stream)
}

/// A classic sound's notes: (frequency in Hz, length in ms), with
/// frequency 0 meaning a gap. Its vibration is made from them, so what is
/// felt follows what is heard (see [`crate::sound_styles::feel`]).
pub fn notes(tone: Tone) -> &'static [(f32, u32)] {
    match tone {
        Tone::IncomingStart => &[(880.0, 50), (1320.0, 70)],
        Tone::IncomingEnd => &[(1320.0, 50), (880.0, 70)],
        Tone::Granted => &[(1046.5, 90)],
        Tone::OwnEnd => &[(784.0, 60)],
        Tone::Busy => &[(420.0, 140), (0.0, 80), (420.0, 140)],
        // A rising chord, and the same falling further.
        Tone::Connected => &[(523.3, 60), (659.3, 60), (784.0, 100)],
        Tone::ConnectionLost => &[(784.0, 60), (659.3, 60), (523.3, 60), (392.0, 140)],
        // Two short notes apart, so they do not sound like someone talking.
        Tone::ContactOnline => &[(740.0, 40), (0.0, 30), (987.8, 60)],
        Tone::ContactOffline => &[(987.8, 40), (0.0, 30), (740.0, 60)],
        Tone::CutOff => &[(784.0, 70), (0.0, 30), (523.3, 70), (0.0, 30), (392.0, 120)],
        Tone::TimeWarning => &[
            (1568.0, 40),
            (0.0, 50),
            (1568.0, 40),
            (0.0, 50),
            (1568.0, 40),
        ],
        Tone::Invitation => &[
            (1318.5, 60),
            (0.0, 30),
            (1568.0, 60),
            (0.0, 30),
            (2093.0, 90),
        ],
        Tone::KeysChanged => &[
            (330.0, 120),
            (0.0, 40),
            (330.0, 120),
            (0.0, 40),
            (262.0, 200),
        ],
        // Two quick high notes: short, so it rides over talk.
        Tone::Message => &[(1760.0, 35), (0.0, 25), (2093.0, 45)],
        Tone::MessageSent => &[(1568.0, 30)],
        // The message notes, and one higher: it is to you.
        Tone::Reply => &[
            (1760.0, 35),
            (0.0, 25),
            (2093.0, 35),
            (0.0, 25),
            (2637.0, 50),
        ],
        // A quick upward blip.
        Tone::Reaction => &[(1318.5, 30), (1975.5, 45)],
        // Down for quiet, up for sound again.
        Tone::Deafened => &[(659.3, 60), (0.0, 20), (440.0, 100)],
        Tone::Undeafened => &[(440.0, 60), (0.0, 20), (659.3, 100)],
        // A short high tick, as a channel knob.
        Tone::ChannelChanged => &[(2093.0, 25)],
        // The invitation's notes, coming back down.
        Tone::ContactRequest => &[
            (1318.5, 60),
            (0.0, 30),
            (1568.0, 60),
            (0.0, 30),
            (1318.5, 90),
        ],
        // A knock, knock.
        Tone::Nudge => &[(392.0, 50), (0.0, 70), (392.0, 50), (0.0, 140), (587.3, 90)],
        Tone::Missed => &[(659.3, 70), (0.0, 40), (523.3, 70), (0.0, 40), (659.3, 110)],
        // A fanfare, lower than the invitation.
        Tone::Announcement => &[
            (523.3, 80),
            (0.0, 20),
            (659.3, 80),
            (0.0, 20),
            (784.0, 80),
            (0.0, 20),
            (1046.5, 160),
        ],
    }
}

/// Builds a classic sound from its [`notes`].
pub(crate) fn make_tone(tone: Tone, rate: u32) -> Vec<f32> {
    let mut out = Vec::new();
    for &(freq, ms) in notes(tone) {
        let n = (rate * ms / 1000) as usize;
        // 5 ms fade in and out so the beeps do not click.
        let fade = ((rate / 200) as usize).min(n / 2).max(1);
        for i in 0..n {
            if freq == 0.0 {
                out.push(0.0);
                continue;
            }
            let env = (i.min(n - 1 - i) as f32 / fade as f32).min(1.0);
            let t = i as f32 / rate as f32;
            out.push((t * freq * std::f32::consts::TAU).sin() * TONE_VOLUME * env);
        }
    }
    out
}

/// The microphones there are, by the names [`crate::audio_settings`]
/// keeps.
#[cfg(target_os = "android")]
pub fn input_devices() -> Vec<String> {
    Vec::new()
}

#[cfg(not(target_os = "android"))]
pub fn input_devices() -> Vec<String> {
    #[cfg(target_os = "linux")]
    if use_openal() {
        return openal::devices(true);
    }
    cpal::default_host()
        .input_devices()
        .map(|all| all.map(|d| device_label(&d)).collect())
        .unwrap_or_default()
}

/// The speakers there are, by name.
#[cfg(target_os = "android")]
pub fn output_devices() -> Vec<String> {
    Vec::new()
}

#[cfg(not(target_os = "android"))]
pub fn output_devices() -> Vec<String> {
    #[cfg(target_os = "linux")]
    if use_openal() {
        return openal::devices(false);
    }
    cpal::default_host()
        .output_devices()
        .map(|all| all.map(|d| device_label(&d)).collect())
        .unwrap_or_default()
}

#[cfg(not(target_os = "android"))]
fn device_label(device: &cpal::Device) -> String {
    device
        .description()
        .map(|d| d.name().to_string())
        .unwrap_or_else(|_| "unknown device".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tone_is_listed_once_with_a_name_of_its_own() {
        let every = [
            Tone::Granted,
            Tone::OwnEnd,
            Tone::Busy,
            Tone::CutOff,
            Tone::TimeWarning,
            Tone::Deafened,
            Tone::Undeafened,
            Tone::ChannelChanged,
            Tone::IncomingStart,
            Tone::IncomingEnd,
            Tone::Connected,
            Tone::ConnectionLost,
            Tone::ContactOnline,
            Tone::ContactOffline,
            Tone::Invitation,
            Tone::ContactRequest,
            Tone::KeysChanged,
            Tone::Message,
            Tone::Reply,
            Tone::Reaction,
            Tone::MessageSent,
            Tone::Nudge,
            Tone::Missed,
            Tone::Announcement,
        ];
        for tone in every {
            // Every one is here, or this does not build.
            match tone {
                Tone::IncomingStart
                | Tone::IncomingEnd
                | Tone::Granted
                | Tone::OwnEnd
                | Tone::Busy
                | Tone::Connected
                | Tone::ConnectionLost
                | Tone::ContactOnline
                | Tone::ContactOffline
                | Tone::CutOff
                | Tone::TimeWarning
                | Tone::Invitation
                | Tone::ContactRequest
                | Tone::KeysChanged
                | Tone::Message
                | Tone::Reply
                | Tone::Reaction
                | Tone::MessageSent
                | Tone::Nudge
                | Tone::Missed
                | Tone::Announcement
                | Tone::Deafened
                | Tone::Undeafened
                | Tone::ChannelChanged => {}
            }
        }
        assert_eq!(Tone::ALL, every);
        let names: std::collections::HashSet<&str> = every.iter().map(|t| t.name()).collect();
        assert_eq!(names.len(), every.len(), "two tones share a name");
    }

    #[test]
    fn mic_encoder_makes_whole_constant_bitrate_frames() {
        // 50 ms at 16 kHz: two whole 20 ms frames, and 10 ms left over.
        let mut encoder = MicEncoder::with_quality(16_000, Quality::Standard);
        let tone: Vec<f32> = (0..800).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let mut frames = encoder.push(&tone);
        let rest = encoder.flush();
        assert!(!frames.is_empty(), "at least one whole frame");
        frames.extend(rest);
        // Constant bitrate: every frame the same size, so packet sizes say
        // nothing about the words.
        assert!(frames.windows(2).all(|w| w[0].len() == w[1].len()));
        let mut decoder = StreamDecoder::new(SAMPLE_RATE, Codec::Opus);
        for (seq, frame) in frames.iter().enumerate() {
            assert_eq!(decoder.decode(seq as u32, frame).len(), FRAME_SAMPLES);
        }
        encoder.reset(Quality::Standard);
        assert!(encoder.flush().is_empty(), "a reset turn has nothing left");
    }

    #[test]
    fn noise_suppression_takes_noise_out_and_keeps_every_sample() {
        use crate::audio_settings::NoiseSuppression;
        const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
        // Steady noise: pink, like a fan or rushing air, a second of it,
        // from a fixed pseudo-random seed.
        let mut seed = 1u32;
        let (mut b0, mut b1, mut b2) = (0.0f32, 0.0f32, 0.0f32);
        let hiss: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|_| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                let white = (seed >> 8) as f32 / (1u32 << 24) as f32 * 2.0 - 1.0;
                b0 = 0.99765 * b0 + white * 0.099_046;
                b1 = 0.963 * b1 + white * 0.296_516_4;
                b2 = 0.57 * b2 + white * 1.052_691_3;
                (b0 + b1 + b2 + white * 0.1848) * 0.01
            })
            .collect();
        let loudness = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32;
        let mut quietest = f32::MAX;
        for level in [
            NoiseSuppression::Low,
            NoiseSuppression::Medium,
            NoiseSuppression::High,
        ] {
            let mut d = Denoiser::new(level).unwrap();
            let mut out = Vec::new();
            // In odd-sized pieces, as a microphone gives them.
            for piece in hiss.chunks(333) {
                d.raw.extend_from_slice(piece);
                d.run(&mut out);
            }
            d.drain(&mut out);
            // Every sample out, plus the one frame it comes late by.
            assert_eq!(out.len(), hiss.len() + N, "{level:?}");
            let after = loudness(&out[SAMPLE_RATE as usize / 2..]);
            let before = loudness(&hiss[SAMPLE_RATE as usize / 2..]);
            eprintln!("LEVEL {level:?}: {after} of {before}");
            assert!(
                after <= quietest * 1.01,
                "{level:?} is no stronger than the one before"
            );
            quietest = after;
        }
        assert!(Denoiser::new(NoiseSuppression::Off).is_none());
        // Nothing in, nothing out.
        let mut d = Denoiser::new(NoiseSuppression::Medium).unwrap();
        let mut out = Vec::new();
        d.drain(&mut out);
        assert!(out.is_empty());
    }

    #[test]
    fn a_late_end_never_stops_the_next_turn() {
        let gate = TurnGate::default();
        let first = gate.next();
        gate.open(first);
        // Let go, and press again before the hang time is up.
        let ending = gate.current();
        let second = gate.next();
        gate.open(second);
        assert!(!gate.close(ending), "the first turn's end came late");
        assert!(gate.is_open());
        assert!(gate.close(second));
        assert!(!gate.is_open());
    }

    #[test]
    fn turns_from_many_threads_end_up_with_the_last() {
        let gate = Arc::new(TurnGate::default());
        let threads: Vec<_> = (0..8)
            .map(|_| {
                let gate = gate.clone();
                std::thread::spawn(move || {
                    for _ in 0..10_000 {
                        let turn = gate.next();
                        gate.open(turn);
                        gate.close(turn.saturating_sub(1));
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        let last = gate.next();
        gate.open(last);
        // Stale ends from every thread lose to the newest turn.
        for stale in 1..last {
            assert!(!gate.close(stale));
        }
        assert_eq!(gate.current(), last);
    }

    #[test]
    fn the_encoder_ignores_an_old_turns_end() {
        let (chunks, rx) = std_mpsc::channel();
        let (packets, mut out) = tokio::sync::mpsc::unbounded_channel();
        let encoder = std::thread::spawn(move || {
            encoder_thread(SAMPLE_RATE, rx, packets, VoiceHook::default())
        });
        chunks.send(Chunk::Reset(1, Quality::Standard)).unwrap();
        chunks.send(Chunk::Reset(2, Quality::Standard)).unwrap();
        chunks
            .send(Chunk::Samples(vec![0.1; FRAME_SAMPLES].into()))
            .unwrap();
        // Turn 1's end, arriving after turn 2 began: no end marker.
        chunks.send(Chunk::Flush(1)).unwrap();
        chunks.send(Chunk::Flush(2)).unwrap();
        drop(chunks);
        encoder.join().unwrap();
        let mut got = Vec::new();
        while let Ok(p) = out.try_recv() {
            got.push(p.is_empty());
        }
        // Turn 1, not flushed, is marked over as turn 2 starts, so
        // nothing of it passes for turn 2's; then turn 2's frame and end.
        // (How many frames depends on what the chain holds back.)
        let ends: Vec<usize> = (0..got.len()).filter(|&i| got[i]).collect();
        assert_eq!(ends, [0, got.len() - 1], "{got:?}");
        assert!(got.len() >= 3, "{got:?}");
    }

    #[test]
    fn same_rate_passes_through() {
        let mut r = Resampler::new(48_000, 48_000);
        let mut out = Vec::new();
        r.process(&[0.1, 0.2, 0.3], &mut out);
        assert_eq!(out, [0.1, 0.2, 0.3]);
    }

    #[test]
    fn resampled_length_tracks_ratio() {
        for (from, to) in [
            (44_100, 48_000),
            (48_000, 44_100),
            (16_000, 48_000),
            (48_000, 24_000),
        ] {
            let mut r = Resampler::new(from, to);
            let mut out = Vec::new();
            let block = vec![0.5f32; 441];
            let blocks = 200;
            for _ in 0..blocks {
                r.process(&block, &mut out);
            }
            let expected = (441 * blocks) as f64 * to as f64 / from as f64;
            // Up to a chunk is held back, and the filter delays a little.
            let slack = f64::from(to) / 25.0;
            assert!(
                (out.len() as f64 - expected).abs() <= slack,
                "{from}->{to}: got {} want about {expected}",
                out.len()
            );
            // A constant signal stays constant once the filter has settled.
            let settled = &out[out.len() / 2..];
            assert!(
                settled.iter().all(|&s| (s - 0.5).abs() < 1e-3),
                "{from}->{to}"
            );
        }
    }

    #[test]
    fn a_whole_clip_keeps_its_length() {
        for (from, to) in [(44_100, 48_000), (48_000, 22_050)] {
            let clip = vec![0.25f32; from as usize / 2];
            let out = resample_all(from, to, &clip);
            let expected = to as usize / 2;
            assert!(
                out.len().abs_diff(expected) <= 2,
                "{} vs {expected}",
                out.len()
            );
        }
    }

    #[test]
    fn opus_roundtrip_keeps_a_tone() {
        let mut enc = new_opus_encoder(Quality::Standard);
        let mut dec = StreamDecoder::new(48_000, Codec::Opus);
        let tone: Vec<f32> = (0..FRAME_SAMPLES * 10)
            .map(|i| (i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5)
            .collect();
        let mut decoded = Vec::new();
        for (seq, frame) in tone.chunks(FRAME_SAMPLES).enumerate() {
            let mut packet = Vec::with_capacity(1275);
            enc.encode_float_to_vec(frame, &mut packet).unwrap();
            // Constant bitrate: 24 kbit/s over 20 ms is 60 bytes.
            assert_eq!(packet.len(), 60);
            decoded.extend(dec.decode(seq as u32, &packet));
        }
        assert_eq!(decoded.len(), tone.len());
        let energy: f32 = decoded[FRAME_SAMPLES * 5..]
            .iter()
            .map(|s| s * s)
            .sum::<f32>();
        assert!(energy > 100.0, "decoded audio is too quiet: {energy}");
    }

    #[test]
    fn lost_frames_are_concealed() {
        let mut enc = new_opus_encoder(Quality::Standard);
        let mut dec = StreamDecoder::new(48_000, Codec::Opus);
        let silence = vec![0.0f32; FRAME_SAMPLES];
        let mut packet = Vec::with_capacity(1275);
        enc.encode_float_to_vec(&silence, &mut packet).unwrap();
        assert_eq!(dec.decode(0, &packet).len(), FRAME_SAMPLES);
        // Frames 1 and 2 never arrived.
        assert_eq!(dec.decode_now(3, &packet).len(), FRAME_SAMPLES * 3);
        // A late duplicate is ignored.
        assert!(dec.decode(2, &packet).is_empty());
    }

    #[test]
    fn packets_out_of_order_are_put_back_in_order_and_lost_ones_filled() {
        let mut enc = new_opus_encoder(Quality::Standard);
        let tone: Vec<f32> = (0..FRAME_SAMPLES * 12)
            .map(|i| (i as f32 / 48_000.0 * 440.0 * std::f32::consts::TAU).sin() * 0.5)
            .collect();
        let packets: Vec<Vec<u8>> = tone
            .chunks(FRAME_SAMPLES)
            .map(|f| {
                let mut p = Vec::with_capacity(1275);
                enc.encode_float_to_vec(f, &mut p).unwrap();
                p
            })
            .collect();
        let mut dec = StreamDecoder::new(48_000, Codec::Opus);
        let mut heard = 0;
        let mut take = |dec: &mut StreamDecoder, seq: usize| {
            heard += dec.decode(seq as u32, &packets[seq]).len();
            heard
        };
        assert_eq!(take(&mut dec, 0), FRAME_SAMPLES);
        // 2 before 1: held, then both, in order, none lost.
        assert_eq!(take(&mut dec, 2), FRAME_SAMPLES);
        assert_eq!(take(&mut dec, 1), FRAME_SAMPLES * 3);
        // 4 never comes: 5 and 6 are held for it, then 7 gives up on it.
        take(&mut dec, 3);
        assert_eq!(take(&mut dec, 5), FRAME_SAMPLES * 4);
        assert_eq!(take(&mut dec, 6), FRAME_SAMPLES * 4);
        assert_eq!(take(&mut dec, 7), FRAME_SAMPLES * 8);
        // 4 late, after all: too late, dropped.
        assert_eq!(take(&mut dec, 4), FRAME_SAMPLES * 8);
        // The turn ends with 9 and 10 held for 8: played as it ends.
        take(&mut dec, 9);
        take(&mut dec, 10);
        assert_eq!(heard, FRAME_SAMPLES * 8);
        assert_eq!(dec.flush().len(), FRAME_SAMPLES * 3);
    }

    #[test]
    fn a_turn_carries_on_after_a_long_gap() {
        let mut enc = new_opus_encoder(Quality::Standard);
        let mut dec = StreamDecoder::new(48_000, Codec::Opus);
        let mut packet = Vec::with_capacity(1275);
        enc.encode_float_to_vec(&vec![0.0f32; FRAME_SAMPLES], &mut packet)
            .unwrap();
        assert_eq!(dec.decode(0, &packet).len(), FRAME_SAMPLES);
        // Twelve seconds with nothing: the rest still plays, unfilled.
        assert_eq!(dec.decode(600, &packet).len(), FRAME_SAMPLES);
        assert_eq!(dec.decode(601, &packet).len(), FRAME_SAMPLES);
        assert!(dec.decode(300, &packet).is_empty());
    }

    #[test]
    fn tones_are_quiet_and_sized() {
        let t = make_tone(Tone::Busy, 48_000);
        assert_eq!(t.len(), 48 * (140 + 80 + 140));
        assert!(t.iter().all(|s| s.abs() <= TONE_VOLUME));
        // Every tone is short, so a few fit in the queue.
        for tone in Tone::ALL {
            let t = make_tone(tone, 48_000);
            assert!(!t.is_empty() && t.len() <= 48_000, "{tone:?}");
            assert!(t.iter().all(|s| s.abs() <= TONE_VOLUME), "{tone:?}");
        }
    }

    #[test]
    fn streams_buffer_then_mix() {
        let mut p = Playout {
            prebuffer: 3,
            ..Default::default()
        };
        let voice = |samples: &[f32]| VoiceStream {
            samples: samples.iter().copied().collect(),
            buffering: true,
            starved: false,
            ended: false,
            gain: 1.0,
        };
        p.voices.insert(1, voice(&[0.1, 0.1]));
        // Only two of three samples so far: still buffering, silent.
        assert_eq!(p.next_sample(), 0.0);
        p.voices.get_mut(&1).unwrap().samples.push_back(0.1);
        assert_eq!(p.next_sample(), 0.1);

        // A second stream that has ended plays at once, without waiting.
        p.voices.insert(
            2,
            VoiceStream {
                ended: true,
                ..voice(&[0.2])
            },
        );
        assert!((p.next_sample() - 0.3).abs() < 1e-6);
        p.drop_finished();
        assert!(!p.voices.contains_key(&2));
        assert!(p.voices.contains_key(&1), "stream 1 has not ended yet");
    }

    #[test]
    fn low_quality_sends_a_third_as_many_packets_each_the_same_size() {
        let tone: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|i| (i as f32 * 0.05).sin() * 0.3)
            .collect();
        let normal = MicEncoder::with_quality(SAMPLE_RATE, Quality::Standard).push(&tone);
        let low = MicEncoder::with_quality(SAMPLE_RATE, Quality::Low).push(&tone);
        assert_eq!(normal.len(), 50);
        assert_eq!(low.len(), 16, "60 ms packets: 16 whole ones in a second");
        let size = low[0].len();
        assert!(low.iter().all(|p| p.len() == size), "constant bitrate");
        // 12 kbit/s in 60 ms is 90 bytes; 24 kbit/s in 20 ms is 60.
        assert_eq!(size, 90);
        assert_eq!(normal[0].len(), 60);
        assert_eq!(
            packet_duration(Codec::Opus, &low[0]),
            std::time::Duration::from_millis(60)
        );
        assert_eq!(
            packet_duration(Codec::Opus, &normal[0]),
            std::time::Duration::from_millis(20)
        );

        // They play at their length, and a lost one is filled in.
        let mut dec = StreamDecoder::new(SAMPLE_RATE, Codec::Opus);
        assert_eq!(dec.decode(0, &low[0]).len(), FRAME_SAMPLES * 3);
        assert_eq!(dec.decode_now(2, &low[2]).len(), FRAME_SAMPLES * 3 * 2);
    }

    #[test]
    fn each_quality_costs_what_its_choice_says() {
        // Besides the voice, each packet carries the app's header (kind
        // and number, 5 bytes), its sealing, and the network's: IPv4 20,
        // UDP 8, QUIC's short header 11 and tag 16, the datagram's frame 3.
        const NETWORK: usize = 20 + 8 + 11 + 16 + 3;
        const BESIDES: usize = 5 + heimdall_e2ee::AUDIO_SEAL_BYTES + NETWORK;
        let tone: Vec<f32> = (0..SAMPLE_RATE as usize * 3)
            .map(|i| (i as f32 / 48_000.0 * 300.0 * std::f32::consts::TAU).sin() * 0.4)
            .collect();
        let mut costs = Vec::new();
        for quality in Quality::ALL {
            let mut packets = MicEncoder::with_quality(SAMPLE_RATE, quality).push(&tone);
            let voice = packets.pop().unwrap().len();
            assert!(
                packets[1..].iter().all(|p| p.len() == voice),
                "{quality:?}: constant"
            );
            let codec = codec_of(quality);
            let each = packet_duration(codec, &packets[1]).as_secs_f64();
            let kbits = ((voice + BESIDES) * 8) as f64 / each / 1000.0;
            let said = format!("about {} kbit/s", kbits.round());
            assert!(
                crate::audio_settings::quality_words(quality).contains(&said),
                "{quality:?}: {said}"
            );
            costs.push(kbits);
        }
        assert!(costs.is_sorted(), "{costs:?}");
    }

    #[test]
    fn ultra_low_quality_is_codec2_and_a_lost_packet_plays_from_the_next() {
        let tone: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|i| (i as f32 / 48_000.0 * 300.0 * std::f32::consts::TAU).sin() * 0.4)
            .collect();
        let mut encoder = MicEncoder::with_quality(SAMPLE_RATE, Quality::UltraLow);
        let mut packets = encoder.push(&tone);
        packets.extend(encoder.flush());
        // 120 ms each: about 9 in a second, the first with no packet
        // before it, the rest carrying the one before too.
        assert!(
            (8..=10).contains(&packets.len()),
            "{} packets",
            packets.len()
        );
        assert_eq!(packets[0].len(), CODEC2_PACKET_BYTES);
        assert!(
            packets[1..]
                .iter()
                .all(|p| p.len() == CODEC2_PACKET_BYTES * 2)
        );
        assert_eq!(
            packets[2][CODEC2_PACKET_BYTES..],
            packets[1][..CODEC2_PACKET_BYTES]
        );
        assert_eq!(
            packet_duration(Codec::Codec2, &packets[3]),
            std::time::Duration::from_millis(120)
        );

        // Decoded at Codec2's own rate, so no resampling: 960 samples a
        // packet, and packet 5 lost is played from packet 6's copy.
        const PACKET: usize = CODEC2_FRAME_SAMPLES * CODEC2_FRAMES;
        let loudness = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32;
        let mut whole = StreamDecoder::new(CODEC2_RATE, Codec::Codec2);
        let mut lossy = StreamDecoder::new(CODEC2_RATE, Codec::Codec2);
        let mut heard = Vec::new();
        for (seq, p) in packets.iter().enumerate().take(7) {
            heard.push(whole.decode(seq as u32, p));
            if seq != 5 {
                let got = lossy.decode_now(seq as u32, p);
                let want = if seq == 6 { PACKET * 2 } else { PACKET };
                assert_eq!(got.len(), want);
                if seq == 6 {
                    // Codec2 models speech: a pure tone comes out quiet, but
                    // not silent.
                    assert!(loudness(&got[..PACKET]) > 0.0003, "the lost packet plays");
                }
            }
        }
        assert!(loudness(&heard[4]) > 0.0003, "the tone comes through");
        // Something not a Codec2 packet is dropped.
        assert!(lossy.decode(7, &[1, 2, 3]).is_empty());
    }

    #[test]
    fn echo_cancellation_and_gain_keep_every_sample_and_lift_a_quiet_voice() {
        let settings = crate::audio_settings::AudioSettings {
            echo_cancellation: true,
            auto_gain: true,
            ..Default::default()
        };
        let mut p = Processor::new(&settings).expect("on");
        // Tests run side by side: others may hold their own.
        assert!(ECHO_REFERENCE.load(Ordering::Relaxed) >= 1);
        // A quiet voice-like tone, two seconds, in uneven pieces.
        let quiet: Vec<f32> = (0..SAMPLE_RATE as usize * 2)
            .map(|i| (i as f32 / 48_000.0 * 220.0 * std::f32::consts::TAU).sin() * 0.02)
            .collect();
        let mut out = Vec::new();
        for piece in quiet.chunks(777) {
            out.extend(p.run(piece));
        }
        assert_eq!(out.len(), quiet.len() / Processor::FRAME * Processor::FRAME);
        let loudness = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32;
        let tail = out.len() / 2;
        assert!(
            loudness(&out[tail..]) > loudness(&quiet[tail..]),
            "automatic gain lifts it"
        );
        drop(p);
        // Both off: nothing is done.
        assert!(Processor::new(&Default::default()).is_none());
    }

    #[test]
    fn a_device_too_busy_to_keep_up_is_noticed() {
        let ms = std::time::Duration::from_millis;
        let mut pace = Pace::default();
        // Busy, but keeping up.
        for _ in 0..99 {
            assert!(!pace.took(ms(20), ms(10)));
        }
        assert!(!pace.took(ms(20), ms(10)));
        // Falling behind.
        for _ in 0..99 {
            assert!(!pace.took(ms(20), ms(19)));
        }
        assert!(pace.took(ms(20), ms(19)));
        // Lightening keeps what was heard.
        let settings = crate::audio_settings::AudioSettings {
            noise_suppression: crate::audio_settings::NoiseSuppression::High,
            ..Default::default()
        };
        let mut enc = MicEncoder::with_quality(SAMPLE_RATE, Quality::Standard);
        enc.chain.denoiser = Denoiser::new(settings.noise_suppression);
        enc.push(&vec![0.1; 700]);
        assert!(enc.processing());
        enc.lighten();
        assert!(!enc.processing());
        assert!(enc.pending.len() >= 700 - nnnoiseless::DenoiseState::FRAME_SIZE);
    }

    #[test]
    fn vox_opens_on_speech_not_a_click_and_closes_after_the_hang() {
        let mut g = VoxGate::new(0.75, 30, 500);
        // A click: two likely frames.
        assert_eq!(g.frame(0.9), None);
        assert_eq!(g.frame(0.9), None);
        assert_eq!(g.frame(0.1), None);
        // Speech.
        assert_eq!(g.frame(0.9), None);
        assert_eq!(g.frame(0.8), None);
        assert_eq!(g.frame(0.95), Some(true));
        // A pause shorter than the hang keeps it open.
        for _ in 0..40 {
            assert_eq!(g.frame(0.2), None);
        }
        assert_eq!(g.frame(0.9), None);
        for _ in 0..49 {
            assert_eq!(g.frame(0.0), None);
        }
        assert_eq!(g.frame(0.0), Some(false));
        assert_eq!(g.frame(0.0), None);
    }

    #[test]
    fn lower_vox_sensitivity_needs_surer_and_longer_speech() {
        use crate::audio_settings::VoxSensitivity;
        let frames_to_open = |s: VoxSensitivity, speech: f32| {
            let mut g = VoxGate::new(s.speech(), s.start_ms(), 1000);
            (1..=30).find(|_| g.frame(speech) == Some(true))
        };
        // A laugh or a knock: fairly likely speech for 80 ms.
        assert_eq!(frames_to_open(VoxSensitivity::Lowest, 0.96), None);
        assert_eq!(frames_to_open(VoxSensitivity::Medium, 0.96), Some(4));
        assert_eq!(frames_to_open(VoxSensitivity::VeryHigh, 0.6), Some(3));
        assert_eq!(frames_to_open(VoxSensitivity::Lowest, 0.99), Some(15));
        let mut sure = VoxSensitivity::ALL.map(|s| (s.speech(), s.start_ms()));
        sure.reverse();
        assert!(sure.is_sorted(), "each step lower is at least as sure");
        assert_eq!(
            VoxSensitivity::named("very low"),
            Some(VoxSensitivity::VeryLow)
        );
    }

    #[test]
    fn a_turn_played_faster_is_shorter() {
        let rate = std::num::NonZeroU32::new(SAMPLE_RATE).unwrap();
        let mut stretch = wsola::TimeStretch::new(rate, std::num::NonZeroU16::MIN).unwrap();
        stretch.set_tempo(1.5);
        let voice: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|i| (i as f32 / 48_000.0 * 180.0 * std::f32::consts::TAU).sin() * 0.3)
            .collect();
        let mut out = Vec::new();
        // As it comes: a packet at a time.
        for packet in voice.chunks(FRAME_SAMPLES) {
            stretch.push(packet);
            out.extend(stretched(&mut stretch));
        }
        stretch.set_draining();
        out.extend(stretched(&mut stretch));
        let want = SAMPLE_RATE as usize * 2 / 3;
        assert!(
            out.len().abs_diff(want) < SAMPLE_RATE as usize / 20,
            "{}",
            out.len()
        );
    }

    #[test]
    fn high_quality_needs_a_microphone_that_records_it() {
        assert_eq!(
            MicEncoder::with_quality(16_000, Quality::High).quality(),
            Quality::Standard
        );
        let mut high = MicEncoder::with_quality(SAMPLE_RATE, Quality::High);
        assert_eq!(high.quality(), Quality::High);
        let tone = vec![0.1f32; FRAME_SAMPLES * 5];
        let packets = high.push(&tone);
        // 48 kbit/s in 20 ms is 120 bytes.
        assert_eq!(packets[0].len(), 120);
    }

    #[test]
    fn a_lost_packet_is_rebuilt_from_the_next() {
        let tone: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|i| (i as f32 * 0.05).sin() * 0.3)
            .collect();
        let packets = MicEncoder::with_quality(SAMPLE_RATE, Quality::Standard).push(&tone);
        let loudness = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32;
        // Packet 30 lost: what stands in for it, from packet 31's copy,
        // is the tone, near its full loudness.
        let mut dec = StreamDecoder::new(SAMPLE_RATE, Codec::Opus);
        for (seq, p) in packets.iter().enumerate().take(30) {
            dec.decode(seq as u32, p);
        }
        let both = dec.decode_now(31, &packets[31]);
        assert_eq!(both.len(), FRAME_SAMPLES * 2);
        let rebuilt = loudness(&both[..FRAME_SAMPLES]);
        let whole = loudness(&tone[..]);
        assert!(rebuilt > whole * 0.3, "rebuilt {rebuilt}, the tone {whole}");
    }

    #[test]
    fn the_wait_before_a_voice_grows_when_it_runs_dry_and_shrinks_again() {
        let mut p = Playout::new(1000);
        let at_first = p.prebuffer;
        p.voices.insert(
            1,
            VoiceStream {
                samples: [0.1].into_iter().collect(),
                buffering: false,
                starved: false,
                ended: false,
                gain: 1.0,
            },
        );
        p.next_sample();
        // Nothing more came in time.
        p.next_sample();
        assert!(p.voices[&1].buffering, "waits again");
        assert_eq!(p.prebuffer, at_first * 3 / 2);
        // That turn ends; it starved, so the wait stays.
        p.voices.get_mut(&1).unwrap().ended = true;
        p.drop_finished();
        assert_eq!(p.prebuffer, at_first * 3 / 2);
        // Smooth turns bring it back down, never below the least.
        for n in 0..100 {
            p.voices.insert(
                n + 2,
                VoiceStream {
                    samples: VecDeque::new(),
                    buffering: false,
                    starved: false,
                    ended: true,
                    gain: 1.0,
                },
            );
            p.drop_finished();
        }
        assert_eq!(p.prebuffer, LEAST_PREBUFFER_MS as usize);
    }

    #[test]
    fn while_you_talk_voices_are_lowered_but_sounds_are_not() {
        let mut p = Playout::default();
        p.voices.insert(
            1,
            VoiceStream {
                samples: [0.4, 0.4, 0.4].into_iter().collect(),
                buffering: false,
                starved: false,
                ended: false,
                gain: 1.0,
            },
        );
        p.tones.extend([0.2, 0.2, 0.2]);
        assert!((p.next_sample() - 0.6).abs() < 1e-6);
        p.ducked = Some(0.25);
        assert!((p.next_sample() - (0.2 + 0.1)).abs() < 1e-6);
        // Silent: the voice is gone, and so is what it said meanwhile.
        p.ducked = Some(0.0);
        assert!((p.next_sample() - 0.2).abs() < 1e-6);
        assert!(p.voices[&1].samples.is_empty());
    }

    #[test]
    fn vox_judges_the_chains_sound_and_listening_alone_changes_nothing() {
        use crate::audio_settings::NoiseSuppression;
        const N: usize = nnnoiseless::DenoiseState::FRAME_SIZE;
        let config = ChainConfig {
            echo: false,
            noise: NoiseSuppression::Off,
            gain: false,
            vox: true,
        };
        let mut chain = MicChain::new(SAMPLE_RATE, config);
        assert!(!chain.processing(), "listening is not processing");
        let tone: Vec<f32> = (0..4_800).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let (mut out, mut speech) = (Vec::new(), Vec::new());
        for piece in tone.chunks(333) {
            chain.push(piece, &mut out, &mut speech);
        }
        // A reckoning each 10 ms, and the sound as it came, a frame late.
        assert_eq!(speech.len(), tone.len() / N);
        assert_eq!(&out[N..], &tone[..out.len() - N]);
        chain.drain(&mut out);
        assert_eq!(out.len(), tone.len() + N);
        // Lightened, VOX still hears.
        chain.lighten(&mut out);
        speech.clear();
        chain.push(&tone, &mut out, &mut speech);
        assert_eq!(speech.len(), tone.len() / N);
        // Without VOX or noise suppression, RNNoise does not run.
        let mut plain = MicChain::new(
            SAMPLE_RATE,
            ChainConfig {
                vox: false,
                ..config
            },
        );
        speech.clear();
        plain.push(&tone, &mut out, &mut speech);
        assert!(speech.is_empty());
    }

    #[test]
    fn a_denoised_turn_sends_every_sample() {
        use crate::audio_settings::NoiseSuppression;
        // 50 ms at 48 kHz, and the 10 ms RNNoise holds back: 60 ms, so
        // three 20 ms frames.
        let mut encoder = MicEncoder::with_quality(SAMPLE_RATE, Quality::Standard);
        encoder.chain.denoiser = Denoiser::new(NoiseSuppression::Medium);
        let tone: Vec<f32> = (0..2_400).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let mut frames = encoder.push(&tone);
        frames.extend(encoder.flush());
        assert_eq!(frames.len(), 3);
        encoder.reset(Quality::Standard);
        assert!(encoder.flush().is_empty(), "a reset turn has nothing left");
    }
}
