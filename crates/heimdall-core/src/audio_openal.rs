//! Sound through OpenAL Soft on Linux, as barnard does: it reaches
//! PipeWire, PulseAudio, ALSA or OSS, so it works in a text console with no
//! desktop as well as in one. The library is loaded when sound starts; if it
//! is not installed, the engine falls back to ALSA through cpal.
//!
//! OpenAL Soft picks the first driver that works. To choose one, set
//! `ALSOFT_DRIVERS` (`pipewire`, `pulse`, `alsa`, `oss`), or give
//! `--audio-driver` to the terminal clients.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc as std_mpsc;
use std::thread::JoinHandle;
use std::time::Duration;

use alto::{Alto, DeviceObject, Mono, Source, SourceState};
use anyhow::{Context as _, anyhow};
use heimdall_proto::SAMPLE_RATE;
use parking_lot::Mutex;

use super::{Chunk, Playout, TurnGate};

/// Samples in one queued buffer: 10 ms.
const CHUNK: usize = SAMPLE_RATE as usize / 100;
/// Buffers kept queued for the speakers: 60 ms ahead.
const QUEUED: usize = 6;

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

/// Runs `body` on a thread of its own: OpenAL's device and context stay on
/// it. `body` reports the device's name, or why it could not open, once.
fn spawn(
    name: &str,
    body: impl FnOnce(&AtomicBool, &dyn Fn(anyhow::Result<String>)) + Send + 'static,
) -> anyhow::Result<(Worker, String)> {
    let stop = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std_mpsc::channel();
    let flag = stop.clone();
    let thread = std::thread::Builder::new()
        .name(name.into())
        .spawn(move || {
            let ready = move |r: anyhow::Result<String>| drop(ready_tx.send(r));
            body(&flag, &ready);
        })
        .context("starting the sound thread")?;
    let mut worker = Worker {
        stop,
        thread: Some(thread),
    };
    match ready_rx.recv() {
        Ok(Ok(device)) => Ok((worker, device)),
        Ok(Err(e)) => Err(e),
        Err(_) => {
            worker.thread.take();
            Err(anyhow!("the sound thread stopped"))
        }
    }
}

/// OpenAL, loaded once and never unloaded: unloading it while its own
/// clean-up at exit is still registered crashes the program as it ends.
fn load() -> anyhow::Result<Alto> {
    static ALTO: std::sync::OnceLock<Result<Alto, String>> = std::sync::OnceLock::new();
    ALTO.get_or_init(|| Alto::load_default().map_err(|e| e.to_string()))
        .clone()
        .map_err(|e| anyhow!("OpenAL is not installed ({e})"))
}

fn label(spec: Option<&std::ffi::CStr>, driver_hint: &str) -> String {
    let name = spec
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "the default device".into());
    match std::env::var("ALSOFT_DRIVERS") {
        Ok(d) if !d.trim().is_empty() => format!("{name} (OpenAL, {d})"),
        _ => format!("{name} ({driver_hint})"),
    }
}

/// The devices OpenAL offers, microphones or speakers, by name.
pub(super) fn devices(capture: bool) -> Vec<String> {
    let Ok(alto) = load() else {
        return Vec::new();
    };
    let all = if capture {
        alto.enumerate_captures()
    } else {
        alto.enumerate_outputs()
    };
    all.iter()
        .map(|d| d.to_string_lossy().into_owned())
        .collect()
}

/// `wanted` as OpenAL names it, if it is there; otherwise the default.
fn chosen(wanted: Option<String>, capture: bool) -> Option<std::ffi::CString> {
    let name = wanted?;
    if devices(capture).contains(&name) {
        std::ffi::CString::new(name).ok()
    } else {
        tracing::info!("the chosen device is not here; using the default");
        None
    }
}

/// The microphone: 48 kHz mono, read every 10 ms while the program runs;
/// only what comes while a turn is open goes on to the encoder. `wanted`
/// names the device; `None` is the default.
pub(super) fn capture(
    gate: Arc<TurnGate>,
    chunks: std_mpsc::SyncSender<Chunk>,
    wanted: Option<String>,
) -> anyhow::Result<(Worker, String)> {
    spawn("openal-capture", move |stop, ready| {
        let opened = load().and_then(|alto| {
            let device = chosen(wanted, true);
            alto.open_capture::<Mono<i16>>(device.as_deref(), SAMPLE_RATE, SAMPLE_RATE as i32 / 2)
                .map_err(|e| anyhow!("no microphone ({e})"))
        });
        let mut mic = match opened {
            Ok(m) => m,
            Err(e) => return ready(Err(e)),
        };
        mic.start();
        ready(Ok(label(mic.specifier(), "OpenAL")));
        let mut pcm: Vec<i16> = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let waiting = mic.samples_len().max(0) as usize;
            if waiting > 0 {
                pcm.resize(waiting, 0);
                if mic.capture_samples(&mut pcm[..]).is_ok() && gate.wanted() {
                    let mono = pcm
                        .iter()
                        .map(|&s| f32::from(s) / crate::audio::PCM_SCALE)
                        .collect();
                    let _ = chunks.try_send(Chunk::Samples(mono));
                }
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        mic.stop();
    })
}

/// The speakers: 48 kHz mono, a few 10 ms buffers queued ahead, refilled
/// from the mix as they play.
pub(super) fn playback(
    shared: Arc<Mutex<Playout>>,
    wanted: Option<String>,
) -> anyhow::Result<(Worker, String)> {
    spawn("openal-playback", move |stop, ready| {
        let opened = load().and_then(|alto| {
            let device = chosen(wanted, false);
            let device = alto
                .open(device.as_deref())
                .map_err(|e| anyhow!("no speakers ({e})"))?;
            let context = device
                .new_context(None)
                .map_err(|e| anyhow!("speakers would not start ({e})"))?;
            Ok((device, context))
        });
        let (device, context) = match opened {
            Ok(d) => d,
            Err(e) => return ready(Err(e)),
        };
        let silence = [0i16; CHUNK];
        let made = context.new_streaming_source().and_then(|source| {
            let buffers = (0..QUEUED)
                .map(|_| context.new_buffer::<Mono<i16>, _>(&silence[..], SAMPLE_RATE as i32))
                .collect::<Result<Vec<_>, _>>()?;
            Ok((source, buffers))
        });
        let (mut source, mut free) = match made {
            Ok(m) => m,
            Err(e) => return ready(Err(anyhow!("speakers would not start ({e})"))),
        };
        ready(Ok(label(device.specifier(), "OpenAL")));
        let mut pcm = [0i16; CHUNK];
        while !stop.load(Ordering::Relaxed) {
            for _ in 0..source.buffers_processed() {
                match source.unqueue_buffer() {
                    Ok(b) => free.push(b),
                    Err(_) => break,
                }
            }
            while let Some(mut buffer) = free.pop() {
                {
                    let mut p = shared.lock();
                    for s in pcm.iter_mut() {
                        *s = (p.next_sample().clamp(-1.0, 1.0) * crate::audio::I16_SCALE) as i16;
                    }
                    p.drop_finished();
                }
                let queued = buffer
                    .set_data::<Mono<i16>, _>(&pcm[..], SAMPLE_RATE as i32)
                    .and_then(|()| source.queue_buffer(buffer));
                if let Err(e) = queued {
                    tracing::warn!("speaker error: {e}");
                    break;
                }
            }
            // It stops when it runs dry, as after the computer was busy.
            if source.state() != SourceState::Playing {
                source.play();
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Capture, Playback, Tone};

    /// Needs OpenAL Soft and a sound system: `cargo test -- --ignored
    /// openal_plays`. Plays a tone and opens the microphone.
    #[test]
    #[ignore]
    fn openal_plays_and_listens() {
        if let Err(e) = super::playback(Default::default(), None) {
            panic!("OpenAL: {e:#}");
        }
        let speakers = Playback::start().unwrap();
        println!("speakers: {}", speakers.device_name);
        assert!(speakers.device_name.contains("OpenAL") || speakers.device_name.contains('('));
        speakers.tone(Tone::IncomingStart);
        std::thread::sleep(std::time::Duration::from_millis(800));
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        match Capture::start(tx) {
            Ok(mic) => println!("microphone: {}", mic.device_name),
            Err(e) => println!("no microphone: {e:#}"),
        }
    }
}
