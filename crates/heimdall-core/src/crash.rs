//! What a panic leaves behind, and telling the person the next time.
//!
//! Without this a panic is printed to standard error, which the desktop
//! app on Windows does not have: the app vanishes and nothing says why.
//! The hook writes the panic's message, where in the code it happened and
//! a backtrace to the log, and to `crash-DATE-TIME.txt` in the log folder.
//! The file is written at once by the panicking thread: the log's own
//! writer works in the background and may not get to it.
//!
//! Crash files hold the panic's text and code locations, nothing else: no
//! address, key, message or login.
//!
//! On its next start the app asks [`unseen`] once, and says that Heimdall
//! closed unexpectedly if a crash file is newer than the last one it told
//! of.

use std::backtrace::Backtrace;
use std::io::Write;
use std::path::{Path, PathBuf};

/// What the apps say on the start after a crash. The desktop app adds a
/// button to open the folder; the terminal apps add the folder's path.
pub const NOTICE: &str =
    "Heimdall closed unexpectedly last time. A crash report is in the log folder.";

/// Crash files kept; older ones are deleted when a new one is noticed.
const KEEP: usize = 10;

/// In the log folder: the name of the newest crash file already told of.
const SEEN: &str = "crash-seen.txt";

/// Where the hook writes crash files, once it is set.
static HOOK_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Sets the panic hook for `program` (its name goes in the report). Crash
/// files go to the log folder ([`crate::logs::dir`]). The hook that was
/// there before still runs after: the standard one prints to standard
/// error.
pub fn install(program: &'static str) {
    install_in(program, crate::logs::dir());
}

fn install_in(program: &'static str, dir: Option<PathBuf>) {
    if let Some(dir) = &dir {
        let _ = HOOK_DIR.set(dir.clone());
    }
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let report = report(program, info);
        tracing::error!("panic: {report}");
        if let Some(dir) = &dir {
            match write(dir, &report) {
                Ok(path) => tracing::error!("crash report written to {}", path.display()),
                Err(e) => tracing::error!("could not write a crash report: {e}"),
            }
        }
        before(info);
    }));
}

/// The panic as text: the message, where, on which thread, the program
/// and version, and a backtrace.
fn report(program: &str, info: &std::panic::PanicHookInfo<'_>) -> String {
    let message = info
        .payload()
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| info.payload().downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a panic without a message".into());
    let place = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "an unknown place".into());
    let thread = std::thread::current();
    format!(
        "{message}\nat {place}\nthread: {}\n{program} {} on {} {}\n\nbacktrace:\n{}",
        thread.name().unwrap_or("unnamed"),
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        Backtrace::force_capture()
    )
}

/// Writes `report` to a new crash file in `dir`, and waits for it to be
/// on disk.
fn write(dir: &Path, report: &str) -> std::io::Result<PathBuf> {
    crate::links::create_private_dir(dir)?;
    let stamp = jiff::Timestamp::now()
        .to_zoned_datetime(jiff::tz::TimeZone::system())
        .strftime("%Y-%m-%d-%H%M%S")
        .to_string();
    // Two panics in one second: the later one gets a number.
    let mut n = 0;
    loop {
        let name = match n {
            0 => format!("crash-{stamp}.txt"),
            n => format!("crash-{stamp}-{n}.txt"),
        };
        let path = dir.join(name);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                file.write_all(report.as_bytes())?;
                file.sync_all()?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
            Err(e) => return Err(e),
        }
    }
}

/// The crash files in `dir`, oldest first: their names carry the time.
pub fn files_in(dir: &Path) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("crash-") && n.ends_with(".txt") && n != SEEN)
        })
        .collect();
    files.sort();
    files
}

/// The newest crash file, if the person has not been told of it yet; it
/// then counts as told. Call once at the start, and say [`NOTICE`] if it
/// gives one. Also deletes all but the newest few crash files.
pub fn unseen() -> Option<PathBuf> {
    unseen_in(&crate::logs::dir()?)
}

fn unseen_in(dir: &Path) -> Option<PathBuf> {
    let files = files_in(dir);
    let newest = files.last()?.clone();
    for old in files.iter().rev().skip(KEEP) {
        let _ = std::fs::remove_file(old);
    }
    let name = newest.file_name()?.to_str()?.to_string();
    let seen = std::fs::read_to_string(dir.join(SEEN)).unwrap_or_default();
    if seen.trim() >= name.as_str() {
        return None;
    }
    // Told once, even if this cannot be written down.
    let _ = crate::links::write_private(&dir.join(SEEN), &name);
    Some(newest)
}

/// Counts every crash file there is as told of. For a panic the app
/// lived through and has said so already, such as one in the engine that
/// it recovered from: the next start has nothing to tell. Only where
/// [`install`] set the hook: without it there are no crash files.
pub fn mark_seen() {
    if let Some(dir) = HOOK_DIR.get() {
        mark_seen_in(dir);
    }
}

fn mark_seen_in(dir: &Path) {
    if let Some(name) = files_in(dir)
        .last()
        .and_then(|newest| newest.file_name()?.to_str().map(str::to_string))
    {
        let _ = crate::links::write_private(&dir.join(SEEN), &name);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One test only sets the hook: it is the whole program's.
    #[test]
    fn a_panic_writes_a_crash_file_and_the_next_start_is_told_once() {
        let dir = tempfile::tempdir().unwrap();
        let logs = dir.path().join("logs");
        assert_eq!(unseen_in(&logs), None);
        install_in("heimdall-test", Some(logs.clone()));
        let panicked = std::thread::Builder::new()
            .name("crash-test".into())
            .spawn(|| panic!("a deliberate panic, for the test"))
            .unwrap()
            .join();
        let _ = std::panic::take_hook();
        assert!(panicked.is_err());

        // Another test that panics on purpose meanwhile leaves one too.
        let files = files_in(&logs);
        let text = files
            .iter()
            .map(|file| std::fs::read_to_string(file).unwrap())
            .find(|text| text.starts_with("a deliberate panic, for the test\nat "))
            .unwrap_or_else(|| panic!("no crash file for the panic among {files:?}"));
        assert!(text.contains("crash.rs"), "{text}");
        assert!(text.contains("thread: crash-test"), "{text}");
        assert!(text.contains("heimdall-test "), "{text}");
        assert!(text.contains("backtrace:"), "{text}");

        // Told of once; not again until there is a newer one.
        assert_eq!(unseen_in(&logs), files.last().cloned());
        assert_eq!(unseen_in(&logs), None);
        let newer = logs.join("crash-9999-01-01-000000.txt");
        std::fs::write(&newer, "later").unwrap();
        assert_eq!(unseen_in(&logs), Some(newer));
        assert_eq!(unseen_in(&logs), None);

        // One the app lived through and said at the time: not told again.
        std::fs::write(logs.join("crash-9999-01-02-000000.txt"), "recovered").unwrap();
        mark_seen_in(&logs);
        assert_eq!(unseen_in(&logs), None);
    }

    #[test]
    fn only_the_newest_crash_files_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..KEEP + 3 {
            std::fs::write(
                dir.path().join(format!("crash-2026-01-01-0000{n:02}.txt")),
                "x",
            )
            .unwrap();
        }
        std::fs::write(dir.path().join("heimdall.2026-01-01.log"), "log").unwrap();
        assert!(unseen_in(dir.path()).is_some());
        let left = files_in(dir.path());
        assert_eq!(left.len(), KEEP);
        assert!(left[0].ends_with("crash-2026-01-01-000003.txt"));
        assert!(dir.path().join("heimdall.2026-01-01.log").exists());
    }
}
