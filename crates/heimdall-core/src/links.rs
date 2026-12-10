//! Staying logged in, and opening `heimdall://` login links.
//!
//! A device token from the server is kept in the system's credential store
//! (Windows Credential Manager, the Secret Service on Linux, the Keychain on
//! macOS), never in a plain settings file.
//!
//! `heimdall://login?...` links from the account web page open this app:
//! it registers itself for the scheme for the current user only.
//!
//! The portable copy (a `portable.txt` file next to the program) keeps
//! everything in a `data` folder beside it instead: settings, keys, logs and
//! the login token, which is then a file there rather than in the
//! credential store. It writes nothing to the registry, so login links do
//! not open it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const SERVICE: &str = "Heimdall";

/// The file that makes a copy portable, next to the program.
pub const PORTABLE_MARKER: &str = "portable.txt";

/// The data folder of a portable copy whose program is in `program_dir`:
/// `data` beside it, when the marker file is there.
pub fn portable_data_in(program_dir: &Path) -> Option<PathBuf> {
    program_dir
        .join(PORTABLE_MARKER)
        .is_file()
        .then(|| program_dir.join("data"))
}

/// This copy's portable data folder, or `None` when it is installed.
pub fn portable_dir() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        portable_data_in(exe.parent()?)
    })
    .as_deref()
}

/// A name safe to use as a file name, from an address.
fn file_name(address: &str) -> Option<String> {
    let name: String = address
        .trim()
        .to_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || "@.-_".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect();
    // Not empty, and not `.` or `..`.
    (!name.chars().all(|c| c == '.')).then_some(name)
}

/// Where a portable copy keeps an address's login token.
fn token_file(data: &Path, address: &str) -> Option<PathBuf> {
    Some(data.join("tokens").join(file_name(address)?))
}

/// The saved login token for an address, if there is one.
pub fn saved_token(address: &str) -> Option<String> {
    if let Some(data) = portable_dir() {
        let token = std::fs::read_to_string(token_file(data, address)?).ok()?;
        return Some(token.trim().to_string()).filter(|t| !t.is_empty());
    }
    keyring::Entry::new(SERVICE, &address.to_lowercase())
        .ok()?
        .get_password()
        .ok()
}

/// Saves a device token for an address. Returns why it could not.
pub fn save_token(address: &str, token: &str) -> Result<(), String> {
    if let Some(data) = portable_dir() {
        let file = token_file(data, address).ok_or("no address")?;
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        return std::fs::write(file, token).map_err(|e| e.to_string());
    }
    keyring::Entry::new(SERVICE, &address.to_lowercase())
        .and_then(|e| e.set_password(token))
        .map_err(|e| e.to_string())
}

pub fn forget_token(address: &str) {
    if let Some(data) = portable_dir() {
        if let Some(file) = token_file(data, address) {
            let _ = std::fs::remove_file(file);
        }
        return;
    }
    if let Ok(entry) = keyring::Entry::new(SERVICE, &address.to_lowercase()) {
        let _ = entry.delete_credential();
    }
}

/// Where this computer keeps an account's encryption keys: a small
/// database in the app's data folder (`%APPDATA%\Heimdall\keys` on
/// Windows, `~/.local/share/heimdall/keys` on Linux). `None` if there is no
/// such folder; keys then last one session.
pub fn key_store(address: &str) -> Option<PathBuf> {
    let name = file_name(address)?;
    Some(data_dir()?.join("keys").join(format!("{name}.db")))
}

/// The app's data folder: beside the program for a portable copy, else the
/// user's (`%APPDATA%\Heimdall`, `~/.local/share/heimdall`).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = portable_dir() {
        return Some(dir.to_path_buf());
    }
    if cfg!(windows) {
        std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("Heimdall"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local").join("share"))
            })
            .map(|d| d.join("heimdall"))
    }
}

/// A name for this device on the account page: the computer's name.
pub fn device_label() -> String {
    let host = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .ok()
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|h| h.trim().to_string())
        })
        .filter(|h| !h.is_empty());
    match host {
        Some(host) => format!("Heimdall on {host}"),
        None => "Heimdall desktop".to_string(),
    }
}

/// Makes `heimdall://` links open this program, for the current user.
/// Cheap to call on every start; only writes when something changed.
pub fn register_scheme() -> Result<(), String> {
    if portable_dir().is_some() {
        // A portable copy leaves the registry alone.
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    platform::register(&exe.to_string_lossy())
}

#[cfg(windows)]
mod platform {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;

    pub fn register(exe: &str) -> Result<(), String> {
        let command = format!("\"{exe}\" \"%1\"");
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let path = r"Software\Classes\heimdall";
        if let Ok(existing) = hkcu.open_subkey(format!(r"{path}\shell\open\command"))
            && existing.get_value::<String, _>("").ok().as_deref() == Some(command.as_str())
        {
            return Ok(());
        }
        let (key, _) = hkcu.create_subkey(path).map_err(|e| e.to_string())?;
        key.set_value("", &"URL:Heimdall login link")
            .map_err(|e| e.to_string())?;
        key.set_value("URL Protocol", &"")
            .map_err(|e| e.to_string())?;
        let (cmd, _) = key
            .create_subkey(r"shell\open\command")
            .map_err(|e| e.to_string())?;
        cmd.set_value("", &command).map_err(|e| e.to_string())
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
mod platform {
    pub fn register(exe: &str) -> Result<(), String> {
        let home = std::env::var("HOME").map_err(|_| "no home folder".to_string())?;
        let data =
            std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{home}/.local/share"));
        let dir = format!("{data}/applications");
        let file = format!("{dir}/heimdall-links.desktop");
        let exec = exe.replace('\\', "\\\\").replace(' ', "\\s");
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Heimdall\nComment=Push-to-talk\nExec={exec} %u\n\
             NoDisplay=true\nMimeType=x-scheme-handler/heimdall;\n"
        );
        if std::fs::read_to_string(&file).ok().as_deref() == Some(desktop.as_str()) {
            return Ok(());
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&file, desktop).map_err(|e| e.to_string())?;
        let _ = std::process::Command::new("xdg-mime")
            .args([
                "default",
                "heimdall-links.desktop",
                "x-scheme-handler/heimdall",
            ])
            .status();
        Ok(())
    }
}

#[cfg(target_os = "macos")]
mod platform {
    pub fn register(_exe: &str) -> Result<(), String> {
        // On macOS the scheme is declared in the app bundle's Info.plist.
        Ok(())
    }
}

/// Where the running app listens for links opened while it is running.
pub fn ipc_service() -> String {
    if cfg!(windows) {
        // A DDE service name on Windows.
        "HeimdallPushToTalk".to_string()
    } else {
        // A Unix socket only this user can reach.
        let dir = std::env::var("XDG_RUNTIME_DIR")
            .unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let user = std::env::var("USER").unwrap_or_default();
        format!("{dir}/heimdall-{user}.sock")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_only_with_the_marker() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(portable_data_in(dir.path()), None);
        std::fs::write(dir.path().join(PORTABLE_MARKER), "portable").unwrap();
        assert_eq!(portable_data_in(dir.path()), Some(dir.path().join("data")));
        // A folder by that name does not count.
        let other = tempfile::tempdir().unwrap();
        std::fs::create_dir(other.path().join(PORTABLE_MARKER)).unwrap();
        assert_eq!(portable_data_in(other.path()), None);
    }

    #[test]
    fn token_files_are_named_safely() {
        let data = Path::new("data");
        assert_eq!(
            token_file(data, " Kim@Example.org "),
            Some(data.join("tokens").join("kim@example.org"))
        );
        assert_eq!(
            token_file(data, "../x\\y"),
            Some(data.join("tokens").join(".._x_y"))
        );
        assert_eq!(token_file(data, "  "), None);
        assert_eq!(token_file(data, ".."), None);
    }
}
