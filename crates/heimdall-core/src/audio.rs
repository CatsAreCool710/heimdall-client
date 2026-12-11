//! Microphone capture, speaker playback, Opus coding and the little
//! transmission tones.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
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
use opusic_c::{Application, Bitrate, Channels, Decoder, Encoder, InbandFec, SampleRate, Signal};

/// Opus bitrate. Constant bitrate on purpose: with variable bitrate the size
/// of each packet follows the speech, which leaks words even when encrypted.
const BITRATE: u32 = 24_000;

/// With low data on ([`crate::audio_settings::AudioSettings::low_data`]):
/// half the bitrate, still constant, in 60 ms packets, a third as many,
/// as the packets' own headers cost about as much as the voice in them.
const LOW_DATA_BITRATE: u32 = 12_000;
const LOW_DATA_FRAME_SAMPLES: usize = FRAME_SAMPLES * 3;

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

/// How long an Opus packet plays: 20 ms, or 60 with low data.
pub fn packet_duration(packet: &[u8]) -> std::time::Duration {
    let samples = opusic_c::utils::get_nb_samples(packet, SampleRate::Hz48000)
        .unwrap_or(FRAME_SAMPLES)
        .min(MAX_PACKET_SAMPLES);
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
    Samples(Vec<f32>),
    /// Talk turn n begins: drop anything left over.
    Reset(u64),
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
pub use aaudio::{AndroidAudio, OutputRoute, VoiceUsage, use_android_audio};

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

/// Microphone input. Audio is only encoded while a talk turn is active.
pub struct Capture {
    _running: Running,
    gate: Arc<TurnGate>,
    chunks: std_mpsc::Sender<Chunk>,
    pub device_name: String,
}

impl Capture {
    /// Starts the default microphone. Each encoded 20 ms Opus packet is sent
    /// on `packets`; an empty packet marks the end of a talk turn.
    #[cfg(target_os = "android")]
    pub fn start(packets: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) -> anyhow::Result<Self> {
        let gate = Arc::new(TurnGate::default());
        let (chunks_tx, chunks_rx) = std_mpsc::channel();
        std::thread::Builder::new()
            .name("opus-encoder".into())
            .spawn(move || encoder_thread(SAMPLE_RATE, chunks_rx, packets))
            .context("starting encoder thread")?;
        let (worker, device_name) = aaudio::capture(gate.clone(), chunks_tx.clone())?;
        Ok(Capture {
            _running: Running::AAudio(worker),
            gate,
            chunks: chunks_tx,
            device_name,
        })
    }

    #[cfg(not(target_os = "android"))]
    pub fn start(packets: tokio::sync::mpsc::UnboundedSender<Vec<u8>>) -> anyhow::Result<Self> {
        #[cfg(target_os = "linux")]
        if use_openal() {
            let gate = Arc::new(TurnGate::default());
            let (chunks_tx, chunks_rx) = std_mpsc::channel();
            let wanted = crate::audio_settings::get().microphone;
            match openal::capture(gate.clone(), chunks_tx.clone(), wanted) {
                Ok((worker, device_name)) => {
                    std::thread::Builder::new()
                        .name("opus-encoder".into())
                        .spawn(move || encoder_thread(SAMPLE_RATE, chunks_rx, packets))
                        .context("starting encoder thread")?;
                    return Ok(Capture {
                        _running: Running::OpenAl(worker),
                        gate,
                        chunks: chunks_tx,
                        device_name,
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
        let (chunks_tx, chunks_rx) = std_mpsc::channel();

        std::thread::Builder::new()
            .name("opus-encoder".into())
            .spawn(move || encoder_thread(rate, chunks_rx, packets))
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
        })
    }

    pub fn begin_turn(&self) {
        let turn = self.gate.next();
        // The encoder hears of the turn before any of its samples.
        let _ = self.chunks.send(Chunk::Reset(turn));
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
    chunks: &std_mpsc::Sender<Chunk>,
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
            if !gate.is_open() {
                return;
            }
            let mono: Vec<f32> = data
                .chunks(channels)
                .map(|frame| {
                    frame.iter().map(|s| f32::from_sample(*s)).sum::<f32>() / channels as f32
                })
                .collect();
            let _ = chunks.send(Chunk::Samples(mono));
        },
        |err| tracing::warn!("microphone error: {err}"),
        None,
    )?;
    Ok(stream)
}

fn new_encoder(low_data: bool) -> Encoder {
    let mut enc =
        Encoder::new(Channels::Mono, SampleRate::Hz48000, Application::Voip).expect("opus encoder");
    let bitrate = if low_data { LOW_DATA_BITRATE } else { BITRATE };
    enc.set_bitrate(Bitrate::Value(bitrate))
        .expect("set bitrate");
    enc.set_vbr(false).expect("set cbr");
    enc.set_signal(Signal::Voice).expect("set signal");
    enc.set_inband_fec(InbandFec::Mode1).expect("set fec");
    enc.set_packet_loss(EXPECTED_LOSS_PERCENT)
        .expect("set expected loss");
    enc
}

/// Turns microphone samples into the Opus frames a turn sends: resampled
/// to 48 kHz, cut into 20 ms frames, constant bitrate. For the desktop's
/// own capture, and for apps that capture the microphone themselves
/// (Android, through heimdall-mobile).
pub struct MicEncoder {
    encoder: Encoder,
    /// Samples a packet holds: 20 ms, or 60 with low data.
    frame: usize,
    low_data: bool,
    input_rate: u32,
    resampler: Resampler,
    /// Takes out noise, when it is on; read again at each turn's start.
    denoiser: Option<Denoiser>,
    pending: Vec<f32>,
}

impl MicEncoder {
    /// For samples at `input_rate` Hz, mono.
    pub fn new(input_rate: u32) -> Self {
        Self::with_low_data(input_rate, crate::audio_settings::get().low_data)
    }

    /// As [`MicEncoder::new`], with low data on or off whatever the
    /// settings say.
    pub fn with_low_data(input_rate: u32, low_data: bool) -> Self {
        MicEncoder {
            encoder: new_encoder(low_data),
            frame: if low_data {
                LOW_DATA_FRAME_SAMPLES
            } else {
                FRAME_SAMPLES
            },
            low_data,
            input_rate,
            resampler: Resampler::new(input_rate, SAMPLE_RATE),
            denoiser: Denoiser::new(crate::audio_settings::get().noise_suppression),
            pending: Vec::with_capacity(FRAME_SAMPLES * 4),
        }
    }

    /// Takes samples; returns the frames now complete, in order.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<u8>> {
        match &mut self.denoiser {
            Some(d) => {
                self.resampler.process(samples, &mut d.raw);
                d.run(&mut self.pending);
            }
            None => self.resampler.process(samples, &mut self.pending),
        }
        let mut frames = Vec::new();
        while self.pending.len() >= self.frame {
            frames.extend(self.encode());
            self.pending.drain(..self.frame);
        }
        frames
    }

    /// Ends a turn: what is left, padded with silence to whole frames.
    /// Usually one frame or none; two when the denoiser held some back.
    pub fn flush(&mut self) -> Vec<Vec<u8>> {
        if let Some(d) = &mut self.denoiser {
            d.drain(&mut self.pending);
        }
        let mut frames = Vec::new();
        while !self.pending.is_empty() {
            if self.pending.len() < self.frame {
                self.pending.resize(self.frame, 0.0);
            }
            frames.extend(self.encode());
            self.pending.drain(..self.frame);
        }
        frames
    }

    /// Starts afresh for a new turn, with the noise suppression and low
    /// data the settings say now.
    pub fn reset(&mut self) {
        let settings = crate::audio_settings::get();
        self.pending.clear();
        self.resampler = Resampler::new(self.input_rate, SAMPLE_RATE);
        self.denoiser = Denoiser::new(settings.noise_suppression);
        if settings.low_data != self.low_data {
            *self = MicEncoder::with_low_data(self.input_rate, settings.low_data);
        } else {
            let _ = self.encoder.reset();
        }
    }

    fn encode(&mut self) -> Option<Vec<u8>> {
        let mut out = Vec::with_capacity(1275);
        match self
            .encoder
            .encode_float_to_vec(&self.pending[..self.frame], &mut out)
        {
            Ok(_) => Some(out),
            Err(e) => {
                tracing::warn!("opus encode error: {e:?}");
                None
            }
        }
    }
}

/// Scales RNNoise's 16-bit-range samples to and from ours.
const PCM_SCALE: f32 = 32_768.0;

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
        })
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
            let start = out.len();
            out.extend(output.iter().map(|s| s / PCM_SCALE));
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
    }
}

fn encoder_thread(
    device_rate: u32,
    chunks: std_mpsc::Receiver<Chunk>,
    packets: tokio::sync::mpsc::UnboundedSender<Vec<u8>>,
) {
    let mut encoder = MicEncoder::new(device_rate);
    let mut turn = 0;

    while let Ok(chunk) = chunks.recv() {
        match chunk {
            Chunk::Reset(new) => {
                turn = new;
                encoder.reset();
            }
            Chunk::Samples(samples) => {
                for frame in encoder.push(&samples) {
                    if packets.send(frame).is_err() {
                        return;
                    }
                }
            }
            Chunk::Flush(ended) if ended != turn => {}
            Chunk::Flush(_) => {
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
}

// ---------------------------------------------------------------------------
// Decoding
// ---------------------------------------------------------------------------

/// Decodes one incoming talk turn and converts it to the speaker's rate.
pub struct StreamDecoder {
    decoder: Decoder,
    resampler: Resampler,
    next_seq: u32,
    /// How long the last packet was, in samples: what a lost one is
    /// taken to have been.
    last: usize,
}

impl StreamDecoder {
    pub fn new(output_rate: u32) -> Self {
        StreamDecoder {
            decoder: Decoder::new(Channels::Mono, SampleRate::Hz48000).expect("opus decoder"),
            resampler: Resampler::new(SAMPLE_RATE, output_rate),
            next_seq: 0,
            last: FRAME_SAMPLES,
        }
    }

    /// Decodes a packet, concealing up to a few lost packets before it:
    /// the one just before from the copy this one carries (in-band FEC),
    /// any others by Opus's loss concealment.
    pub fn decode(&mut self, seq: u32, packet: &[u8]) -> Vec<f32> {
        if seq < self.next_seq {
            return Vec::new(); // duplicate or out of order; drop it
        }
        // Far ahead (over ten seconds): not believable; dropped, so one bad
        // frame cannot make the rest of the turn look old.
        if seq - self.next_seq > 500 {
            return Vec::new();
        }
        let this = opusic_c::utils::get_nb_samples(packet, SampleRate::Hz48000)
            .unwrap_or(self.last)
            .clamp(1, MAX_PACKET_SAMPLES);
        let mut pcm = Vec::with_capacity(this * 2);
        let missing = (seq - self.next_seq).min(5);
        for n in 0..missing {
            let rebuilt = n + 1 == missing
                && self
                    .decoder
                    .decode_float_to_vec(packet, &mut pcm, self.last, true)
                    .is_ok();
            if !rebuilt {
                let _ = self
                    .decoder
                    .decode_float_to_vec(&[], &mut pcm, self.last, false);
            }
        }
        if let Err(e) =
            self.decoder
                .decode_float_to_vec(packet, &mut pcm, MAX_PACKET_SAMPLES, false)
        {
            tracing::debug!("opus decode error: {e:?}");
        }
        self.last = this;
        self.next_seq = seq.saturating_add(1);

        let mut out = Vec::with_capacity(pcm.len() * 2);
        self.resampler.process(&pcm, &mut out);
        out
    }
}

// ---------------------------------------------------------------------------
// Playback
// ---------------------------------------------------------------------------

/// A sound the app plays for something that happened. Each can come from
/// a sound pack (see [`crate::sounds`]); the built-in ones are in the
/// chosen style (see [`crate::sound_styles`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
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
        match self {
            Tone::IncomingStart => "incoming_start",
            Tone::IncomingEnd => "incoming_end",
            Tone::Granted => "granted",
            Tone::OwnEnd => "own_end",
            Tone::Busy => "busy",
            Tone::Connected => "connected",
            Tone::ConnectionLost => "connection_lost",
            Tone::ContactOnline => "contact_online",
            Tone::ContactOffline => "contact_offline",
            Tone::CutOff => "cut_off",
            Tone::TimeWarning => "time_warning",
            Tone::Invitation => "invitation",
            Tone::KeysChanged => "keys_changed",
            Tone::Message => "message",
            Tone::MessageSent => "message_sent",
            Tone::Nudge => "nudge",
            Tone::Missed => "missed",
            Tone::Announcement => "announcement",
            Tone::ContactRequest => "contact_request",
            Tone::Reply => "reply",
            Tone::Reaction => "reaction",
            Tone::Deafened => "deafened",
            Tone::Undeafened => "undeafened",
            Tone::ChannelChanged => "channel_changed",
        }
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
            Tone::CutOff => "Your turn is ended for you: time limit, admin or room",
            Tone::TimeWarning => "Five seconds of your turn are left",
            Tone::Invitation => "Someone invites you to a channel",
            Tone::ContactRequest => "Someone asks to add you as a contact",
            Tone::Reply => "Someone answers one of your messages",
            Tone::Reaction => "Someone reacts to one of your messages",
            Tone::Deafened => "You deafen this device",
            Tone::Undeafened => "You undeafen it",
            Tone::ChannelChanged => "You choose another conversation to talk to",
            Tone::KeysChanged => "A contact's keys changed",
            Tone::Message => "A text message comes",
            Tone::MessageSent => "Your text message is sent",
            Tone::Nudge => "Someone nudges you",
            Tone::Missed => "Turns you missed wait to be played",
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
}

impl Playout {
    fn new(rate: u32) -> Self {
        let per_ms = (rate / 1000).max(1) as usize;
        Playout {
            prebuffer: per_ms * PREBUFFER_MS as usize,
            per_ms,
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
        self.tones.pop_front().unwrap_or(0.0) + voices * self.ducked.unwrap_or(1.0)
    }

    fn drop_finished(&mut self) {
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
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    fn busy(&self) -> bool {
        !self.tones.is_empty() || !self.voices.is_empty()
    }

    /// Drops everything waiting, as when the speakers cannot play it.
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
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
        let shared = Arc::new(Mutex::new(Playout {
            prebuffer: (rate * PREBUFFER_MS / 1000) as usize,
            ..Default::default()
        }));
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

    /// Plays a tone right away, mixed over any voice; nothing if it is
    /// turned off.
    pub fn tone(&self, tone: Tone) {
        told(tone);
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

/// The speakers as the engine sees them: decodes each incoming stream and
/// plays them mixed.
pub struct Speakers {
    playback: Playback,
    decoders: HashMap<u32, StreamDecoder>,
}

impl Speakers {
    pub fn start() -> anyhow::Result<Self> {
        Ok(Speakers {
            playback: Playback::start()?,
            decoders: HashMap::new(),
        })
    }

    pub fn device_name(&self) -> &str {
        &self.playback.device_name
    }
}

impl crate::engine::Speaker for Speakers {
    fn voice_started(&mut self, stream: u32) {
        self.decoders
            .insert(stream, StreamDecoder::new(self.playback.rate));
        self.playback.voice_started(stream);
    }

    fn voice_frame(&mut self, stream: u32, seq: u32, payload: &[u8]) {
        if let Some(dec) = self.decoders.get_mut(&stream) {
            let pcm = dec.decode(seq, payload);
            self.playback.push_voice(stream, &pcm);
        }
    }

    fn voice_ended(&mut self, stream: u32) {
        self.decoders.remove(&stream);
        self.playback.voice_ended(stream);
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
        |err| tracing::warn!("speaker error: {err}"),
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
    fn mic_encoder_makes_whole_constant_bitrate_frames() {
        // 50 ms at 16 kHz: two whole 20 ms frames, and 10 ms left over.
        let mut encoder = MicEncoder::new(16_000);
        let tone: Vec<f32> = (0..800).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let mut frames = encoder.push(&tone);
        let rest = encoder.flush();
        assert!(!frames.is_empty(), "at least one whole frame");
        frames.extend(rest);
        // Constant bitrate: every frame the same size, so packet sizes say
        // nothing about the words.
        assert!(frames.windows(2).all(|w| w[0].len() == w[1].len()));
        let mut decoder = StreamDecoder::new(SAMPLE_RATE);
        for (seq, frame) in frames.iter().enumerate() {
            assert_eq!(decoder.decode(seq as u32, frame).len(), FRAME_SAMPLES);
        }
        encoder.reset();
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
        let encoder = std::thread::spawn(move || encoder_thread(SAMPLE_RATE, rx, packets));
        chunks.send(Chunk::Reset(1)).unwrap();
        chunks.send(Chunk::Reset(2)).unwrap();
        chunks
            .send(Chunk::Samples(vec![0.1; FRAME_SAMPLES]))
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
        assert_eq!(got, [false, true], "one frame, then one end marker");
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
        let mut enc = new_encoder(false);
        let mut dec = StreamDecoder::new(48_000);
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
        let mut enc = new_encoder(false);
        let mut dec = StreamDecoder::new(48_000);
        let silence = vec![0.0f32; FRAME_SAMPLES];
        let mut packet = Vec::with_capacity(1275);
        enc.encode_float_to_vec(&silence, &mut packet).unwrap();
        assert_eq!(dec.decode(0, &packet).len(), FRAME_SAMPLES);
        // Frames 1 and 2 never arrived.
        assert_eq!(dec.decode(3, &packet).len(), FRAME_SAMPLES * 3);
        // A late duplicate is ignored.
        assert!(dec.decode(2, &packet).is_empty());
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
    fn low_data_sends_a_third_as_many_packets_each_the_same_size() {
        let tone: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|i| (i as f32 * 0.05).sin() * 0.3)
            .collect();
        let normal = MicEncoder::with_low_data(SAMPLE_RATE, false).push(&tone);
        let low = MicEncoder::with_low_data(SAMPLE_RATE, true).push(&tone);
        assert_eq!(normal.len(), 50);
        assert_eq!(low.len(), 16, "60 ms packets: 16 whole ones in a second");
        let size = low[0].len();
        assert!(low.iter().all(|p| p.len() == size), "constant bitrate");
        // 12 kbit/s in 60 ms is 90 bytes; 24 kbit/s in 20 ms is 60.
        assert_eq!(size, 90);
        assert_eq!(normal[0].len(), 60);
        assert_eq!(
            packet_duration(&low[0]),
            std::time::Duration::from_millis(60)
        );
        assert_eq!(
            packet_duration(&normal[0]),
            std::time::Duration::from_millis(20)
        );

        // They play at their length, and a lost one is filled in.
        let mut dec = StreamDecoder::new(SAMPLE_RATE);
        assert_eq!(dec.decode(0, &low[0]).len(), LOW_DATA_FRAME_SAMPLES);
        assert_eq!(dec.decode(2, &low[2]).len(), LOW_DATA_FRAME_SAMPLES * 2);
    }

    #[test]
    fn a_lost_packet_is_rebuilt_from_the_next() {
        let tone: Vec<f32> = (0..SAMPLE_RATE as usize)
            .map(|i| (i as f32 * 0.05).sin() * 0.3)
            .collect();
        let packets = MicEncoder::with_low_data(SAMPLE_RATE, false).push(&tone);
        let loudness = |s: &[f32]| s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32;
        // Packet 30 lost: what stands in for it, from packet 31's copy,
        // is the tone, near its full loudness.
        let mut dec = StreamDecoder::new(SAMPLE_RATE);
        for (seq, p) in packets.iter().enumerate().take(30) {
            dec.decode(seq as u32, p);
        }
        let both = dec.decode(31, &packets[31]);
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
    fn a_denoised_turn_sends_every_sample() {
        use crate::audio_settings::NoiseSuppression;
        // 50 ms at 48 kHz, and the 10 ms RNNoise holds back: 60 ms, so
        // three 20 ms frames.
        let mut encoder = MicEncoder::new(SAMPLE_RATE);
        encoder.denoiser = Denoiser::new(NoiseSuppression::Medium);
        let tone: Vec<f32> = (0..2_400).map(|i| (i as f32 * 0.05).sin() * 0.3).collect();
        let mut frames = encoder.push(&tone);
        frames.extend(encoder.flush());
        assert_eq!(frames.len(), 3);
        encoder.reset();
        assert!(encoder.flush().is_empty(), "a reset turn has nothing left");
    }
}
