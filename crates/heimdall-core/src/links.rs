//! Staying logged in, and opening `heimdall://` links: login links,
//! server invitations and channel links ([`parse_link`]).
//!
//! A device token from the server is kept in the system's credential store
//! (Windows Credential Manager, the Secret Service on Linux, the Keychain on
//! macOS), never in a plain settings file.
//!
//! `heimdall://login?...` links from the account web page open this app:
//! it registers itself for the scheme for the current user only.
//!
//! A portable copy (one with a `data` folder next to the program) keeps
//! everything in that folder instead: settings, keys, logs and
//! the login token, which is then a file there rather than in the
//! credential store. It writes nothing to the registry, so login links do
//! not open it.
//!
//! On Android there is no credential store Rust can reach: the app hands
//! one in ([`use_key_safe`]), with the folder the system gives it
//! ([`use_data_dir`]).

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use crate::secret::Hidden;

// The name of the system credential store's entries (none on Android).
#[cfg_attr(target_os = "android", allow(dead_code))]
const SERVICE: &str = "Heimdall";

/// The folder beside the program that makes a copy portable, and holds
/// all it keeps. The installer never makes one.
pub const PORTABLE_FOLDER: &str = "data";

/// The data folder of a portable copy whose program is in `program_dir`:
/// its `data` folder, when there is one.
pub fn portable_data_in(program_dir: &Path) -> Option<PathBuf> {
    let data = program_dir.join(PORTABLE_FOLDER);
    data.is_dir().then_some(data)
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

/// A credential store an app provides itself, used in place of the
/// system's: on Android, secrets sealed with a key in the Android Keystore.
/// Entries are named as in the system's store, without the service name.
pub trait KeySafe: Send + Sync {
    /// The entry's value, or `None` if there is no such entry.
    fn get(&self, name: &str) -> Result<Option<String>, String>;
    fn set(&self, name: &str, value: &str) -> Result<(), String>;
    /// Deleting an entry that is not there is not an error.
    fn delete(&self, name: &str) -> Result<(), String>;
}

static KEY_SAFE: OnceLock<Arc<dyn KeySafe>> = OnceLock::new();

/// Keeps login tokens and key store keys in `safe` from now on, instead of
/// the system's credential store. Once per process, before any login;
/// later calls are ignored.
pub fn use_key_safe(safe: Arc<dyn KeySafe>) {
    let _ = KEY_SAFE.set(safe);
}

static APP_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Uses `dir` as the app's data folder, for systems that give each app its
/// own (Android). Once per process, before anything is kept; later calls
/// are ignored. A portable copy's folder still comes first.
pub fn use_data_dir(dir: PathBuf) {
    let _ = APP_DATA_DIR.set(dir);
}

/// Why the credential store gave nothing.
#[derive(Debug)]
enum StoreError {
    /// It works, and has no such entry.
    NoEntry,
    /// There is no store to use, or it is out of reach.
    NoStore(String),
    /// There is an entry, but it would not open.
    Broken(String),
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            StoreError::NoEntry => f.write_str("no such entry"),
            StoreError::NoStore(e) | StoreError::Broken(e) => f.write_str(e),
        }
    }
}

#[cfg(not(target_os = "android"))]
impl From<keyring::Error> for StoreError {
    fn from(e: keyring::Error) -> Self {
        match e {
            keyring::Error::NoEntry => StoreError::NoEntry,
            keyring::Error::NoDefaultStore
            | keyring::Error::PlatformFailure(_)
            | keyring::Error::NoStorageAccess(_) => StoreError::NoStore(e.to_string()),
            e => StoreError::Broken(e.to_string()),
        }
    }
}

/// Reads an entry of the credential store.
fn store_get(name: &str) -> Result<String, StoreError> {
    if let Some(safe) = KEY_SAFE.get() {
        return safe
            .get(name)
            .map_err(StoreError::Broken)?
            .ok_or(StoreError::NoEntry);
    }
    #[cfg(not(target_os = "android"))]
    {
        Ok(keyring::Entry::new(SERVICE, name).and_then(|e| e.get_password())?)
    }
    #[cfg(target_os = "android")]
    {
        Err(StoreError::NoStore("no credential store".into()))
    }
}

/// Writes an entry. An error from the system's store means there is none
/// to use, so the caller keeps the value in a file; an app's own store
/// ([`use_key_safe`]) is the only place it keeps secrets.
fn store_set(name: &str, value: &str) -> Result<(), StoreError> {
    if let Some(safe) = KEY_SAFE.get() {
        return safe.set(name, value).map_err(StoreError::Broken);
    }
    #[cfg(not(target_os = "android"))]
    {
        keyring::Entry::new(SERVICE, name)
            .and_then(|e| e.set_password(value))
            .map_err(|e| StoreError::NoStore(e.to_string()))
    }
    #[cfg(target_os = "android")]
    {
        let _ = value;
        Err(StoreError::NoStore("no credential store".into()))
    }
}

fn store_delete(name: &str) {
    if let Some(safe) = KEY_SAFE.get() {
        if let Err(e) = safe.delete(name) {
            tracing::warn!("could not delete a saved secret: {e}");
        }
        #[cfg(not(target_os = "android"))]
        return;
    }
    #[cfg(not(target_os = "android"))]
    if let Ok(entry) = keyring::Entry::new(SERVICE, name) {
        let _ = entry.delete_credential();
    }
}

/// The characters an address keeps in a file name: letters, digits and
/// `@ . - _`. Others are percent-encoded, so two addresses never share a
/// file.
const FILE_NAME_KEEPS: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC
    .remove(b'@')
    .remove(b'.')
    .remove(b'-')
    .remove(b'_');

/// A name safe to use as a file name, from an address: in lower case, as
/// addresses are the same in any case.
fn file_name(address: &str) -> Option<String> {
    let lower = address.trim().to_lowercase();
    let name = percent_encoding::utf8_percent_encode(&lower, FILE_NAME_KEEPS).to_string();
    // Not empty, and not `.` or `..`.
    (!name.chars().all(|c| c == '.')).then_some(name)
}

/// Where a portable copy keeps an address's login token.
fn token_file(data: &Path, address: &str) -> Option<PathBuf> {
    Some(data.join("tokens").join(file_name(address)?))
}

/// Where a login token is kept as a file: in a portable copy's data
/// folder, or where there is no credential store to keep it, as on a
/// computer without a desktop (a server, a Raspberry Pi, over SSH).
fn token_folder() -> Option<PathBuf> {
    portable_dir().map(Path::to_path_buf).or_else(data_dir)
}

fn read_token(data: &Path, address: &str) -> Option<String> {
    let token = std::fs::read_to_string(token_file(data, address)?).ok()?;
    Some(token.trim().to_string()).filter(|t| !t.is_empty())
}

/// The saved login token for an address, if there is one.
pub fn saved_token(address: &str) -> Option<Hidden> {
    saved_token_text(address).map(Hidden::new)
}

fn saved_token_text(address: &str) -> Option<String> {
    if let Some(data) = portable_dir() {
        return read_token(data, address);
    }
    match store_get(&address.to_lowercase()) {
        Ok(token) => {
            // A file left from when the credential store did not work is
            // out of date now.
            remove_token_file(address);
            Some(token)
        }
        Err(e) if file_fallback(&e) => read_token(&data_dir()?, address),
        // There is an entry, but it would not open: a file would be an
        // older login, not this one.
        Err(e) => {
            tracing::warn!("the saved login would not open: {e}");
            None
        }
    }
}

/// Whether, after the credential store answered `e`, a token file may be
/// the login: when the store has no entry, or there is no store to use.
fn file_fallback(e: &StoreError) -> bool {
    matches!(e, StoreError::NoEntry | StoreError::NoStore(_))
}

/// Deletes an address's token file outside a portable copy, if any.
fn remove_token_file(address: &str) {
    if let Some(file) = data_dir().and_then(|d| token_file(&d, address))
        && file.exists()
    {
        let _ = std::fs::remove_file(file);
    }
}

/// Saves a device token for an address: in the credential store, or if
/// there is none, in a file only this user can read. Returns why it could
/// not.
pub fn save_token(address: &str, token: &Hidden) -> Result<(), String> {
    let token = token.expose();
    if portable_dir().is_none() {
        match store_set(&address.to_lowercase(), token) {
            Ok(()) => {
                // Only the credential store keeps it from now on.
                remove_token_file(address);
                return Ok(());
            }
            Err(StoreError::NoStore(e)) => {
                tracing::info!("no credential store ({e}); keeping the login in a file")
            }
            Err(e) => return Err(format!("could not keep the login: {e}")),
        }
    }
    let data = token_folder().ok_or("no data folder")?;
    let file = token_file(&data, address).ok_or("no address")?;
    create_private_dir(&data).map_err(|e| e.to_string())?;
    write_private(&file, token).map_err(|e| e.to_string())
}

/// Keeps the device tokens the engine hands out ([`Event::DeviceToken`]),
/// as every app does: one that comes while logging in (or from a browser
/// login, [`Tokens::pending`]) is saved once [`Event::Connected`] says the
/// address; one that comes later, with a changed password, replaces the
/// saved one, if this computer keeps one; and a login saved here that the
/// server turns down for good is forgotten. The engine only hands out
/// tokens for a login the person asked to keep.
///
/// [`Event::DeviceToken`]: crate::engine::Event::DeviceToken
/// [`Event::Connected`]: crate::engine::Event::Connected
#[derive(Debug, Default)]
pub struct Tokens {
    /// The address a saved token logged in with, to forget if refused.
    pub saved_login: Option<String>,
    /// A token waiting for the address it is kept under.
    pub pending: Option<Hidden>,
    /// The address to keep tokens under, if not the one the server says
    /// when connected: as typed, for the terminals.
    pub keep_as: Option<String>,
    /// The address tokens are kept under, once connected.
    address: Option<String>,
}

/// A token that could not be saved: why, and whether it came with a new
/// password. Shown, it reads as the terminals say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotSaved {
    pub new_password: bool,
    pub why: String,
}

impl std::fmt::Display for NotSaved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.new_password {
            write!(
                f,
                "Could not keep the new login on this computer, so you will need your new password next time: {}.",
                self.why
            )
        } else {
            write!(
                f,
                "Could not keep the login on this computer, so you will need your password next time: {}.",
                self.why
            )
        }
    }
}

impl Tokens {
    /// For a login made with the token saved for `saved_login`, if any;
    /// with a token waiting to be kept (`pending`), under `keep_as` if
    /// given.
    pub fn new(
        saved_login: Option<String>,
        pending: Option<Hidden>,
        keep_as: Option<String>,
    ) -> Self {
        Tokens {
            saved_login,
            pending,
            keep_as,
            address: None,
        }
    }

    /// Takes in one of the engine's events: `Some` when it saved a token,
    /// or could not.
    pub fn event(&mut self, event: &crate::engine::Event) -> Option<Result<(), NotSaved>> {
        use crate::engine::{Event, Refusal};
        match event {
            Event::DeviceToken(token) => match &self.address {
                Some(address) if saved_token(address).is_some() => {
                    Some(self.save(address.clone(), token, true))
                }
                Some(_) => None,
                None => {
                    self.pending = Some(token.clone());
                    None
                }
            },
            Event::Connected {
                address,
                resumed: false,
                ..
            } => {
                let address = self.keep_as.clone().unwrap_or_else(|| address.clone());
                self.address = Some(address.clone());
                let token = self.pending.take()?;
                Some(self.save(address, &token, false))
            }
            Event::LoginRefused(Refusal::Invalid) => {
                if let Some(address) = self.saved_login.take() {
                    forget_token(&address);
                }
                None
            }
            _ => None,
        }
    }

    fn save(
        &mut self,
        address: String,
        token: &Hidden,
        new_password: bool,
    ) -> Result<(), NotSaved> {
        save_token(&address, token).map_err(|why| NotSaved { new_password, why })?;
        self.saved_login = Some(address);
        Ok(())
    }
}

/// Makes a folder, and the folders above it, that only this user can open
/// (mode 0700 on Unix; on Windows the user's profile already is private).
pub fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        // One made earlier, or by hand, may be open to others.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(windows)]
    {
        std::fs::create_dir_all(dir)?;
        // A folder under the user's profile is theirs already; a portable
        // copy's, beside the program, takes what its folder allows, which
        // may be every user of the computer.
        crate::control::win::make_private(dir)
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::create_dir_all(dir)
    }
}

/// Writes a file only this user can read (mode 0600 on Unix), in a
/// private folder, all at once: through a temporary file renamed over it,
/// so a crash never leaves half a token.
pub fn write_private(file: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    let dir = file
        .parent()
        .ok_or_else(|| std::io::Error::other("no folder"))?;
    create_private_dir(dir)?;
    // Made only this user's (0600 on Unix), deleted if anything fails.
    let mut out = tempfile::NamedTempFile::new_in(dir)?;
    out.write_all(contents.as_bytes())?;
    out.as_file().sync_all()?;
    out.persist(file).map_err(|e| e.error)?;
    Ok(())
}

pub fn forget_token(address: &str) {
    if let Some(file) = token_folder().and_then(|d| token_file(&d, address)) {
        let _ = std::fs::remove_file(file);
    }
    if portable_dir().is_some() {
        return;
    }
    store_delete(&address.to_lowercase());
}

/// Where this computer keeps an account's encryption keys: a small
/// database in the app's data folder (`%APPDATA%\Heimdall\keys` on
/// Windows, `~/.local/share/heimdall/keys` on Linux). `None` if there is no
/// such folder; keys then last one session.
pub fn key_store(address: &str) -> Option<PathBuf> {
    let name = file_name(address)?;
    Some(data_dir()?.join("keys").join(format!("{name}.db")))
}

/// The key that encrypts an account's key store and history files on
/// this computer (SQLCipher): 32 random bytes, made the first time.
///
/// For a key store in the app's own data folder it is kept in the
/// system's credential store (Windows Credential Manager, the macOS
/// keychain, the Secret Service on Linux), so the files alone, in a backup
/// or on a disk taken out of the computer, cannot be read. Where there is
/// no credential store (a computer without a desktop), for a portable
/// copy, and for a key store kept anywhere else, the key is in a file
/// beside the key store that only this user can read. That keeps other
/// users of the computer out, and a copy of the database alone is
/// unreadable; someone who can read all of this user's files can read the
/// key too.
pub fn store_key(key_store: &Path) -> Result<zeroize::Zeroizing<[u8; 32]>, String> {
    let read = |text: &str| {
        heimdall_proto::from_b64(text.trim())
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
            .map(zeroize::Zeroizing::new)
            .ok_or_else(|| "the key kept for this device's key store is not a key".to_string())
    };
    let file = store_key_file(key_store);
    let mut entry = store_key_entry(key_store);
    if let Some(name) = &entry {
        match store_get(name) {
            Ok(text) => return read(&text),
            Err(StoreError::NoEntry) => {}
            Err(e) if file_fallback(&e) => entry = None,
            // There is a key, but it would not open: a new one would not
            // open the key store either.
            Err(e) => {
                return Err(format!(
                    "the key of this device's key store would not open: {e}"
                ));
            }
        }
    }
    if let Ok(text) = std::fs::read_to_string(&file) {
        return read(&text);
    }
    let key = zeroize::Zeroizing::new(heimdall_e2ee::RoomKey::random().to_bytes());
    let text = zeroize::Zeroizing::new(heimdall_proto::to_b64(&*key));
    if let Some(name) = &entry {
        match store_set(name, &text) {
            Ok(()) => return Ok(key),
            Err(StoreError::NoStore(e)) => {
                tracing::info!("no credential store ({e}); keeping the key store's key in a file")
            }
            Err(e) => return Err(format!("could not keep the key store's key: {e}")),
        }
    }
    write_private(&file, &text).map_err(|e| format!("could not keep the key store's key: {e}"))?;
    Ok(key)
}

/// Forgets a key store's key, as logging out for good does.
pub fn forget_store_key(key_store: &Path) {
    let _ = std::fs::remove_file(store_key_file(key_store));
    if let Some(name) = store_key_entry(key_store) {
        store_delete(&name);
    }
}

/// The file a key store's key is kept in when it is not in the
/// credential store: beside the key store.
fn store_key_file(key_store: &Path) -> PathBuf {
    let mut name = key_store.file_name().unwrap_or_default().to_os_string();
    name.push(".key");
    key_store.with_file_name(name)
}

/// The credential store entry for a key store's key: only for a key
/// store in the app's own data folder, and not for a portable copy.
fn store_key_entry(key_store: &Path) -> Option<String> {
    if portable_dir().is_some() {
        return None;
    }
    let dir = data_dir()?.join("keys");
    if key_store.parent() != Some(dir.as_path()) {
        return None;
    }
    Some(format!("key store {}", key_store.file_name()?.to_str()?))
}

/// The app's data folder: beside the program for a portable copy, else the
/// user's (`%APPDATA%\Heimdall`, `~/.local/share/heimdall`).
pub fn data_dir() -> Option<PathBuf> {
    if let Some(dir) = portable_dir() {
        return Some(dir.to_path_buf());
    }
    if let Some(dir) = APP_DATA_DIR.get() {
        return Some(dir.clone());
    }
    let name = if cfg!(windows) {
        "Heimdall"
    } else {
        "heimdall"
    };
    dirs::data_dir().map(|d| d.join(name))
}

/// A name for this device on the account page: the computer's name.
pub fn device_label() -> String {
    let host = gethostname::gethostname()
        .into_string()
        .ok()
        .map(|h| h.trim().to_string())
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
        key.set_value("", &"URL:Heimdall link")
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
        let exec = super::desktop_exec(exe);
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

/// A program path for the `Exec` line of a desktop entry: quoted, with
/// the characters the specification reserves escaped, so a path with
/// spaces or quotes in it still works.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
fn desktop_exec(exe: &str) -> String {
    let mut out = String::from("\"");
    for c in exe.chars() {
        match c {
            // Escaped for the quoting rule, and that backslash escaped
            // again for the string rule, which applies first.
            '"' | '`' | '$' => {
                out.push_str("\\\\");
                out.push(c);
            }
            '\\' => out.push_str("\\\\\\\\"),
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The name this copy of the app goes by, so a second one started finds
/// the first. A portable copy adds a short fingerprint of its data folder,
/// so it and an installed copy, or two portable ones, run side by side
/// without handing links to each other.
pub fn instance_name() -> String {
    instance_name_for(portable_dir())
}

fn instance_name_for(portable: Option<&Path>) -> String {
    const BASE: &str = "HeimdallPushToTalk";
    let Some(dir) = portable else {
        return BASE.to_string();
    };
    use sha2::{Digest, Sha256};
    let mut path = dir.to_string_lossy().into_owned();
    if cfg!(windows) {
        // The same folder, however it is spelled.
        path = path.to_lowercase();
    }
    let digest = Sha256::digest(path.as_bytes());
    let short = hex::encode(&digest[..4]);
    format!("{BASE}-{short}")
}

/// Where the running app listens for links opened while it is running.
pub fn ipc_service() -> String {
    let name = instance_name();
    if cfg!(windows) {
        // A DDE service name on Windows.
        name
    } else {
        // A Unix socket only this user can reach.
        let user = std::env::var("USER").unwrap_or_default();
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
            .or_else(|| private_temp_dir(&user))
            .or_else(data_dir)
            .unwrap_or_else(std::env::temp_dir);
        dir.join(format!("{name}.sock"))
            .to_string_lossy()
            .into_owned()
    }
}

/// Without a runtime folder: `heimdall-USER` in the temporary folder, made
/// only this user can open. `None` if one by that name is someone else's
/// or open to others.
#[cfg(unix)]
fn private_temp_dir(user: &str) -> Option<PathBuf> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
    let dir = std::env::temp_dir().join(format!("heimdall-{user}"));
    match std::fs::DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => return Some(dir),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    // Not a link, ours (the owner of our home folder), and closed to others.
    let meta = std::fs::symlink_metadata(&dir).ok()?;
    let home = std::fs::metadata(std::env::var_os("HOME")?).ok()?;
    let ours = meta.is_dir() && meta.uid() == home.uid() && meta.permissions().mode() & 0o077 == 0;
    ours.then_some(dir)
}

#[cfg(not(unix))]
fn private_temp_dir(_user: &str) -> Option<PathBuf> {
    None
}

/// Where a login link would connect, as people know it: the server's host
/// name, or the domain of the address when the link names no server and it
/// is found from there. Refuses links that would connect without
/// encryption to anything but this computer.
pub fn link_server_host(server: &str, address: &str) -> Result<String, String> {
    let server = server.trim();
    if server.is_empty() {
        let domain = heimdall_proto::split_address(address).1.unwrap_or("");
        return if domain.is_empty() {
            Err("The link names no server, and its address has no domain.".to_string())
        } else {
            Ok(domain.to_lowercase())
        };
    }
    let url =
        reqwest::Url::parse(server).map_err(|_| "The link's server is not a valid address.")?;
    let host = url
        .host_str()
        .filter(|h| !h.is_empty())
        .ok_or("The link's server has no host name.")?
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_lowercase();
    match url.scheme() {
        "wss" => Ok(host),
        "ws" if is_this_computer(&host) => Ok(host),
        "ws" => Err(format!(
            "The link would connect to {host} without encryption, so it was not used."
        )),
        _ => Err("The link's server is not a Heimdall server address.".to_string()),
    }
}

/// Any `heimdall://` link someone pastes or opens.
#[derive(Clone, PartialEq, Eq)]
pub enum HeimdallLink {
    /// Logs the app in, from the account web page: works like a password.
    Login(crate::engine::LoginLink),
    /// A server invitation: open the sign-up with it.
    Invite(heimdall_proto::InviteLink),
    /// A channel to add, once logged in.
    Channel(heimdall_proto::ChannelLink),
}

impl std::fmt::Debug for HeimdallLink {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Login and invitation links are secrets: only what they are for.
        match self {
            HeimdallLink::Login(l) => f
                .debug_struct("Login")
                .field("address", &l.address)
                .field("server", &l.server)
                .finish_non_exhaustive(),
            HeimdallLink::Invite(i) => f.debug_tuple("Invite").field(i).finish(),
            HeimdallLink::Channel(c) => f.debug_tuple("Channel").field(c).finish(),
        }
    }
}

impl HeimdallLink {
    /// What the link is, to say before acting on it: never its secret.
    pub fn describe(&self) -> String {
        match self {
            HeimdallLink::Login(l) => match link_server_host(&l.server, &l.address) {
                Ok(host) => format!("a login link for {} on {host}", l.address),
                Err(_) => format!("a login link for {}", l.address),
            },
            HeimdallLink::Invite(i) => format!("an invitation to sign up on {}", i.domain),
            HeimdallLink::Channel(c) if c.key.is_some() => {
                format!(
                    "a link to the invite-only channel {} on {}",
                    c.name, c.domain
                )
            }
            HeimdallLink::Channel(c) => format!("a link to the channel {} on {}", c.name, c.domain),
        }
    }
}

/// The `heimdall:` link in pasted text, as it comes from mail, chat or a
/// web page: the first word that is one, without the angle brackets,
/// quotes or punctuation around it.
fn link_in(text: &str) -> Option<&str> {
    text.split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| {
                matches!(
                    c,
                    '<' | '>' | '"' | '\'' | '(' | ')' | '[' | ']' | ',' | ';' | '.'
                )
            })
        })
        .find(|word| {
            word.get(..9)
                .is_some_and(|scheme| scheme.eq_ignore_ascii_case("heimdall:"))
        })
}

/// Reads any Heimdall link in pasted text: a login link, a server
/// invitation or a channel link. `None` if there is none, or it is not
/// one this version knows.
pub fn parse_link(text: &str) -> Option<HeimdallLink> {
    let link = link_in(text)?;
    // The scheme may come in capitals from some mail programs.
    let link = format!("heimdall:{}", &link[9..]);
    if let Some(login) = crate::engine::parse_login_link(&link) {
        return Some(HeimdallLink::Login(login));
    }
    if let Ok(invite) = link.parse() {
        return Some(HeimdallLink::Invite(invite));
    }
    link.parse().ok().map(HeimdallLink::Channel)
}

/// An invitation as typed or pasted into a sign-up's invitation field:
/// its link, or the code alone (spaces taken out). The link's server and
/// domain come with it, when it is one.
pub fn invite_code(text: &str) -> Option<(String, Option<heimdall_proto::InviteLink>)> {
    if let Some(HeimdallLink::Invite(link)) = parse_link(text) {
        return Some((link.code.clone(), Some(link)));
    }
    let code: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    heimdall_proto::valid_invite_code(&code).then_some((code, None))
}

/// Whether text holds a link that works like a password (a login link or
/// an invitation), which must not be shown, kept in a history or taken on
/// a command line, even one too broken to use.
pub fn holds_secret_link(text: &str) -> bool {
    // Anywhere in the text, in any case, with any slashes or none.
    let lower = text.to_ascii_lowercase();
    lower.match_indices("heimdall:").any(|(at, scheme)| {
        let rest = lower[at + scheme.len()..].trim_start_matches(['/', '\\']);
        rest.starts_with("login") || rest.starts_with("invite")
    }) || matches!(
        parse_link(text),
        Some(HeimdallLink::Login(_) | HeimdallLink::Invite(_))
    )
}

/// This computer: localhost, or a loopback address. Narrower than
/// [`crate::engine::is_local_host`], which also takes the local network
/// and .test names for a server typed in by hand.
fn is_this_computer(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_store_outside_the_data_folder_keeps_its_key_in_a_file_beside_it() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("kim.db");
        assert_eq!(store_key_entry(&store), None, "not in the credential store");
        let key = store_key(&store).unwrap();
        let file = store_key_file(&store);
        assert_eq!(file, dir.path().join("kim.db.key"));
        assert!(file.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&file).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        // The same key the next time, and another store has its own.
        assert_eq!(*store_key(&store).unwrap(), *key);
        assert_ne!(*store_key(&dir.path().join("sam.db")).unwrap(), *key);
        // Logging out for good deletes it; a damaged file is not replaced
        // by a new key, which would not open the key store.
        forget_store_key(&store);
        assert!(!file.exists());
        std::fs::write(&file, "not a key").unwrap();
        assert!(store_key(&store).is_err());
    }

    #[test]
    fn every_kind_of_link_is_read_from_pasted_text() {
        let login = "heimdall://login?address=kim%40example.org&server=wss%3A%2F%2Fptt.example.org%2Fws&token=abc";
        let invite = "heimdall://invite?domain=example.org&code=abcdefghijklmnopqrstuv";
        let channel = "heimdall://channel/example.org/Book%20club";
        for pasted in [
            login.to_string(),
            format!("  {login}\n"),
            format!("<{login}>"),
            format!("Here you go: <{login}>."),
            format!("\"{login}\""),
            login.replace("heimdall:", "HEIMDALL:"),
        ] {
            let Some(HeimdallLink::Login(l)) = parse_link(&pasted) else {
                panic!("{pasted}")
            };
            assert_eq!(
                (l.address.as_str(), l.token.expose()),
                ("kim@example.org", "abc")
            );
            assert!(holds_secret_link(&pasted));
        }
        let Some(HeimdallLink::Invite(i)) = parse_link(&format!("Join us! {invite}")) else {
            panic!()
        };
        assert_eq!(i.code, "abcdefghijklmnopqrstuv");
        assert!(holds_secret_link(invite));
        let found = parse_link(&format!("({channel})")).unwrap();
        let HeimdallLink::Channel(c) = &found else {
            panic!()
        };
        assert_eq!(c.name, "Book club");
        assert!(!holds_secret_link(channel));
        assert_eq!(
            found.describe(),
            "a link to the channel Book club on example.org"
        );
        // What a link says of itself never holds its secret.
        let login = parse_link(login).unwrap();
        assert_eq!(
            login.describe(),
            "a login link for kim@example.org on ptt.example.org"
        );
        assert!(!format!("{login:?}").contains("abc\""));
        assert!(!format!("{:?}", parse_link(invite).unwrap()).contains("abcdefghij"));

        for garbage in [
            "",
            "hello there",
            "https://example.org/account",
            "heimdall:",
            "heimdall://",
            "heimdall://nothing?x=1",
            "heimdall://login?address=kim%40example.org",
            "heimdall://invite?domain=example.org&code=short",
            "heimdall://channel/example.org",
            "heimdall\u{fffd}://login",
            "\u{1f600}\u{1f600}\u{1f600}",
        ] {
            assert_eq!(parse_link(garbage), None, "{garbage}");
        }
        // A broken login or invitation link is still kept out of sight.
        assert!(holds_secret_link("heimdall://login?address=x"));
        assert!(holds_secret_link("<heimdall://invite?code=x>"));
        // However it is written, wherever it is in the text.
        assert!(holds_secret_link("HEIMDALL:LOGIN?address=x"));
        assert!(holds_secret_link("see:heimdall:///invite?code=x"));
        assert!(holds_secret_link("link=heimdall:\\login"));
        assert!(!holds_secret_link("heimdall://channel/general@example.org"));
    }

    #[test]
    fn invitations_are_taken_as_links_or_codes() {
        assert_eq!(
            invite_code(" abcd efgh ijkl mnop "),
            Some(("abcdefghijklmnop".to_string(), None))
        );
        let (code, link) =
            invite_code("heimdall://invite?domain=example.org&code=abcdefghijklmnop").unwrap();
        assert_eq!(code, "abcdefghijklmnop");
        assert_eq!(link.unwrap().domain, "example.org");
        assert_eq!(invite_code("too short"), None);
        assert_eq!(invite_code("heimdall://channel/example.org/x"), None);
    }

    #[test]
    fn file_names_are_one_per_address() {
        assert_eq!(
            file_name("Kim_Lee@Example.org").unwrap(),
            "kim_lee@example.org"
        );
        assert_ne!(file_name("a+b@x.test"), file_name("a_b@x.test"));
        assert_eq!(file_name("a+b@x.test").unwrap(), "a%2Bb@x.test");
        assert_eq!(file_name(".."), None);
        assert_eq!(file_name("../x").unwrap(), "..%2Fx");
    }

    #[test]
    fn portable_only_with_a_data_folder() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(portable_data_in(dir.path()), None);
        std::fs::create_dir(dir.path().join(PORTABLE_FOLDER)).unwrap();
        assert_eq!(portable_data_in(dir.path()), Some(dir.path().join("data")));
        // A file by that name does not count.
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join(PORTABLE_FOLDER), "not a folder").unwrap();
        assert_eq!(portable_data_in(other.path()), None);
    }

    #[test]
    fn portable_copies_have_their_own_instance_name() {
        assert_eq!(instance_name_for(None), "HeimdallPushToTalk");
        let a = instance_name_for(Some(Path::new("/media/stick/Heimdall/data")));
        let b = instance_name_for(Some(Path::new("/home/kim/Heimdall/data")));
        assert!(a.starts_with("HeimdallPushToTalk-") && a.len() == "HeimdallPushToTalk-".len() + 8);
        assert_ne!(a, b);
        assert_eq!(
            a,
            instance_name_for(Some(Path::new("/media/stick/Heimdall/data")))
        );
    }

    #[test]
    fn desktop_exec_is_quoted() {
        assert_eq!(desktop_exec("/usr/bin/heimdall"), "\"/usr/bin/heimdall\"");
        assert_eq!(
            desktop_exec("/home/kim/My Apps/heimdall"),
            "\"/home/kim/My Apps/heimdall\""
        );
        assert_eq!(desktop_exec("/a\"b$c`d"), "\"/a\\\\\"b\\\\$c\\\\`d\"");
        assert_eq!(desktop_exec("/a\\b"), "\"/a\\\\\\\\b\"");
        assert_eq!(desktop_exec("/100%/x"), "\"/100%%/x\"");
    }

    #[test]
    fn link_servers() {
        let ok = |s: &str, a: &str| link_server_host(s, a).unwrap();
        assert_eq!(
            ok("wss://Talk.Example.org/ws", "kim@example.org"),
            "talk.example.org"
        );
        assert_eq!(ok("", "kim@Example.org"), "example.org");
        assert_eq!(ok("ws://localhost:8080/ws", "kim@example.org"), "localhost");
        assert_eq!(ok("ws://127.0.0.1:8080/ws", "kim@example.org"), "127.0.0.1");
        assert_eq!(ok("ws://[::1]:8080/ws", "kim@example.org"), "::1");
        assert!(link_server_host("ws://example.org/ws", "kim@example.org").is_err());
        assert!(link_server_host("ws://192.0.2.1/ws", "kim@example.org").is_err());
        assert!(link_server_host("https://example.org", "kim@example.org").is_err());
        assert!(link_server_host("", "kim").is_err());
        assert!(link_server_host("wss://", "kim@example.org").is_err());
    }

    #[test]
    fn private_files_are_replaced_whole() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir
            .path()
            .join("data")
            .join("tokens")
            .join("kim@example.org");
        write_private(&file, "one").unwrap();
        write_private(&file, "two").unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "two");
        let names: Vec<_> = std::fs::read_dir(file.parent().unwrap())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(names.len(), 1, "{names:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&file), 0o600);
            assert_eq!(mode(file.parent().unwrap()), 0o700);
        }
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
            Some(data.join("tokens").join("..%2Fx%5Cy"))
        );
        assert_eq!(token_file(data, "  "), None);
        assert_eq!(token_file(data, ".."), None);
    }
}
