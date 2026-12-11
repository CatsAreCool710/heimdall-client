//! The app's diagnostic log: a file per day in the app's data folder, kept
//! for a week, for finding out what went wrong.
//!
//! It never holds keys, passwords, login tokens or links, recovery words,
//! audio or what was said; at the detailed level it does name
//! conversations and contacts, so it stays on this computer unless you
//! send it to someone. The level is picked in the app (Settings,
//! Diagnostics) and can change while it runs; the `HEIMDALL_LOG`
//! environment variable, a filter such as `debug`, wins over it.
//!
//! Lines carry spans with short random ids, so one thing can be followed
//! through the log: `conn{id=7f3a}` for one connection to the server,
//! `room{id=..}` for one conversation and `turn{id=..}` for one talk turn.
//! The ids are made up here and say nothing of who or what.
//!
//! Whatever the level, the libraries that carry messages to the server
//! and that open the encrypted files are never logged below `info`:
//! their own output prints whole messages, login tokens among them, and
//! the files' keys ([`QUIET`]). The level for everything is trace for
//! Heimdall's own code, not for every library under it.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, reload};

/// How much goes in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Level {
    Off,
    /// Connections, problems and warnings.
    Normal,
    /// Also every talk turn, room and key change: for bug reports.
    Detailed,
    /// Also every step the app takes: for hunting one bug. Large, so the
    /// apps go back to [`Level::Normal`] the next time they start.
    Everything,
}

/// Libraries held at `info` whatever the level asked for, even through
/// `HEIMDALL_LOG`: below it the WebSocket library prints each message it
/// carries, login tokens among them, and the database library prints
/// each statement, the one that gives a file its key among them.
pub const QUIET: [&str; 3] = ["tungstenite", "tokio_tungstenite", "sqlx"];

/// `filter` as tracing reads it, with the libraries in [`QUIET`] held at
/// `info`. None if it is not a filter.
pub fn filter(filter: &str) -> Option<EnvFilter> {
    let mut filter = EnvFilter::try_new(filter).ok()?;
    for library in QUIET {
        filter = filter.add_directive(format!("{library}=info").parse().ok()?);
    }
    Some(filter)
}

/// A short random id for a span: `7f3a`.
pub fn span_id() -> String {
    let id = uuid::Uuid::now_v7();
    // The last bytes are the random ones.
    hex::encode(&id.as_bytes()[14..])
}

impl Level {
    /// As kept in the app's settings.
    pub fn name(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Normal => "normal",
            Level::Detailed => "detailed",
            Level::Everything => "everything",
        }
    }

    pub fn from_name(name: &str) -> Level {
        match name {
            "off" => Level::Off,
            "detailed" => Level::Detailed,
            "everything" | "trace" => Level::Everything,
            _ => Level::Normal,
        }
    }

    /// The level to start with when `self` was the one kept: everything
    /// is for one session, so the next start is normal again.
    pub fn at_start(self) -> Level {
        match self {
            Level::Everything => Level::Normal,
            other => other,
        }
    }

    fn from_number(n: u8) -> Level {
        match n {
            0 => Level::Off,
            2 => Level::Detailed,
            3 => Level::Everything,
            _ => Level::Normal,
        }
    }

    /// The filter this level stands for.
    pub fn filter(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Normal => "warn,heimdall_core=info,heimdall_gui=info,heimdall_e2ee=info",
            Level::Detailed => "info,heimdall_core=debug,heimdall_gui=debug,heimdall_e2ee=debug",
            // Heimdall's own code at trace; the libraries under it no
            // further than is known to be safe and of use.
            Level::Everything => {
                "info,heimdall_core=trace,heimdall_gui=trace,heimdall_cli=trace,heimdall_tui=trace,heimdall_e2ee=trace,heimdall_opaque=trace,heimdall_proto=trace,quinn=debug"
            }
        }
    }
}

static HANDLE: OnceLock<reload::Handle<EnvFilter, Registry>> = OnceLock::new();
static GUARD: OnceLock<WorkerGuard> = OnceLock::new();
static LEVEL: AtomicU8 = AtomicU8::new(1);
/// `HEIMDALL_LOG` was set: the menu does not change the level.
static FROM_ENV: AtomicU8 = AtomicU8::new(0);

/// Where the log files go.
pub fn dir() -> Option<PathBuf> {
    crate::links::data_dir().map(|d| d.join("logs"))
}

/// Starts logging at `level`. Call once, early.
pub fn init(level: Level) {
    let (filter, from_env) = match std::env::var("HEIMDALL_LOG").ok().and_then(|f| filter(&f)) {
        Some(f) => (f, true),
        None => (
            filter(level.filter()).unwrap_or_else(|| EnvFilter::new("warn")),
            false,
        ),
    };
    FROM_ENV.store(from_env as u8, Ordering::Relaxed);
    LEVEL.store(level as u8, Ordering::Relaxed);
    let (filter, handle) = reload::Layer::new(filter);
    let file = dir().and_then(|dir| {
        // The data folder keeps keys and logins too: made private before
        // anything is written in it, like the log folder itself.
        if let Some(data) = dir.parent() {
            crate::links::create_private_dir(data).ok()?;
        }
        crate::links::create_private_dir(&dir).ok()?;
        RollingFileAppender::builder()
            .rotation(Rotation::DAILY)
            .filename_prefix("heimdall")
            .filename_suffix("log")
            .max_log_files(7)
            .build(dir)
            .ok()
    });
    let registry = tracing_subscriber::registry().with(filter);
    let result = match file {
        Some(file) => {
            let (writer, guard) = tracing_appender::non_blocking(file);
            let _ = GUARD.set(guard);
            registry
                .with(
                    tracing_subscriber::fmt::layer()
                        .with_writer(writer)
                        .with_ansi(false),
                )
                .try_init()
        }
        // No folder to write to: standard error, seen in debug builds.
        None => registry
            .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
            .try_init(),
    };
    if result.is_ok() {
        let _ = HANDLE.set(handle);
        tracing::info!(
            build = crate::BUILD_INFO,
            os = std::env::consts::OS,
            "Heimdall started"
        );
    }
}

/// The level picked in the app.
pub fn level() -> Level {
    Level::from_number(LEVEL.load(Ordering::Relaxed))
}

/// Changes the level at once.
pub fn set_level(level: Level) {
    LEVEL.store(level as u8, Ordering::Relaxed);
    if FROM_ENV.load(Ordering::Relaxed) == 1 {
        return;
    }
    if let (Some(handle), Some(filter)) = (HANDLE.get(), filter(level.filter())) {
        let _ = handle.reload(filter);
    }
    tracing::info!(level = level.name(), "log level changed");
}

/// The log files in the log folder, newest first: `heimdall.DATE.log`.
pub fn files() -> Vec<PathBuf> {
    let Some(dir) = dir() else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("heimdall.") && n.ends_with(".log"))
        })
        .collect();
    files.sort();
    files.reverse();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_level_reads_back_from_its_name() {
        for level in [
            Level::Off,
            Level::Normal,
            Level::Detailed,
            Level::Everything,
        ] {
            // Every one is here, or this does not build.
            match level {
                Level::Off | Level::Normal | Level::Detailed | Level::Everything => {}
            }
            assert_eq!(Level::from_name(level.name()), level);
        }
    }

    #[test]
    fn everything_is_for_one_session() {
        assert_eq!(Level::from_name("everything"), Level::Everything);
        assert_eq!(
            Level::from_name(Level::Everything.name()),
            Level::Everything
        );
        assert_eq!(Level::Everything.at_start(), Level::Normal);
        assert_eq!(Level::Detailed.at_start(), Level::Detailed);
        assert_eq!(Level::Off.at_start(), Level::Off);
        for level in [
            Level::Off,
            Level::Normal,
            Level::Detailed,
            Level::Everything,
        ] {
            assert_eq!(Level::from_number(level as u8), level);
            assert!(filter(level.filter()).is_some());
        }
    }

    #[test]
    fn message_carrying_libraries_stay_quiet_at_any_level() {
        let all = filter("trace").unwrap().to_string();
        for library in QUIET {
            assert!(all.contains(&format!("{library}=info")), "{all}");
        }
        assert_eq!(span_id().len(), 4);
    }
}
