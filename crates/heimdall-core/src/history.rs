//! The device's own history of its conversations (see "History on the
//! device" in the messages proposal): text and voice, sent and received,
//! kept in an SQLite file next to the key store and sealed with a key of
//! this device's own, never with the rooms' keys. Room keys can then be
//! deleted on time while the history stays readable here, and only here.

use std::path::{Path, PathBuf};

use anyhow::Context;
use bytes::{Bytes, BytesMut};
use chacha20poly1305::aead::{Aead, AeadCore, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteJournalMode};
use sqlx::{ConnectOptions, Row};
use tokio_util::codec::{Decoder, Encoder, LengthDelimitedCodec};
use zeroize::Zeroizing;

static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");

/// How long the ids of deleted items are remembered: longer than any
/// room's keys are kept for history, so no copy can come back after.
const REMEMBER_REMOVED: i64 = 400 * 86_400;

/// Sizes of text are kept rounded up to this, like the padding they were
/// sent with.
const SIZE_STEP: usize = 256;

/// What [`History::add`] did.
#[derive(Debug)]
pub enum Kept {
    /// A new item.
    New(HistoryItem),
    /// A copy of one kept already, which had no number from the server
    /// and now has.
    Numbered(HistoryItem),
    /// A copy, or one deleted before: nothing changed.
    Copy,
}

/// What one item is.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum ItemKind {
    Text {
        text: String,
    },
    Voice {
        millis: u32,
        /// Played, or heard live.
        heard: bool,
        /// Its audio is on this device; otherwise the server has it, for a
        /// while.
        downloaded: bool,
    },
}

/// The message a reply answers, as far as this device knows it.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Original {
    /// Kept on this device.
    Known {
        /// This device's number for it, to go to it in a list.
        id: i64,
        /// Who sent it: their address.
        from: String,
        /// Who sent it, as the user knows them ("You" for one's own).
        name: String,
        own: bool,
        /// The start of what it says, or what kind of item it is.
        excerpt: String,
    },
    /// Deleted, for everyone or from this device.
    Deleted,
    /// Not on this device: sent before its history starts, pruned by its
    /// limits, or never caught up on.
    Unknown,
}

/// What a reply answers: the answered message's id, as the reply's
/// sender gave it inside the sealed message, and what this device has of
/// that message.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reply {
    pub uid: String,
    pub original: Original,
}

impl Reply {
    /// How a reply is introduced: `replying to Sam, "on my way"`.
    pub fn lead_in(&self) -> String {
        match &self.original {
            Original::Known {
                name, own, excerpt, ..
            } => {
                let who = if *own { "you" } else { name.as_str() };
                format!("replying to {who}, \"{excerpt}\"")
            }
            Original::Deleted => "replying to a deleted message".into(),
            Original::Unknown => "replying to a message this computer does not have".into(),
        }
    }
}

/// What became of an item given to [`place`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placed {
    /// It was in the list, at this index, and is replaced.
    Changed(usize),
    /// It is new, and now the list's last.
    Added,
    /// It is older than everything in the list, so it is left out.
    Outside,
}

/// Puts an item that came or changed into `shown`, a conversation's
/// history as a list shows it, oldest first.
///
/// The apps show the newest items of a conversation. An item this device
/// kept before any of those can still change (a turn is played, or the
/// message a reply answers is deleted): it is not in the list, and does
/// not belong at its end as a new one does. A device numbers its items as
/// it keeps them, so such an item's number is below every one shown.
pub fn place(shown: &mut Vec<HistoryItem>, item: HistoryItem) -> Placed {
    if let Some(at) = shown.iter().position(|i| i.id == item.id) {
        shown[at] = item;
        return Placed::Changed(at);
    }
    if shown
        .iter()
        .map(|i| i.id)
        .min()
        .is_some_and(|oldest| item.id < oldest)
    {
        return Placed::Outside;
    }
    shown.push(item);
    Placed::Added
}

/// The most characters of a message quoted where a reply is introduced.
pub const EXCERPT_CHARS: usize = 60;

/// The first `max` characters of `text` as people see them (grapheme
/// clusters), so a cut never splits an accented letter or an emoji.
pub fn cut(text: &str, max: usize) -> &str {
    use unicode_segmentation::UnicodeSegmentation;
    match text.grapheme_indices(true).nth(max) {
        Some((at, _)) => &text[..at],
        None => text,
    }
}

/// The start of `text`, for quoting in a reply's lead-in: at most
/// [`EXCERPT_CHARS`] characters, with an ellipsis if it was cut.
pub fn excerpt(text: &str) -> String {
    let text = text.trim();
    let mut short = cut(text, EXCERPT_CHARS).to_string();
    if short.len() < text.len() {
        short = short.trim_end().to_string();
        short.push('\u{2026}');
    }
    short
}

/// Longest reaction, in characters: an emoji or a short word.
pub const MAX_REACTION_CHARS: usize = 32;

/// Most different reactions one person keeps on one item.
pub const MAX_REACTIONS_EACH: usize = 10;

/// One person's reaction to an item.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Reaction {
    /// Who reacted: their address.
    pub from: String,
    /// Who reacted, as the user knows them ("You" for one's own). Filled
    /// in by the engine.
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub own: bool,
    /// The emoji, or a short word.
    pub emoji: String,
}

/// One item of a conversation's history.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct HistoryItem {
    /// This device's number for it.
    pub id: i64,
    pub room: String,
    /// The server's number for it, 0 if it has none.
    pub seq: u64,
    /// The message's or turn's own id.
    pub uid: String,
    /// When it was sent, in seconds since 1970, by the sender's clock.
    pub at: i64,
    /// Who sent it: their address.
    pub from: String,
    /// Who sent it, as the user knows them ("You" for one's own).
    pub name: String,
    pub own: bool,
    pub kind: ItemKind,
    /// For a message that answers another: which, and what is known of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<Reply>,
    /// Reactions to it, in the order they came.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
}

impl HistoryItem {
    /// The reactions, said in a sentence: "Reactions: 👍 from Sam and
    /// You; ❤️ from Kim". `None` for none.
    pub fn reactions_words(&self) -> Option<String> {
        let mut groups: Vec<(&str, Vec<&str>)> = Vec::new();
        for r in &self.reactions {
            match groups.iter_mut().find(|(e, _)| *e == r.emoji) {
                Some((_, names)) => names.push(&r.name),
                None => groups.push((&r.emoji, vec![&r.name])),
            }
        }
        if groups.is_empty() {
            return None;
        }
        let parts: Vec<String> = groups
            .into_iter()
            .map(|(emoji, names)| format!("{emoji} from {}", and_list(&names)))
            .collect();
        Some(format!("Reactions: {}", parts.join("; ")))
    }

    pub fn is_missed(&self) -> bool {
        matches!(self.kind, ItemKind::Voice { heard: false, .. })
    }

    /// What it says in short, for quoting where a reply to it is
    /// introduced.
    pub fn excerpt(&self) -> String {
        match &self.kind {
            ItemKind::Text { text } => excerpt(text),
            ItemKind::Voice { millis, .. } => {
                let secs = millis.div_ceil(1000);
                format!("voice, {secs} second{}", if secs == 1 { "" } else { "s" })
            }
        }
    }

    /// How a message is said as it comes: "Kim in Lobby: on my way", or
    /// "Kim in Lobby, replying to Sam, "where are you": on my way".
    /// `None` for a voice turn.
    pub fn announcement(&self, conversation: &str) -> Option<String> {
        let ItemKind::Text { text } = &self.kind else {
            return None;
        };
        Some(match &self.reply {
            Some(reply) => format!(
                "{} in {conversation}, {}: {text}",
                self.name,
                reply.lead_in()
            ),
            None => format!("{} in {conversation}: {text}", self.name),
        })
    }

    /// How it reads in a list: "Kim, 14:02: on my way", "Kim, 14:02,
    /// replying to Sam, "where are you": on my way", or "Kim, 14:02,
    /// voice, 8 seconds, missed"; then its reactions, if any: "Kim,
    /// 14:02: on my way. Reactions: 👍 from Sam".
    pub fn line(&self) -> String {
        let line = self.bare_line();
        match self.reactions_words() {
            Some(reactions) => format!("{line}. {reactions}"),
            None => line,
        }
    }

    fn bare_line(&self) -> String {
        let when = when(self.at);
        match &self.kind {
            ItemKind::Text { text } => match &self.reply {
                Some(reply) => format!("{}, {when}, {}: {text}", self.name, reply.lead_in()),
                None => format!("{}, {when}: {text}", self.name),
            },
            ItemKind::Voice {
                millis,
                heard,
                downloaded,
            } => {
                let secs = millis.div_ceil(1000);
                let mut line = format!(
                    "{}, {when}, voice, {secs} second{}",
                    self.name,
                    if secs == 1 { "" } else { "s" }
                );
                if !heard {
                    line.push_str(", missed");
                }
                if !downloaded {
                    line.push_str(", not downloaded");
                }
                line
            }
        }
    }
}

/// A time as the user reads it, in their time zone: "14:02" today,
/// "Mon 14:02" this week, "3 Mar 14:02" otherwise.
pub fn when(at: i64) -> String {
    let Ok(stamp) = jiff::Timestamp::from_second(at) else {
        return String::new();
    };
    let zone = jiff::tz::TimeZone::system();
    let then = stamp.to_zoned_datetime(zone.clone());
    let now = jiff::Timestamp::now().to_zoned_datetime(zone);
    let days = (now.date() - then.date()).get_days();
    let format = if then.date() == now.date() {
        "%H:%M"
    } else if (0..7).contains(&days) && now.date().year() == then.date().year() {
        "%a %H:%M"
    } else if now.date().year() == then.date().year() {
        "%-d %b %H:%M"
    } else {
        "%-d %b %Y %H:%M"
    };
    then.strftime(format).to_string()
}

/// How much a device keeps of each conversation, and in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Limits {
    pub texts: u32,
    pub turns: u32,
    pub total_bytes: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            texts: 10_000,
            turns: 1_000,
            total_bytes: 200 << 20,
        }
    }
}

/// A new item to keep.
pub struct NewItem<'a> {
    pub room: &'a str,
    pub seq: u64,
    pub at: i64,
    pub from: &'a str,
    pub own: bool,
    /// A message's id or a turn's: the same one again is not kept twice.
    pub uid: &'a str,
    /// For a reply, the id of the message it answers.
    pub reply_to: Option<&'a str>,
    pub content: NewContent<'a>,
}

pub enum NewContent<'a> {
    Text(&'a str),
    /// A turn's frames, if this device has them, and whether it was heard.
    Voice {
        millis: u32,
        frames: Option<&'a [Vec<u8>]>,
        heard: bool,
        /// What its audio is encoded with.
        codec: crate::audio::Codec,
    },
}

/// Where a device keeps its history: next to its key store.
pub fn path_for(key_store: &Path) -> PathBuf {
    let mut name = key_store.file_name().unwrap_or_default().to_os_string();
    name.push(".history");
    key_store.with_file_name(name)
}

/// The copy of the history at `path` made before the migration numbered
/// `first` changed its layout: `kim.db.history.before-0007`.
pub fn copy_path(path: &Path, first: i64) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".before-{first:04}"));
    path.with_file_name(name)
}

/// The copies of the history at `path` made before updates, oldest first.
pub fn copies(path: &Path) -> Vec<PathBuf> {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let start = format!("{name}.before-");
    let mut copies: Vec<PathBuf> = path
        .parent()
        .and_then(|dir| std::fs::read_dir(dir).ok())
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|file| {
            file.file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix(&start))
                .is_some_and(|number| {
                    !number.is_empty() && number.bytes().all(|b| b.is_ascii_digit())
                })
        })
        .collect();
    copies.sort();
    copies
}

/// Before an update of Heimdall changes the history's layout, the file
/// is copied beside itself ([`copy_path`]), sealed as it is, so a failed
/// update loses nothing. Only the newest copy is kept: a history can be
/// large. A new history has nothing to copy.
fn copy_before_migrating(conn: &mut SqliteConnection, path: &Path) -> anyhow::Result<()> {
    let has_table: i64 = block(
        sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
        )
        .fetch_one(&mut *conn),
    )?;
    if has_table == 0 {
        return Ok(());
    }
    let applied: Vec<i64> = block(
        sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
            .fetch_all(&mut *conn),
    )?;
    let first = MIGRATOR
        .iter()
        .map(|m| m.version)
        .filter(|version| !applied.contains(version))
        .min();
    let (Some(first), false) = (first, applied.is_empty()) else {
        return Ok(());
    };
    let copy = copy_path(path, first);
    // One left by an update that did not finish is replaced.
    match std::fs::remove_file(&copy) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            return Err(e).with_context(|| format!("replacing {}", copy.display()));
        }
        _ => {}
    }
    block(
        sqlx::query("VACUUM INTO ?")
            .bind(copy.to_string_lossy().to_string())
            .execute(&mut *conn),
    )
    .with_context(|| {
        format!(
            "Could not copy this device's history to {} before updating it",
            copy.display()
        )
    })?;
    tracing::info!("copied the history before updating its layout");
    for old in copies(path).into_iter().filter(|old| *old != copy) {
        let _ = std::fs::remove_file(old);
    }
    Ok(())
}

/// Deletes a device's history file, as logging out for good does, and
/// the copy made before an update.
pub fn destroy(key_store: &Path) -> anyhow::Result<()> {
    let path = path_for(key_store);
    for copy in copies(&path) {
        std::fs::remove_file(&copy).with_context(|| format!("deleting {}", copy.display()))?;
    }
    for end in ["", "-wal", "-shm"] {
        let mut file = path.clone().into_os_string();
        file.push(end);
        match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                return Err(e).with_context(|| format!("deleting {}", file.display()));
            }
            _ => {}
        }
    }
    Ok(())
}

fn unix_now() -> i64 {
    jiff::Timestamp::now().as_second()
}

/// Runs a database call from code that is not async, as the key store does.
fn block<F: std::future::Future>(task: F) -> F::Output {
    tokio::task::block_in_place(|| tokio::runtime::Handle::current().block_on(task))
}

/// "Sam", "Sam and You", "Kim, Sam and You".
fn and_list(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn codec() -> LengthDelimitedCodec {
    LengthDelimitedCodec::builder()
        .length_field_length(4)
        .max_frame_length(1 << 20)
        .new_codec()
}

/// What a sealed column is bound to: its room, its item and which column,
/// so sealed values cannot be moved between items or columns.
fn aad(room: &str, uid: &str, column: &str) -> Vec<u8> {
    [
        room.as_bytes(),
        b"\0",
        uid.as_bytes(),
        b"\0",
        column.as_bytes(),
    ]
    .concat()
}

/// How a codec is kept in the `codec` column.
fn codec_name(codec: crate::audio::Codec) -> &'static str {
    match codec {
        crate::audio::Codec::Opus => "opus",
        crate::audio::Codec::Codec2 => "codec2_1600",
    }
}

fn pack(frames: &[Vec<u8>]) -> anyhow::Result<Vec<u8>> {
    let mut codec = codec();
    let mut out = BytesMut::new();
    for frame in frames {
        codec.encode(Bytes::copy_from_slice(frame), &mut out)?;
    }
    Ok(out.to_vec())
}

fn unpack(blob: &[u8]) -> anyhow::Result<Vec<Vec<u8>>> {
    let mut codec = codec();
    let mut buf = BytesMut::from(blob);
    let mut frames = Vec::new();
    while let Some(frame) = codec.decode(&mut buf)? {
        frames.push(frame.to_vec());
    }
    Ok(frames)
}

pub struct History {
    conn: SqliteConnection,
    cipher: XChaCha20Poly1305,
    limits: Limits,
    /// Its file, for the copy made before an update; `None` in memory.
    file: Option<PathBuf>,
}

impl History {
    /// Opens (or makes) the history at `path`, in memory for `None`. What
    /// people said is sealed with `key`, item by item. With `file_key`
    /// the whole file is encrypted as well (SQLCipher), so that who talked
    /// where and when is not readable from it either; the build must have
    /// SQLCipher for that ([`heimdall_e2ee::cipher_available`]).
    pub async fn open(
        path: Option<PathBuf>,
        key: [u8; 32],
        file_key: Option<&[u8; 32]>,
    ) -> anyhow::Result<History> {
        {
            let key = Zeroizing::new(key);
            let file = path.clone();
            let mut options = match path {
                Some(path) => SqliteConnectOptions::new()
                    .filename(path)
                    .create_if_missing(true),
                None => SqliteConnectOptions::new().in_memory(true),
            };
            if let Some(file_key) = file_key {
                // Before anything else is read or written.
                options = options.pragma("key", heimdall_e2ee::cipher_pragma(file_key).to_string());
            }
            let options = options
                // The key is a statement too: never into the log, slow or not.
                .log_statements(tracing::log::LevelFilter::Off)
                .log_slow_statements(tracing::log::LevelFilter::Off, std::time::Duration::MAX)
                .journal_mode(SqliteJournalMode::Wal)
                // What is deleted is overwritten, not left in free pages.
                .pragma("secure_delete", "ON");
            let mut conn = options
                .connect()
                .await
                .context("Could not open this device's history")?;
            // Every step below blocks in place: their futures trip the
            // compiler's check that ours is `Send`.
            let ready = (|conn: &mut SqliteConnection| -> anyhow::Result<()> {
                // A file that does not open with this key was made by an
                // older Heimdall, or its key was lost.
                block(sqlx::query("SELECT count(*) FROM sqlite_master").execute(&mut *conn))
                    .context(
                        "This device's history does not open with its key: it was made by an older Heimdall, or its key was lost. Delete the history file to start a new one",
                    )?;
                if let Some(file) = &file {
                    copy_before_migrating(conn, file)?;
                }
                block(MIGRATOR.run(&mut *conn))?;
                block(
                    sqlx::query("DELETE FROM removed WHERE at < ?")
                        .bind(unix_now() - REMEMBER_REMOVED)
                        .execute(&mut *conn),
                )?;
                Ok(())
            })(&mut conn);
            if let Err(e) = ready {
                // Closed before saying so, so the file can be deleted or
                // replaced straight away, as the error may suggest.
                use sqlx::Connection;
                conn.close().await.ok();
                return Err(e);
            }
            Ok(History {
                conn,
                cipher: XChaCha20Poly1305::new((&*key).into()),
                limits: Limits::default(),
                file,
            })
        }
    }

    pub fn set_limits(&mut self, limits: Limits) {
        self.limits = limits;
    }

    /// Closes the file, waiting until it is, so it can be deleted.
    pub async fn close(self) -> anyhow::Result<()> {
        use sqlx::Connection;
        Ok(self.conn.close().await?)
    }

    fn seal(&self, aad: &[u8], plain: &[u8]) -> anyhow::Result<Vec<u8>> {
        let nonce = XChaCha20Poly1305::generate_nonce(&mut chacha20poly1305::aead::OsRng);
        let sealed = self
            .cipher
            .encrypt(&nonce, Payload { msg: plain, aad })
            .map_err(|_| anyhow::anyhow!("could not seal a history item"))?;
        Ok([nonce.as_slice(), &sealed].concat())
    }

    fn open_sealed(&self, aad: &[u8], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        if sealed.len() < 24 {
            return None;
        }
        let (nonce, rest) = sealed.split_at(24);
        self.cipher
            .decrypt(XNonce::from_slice(nonce), Payload { msg: rest, aad })
            .ok()
            .map(Zeroizing::new)
    }

    /// Keeps an item, unless one with its uid is kept already or was
    /// deleted.
    pub fn add(&mut self, item: NewItem<'_>) -> anyhow::Result<Kept> {
        if self.was_removed(item.room, item.uid) {
            return Ok(Kept::Copy);
        }
        let who = self.seal(&aad(item.room, item.uid, "who"), item.from.as_bytes())?;
        let body_aad = aad(item.room, item.uid, "body");
        let (kind, body, millis, heard, size, codec) = match item.content {
            NewContent::Text(text) => (
                0,
                Some(self.seal(&body_aad, text.as_bytes())?),
                0,
                true,
                text.len().div_ceil(SIZE_STEP) * SIZE_STEP,
                crate::audio::Codec::Opus,
            ),
            NewContent::Voice {
                millis,
                frames,
                heard,
                codec,
            } => {
                let body = match frames {
                    Some(frames) => Some(self.seal(&body_aad, &pack(frames)?)?),
                    None => None,
                };
                let size = body.as_ref().map_or(0, Vec::len);
                (1, body, millis, heard, size, codec)
            }
        };
        let done = block(
            sqlx::query(
                "INSERT OR IGNORE INTO items (room, seq, at, kind, own, uid, who, body, millis, heard, size, reply, codec)
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )
            .bind(item.room)
            .bind(item.seq as i64)
            .bind(item.at)
            .bind(kind)
            .bind(item.own)
            .bind(item.uid)
            .bind(who)
            .bind(body)
            .bind(i64::from(millis))
            .bind(heard)
            .bind(size as i64)
            .bind(item.reply_to)
            .bind(codec_name(codec))
            .execute(&mut self.conn),
        )?;
        if done.rows_affected() == 0 {
            // Kept already: it may have its number from the server now.
            return Ok(match self.number(item.room, item.uid, item.seq)? {
                Some(item) => Kept::Numbered(item),
                None => Kept::Copy,
            });
        }
        let id = done.last_insert_rowid();
        self.prune(item.room, Some(id))?;
        Ok(match self.item(id)? {
            Some(item) => Kept::New(item),
            None => Kept::Copy,
        })
    }

    /// Gives an item its number from the server, by its uid, if it has
    /// none yet: a number is never changed, so the server cannot point one
    /// item's number at another. Returns the item if it changed.
    pub fn number(
        &mut self,
        room: &str,
        uid: &str,
        seq: u64,
    ) -> anyhow::Result<Option<HistoryItem>> {
        if seq == 0 {
            return Ok(None);
        }
        let id: Option<i64> = block(
            sqlx::query_scalar(
                "UPDATE items SET seq = ? WHERE room = ? AND uid = ? AND seq = 0 RETURNING id",
            )
            .bind(seq as i64)
            .bind(room)
            .bind(uid)
            .fetch_optional(&mut self.conn),
        )?;
        match id {
            Some(id) => self.item(id),
            None => Ok(None),
        }
    }

    /// Whether an item with this uid is kept, or was deleted.
    pub fn has(&mut self, room: &str, uid: &str) -> bool {
        self.was_removed(room, uid)
            || block(
                sqlx::query_scalar::<_, i64>("SELECT id FROM items WHERE room = ? AND uid = ?")
                    .bind(room)
                    .bind(uid)
                    .fetch_optional(&mut self.conn),
            )
            .ok()
            .flatten()
            .is_some()
    }

    fn was_removed(&mut self, room: &str, uid: &str) -> bool {
        block(
            sqlx::query_scalar::<_, i64>("SELECT at FROM removed WHERE room = ? AND uid = ?")
                .bind(room)
                .bind(uid)
                .fetch_optional(&mut self.conn),
        )
        .ok()
        .flatten()
        .is_some()
    }

    /// The item kept by this uid, if any.
    pub fn by_uid(&mut self, room: &str, uid: &str) -> anyhow::Result<Option<HistoryItem>> {
        let item = self.by_uid_raw(room, uid)?;
        Ok(item.map(|i| self.resolved(i)))
    }

    /// As [`History::by_uid`], without looking up what a reply answers.
    fn by_uid_raw(&mut self, room: &str, uid: &str) -> anyhow::Result<Option<HistoryItem>> {
        let row = block(
            sqlx::query(&format!(
                "SELECT {} FROM items WHERE room = ? AND uid = ?",
                Self::COLUMNS
            ))
            .bind(room)
            .bind(uid)
            .fetch_optional(&mut self.conn),
        )?;
        Ok(row.and_then(|r| self.row_item(&r)))
    }

    /// An item as kept, or `None` if this device's key does not open it
    /// (a history file from another install).
    fn row_item(&self, row: &sqlx::sqlite::SqliteRow) -> Option<HistoryItem> {
        let room: String = row.get("room");
        let uid: String = row.get("uid");
        let who: Vec<u8> = row.get("who");
        let from = self
            .open_sealed(&aad(&room, &uid, "who"), &who)
            .map(|b| String::from_utf8_lossy(&b).into_owned())?;
        let body: Option<Vec<u8>> = row.get("body");
        let kind = if row.get::<i64, _>("kind") == 0 {
            ItemKind::Text {
                text: body
                    .and_then(|b| self.open_sealed(&aad(&room, &uid, "body"), &b))
                    .map(|b| String::from_utf8_lossy(&b).into_owned())?,
            }
        } else {
            ItemKind::Voice {
                millis: row.get::<i64, _>("millis") as u32,
                heard: row.get("heard"),
                downloaded: body.is_some(),
            }
        };
        let reactions = self.open_reactions(&room, &uid, row.get("reactions"));
        Some(HistoryItem {
            id: row.get("id"),
            room,
            seq: row.get::<i64, _>("seq") as u64,
            uid,
            at: row.get("at"),
            name: from.clone(),
            from,
            own: row.get("own"),
            kind,
            // What it answers is looked up by [`History::resolved`].
            reply: row.get::<Option<String>, _>("reply").map(|uid| Reply {
                uid,
                original: Original::Unknown,
            }),
            reactions,
        })
    }

    const COLUMNS: &str =
        "id, room, seq, uid, at, kind, own, who, body, millis, heard, reply, reactions";

    /// An item's reactions as kept: who and what, sealed together.
    fn open_reactions(&self, room: &str, uid: &str, sealed: Option<Vec<u8>>) -> Vec<Reaction> {
        sealed
            .and_then(|s| self.open_sealed(&aad(room, uid, "reactions"), &s))
            .and_then(|plain| serde_json::from_slice::<Vec<(String, String)>>(&plain).ok())
            .unwrap_or_default()
            .into_iter()
            .map(|(from, emoji)| Reaction {
                from,
                name: String::new(),
                own: false,
                emoji,
            })
            .collect()
    }

    /// Adds `from`'s reaction `emoji` to the item `uid` (`on`), or takes
    /// it away. Returns the item if it changed; `None` if it is not kept
    /// here, or nothing changed.
    pub fn react(
        &mut self,
        room: &str,
        uid: &str,
        from: &str,
        emoji: &str,
        on: bool,
    ) -> anyhow::Result<Option<HistoryItem>> {
        let row: Option<(i64, Option<Vec<u8>>)> = block(
            sqlx::query_as("SELECT id, reactions FROM items WHERE room = ? AND uid = ?")
                .bind(room)
                .bind(uid)
                .fetch_optional(&mut self.conn),
        )?;
        let Some((id, sealed)) = row else {
            return Ok(None);
        };
        let mut pairs: Vec<(String, String)> = self
            .open_reactions(room, uid, sealed)
            .into_iter()
            .map(|r| (r.from, r.emoji))
            .collect();
        let had = pairs.iter().position(|(f, e)| f == from && e == emoji);
        match (on, had) {
            (true, None) => {
                if pairs.iter().filter(|(f, _)| f == from).count() >= MAX_REACTIONS_EACH {
                    return Ok(None);
                }
                pairs.push((from.to_string(), emoji.to_string()));
            }
            (false, Some(at)) => {
                pairs.remove(at);
            }
            _ => return Ok(None),
        }
        let sealed = if pairs.is_empty() {
            None
        } else {
            Some(self.seal(&aad(room, uid, "reactions"), &serde_json::to_vec(&pairs)?)?)
        };
        block(
            sqlx::query("UPDATE items SET reactions = ? WHERE id = ?")
                .bind(sealed)
                .bind(id)
                .execute(&mut self.conn),
        )?;
        self.item(id)
    }

    /// Fills in what a reply answers, as far as this device has it: the
    /// message itself, that it was deleted, or nothing.
    fn resolved(&mut self, mut item: HistoryItem) -> HistoryItem {
        if let Some(reply) = &mut item.reply {
            reply.original = match self.by_uid_raw(&item.room, &reply.uid) {
                Ok(Some(found)) => Original::Known {
                    id: found.id,
                    excerpt: found.excerpt(),
                    name: found.from.clone(),
                    from: found.from,
                    own: found.own,
                },
                _ if self.was_removed(&item.room, &reply.uid) => Original::Deleted,
                _ => Original::Unknown,
            };
        }
        item
    }

    /// The items of a room that answer the item `uid`.
    pub fn replies_to(&mut self, room: &str, uid: &str) -> anyhow::Result<Vec<HistoryItem>> {
        let rows = block(
            sqlx::query(&format!(
                "SELECT {} FROM items WHERE room = ? AND reply = ? ORDER BY at, id",
                Self::COLUMNS
            ))
            .bind(room)
            .bind(uid)
            .fetch_all(&mut self.conn),
        )?;
        let items: Vec<HistoryItem> = rows.iter().filter_map(|r| self.row_item(r)).collect();
        Ok(items.into_iter().map(|i| self.resolved(i)).collect())
    }

    pub fn item(&mut self, id: i64) -> anyhow::Result<Option<HistoryItem>> {
        let row = block(
            sqlx::query(&format!("SELECT {} FROM items WHERE id = ?", Self::COLUMNS))
                .bind(id)
                .fetch_optional(&mut self.conn),
        )?;
        let item = row.and_then(|r| self.row_item(&r));
        Ok(item.map(|i| self.resolved(i)))
    }

    /// The item the server numbered `seq` in a room (never 0: those were
    /// not stored there).
    pub fn by_seq(&mut self, room: &str, seq: u64) -> anyhow::Result<Option<HistoryItem>> {
        if seq == 0 {
            return Ok(None);
        }
        let row = block(
            sqlx::query(&format!(
                "SELECT {} FROM items WHERE room = ? AND seq = ?",
                Self::COLUMNS
            ))
            .bind(room)
            .bind(seq as i64)
            .fetch_optional(&mut self.conn),
        )?;
        let item = row.and_then(|r| self.row_item(&r));
        Ok(item.map(|i| self.resolved(i)))
    }

    /// A room's newest `limit` items, oldest first.
    pub fn items(&mut self, room: &str, limit: u32) -> anyhow::Result<Vec<HistoryItem>> {
        let rows = block(
            sqlx::query(&format!(
                "SELECT {} FROM (SELECT * FROM items WHERE room = ? ORDER BY at DESC, id DESC LIMIT ?)
                 ORDER BY at, id",
                Self::COLUMNS
            ))
            .bind(room)
            .bind(i64::from(limit))
            .fetch_all(&mut self.conn),
        )?;
        let items: Vec<HistoryItem> = rows.iter().filter_map(|r| self.row_item(r)).collect();
        Ok(items.into_iter().map(|i| self.resolved(i)).collect())
    }

    /// The first turn not heard yet in a room after item `after`, oldest
    /// first.
    pub fn next_missed(&mut self, room: &str, after: i64) -> anyhow::Result<Option<HistoryItem>> {
        let row = block(
            sqlx::query(&format!(
                "SELECT {} FROM items WHERE room = ? AND kind = 1 AND heard = 0 AND id > ?
                 ORDER BY at, id LIMIT 1",
                Self::COLUMNS
            ))
            .bind(room)
            .bind(after)
            .fetch_optional(&mut self.conn),
        )?;
        Ok(row.and_then(|r| self.row_item(&r)))
    }

    /// When the latest message or turn was sent, per room.
    pub fn latest(&mut self) -> anyhow::Result<Vec<(String, i64)>> {
        Ok(block(
            sqlx::query_as("SELECT room, MAX(at) FROM items GROUP BY room")
                .fetch_all(&mut self.conn),
        )?)
    }

    /// Turns not heard yet, per room.
    pub fn missed_counts(&mut self) -> anyhow::Result<Vec<(String, u32)>> {
        let rows: Vec<(String, i64)> = block(
            sqlx::query_as(
                "SELECT room, COUNT(*) FROM items WHERE kind = 1 AND heard = 0 GROUP BY room",
            )
            .fetch_all(&mut self.conn),
        )?;
        Ok(rows.into_iter().map(|(r, n)| (r, n as u32)).collect())
    }

    /// A turn's frames, if they are on this device.
    pub fn frames(&mut self, id: i64) -> anyhow::Result<Option<Vec<Vec<u8>>>> {
        let row: Option<(String, String, Option<Vec<u8>>)> = block(
            sqlx::query_as("SELECT room, uid, body FROM items WHERE id = ? AND kind = 1")
                .bind(id)
                .fetch_optional(&mut self.conn),
        )?;
        let Some((room, uid, Some(body))) = row else {
            return Ok(None);
        };
        match self.open_sealed(&aad(&room, &uid, "body"), &body) {
            Some(plain) => Ok(Some(unpack(&plain)?)),
            None => Ok(None),
        }
    }

    /// What a turn's audio is encoded with.
    pub fn codec(&mut self, id: i64) -> crate::audio::Codec {
        let name: Option<String> = block(
            sqlx::query_scalar("SELECT codec FROM items WHERE id = ?")
                .bind(id)
                .fetch_optional(&mut self.conn),
        )
        .ok()
        .flatten();
        match name.as_deref() {
            Some("codec2_1600") => crate::audio::Codec::Codec2,
            _ => crate::audio::Codec::Opus,
        }
    }

    /// Keeps a downloaded turn's frames.
    pub fn set_frames(&mut self, id: i64, frames: &[Vec<u8>]) -> anyhow::Result<()> {
        let Some(item) = self.item(id)? else {
            return Ok(());
        };
        let body = self.seal(&aad(&item.room, &item.uid, "body"), &pack(frames)?)?;
        block(
            sqlx::query("UPDATE items SET body = ?, size = ? WHERE id = ?")
                .bind(&body)
                .bind(body.len() as i64)
                .bind(id)
                .execute(&mut self.conn),
        )?;
        // Not the one just downloaded: it is about to play.
        self.prune(&item.room, Some(id))
    }

    pub fn set_heard(&mut self, id: i64, heard: bool) -> anyhow::Result<()> {
        block(
            sqlx::query("UPDATE items SET heard = ? WHERE id = ?")
                .bind(heard)
                .bind(id)
                .execute(&mut self.conn),
        )?;
        Ok(())
    }

    /// Deletes one item from this device, and remembers its id so that a
    /// copy sent again is not kept again.
    pub fn remove(&mut self, id: i64) -> anyhow::Result<()> {
        let row: Option<(String, String)> = block(
            sqlx::query_as("DELETE FROM items WHERE id = ? RETURNING room, uid")
                .bind(id)
                .fetch_optional(&mut self.conn),
        )?;
        if let Some((room, uid)) = row {
            self.forget(&room, &uid)?;
        }
        Ok(())
    }

    /// Remembers a message this device sent by the hash of its sealed
    /// bytes: when it comes back from the server with its number, this
    /// device cannot open it (MLS never opens its own messages), and
    /// knows it by this instead.
    pub fn keep_sent(&mut self, room: &str, hash: &[u8], uid: &str) -> anyhow::Result<()> {
        block(
            sqlx::query("INSERT OR REPLACE INTO sent (room, hash, uid, at) VALUES (?, ?, ?, ?)")
                .bind(room)
                .bind(hash)
                .bind(uid)
                .bind(unix_now())
                .execute(&mut self.conn),
        )?;
        // Those the server never numbered are not kept for ever.
        block(
            sqlx::query("DELETE FROM sent WHERE at < ?")
                .bind(unix_now() - REMEMBER_REMOVED)
                .execute(&mut self.conn),
        )?;
        Ok(())
    }

    /// The id of the message this device sent whose sealed bytes hash to
    /// `hash`, once: it is forgotten here.
    pub fn take_sent(&mut self, room: &str, hash: &[u8]) -> anyhow::Result<Option<String>> {
        Ok(block(
            sqlx::query_scalar("DELETE FROM sent WHERE room = ? AND hash = ? RETURNING uid")
                .bind(room)
                .bind(hash)
                .fetch_optional(&mut self.conn),
        )?)
    }

    /// Remembers that the item `uid` was deleted, kept here or not.
    pub fn forget(&mut self, room: &str, uid: &str) -> anyhow::Result<()> {
        block(
            sqlx::query("INSERT OR REPLACE INTO removed (room, uid, at) VALUES (?, ?, ?)")
                .bind(room)
                .bind(uid)
                .bind(unix_now())
                .execute(&mut self.conn),
        )?;
        Ok(())
    }

    /// Deletes a room's items, or every room's for `None`. What the server
    /// still keeps can be caught up on again.
    pub fn clear(&mut self, room: Option<&str>) -> anyhow::Result<()> {
        match room {
            Some(room) => block(
                sqlx::query("DELETE FROM items WHERE room = ?")
                    .bind(room)
                    .execute(&mut self.conn),
            )?,
            None => block(sqlx::query("DELETE FROM items").execute(&mut self.conn))?,
        };
        // What was cleared must not live on in the copy made before an
        // update.
        if let Some(file) = &self.file {
            for copy in copies(file) {
                std::fs::remove_file(&copy)
                    .with_context(|| format!("deleting {}", copy.display()))?;
            }
        }
        Ok(())
    }

    /// What this device remembers having shown under `name`.
    pub fn seen(&mut self, name: &str) -> Option<String> {
        block(
            sqlx::query_scalar::<_, String>("SELECT value FROM seen WHERE name = ?")
                .bind(name)
                .fetch_optional(&mut self.conn),
        )
        .ok()
        .flatten()
    }

    /// Remembers `value` as shown under `name`; `None` forgets it.
    pub fn set_seen(&mut self, name: &str, value: Option<&str>) -> anyhow::Result<()> {
        match value {
            Some(value) => block(
                sqlx::query("INSERT OR REPLACE INTO seen (name, value) VALUES (?, ?)")
                    .bind(name)
                    .bind(value)
                    .execute(&mut self.conn),
            )?,
            None => block(
                sqlx::query("DELETE FROM seen WHERE name = ?")
                    .bind(name)
                    .execute(&mut self.conn),
            )?,
        };
        Ok(())
    }

    /// How far this device has caught up with a room's stored text and
    /// voice.
    pub fn cursor(&mut self, room: &str) -> (u64, u64) {
        block(
            sqlx::query_as::<_, (i64, i64)>(
                "SELECT text_seq, voice_seq FROM cursors WHERE room = ?",
            )
            .bind(room)
            .fetch_optional(&mut self.conn),
        )
        .ok()
        .flatten()
        .map_or((0, 0), |(t, v)| (t as u64, v as u64))
    }

    /// Moves a room's cursors on (never back).
    pub fn advance(&mut self, room: &str, text: u64, voice: u64) -> anyhow::Result<()> {
        block(
            sqlx::query(
                "INSERT INTO cursors (room, text_seq, voice_seq) VALUES (?, ?, ?)
                 ON CONFLICT (room) DO UPDATE SET text_seq = MAX(text_seq, excluded.text_seq),
                   voice_seq = MAX(voice_seq, excluded.voice_seq)",
            )
            .bind(room)
            .bind(text as i64)
            .bind(voice as i64)
            .execute(&mut self.conn),
        )?;
        Ok(())
    }

    /// Starts a room's cursors over, when the server's numbers did.
    pub fn reset_cursor(&mut self, room: &str) -> anyhow::Result<()> {
        block(
            sqlx::query("DELETE FROM cursors WHERE room = ?")
                .bind(room)
                .execute(&mut self.conn),
        )?;
        Ok(())
    }

    /// A channel's welcome message as read here (its JSON), if any.
    pub fn welcome(&mut self, room: &str) -> anyhow::Result<Option<Vec<u8>>> {
        let note: Option<Vec<u8>> = block(
            sqlx::query_scalar("SELECT note FROM welcomes WHERE room = ?")
                .bind(room)
                .fetch_optional(&mut self.conn),
        )?;
        Ok(note
            .and_then(|n| self.open_sealed(&aad(room, "", "welcome"), &n))
            .map(|n| n.to_vec()))
    }

    /// Keeps a channel's welcome message, or forgets it for `None`.
    pub fn set_welcome(&mut self, room: &str, note: Option<&[u8]>) -> anyhow::Result<()> {
        match note {
            Some(note) => {
                let sealed = self.seal(&aad(room, "", "welcome"), note)?;
                block(
                    sqlx::query("INSERT OR REPLACE INTO welcomes (room, note) VALUES (?, ?)")
                        .bind(room)
                        .bind(sealed)
                        .execute(&mut self.conn),
                )?;
            }
            None => {
                block(
                    sqlx::query("DELETE FROM welcomes WHERE room = ?")
                        .bind(room)
                        .execute(&mut self.conn),
                )?;
            }
        }
        Ok(())
    }

    /// A channel moved to room `to`: its items go with it, sealed again
    /// (they are bound to their room), and so does its welcome message.
    /// Turns not downloaded yet stay behind and go, as the old room's copies
    /// do; so do the server's numbers and the cursors, as the new room counts
    /// afresh.
    pub fn move_room(&mut self, from: &str, to: &str) -> anyhow::Result<()> {
        // All or nothing: a crash part way leaves the history where it was.
        block(sqlx::query("BEGIN IMMEDIATE").execute(&mut self.conn))?;
        match self.move_items(from, to) {
            Ok(()) => {
                block(sqlx::query("COMMIT").execute(&mut self.conn))?;
                Ok(())
            }
            Err(e) => {
                let _ = block(sqlx::query("ROLLBACK").execute(&mut self.conn));
                Err(e)
            }
        }
    }

    /// The work of [`History::move_room`], inside its transaction: a few
    /// hundred items at a time, so a long history is never all in memory.
    fn move_items(&mut self, from: &str, to: &str) -> anyhow::Result<()> {
        // Id, uid, sealed sender, sealed body and sealed reactions.
        type Row = (i64, String, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>);
        const BATCH: i64 = 200;
        let welcome = self.welcome(from)?;
        let mut after = i64::MIN;
        loop {
            let rows: Vec<Row> = block(
                sqlx::query_as(
                    "SELECT id, uid, who, body, reactions FROM items WHERE room = ? AND id > ? ORDER BY id LIMIT ?",
                )
                .bind(from)
                .bind(after)
                .bind(BATCH)
                .fetch_all(&mut self.conn),
            )?;
            let Some(last) = rows.last().map(|r| r.0) else {
                break;
            };
            after = last;
            for (id, uid, who, body, reactions) in rows {
                let Some(body) = body else { continue };
                let (Some(who), Some(body)) = (
                    self.open_sealed(&aad(from, &uid, "who"), &who),
                    self.open_sealed(&aad(from, &uid, "body"), &body),
                ) else {
                    continue;
                };
                let who = self.seal(&aad(to, &uid, "who"), &who)?;
                let body = self.seal(&aad(to, &uid, "body"), &body)?;
                let reactions = match reactions
                    .and_then(|r| self.open_sealed(&aad(from, &uid, "reactions"), &r))
                {
                    Some(plain) => Some(self.seal(&aad(to, &uid, "reactions"), &plain)?),
                    None => None,
                };
                block(
                    sqlx::query(
                        "UPDATE OR IGNORE items SET room = ?, seq = 0, epoch = 0, who = ?, body = ?, reactions = ? WHERE id = ?",
                    )
                    .bind(to)
                    .bind(who)
                    .bind(body)
                    .bind(reactions)
                    .bind(id)
                    .execute(&mut self.conn),
                )?;
            }
        }
        self.drop_room(from)?;
        if let Some(welcome) = welcome {
            self.set_welcome(to, Some(&welcome))?;
        }
        Ok(())
    }

    /// A room is gone from this device: its items, cursors, what was
    /// deleted in it and its welcome message.
    pub fn drop_room(&mut self, room: &str) -> anyhow::Result<()> {
        for table in ["items", "cursors", "removed", "welcomes", "sent"] {
            block(
                sqlx::query(&format!("DELETE FROM {table} WHERE room = ?"))
                    .bind(room)
                    .execute(&mut self.conn),
            )?;
        }
        Ok(())
    }

    /// Deletes what a room keeps beyond the limits, oldest first, and voice
    /// beyond the total size, sparing item `spare`.
    fn prune(&mut self, room: &str, spare: Option<i64>) -> anyhow::Result<()> {
        for (kind, most) in [(0, self.limits.texts), (1, self.limits.turns)] {
            block(
                sqlx::query(
                    "DELETE FROM items WHERE room = ? AND kind = ? AND id NOT IN
                     (SELECT id FROM items WHERE room = ? AND kind = ? ORDER BY at DESC, id DESC LIMIT ?)",
                )
                .bind(room)
                .bind(kind)
                .bind(room)
                .bind(kind)
                .bind(i64::from(most))
                .execute(&mut self.conn),
            )?;
        }
        let total: i64 = block(
            sqlx::query_scalar("SELECT COALESCE(SUM(size), 0) FROM items")
                .fetch_one(&mut self.conn),
        )?;
        let over = total - self.limits.total_bytes.min(i64::MAX as u64) as i64;
        if over > 0 {
            // The oldest voice first: drop its audio, keep that it was.
            let oldest: Vec<(i64, i64)> = block(
                sqlx::query_as(
                    "SELECT id, size FROM items WHERE kind = 1 AND body IS NOT NULL AND id != ?
                     ORDER BY at, id",
                )
                .bind(spare.unwrap_or(-1))
                .fetch_all(&mut self.conn),
            )?;
            let mut over = over;
            for (id, size) in oldest {
                if over <= 0 {
                    break;
                }
                block(
                    sqlx::query("UPDATE items SET body = NULL, size = 0 WHERE id = ?")
                        .bind(id)
                        .execute(&mut self.conn),
                )?;
                over -= size;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn open() -> History {
        History::open(None, [7; 32], None).await.unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn clearing_the_history_deletes_the_copy_made_before_an_update() {
        let dir = tempfile::tempdir().unwrap();
        let path = path_for(&dir.path().join("kim.db"));
        let mut h = History::open(Some(path.clone()), [7; 32], None)
            .await
            .unwrap();
        std::fs::write(copy_path(&path, 3), "what was there").unwrap();
        h.clear(Some("room-a")).unwrap();
        assert!(copies(&path).is_empty());
        h.close().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_is_kept_before_an_update_changes_the_layout() {
        let dir = tempfile::tempdir().unwrap();
        let store = dir.path().join("kim.db");
        let path = path_for(&store);
        // Encrypted as the app's is, where the build can.
        let file_key = heimdall_e2ee::cipher_available().await.then_some([9u8; 32]);
        let open = || History::open(Some(path.clone()), [7; 32], file_key.as_ref());

        // A new history, and one that is up to date: nothing to copy.
        let mut h = open().await.unwrap();
        h.keep_sent("room-a", &[1; 32], "uid-1").unwrap();
        h.close().await.unwrap();
        open().await.unwrap().close().await.unwrap();
        assert_eq!(copies(&path), Vec::<PathBuf>::new());

        // As an older Heimdall left it: the last migration not run yet.
        let last = MIGRATOR.iter().map(|m| m.version).max().unwrap();
        let mut h = open().await.unwrap();
        block(
            sqlx::query("DELETE FROM _sqlx_migrations WHERE version = ?")
                .bind(last)
                .execute(&mut h.conn),
        )
        .unwrap();
        h.close().await.unwrap();
        // An older copy, which the new one replaces.
        let older = copy_path(&path, 1);
        std::fs::write(&older, "older").unwrap();

        // Running that migration again fails or not, depending on what it
        // does; the copy is made before either way.
        if let Ok(h) = open().await {
            h.close().await.unwrap();
        }
        let copy = copy_path(&path, last);
        assert!(copy.ends_with(format!("kim.db.history.before-{last:04}")));
        assert_eq!(copies(&path), vec![copy.clone()]);

        // Encrypted like the history itself, where the build can.
        if file_key.is_some() {
            let raw = std::fs::read(&copy).unwrap();
            assert!(!raw.starts_with(b"SQLite format 3"));
        }
        // The copy opens with the same keys and holds what was there.
        std::fs::remove_file(&path).ok();
        for end in ["-wal", "-shm"] {
            let mut side = path.clone().into_os_string();
            side.push(end);
            std::fs::remove_file(side).ok();
        }
        std::fs::rename(&copy, &path).unwrap();
        let mut conn = {
            let mut options = SqliteConnectOptions::new()
                .filename(&path)
                .log_statements(tracing::log::LevelFilter::Off)
                .log_slow_statements(tracing::log::LevelFilter::Off, std::time::Duration::MAX);
            if let Some(file_key) = &file_key {
                options = options.pragma("key", heimdall_e2ee::cipher_pragma(file_key).to_string());
            }
            options.connect().await.unwrap()
        };
        let applied: Vec<i64> = block(
            sqlx::query_scalar("SELECT version FROM _sqlx_migrations ORDER BY version")
                .fetch_all(&mut conn),
        )
        .unwrap();
        assert!(!applied.contains(&last), "{applied:?}");
        assert!(!applied.is_empty());
        drop(conn);

        // Logging out for good deletes the copies with the history.
        std::fs::write(copy_path(&path, 3), "a copy").unwrap();
        destroy(&store).unwrap();
        assert_eq!(copies(&path), Vec::<PathBuf>::new());
        assert!(!path.exists());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_sent_message_is_known_again_once_by_its_sealed_bytes() {
        let mut h = open().await;
        h.keep_sent("room-a", &[1; 32], "uid-1").unwrap();
        h.keep_sent("room-a", &[2; 32], "uid-2").unwrap();
        // Another room, or other bytes: not ours.
        assert_eq!(h.take_sent("room-b", &[1; 32]).unwrap(), None);
        assert_eq!(h.take_sent("room-a", &[3; 32]).unwrap(), None);
        assert_eq!(
            h.take_sent("room-a", &[1; 32]).unwrap().as_deref(),
            Some("uid-1")
        );
        // Once: the server handing the same message back again is not ours.
        assert_eq!(h.take_sent("room-a", &[1; 32]).unwrap(), None);
        assert_eq!(
            h.take_sent("room-a", &[2; 32]).unwrap().as_deref(),
            Some("uid-2")
        );
    }

    fn text<'a>(room: &'a str, uid: &'a str, at: i64, t: &'a str) -> NewItem<'a> {
        NewItem {
            room,
            seq: 0,
            at,
            from: "kim@example.org",
            own: false,
            uid,
            reply_to: None,
            content: NewContent::Text(t),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn replies_know_what_they_answer_while_it_is_kept() {
        let mut h = open().await;
        let Kept::New(first) = h
            .add(text("room-a", "uid-1", 100, "where are you"))
            .unwrap()
        else {
            panic!()
        };
        let reply = |uid: &'static str, to: &'static str| NewItem {
            reply_to: Some(to),
            ..text("room-a", uid, 200, "on my way")
        };
        let Kept::New(answer) = h.add(reply("uid-2", "uid-1")).unwrap() else {
            panic!()
        };
        // Known: the original's number here, its sender and its start.
        let Some(Reply { uid, original }) = &answer.reply else {
            panic!()
        };
        assert_eq!(uid, "uid-1");
        assert_eq!(
            *original,
            Original::Known {
                id: first.id,
                from: "kim@example.org".into(),
                name: "kim@example.org".into(),
                own: false,
                excerpt: "where are you".into(),
            }
        );
        assert!(
            answer
                .line()
                .ends_with(", replying to kim@example.org, \"where are you\": on my way")
        );
        assert_eq!(
            answer.announcement("Lobby").unwrap(),
            "kim@example.org in Lobby, replying to kim@example.org, \"where are you\": on my way"
        );
        assert_eq!(
            h.replies_to("room-a", "uid-1").unwrap(),
            vec![answer.clone()]
        );
        // The same id in another room is another message.
        let Kept::New(elsewhere) = h
            .add(NewItem {
                reply_to: Some("uid-1"),
                ..text("room-b", "uid-9", 200, "hello")
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(elsewhere.reply.unwrap().original, Original::Unknown);
        // An answer to something this device never had.
        let Kept::New(lost) = h.add(reply("uid-3", "uid-0")).unwrap() else {
            panic!()
        };
        assert_eq!(lost.reply.as_ref().unwrap().original, Original::Unknown);
        assert!(
            lost.line()
                .contains("replying to a message this computer does not have")
        );
        // The original is deleted: the answer stays, and says so.
        h.remove(first.id).unwrap();
        let after = h.item(answer.id).unwrap().unwrap();
        assert_eq!(after.reply.as_ref().unwrap().original, Original::Deleted);
        assert!(
            after
                .line()
                .contains("replying to a deleted message: on my way")
        );
        // Listed with the rest, and found again by id.
        let listed = h.items("room-a", 10).unwrap();
        assert_eq!(listed.len(), 2);
        assert_eq!(listed[0], after);
        assert_eq!(h.by_uid("room-a", "uid-2").unwrap().unwrap(), after);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn what_was_shown_is_remembered_by_name() {
        let mut h = open().await;
        assert_eq!(h.seen("motd"), None);
        h.set_seen("motd", Some("abc")).unwrap();
        h.set_seen("motd", Some("def")).unwrap();
        assert_eq!(h.seen("motd").as_deref(), Some("def"));
        assert_eq!(h.seen("other"), None);
        h.set_seen("motd", None).unwrap();
        assert_eq!(h.seen("motd"), None);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_changed_item_older_than_the_list_shown_stays_out_of_it() {
        let mut h = open().await;
        let mut ids = Vec::new();
        for (uid, at) in [("uid-1", 100), ("uid-2", 200), ("uid-3", 300)] {
            let Kept::New(item) = h.add(text("room-a", uid, at, "hello")).unwrap() else {
                panic!()
            };
            ids.push(item.id);
        }
        // The list shows the two newest.
        let mut shown = h.items("room-a", 2).unwrap();
        assert_eq!(shown.len(), 2);
        // One of them changes: replaced where it is.
        let second = h.item(ids[1]).unwrap().unwrap();
        assert_eq!(place(&mut shown, second), Placed::Changed(0));
        // The oldest, not shown, changes: it does not jump to the end.
        let first = h.item(ids[0]).unwrap().unwrap();
        assert_eq!(place(&mut shown, first.clone()), Placed::Outside);
        assert_eq!(shown.len(), 2);
        // A new one goes to the end.
        let Kept::New(new) = h.add(text("room-a", "uid-4", 400, "again")).unwrap() else {
            panic!()
        };
        assert_eq!(place(&mut shown, new.clone()), Placed::Added);
        assert_eq!(shown.last(), Some(&new));
        // An empty list takes anything.
        assert_eq!(place(&mut Vec::new(), first), Placed::Added);
    }

    #[test]
    fn excerpts_are_short() {
        assert_eq!(excerpt("  on my way "), "on my way");
        let long = "word ".repeat(40);
        let short = excerpt(&long);
        assert_eq!(short.chars().count(), EXCERPT_CHARS);
        assert!(short.ends_with('\u{2026}'));
        // Characters, not bytes.
        assert_eq!(
            excerpt(&"\u{e9}".repeat(EXCERPT_CHARS)).chars().count(),
            EXCERPT_CHARS
        );
        // An accent or an emoji made of several characters stays whole.
        assert_eq!(cut("e\u{301}e\u{301}", 1), "e\u{301}");
        assert_eq!(cut("👍🏽 yes", 1), "👍🏽");
        assert_eq!(cut("ok", 5), "ok");
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn items_are_kept_once_sealed_and_listed_in_order() {
        let mut h = open().await;
        let Kept::New(a) = h.add(text("r", "a", 20, "second")).unwrap() else {
            panic!()
        };
        h.add(text("r", "b", 10, "first")).unwrap();
        assert!(
            matches!(h.add(text("r", "a", 20, "again")).unwrap(), Kept::Copy),
            "a copy"
        );
        let items = h.items("r", 10).unwrap();
        let texts: Vec<_> = items
            .iter()
            .map(|i| match &i.kind {
                ItemKind::Text { text } => text.clone(),
                _ => panic!(),
            })
            .collect();
        assert_eq!(texts, ["first", "second"]);
        assert_eq!(items[0].from, "kim@example.org");
        // Sealed: the text is not in the database as is.
        let raw: Vec<u8> = block(
            sqlx::query_scalar("SELECT body FROM items WHERE id = ?")
                .bind(a.id)
                .fetch_one(&mut h.conn),
        )
        .unwrap();
        assert!(!raw.windows(6).any(|w| w == b"second"));
        // A copy with a number from the server gives the kept one its number.
        let mut again = text("r", "a", 20, "second");
        again.seq = 9;
        assert!(matches!(h.add(again).unwrap(), Kept::Numbered(_)));
        assert_eq!(h.by_seq("r", 9).unwrap().unwrap().id, a.id);
        // But never another: the server cannot move a number.
        assert!(h.number("r", "a", 12).unwrap().is_none());
        assert!(h.by_seq("r", 0).unwrap().is_none());
        // Deleted, it is not kept again when the server sends it again.
        h.remove(a.id).unwrap();
        assert!(matches!(
            h.add(text("r", "a", 20, "second")).unwrap(),
            Kept::Copy
        ));
        assert!(h.has("r", "a"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn turns_are_missed_until_played_and_their_audio_kept() {
        let mut h = open().await;
        let Kept::New(turn) = h
            .add(NewItem {
                room: "r",
                seq: 3,
                at: 5,
                from: "bo@example.org",
                own: false,
                uid: "t1",
                reply_to: None,
                content: NewContent::Voice {
                    millis: 1200,
                    frames: None,
                    heard: false,
                    codec: crate::audio::Codec::Opus,
                },
            })
            .unwrap()
        else {
            panic!()
        };
        assert!(turn.is_missed());
        assert_eq!(h.missed_counts().unwrap(), [("r".to_string(), 1)]);
        assert_eq!(h.next_missed("r", 0).unwrap().unwrap().id, turn.id);
        assert_eq!(h.frames(turn.id).unwrap(), None);
        h.set_frames(turn.id, &[vec![1, 2], vec![3]]).unwrap();
        assert_eq!(h.frames(turn.id).unwrap().unwrap(), [vec![1, 2], vec![3]]);
        h.set_heard(turn.id, true).unwrap();
        assert!(h.next_missed("r", 0).unwrap().is_none());
        assert!(matches!(
            h.item(turn.id).unwrap().unwrap().kind,
            ItemKind::Voice {
                heard: true,
                downloaded: true,
                ..
            }
        ));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn limits_cursors_and_clearing() {
        let mut h = open().await;
        h.set_limits(Limits {
            texts: 2,
            ..Limits::default()
        });
        for (i, uid) in ["a", "b", "c"].into_iter().enumerate() {
            h.add(text("r", uid, i as i64, uid)).unwrap();
        }
        assert_eq!(h.items("r", 10).unwrap().len(), 2, "the oldest went");
        assert_eq!(h.cursor("r"), (0, 0));
        h.advance("r", 5, 2).unwrap();
        h.advance("r", 4, 3).unwrap();
        assert_eq!(h.cursor("r"), (5, 3), "never back");
        h.clear(Some("r")).unwrap();
        assert!(h.items("r", 10).unwrap().is_empty());
    }

    /// Every build has SQLCipher: a build that links plain SQLite fails here.
    #[tokio::test(flavor = "multi_thread")]
    async fn the_whole_file_is_encrypted_with_its_key() {
        assert!(
            heimdall_e2ee::cipher_available().await,
            "this build links plain SQLite, not SQLCipher"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.db");
        {
            let mut h = History::open(Some(path.clone()), [1; 32], Some(&[5; 32]))
                .await
                .unwrap();
            h.add(text("room-one", "a", 1, "secret")).unwrap();
        }
        // Not a plain SQLite file, and the room's id is not readable in it.
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.starts_with(b"SQLite format 3"));
        assert!(!raw.windows(8).any(|w| w == b"room-one"));
        // Another file key, or none, does not open it; the right one does.
        assert!(
            History::open(Some(path.clone()), [1; 32], Some(&[6; 32]))
                .await
                .is_err()
        );
        assert!(
            History::open(Some(path.clone()), [1; 32], None)
                .await
                .is_err()
        );
        let mut h = History::open(Some(path), [1; 32], Some(&[5; 32]))
            .await
            .unwrap();
        assert_eq!(h.items("room-one", 10).unwrap().len(), 1);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn another_key_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("h.db");
        {
            let mut h = History::open(Some(path.clone()), [1; 32], None)
                .await
                .unwrap();
            h.add(text("r", "a", 1, "secret")).unwrap();
        }
        let mut other = History::open(Some(path), [2; 32], None).await.unwrap();
        assert!(other.items("r", 10).unwrap().is_empty());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_moved_channel_keeps_its_history_and_welcome() {
        let mut h = open().await;
        h.add(text("old", "a", 1, "one")).unwrap();
        h.add(text("old", "b", 2, "two")).unwrap();
        h.set_welcome("old", Some(b"hi")).unwrap();
        h.move_room("old", "new").unwrap();
        assert!(h.items("old", 10).unwrap().is_empty());
        let items = h.items("new", 10).unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(h.welcome("new").unwrap().as_deref(), Some(b"hi".as_slice()));
        assert!(h.welcome("old").unwrap().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn reactions_are_kept_counted_and_moved() {
        let mut h = open().await;
        h.add(text("old", "a", 1, "one")).unwrap();
        let kim = "kim@example.org";
        assert!(h.react("old", "a", kim, "👍", true).unwrap().is_some());
        // The same twice changes nothing; nor does taking back one not there.
        assert!(h.react("old", "a", kim, "👍", true).unwrap().is_none());
        assert!(h.react("old", "a", kim, "❤️", false).unwrap().is_none());
        // Each person keeps at most so many on one item.
        for i in 1..MAX_REACTIONS_EACH {
            assert!(
                h.react("old", "a", kim, &i.to_string(), true)
                    .unwrap()
                    .is_some()
            );
        }
        assert!(
            h.react("old", "a", kim, "one more", true)
                .unwrap()
                .is_none()
        );
        // Nor on an item not kept here.
        assert!(h.react("old", "zz", kim, "👍", true).unwrap().is_none());
        h.move_room("old", "new").unwrap();
        let items = h.items("new", 10).unwrap();
        assert_eq!(items[0].reactions.len(), MAX_REACTIONS_EACH);
        let has = |r: &[Reaction]| r.iter().any(|r| r.from == kim && r.emoji == "👍");
        assert!(has(&items[0].reactions));
        let item = h.react("new", "a", kim, "👍", false).unwrap().unwrap();
        assert!(!has(&item.reactions));
    }

    #[test]
    fn reactions_read_by_emoji_then_who() {
        let r = |name: &str, emoji: &str| Reaction {
            from: name.to_lowercase(),
            name: name.into(),
            own: name == "You",
            emoji: emoji.into(),
        };
        let mut item = HistoryItem {
            id: 1,
            room: "r".into(),
            seq: 0,
            uid: "u".into(),
            at: 0,
            from: "kim@example.org".into(),
            name: "Kim".into(),
            own: false,
            kind: ItemKind::Text { text: "hi".into() },
            reply: None,
            reactions: vec![r("Sam", "👍"), r("Bo", "❤️"), r("You", "👍")],
        };
        assert_eq!(
            item.reactions_words().unwrap(),
            "Reactions: 👍 from Sam and You; ❤️ from Bo"
        );
        item.reactions.clear();
        assert!(item.reactions_words().is_none());
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_long_history_moves_in_batches() {
        let mut h = open().await;
        for i in 0..450 {
            h.add(text("old", &format!("u{i}"), i, "x")).unwrap();
        }
        h.move_room("old", "new").unwrap();
        assert!(h.items("old", 1000).unwrap().is_empty());
        assert_eq!(h.items("new", 1000).unwrap().len(), 450);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn sealed_values_stay_with_their_item() {
        let mut h = open().await;
        h.add(text("r", "a", 1, "one")).unwrap();
        h.add(text("r", "b", 2, "two")).unwrap();
        // Someone with the file swaps the bodies: neither opens.
        block(
            sqlx::query(
                "UPDATE items SET body = (SELECT body FROM items WHERE uid = 'b') WHERE uid = 'a'",
            )
            .execute(&mut h.conn),
        )
        .unwrap();
        let items = h.items("r", 10).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].uid, "b");
    }
}
