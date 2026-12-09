//! Speaks events through the user's screen reader, using the `tts` crate:
//! on Windows that goes through Tolk to NVDA, JAWS and others; on Linux
//! through Speech Dispatcher; on macOS through the system voice.

use std::time::{Duration, Instant};

use tts::Tts;

pub struct Speech {
    tts: Option<Tts>,
    pub enabled: bool,
    /// What was said lately, to say again if the focus moves over it.
    recent: Vec<(Instant, String)>,
}

/// How far back [`Speech::focus_moved`] looks.
const RECENT: Duration = Duration::from_secs(3);
/// How long to wait for the screen reader to announce the new focus.
const SETTLE: Duration = Duration::from_millis(600);

impl Speech {
    pub fn new(enabled: bool) -> Self {
        Speech {
            tts: Tts::default().ok(),
            enabled,
            recent: Vec::new(),
        }
    }

    /// Whether a screen reader is running, to pick the default for
    /// speaking events. Only Windows can tell; elsewhere this is false.
    pub fn screen_reader_running() -> bool {
        Tts::screen_reader_available()
    }

    /// Queues `text` after anything already being said, so it does not cut
    /// off the screen reader reading the list.
    pub fn say(&mut self, text: &str) {
        if !self.enabled {
            return;
        }
        self.recent.push((Instant::now(), text.to_string()));
        if let Some(tts) = &mut self.tts {
            let _ = tts.speak(text, false);
        }
    }

    /// The app moved the focus, and the screen reader announcing it cuts
    /// off what was being said: once it has, say the last few messages
    /// again, so none is lost.
    pub fn focus_moved(&mut self) {
        self.recent.retain(|(at, _)| at.elapsed() < RECENT);
        if !self.enabled || self.recent.is_empty() {
            return;
        }
        let texts: Vec<String> = self.recent.drain(..).map(|(_, t)| t).collect();
        std::thread::spawn(move || {
            std::thread::sleep(SETTLE);
            wxdragon::app::call_after(Box::new(move || {
                if let Ok(mut tts) = Tts::default() {
                    for text in &texts {
                        let _ = tts.speak(text, false);
                    }
                }
            }));
            wxdragon::app::wake_up_idle();
        });
    }
}
