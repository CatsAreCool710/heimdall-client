//! The diagnostic report: one zip file to attach to a bug report.
//!
//! It is written only when the person asks for it, to the place they
//! choose, and nothing ever sends it anywhere. It holds:
//!
//! - `report.txt`: the program and its version, the operating system,
//!   this computer's settings that are not secret (never the address, the
//!   server, a display name or a status message), and the log level;
//! - the last two log files;
//! - the newest crash report, if there is one.
//!
//! The log holds no keys, passwords, logins, audio or messages; at the
//! detailed level and above it does name conversations and contacts,
//! which `report.txt` says, so the person can decide whom to send it to.

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::Context;
use zip::write::SimpleFileOptions;

/// Log files that go in a report: the newest ones.
const LOG_FILES: usize = 2;

/// Writes the report to `file`. `settings` are name and value pairs,
/// already free of anything secret or personal. Gives what to say.
pub fn write(file: &Path, program: &str, settings: &[(String, String)]) -> anyhow::Result<String> {
    let logs = crate::logs::files();
    let crashes = crate::logs::dir()
        .map(|dir| crate::crash::files_in(&dir))
        .unwrap_or_default();
    write_from(
        file,
        program,
        settings,
        &logs[..logs.len().min(LOG_FILES)],
        crashes.last(),
    )?;
    Ok(format!(
        "Diagnostic report saved to {}. Nothing was sent anywhere: attach the file yourself if you report a bug.",
        file.display()
    ))
}

/// The text of `report.txt`.
fn summary(program: &str, settings: &[(String, String)], attached: &[String]) -> String {
    let mut text = format!(
        "Heimdall diagnostic report\n\n{program} {}\nOperating system: {} ({})\nLog level: {}\n\n",
        crate::BUILD_INFO,
        std::env::consts::OS,
        std::env::consts::ARCH,
        crate::logs::level().name(),
    );
    text.push_str("Settings on this computer:\n");
    for (name, value) in settings {
        text.push_str(&format!("  {name} = {value}\n"));
    }
    text.push_str("\nFiles in this report:\n");
    for name in attached {
        text.push_str(&format!("  {name}\n"));
    }
    if attached.is_empty() {
        text.push_str("  none: the diagnostic log is off, or nothing was logged yet\n");
    }
    text.push_str(
        "\nThe log never holds keys, passwords, logins, audio or messages. At the detailed level and above it names conversations and contacts: read it before sending it to someone you would not tell those.\n",
    );
    text
}

fn write_from(
    file: &Path,
    program: &str,
    settings: &[(String, String)],
    logs: &[PathBuf],
    crash: Option<&PathBuf>,
) -> anyhow::Result<()> {
    let name_of = |path: &PathBuf| {
        path.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let attached: Vec<&PathBuf> = logs.iter().chain(crash).collect();
    let names: Vec<String> = attached.iter().map(|p| name_of(p)).collect();

    let out = std::fs::File::create(file)
        .with_context(|| format!("Could not write {}", file.display()))?;
    let mut zip = zip::ZipWriter::new(out);
    let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("report.txt", options)?;
    zip.write_all(summary(program, settings, &names).as_bytes())?;
    for (path, name) in attached.iter().zip(&names) {
        // A log being written to is read as far as it has got.
        let Ok(contents) = std::fs::read(path) else {
            continue;
        };
        zip.start_file(name.as_str(), options)?;
        zip.write_all(&contents)?;
    }
    zip.finish()?.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn the_report_holds_the_summary_and_the_files_given() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("heimdall.2026-01-02.log");
        std::fs::write(&log, "a line of the log\n").unwrap();
        let older = dir.path().join("heimdall.2026-01-01.log");
        std::fs::write(&older, "an older line\n").unwrap();
        let crash = dir.path().join("crash-2026-01-02-101500.txt");
        std::fs::write(&crash, "a panic\n").unwrap();
        let file = dir.path().join("report.zip");
        write_from(
            &file,
            "heimdall-test",
            &[("say-listeners".into(), "on".into())],
            &[log, older],
            Some(&crash),
        )
        .unwrap();

        let mut zip = zip::ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
        let mut names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "crash-2026-01-02-101500.txt",
                "heimdall.2026-01-01.log",
                "heimdall.2026-01-02.log",
                "report.txt"
            ]
        );
        let mut text = String::new();
        zip.by_name("report.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains(&format!("heimdall-test {}", crate::BUILD_INFO)));
        assert!(text.contains(", commit "), "{text}");
        assert!(text.contains("Operating system: "), "{text}");
        assert!(text.contains("say-listeners = on"), "{text}");
        assert!(text.contains("heimdall.2026-01-02.log"), "{text}");
        let mut line = String::new();
        zip.by_name("heimdall.2026-01-02.log")
            .unwrap()
            .read_to_string(&mut line)
            .unwrap();
        assert_eq!(line, "a line of the log\n");
    }

    #[test]
    fn a_report_without_logs_says_so() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("report.zip");
        write_from(&file, "heimdall-test", &[], &[], None).unwrap();
        let mut zip = zip::ZipArchive::new(std::fs::File::open(&file).unwrap()).unwrap();
        assert_eq!(zip.len(), 1);
        let mut text = String::new();
        zip.by_name("report.txt")
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert!(text.contains("none: the diagnostic log is off"), "{text}");
    }
}
