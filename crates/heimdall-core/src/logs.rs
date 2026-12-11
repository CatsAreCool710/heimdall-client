//! The app's diagnostic log: a file per day in the app's data folder, kept
//! for a week, for finding out what went wrong.
//!
//! It never holds keys, passwords, audio or what was said; at the detailed
//! level it does name conversations and contacts, so it stays on this
//! computer unless you send it to someone. The level is picked in the app
//! (Settings, Diagnostics) and can change while it runs; the `HEIMDALL_LOG`
//! environment variable, a filter such as `debug`, wins over it.

use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Registry, reload};

/// How much goes in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Off,
    /// Connections, problems and warnings.
    Normal,
    /// Also every talk turn, room and key change: for bug reports.
    Detailed,
}

impl Level {
    /// As kept in the app's settings.
    pub fn name(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Normal => "normal",
            Level::Detailed => "detailed",
        }
    }

    pub fn from_name(name: &str) -> Level {
        match name {
            "off" => Level::Off,
            "detailed" => Level::Detailed,
            _ => Level::Normal,
        }
    }

    fn filter(self) -> &'static str {
        match self {
            Level::Off => "off",
            Level::Normal => "warn,heimdall_core=info,heimdall_gui=info,heimdall_e2ee=info",
            Level::Detailed => "info,heimdall_core=debug,heimdall_gui=debug,heimdall_e2ee=debug",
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
    let (filter, from_env) = match std::env::var("HEIMDALL_LOG")
        .ok()
        .and_then(|f| EnvFilter::try_new(f).ok())
    {
        Some(f) => (f, true),
        None => (EnvFilter::new(level.filter()), false),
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
            version = env!("CARGO_PKG_VERSION"),
            os = std::env::consts::OS,
            "Heimdall started"
        );
    }
}

/// The level picked in the app.
pub fn level() -> Level {
    match LEVEL.load(Ordering::Relaxed) {
        0 => Level::Off,
        2 => Level::Detailed,
        _ => Level::Normal,
    }
}

/// Changes the level at once.
pub fn set_level(level: Level) {
    LEVEL.store(level as u8, Ordering::Relaxed);
    if FROM_ENV.load(Ordering::Relaxed) == 1 {
        return;
    }
    if let Some(handle) = HANDLE.get() {
        let _ = handle.reload(EnvFilter::new(level.filter()));
    }
    tracing::info!(level = level.name(), "log level changed");
}
