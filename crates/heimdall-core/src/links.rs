//! Staying logged in, and opening `heimdall://` login links.
//!
//! A device token from the server is kept in the system's credential store
//! (Windows Credential Manager, the Secret Service on Linux, the Keychain on
//! macOS), never in a plain settings file.
//!
//! `heimdall://login?...` links from the account web page open this app:
//! it registers itself for the scheme for the current user only.

const SERVICE: &str = "Heimdall";

/// The saved login token for an address, if there is one.
pub fn saved_token(address: &str) -> Option<String> {
    keyring::Entry::new(SERVICE, &address.to_lowercase())
        .ok()?
        .get_password()
        .ok()
}

/// Saves a device token for an address. Returns why it could not.
pub fn save_token(address: &str, token: &str) -> Result<(), String> {
    keyring::Entry::new(SERVICE, &address.to_lowercase())
        .and_then(|e| e.set_password(token))
        .map_err(|e| e.to_string())
}

pub fn forget_token(address: &str) {
    if let Ok(entry) = keyring::Entry::new(SERVICE, &address.to_lowercase()) {
        let _ = entry.delete_credential();
    }
}

/// Where this computer keeps an account's encryption keys: a small
/// database in the app's data folder (`%APPDATA%\Heimdall\keys` on
/// Windows, `~/.local/share/heimdall/keys` on Linux). `None` if there is no
/// such folder; keys then last one session.
pub fn key_store(address: &str) -> Option<std::path::PathBuf> {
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
    if name.is_empty() {
        return None;
    }
    Some(data_dir()?.join("keys").join(format!("{name}.db")))
}

pub fn data_dir() -> Option<std::path::PathBuf> {
    use std::path::PathBuf;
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
