//! Nudges, text messages, stored history and missed voice on this device
//! (see the messages proposal).
//!
//! Text is an MLS application message: sealed and signed by the sending
//! device's place in the room's group, with the sender encrypted too. The
//! server numbers and keeps it, unable to read it or to tell who sent it
//! from what it keeps. A message opens once, so what is opened is kept
//! here and never opened again. Turns are recorded by the
//! server as they are relayed, still sealed, for members who missed them.
//! What this device heard, sent or caught up on goes into its own history
//! ([`crate::history`]), sealed with a key only this device has.

use std::collections::VecDeque;
use std::time::Duration;

use heimdall_e2ee::{Member, Turn};
use heimdall_proto::Availability;
use heimdall_proto::{
    MAX_HISTORY_BATCH, MAX_TEXT_CHARS, Retention, RoomRequest, StoredMessage, Target, TurnInfo,
    from_b64, is_item_id, to_b64,
};
use tokio::time::Instant;

use super::{
    Event, Mic, NOTE_FRESH_SECONDS, Note, Out, Session, SignedNote, Speaker, Stamped, one_line,
    room, unix_now,
};
use crate::audio::Tone;

/// Under this name the history remembers the message of the day last said.
const MOTD_SEEN: &str = "motd";
use crate::history::{
    HistoryItem, ItemKind, Kept, MAX_REACTION_CHARS, MAX_REACTIONS_EACH, NewContent, NewItem,
    Original,
};

/// The stream number stored turns play on: apart from rooms' and Echo's.
pub(super) const REPLAY_STREAM: u32 = u32::MAX - 1;
/// The shortest Opus packets the apps send: 20 ms.
const FRAME: Duration = Duration::from_millis(20);
/// How far ahead of playback frames go to the speakers.
const LEAD: Duration = Duration::from_millis(300);
/// The pause between one missed turn and the next.
const NEXT_PAUSE: Duration = Duration::from_secs(1);
/// A second nudge from the same person within this is ignored.
const NUDGE_QUIET: Duration = Duration::from_secs(15);
/// The most frames of one turn recorded here: 8 MiB of 60-byte frames is
/// far more than any turn limit.
pub(super) const MAX_RECORDED: usize = 60_000;
/// The longest past epochs' keys are kept for reading stored history,
/// whatever the server says: text, then voice.
const MOST_TEXT_DAYS: u32 = 90;
const MOST_VOICE_HOURS: u32 = 7 * 24;
/// How long to wait for a turn being downloaded.
const DOWNLOAD_WAIT: Duration = Duration::from_secs(30);

/// A stored turn being played.
pub(super) struct Replay {
    room: String,
    item: i64,
    frames: VecDeque<Vec<u8>>,
    /// What its audio is encoded with.
    codec: crate::audio::Codec,
    /// How fast it plays, in percent, from when it starts.
    speed: u16,
    pushed: u32,
    /// When the next frame is due to be heard.
    next: Instant,
    /// Not started yet: waiting for the pause before it, or for its audio.
    started: bool,
    /// Go on to the next missed turn of the room afterwards.
    chain: bool,
    /// While its audio is being downloaded: when it was asked for.
    asked: Option<Instant>,
}

/// What a stored or live note said, once checked.
struct Checked {
    note: Note,
    member: Member,
    at: u64,
}

/// A message as opened: its id, its text, and who and when.
enum Opened {
    Text {
        uid: String,
        body: String,
        /// The id of the message it answers, if it says so.
        reply_to: Option<String>,
        checked: Checked,
    },
    Remove {
        uid: String,
        checked: Checked,
    },
    React {
        uid: String,
        emoji: String,
        on: bool,
        checked: Checked,
    },
}

/// A reaction as it may be kept: one line, short, not empty.
fn reaction_text(emoji: &str) -> Option<String> {
    let emoji = one_line(emoji.trim(), MAX_REACTION_CHARS);
    (!emoji.trim().is_empty()).then(|| emoji.trim().to_string())
}

fn days(n: u32) -> Duration {
    Duration::from_secs(u64::from(n.min(36_500)) * 86_400)
}

fn hours(n: u32) -> Duration {
    Duration::from_secs(u64::from(n.min(876_000)) * 3_600)
}

/// How long ago, for the user.
pub(super) fn ago(at: i64) -> String {
    // A hundred years at most, which jiff's spans hold.
    let secs = (unix_now() as i64 - at).clamp(0, 36_500 * 86_400);
    let span = match secs {
        0..=59 => return "just now".into(),
        60..=3599 => jiff::Span::new().minutes(secs / 60),
        3600..=86_399 => jiff::Span::new().hours(secs / 3600),
        _ => jiff::Span::new().days(secs / 86_400),
    };
    format!("{} ago", super::span_words(&span))
}

fn seconds(millis: u32) -> String {
    super::span_words(&jiff::Span::new().seconds(millis.div_ceil(1000)))
}

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    // --- signed notes, without the freshness check ------------------------

    /// A text message or deletion as sealed: the note, stamped with the
    /// time. MLS signs it with this device's key and pads it.
    fn text_plain(note: &Note) -> Option<Vec<u8>> {
        serde_json::to_vec(&Stamped {
            at: unix_now(),
            note: note.clone(),
        })
        .ok()
    }

    /// Checks a note's signature against the member who sealed it. Unlike
    /// live notes, stored ones may be old.
    fn check_signed(&self, id: &str, plain: &[u8], member: Member) -> Option<Checked> {
        let signed: SignedNote = serde_json::from_slice(plain).ok()?;
        let signature = from_b64(&signed.signature)?;
        if !member.verify(id, signed.body.as_bytes(), &signature) {
            tracing::warn!("a stored note whose signature does not match its sender");
            return None;
        }
        let stamped: Stamped = serde_json::from_str(&signed.body).ok()?;
        Some(Checked {
            note: stamped.note,
            member,
            at: stamped.at,
        })
    }

    /// Opens a message, live or from the server's store. It opens only
    /// once: a copy that comes again, and this device's own messages, give
    /// nothing. One signed after its epoch ended was made by someone who
    /// kept that epoch's keys, and one signed before the server could have
    /// kept it is an old one sent again: both are refused.
    fn open_message(&mut self, id: &str, data: &[u8]) -> Option<Opened> {
        let opened = match self.keys.open_text(id, data) {
            Ok(opened) => opened,
            Err(heimdall_e2ee::OpenError::Own | heimdall_e2ee::OpenError::Replayed) => {
                return None;
            }
            Err(e) => {
                tracing::debug!("a message that does not open: {e}");
                return None;
            }
        };
        // MLS checked the sender's signature: this is who sealed it.
        let member = opened.sender?;
        let stamped: Stamped = serde_json::from_slice(&opened.payload).ok()?;
        let checked = Checked {
            note: stamped.note,
            member,
            at: stamped.at,
        };
        if !self.in_window(checked.at, opened.ended, false) {
            tracing::debug!("a message signed outside its epoch or the server's window");
            return None;
        }
        match &checked.note {
            Note::Text {
                id: uid,
                body,
                reply_to,
            } if is_item_id(uid) => Some(Opened::Text {
                uid: uid.clone(),
                body: one_line(body, MAX_TEXT_CHARS),
                // An id that is not one, or its own: the message is kept
                // as one that answers nothing.
                reply_to: reply_to.clone().filter(|to| is_item_id(to) && to != uid),
                checked,
            }),
            Note::Remove { id: uid } if is_item_id(uid) => Some(Opened::Remove {
                uid: uid.clone(),
                checked,
            }),
            Note::React { id: uid, emoji, on } if is_item_id(uid) => {
                let emoji = reaction_text(emoji)?;
                Some(Opened::React {
                    uid: uid.clone(),
                    emoji,
                    on: *on,
                    checked,
                })
            }
            _ => None,
        }
    }

    /// Whether a note signed at `at`, opened with keys of an epoch that
    /// ended at `ended`, could be what it claims: signed before its epoch
    /// was over, and recently enough that the server may still keep it.
    fn in_window(&self, at: u64, ended: Option<i64>, voice: bool) -> bool {
        let slack = NOTE_FRESH_SECONDS as i64;
        let at = at as i64;
        if ended.is_some_and(|ended| at > ended + slack) {
            return false;
        }
        let r = self.server_retention;
        let window = if voice {
            hours(r.voice_hours.min(MOST_VOICE_HOURS))
        } else {
            days(r.text_days.min(MOST_TEXT_DAYS))
        };
        at + window.as_secs() as i64 + slack >= unix_now() as i64
    }

    /// Opens a stored turn's talk note: who talked, the turn's id and when.
    fn open_turn_note(
        &mut self,
        id: &str,
        epoch: u64,
        note: &[u8],
    ) -> Option<(Member, (Turn, crate::audio::Codec), u64)> {
        let opened = self.keys.open_stored_note(id, epoch, note)?;
        let checked = self.check_signed(id, &opened.payload, opened.sender?)?;
        if !self.in_window(checked.at, opened.ended, true) {
            tracing::debug!("a stored turn signed outside its epoch or the server's window");
            return None;
        }
        let Note::Talk { turn, codec } = checked.note else {
            return None;
        };
        let turn: Turn = from_b64(&turn)?.try_into().ok()?;
        Some((checked.member, (turn, codec), checked.at))
    }

    /// When an item was sent, for the list: the sender's clock, but never
    /// in the future, where it would stay the newest and outlive the rest.
    fn sent_at(at: u64) -> i64 {
        i64::try_from(at.min(unix_now())).unwrap_or(0)
    }

    /// Whether a sound and reading out are wanted for a conversation now:
    /// not when busy, nor for another conversation while solo is on.
    fn wants_alerts(&self, id: &str) -> bool {
        let solo_elsewhere = self
            .solo
            .as_ref()
            .is_some_and(|s| self.conversation_of(id).as_ref() != Some(s));
        !solo_elsewhere && self.vault.status.availability != Availability::Busy && !self.muted(id)
    }

    /// The token that deletes an item this device sent from the server's
    /// store. Only this device can make it, so the server need not know
    /// who sent what.
    pub(super) fn deletion_token(&self, id: &str, uid: &str) -> Vec<u8> {
        use hmac::Mac;
        let mut mac =
            <hmac::Hmac<sha2::Sha256> as hmac::KeyInit>::new_from_slice(&*self.removal_key)
                .expect("HMAC takes any key");
        mac.update(id.as_bytes());
        mac.update(&[0]);
        mac.update(uid.as_bytes());
        mac.finalize().into_bytes().to_vec()
    }

    /// What the server keeps instead: the token's hash.
    pub(super) fn owner(&self, id: &str, uid: &str) -> Vec<u8> {
        use sha2::Digest;
        sha2::Sha256::digest(self.deletion_token(id, uid)).to_vec()
    }

    /// An item with its sender's name as the user knows them, and, for a
    /// reply, the name of who it answers.
    fn named(&self, mut item: HistoryItem) -> HistoryItem {
        item.name = if item.own {
            "You".into()
        } else {
            self.display(&item.from)
        };
        for r in &mut item.reactions {
            r.own = r.from == self.address;
            r.name = if r.own {
                "You".into()
            } else {
                self.display(&r.from)
            };
        }
        if let Some(reply) = &mut item.reply
            && let Original::Known {
                from, name, own, ..
            } = &mut reply.original
        {
            *name = if *own {
                "You".into()
            } else {
                self.display(from)
            };
        }
        item
    }

    fn conversation_of(&self, id: &str) -> Option<Target> {
        self.rooms.get(id).map(|r| r.conversation.clone())
    }

    /// Keeps an item and tells the UI. Returns it if it was new.
    fn keep(&mut self, id: &str, item: NewItem<'_>, live: bool) -> Option<HistoryItem> {
        let (kept, new) = match self.history.add(item) {
            Ok(Kept::New(item)) => (item, true),
            Ok(Kept::Numbered(item)) => (item, false),
            Ok(Kept::Copy) => return None,
            Err(e) => {
                tracing::warn!("could not keep a history item: {e:#}");
                return None;
            }
        };
        self.item_changed(id, kept.clone(), live && new);
        new.then_some(kept)
    }

    /// Tells the UI about an item, new or changed.
    fn item_changed(&mut self, id: &str, item: HistoryItem, live: bool) {
        if let Some(conversation) = self.conversation_of(id) {
            self.emit(Event::Item {
                conversation,
                item: self.named(item),
                live,
            });
        }
    }

    /// Says how many turns wait to be played, per conversation.
    pub(super) fn missed_changed(&mut self) {
        let counts = self.history.missed_counts().unwrap_or_default();
        let counts = counts
            .into_iter()
            .filter_map(|(id, n)| Some((self.conversation_of(&id)?, n)))
            .collect();
        self.emit(Event::Missed(counts));
    }

    // --- the server's settings --------------------------------------------

    /// How long the server keeps history, as it said at login: the keys
    /// to open it are kept as long, and no longer.
    pub(super) fn server_history(&mut self, history: Retention) {
        self.server_retention = history;
        self.keys.keep_history_keys(
            days(history.text_days.min(MOST_TEXT_DAYS)),
            hours(history.voice_hours.min(MOST_VOICE_HOURS)),
        );
    }

    /// A conversation is gone from this device: so are its history and
    /// the keys kept to read what the server stored of it.
    pub(super) fn forget_history(&mut self, id: &str) {
        if self.replay.as_ref().is_some_and(|r| r.room == id) {
            self.stop_replay();
        }
        if let Err(e) = self.history.drop_room(id) {
            tracing::warn!("deleting a conversation's history: {e:#}");
        }
        self.keys.drop_history_keys(id);
    }

    pub(super) fn announcement(&mut self, at: i64, text: String) {
        let text = one_line(&text, heimdall_proto::MAX_ANNOUNCEMENT_CHARS);
        self.speaker.tone(Tone::Announcement);
        self.say(format!("Announcement from the server: {text}"));
        self.emit(Event::Announcement { text, at });
    }

    /// The server's message of the day, at login or as it changes. At
    /// login it is said only if it is not the one this device said last:
    /// it is for reading once, not at every login. [`Command::Motd`] says
    /// it again.
    pub(super) fn motd(&mut self, motd: Option<String>, login: bool) {
        use sha2::Digest;
        let motd = motd
            .map(|m| one_line(&m, heimdall_proto::MAX_ANNOUNCEMENT_CHARS))
            .filter(|m| !m.is_empty());
        let hash = motd
            .as_ref()
            .map(|m| heimdall_proto::to_b64(&sha2::Sha256::digest(m.as_bytes())));
        let known = login && hash.is_some() && self.history.seen(MOTD_SEEN) == hash;
        if let Some(m) = &motd
            && !known
        {
            self.say(if login {
                format!("Message of the day: {m}")
            } else {
                format!("New message of the day: {m}")
            });
        }
        let _ = self.history.set_seen(MOTD_SEEN, hash.as_deref());
        self.motd_now = motd.clone();
        self.emit(Event::Motd(motd));
    }

    /// Says the message of the day again.
    pub(super) fn say_motd(&mut self) {
        match self.motd_now.clone() {
            Some(m) => self.say(format!("Message of the day: {m}")),
            None => self.say("The server has no message of the day."),
        }
    }

    // --- catching up ------------------------------------------------------

    /// A room is open on the server and its keys are here: fetch what was
    /// said in it since this device last caught up.
    pub(super) fn catch_up(&mut self, id: &str) -> Vec<Out> {
        let Some(r) = self.rooms.get_mut(id) else {
            return Vec::new();
        };
        if !r.opened || !r.secured || std::mem::replace(&mut r.caught_up, true) {
            return Vec::new();
        }
        let (retention, last) = (r.retention, r.last);
        let (mut text, mut voice) = self.history.cursor(id);
        if last < text.max(voice) {
            // The server's numbers started over: the room was made again.
            let _ = self.history.reset_cursor(id);
            (text, voice) = (0, 0);
        }
        let mut out = Vec::new();
        if retention.keeps_text() && last > text {
            out.push(room(RoomRequest::History {
                room: id.to_string(),
                after: text,
                limit: MAX_HISTORY_BATCH,
            }));
        }
        if retention.keeps_voice() && last > voice {
            out.push(room(RoomRequest::Missed {
                room: id.to_string(),
                after: voice,
            }));
        }
        out
    }

    /// A page of stored messages.
    pub(super) fn history_page(
        &mut self,
        id: String,
        messages: Vec<StoredMessage>,
        more: bool,
    ) -> Vec<Out> {
        let (before, _) = self.history.cursor(&id);
        let mut new = 0;
        let mut last = None;
        for m in messages {
            last = Some(m.seq);
            if self.stored_message(&id, m.seq, &m.data, false).is_some() {
                new += 1;
            }
        }
        // Only forward: a server sending the same page again gets no more
        // requests for it.
        let last = last.filter(|l| *l > before);
        if let Some(last) = last {
            let _ = self.history.advance(&id, last, 0);
        }
        if new > 0
            && let Some(conversation) = self.conversation_of(&id)
        {
            let name = super::target_name(&conversation).to_string();
            self.say(match new {
                1 => format!("1 new message in {name}."),
                n => format!("{n} new messages in {name}."),
            });
        }
        match (more, last) {
            (true, Some(after)) => vec![room(RoomRequest::History {
                room: id,
                after,
                limit: MAX_HISTORY_BATCH,
            })],
            _ => Vec::new(),
        }
    }

    /// A message, live (`live`) or from the server's store. Returns it if
    /// it was new here, with whether it is new enough to announce.
    fn stored_message(
        &mut self,
        id: &str,
        seq: u64,
        data: &[u8],
        live: bool,
    ) -> Option<HistoryItem> {
        let Some(opened) = self.open_message(id, data) else {
            // One of this device's own, coming back with its number: found
            // by the hash of its sealed bytes, as it cannot be opened here.
            self.number_own(id, seq, data);
            return None;
        };
        let (uid, body, reply_to, checked) = match opened {
            Opened::Text {
                uid,
                body,
                reply_to,
                checked,
            } => (uid, body, reply_to, checked),
            Opened::Remove { uid, checked } => {
                self.removal(id, &uid, &checked.member);
                return None;
            }
            Opened::React {
                uid,
                emoji,
                on,
                checked,
            } => {
                let live = live && checked.at.abs_diff(unix_now()) <= NOTE_FRESH_SECONDS;
                self.reaction(id, &uid, &emoji, on, &checked.member, live);
                return None;
            }
        };
        // Someone in the group who should not be is not heard, live or
        // stored.
        if !self.policy(id).trusted(&checked.member) {
            return None;
        }
        // Sent again long after: kept, but not as news.
        let live = live && checked.at.abs_diff(unix_now()) <= NOTE_FRESH_SECONDS;
        let own = checked.member.address == self.address;
        let at = Self::sent_at(checked.at);
        self.keep(
            id,
            NewItem {
                room: id,
                seq,
                at,
                from: &checked.member.address,
                own,
                uid: &uid,
                reply_to: reply_to.as_deref(),
                content: NewContent::Text(&body),
            },
            live,
        )
    }

    /// A message relayed live, ours included (with its number).
    pub(super) fn message(&mut self, id: String, seq: u64, data: Vec<u8>) {
        if !self.rooms.get(&id).is_some_and(|r| r.opened) {
            return;
        }
        let item = self.stored_message(&id, seq, &data, true);
        if seq > 0 && self.rooms.get(&id).is_some_and(|r| r.caught_up) {
            let _ = self.history.advance(&id, seq, 0);
        }
        if let Some(item) =
            item.filter(|i| !i.own && i.at.abs_diff(unix_now() as i64) <= NOTE_FRESH_SECONDS)
            && self.wants_alerts(&id)
        {
            let to_you = matches!(
                &item.reply,
                Some(crate::history::Reply {
                    original: crate::history::Original::Known { own: true, .. },
                    ..
                })
            );
            self.speaker
                .tone(if to_you { Tone::Reply } else { Tone::Message });
            if let (ItemKind::Text { text }, Some(conversation)) =
                (&item.kind, self.conversation_of(&id))
            {
                let from = self.display(&item.from);
                let title = match &conversation {
                    Target::Channel(c) => format!("{from} in {c}"),
                    Target::Contact(_) => from,
                };
                let body = text.clone();
                self.notify(&title, &body);
            }
        }
    }

    /// The server numbered a message this device sent: its item here
    /// gets the number, which deleting it for everyone needs.
    fn number_own(&mut self, id: &str, seq: u64, data: &[u8]) {
        use sha2::Digest;
        if seq == 0 {
            return;
        }
        let hash = sha2::Sha256::digest(data);
        let Ok(Some(uid)) = self.history.take_sent(id, &hash) else {
            return;
        };
        if let Ok(Some(item)) = self.history.number(id, &uid, seq) {
            self.item_changed(id, item, false);
        }
    }

    /// A reaction from a member of the room's group, to an item kept
    /// here. Said when it is new and to one of ours.
    fn reaction(&mut self, id: &str, uid: &str, emoji: &str, on: bool, by: &Member, live: bool) {
        if !self.policy(id).trusted(by) {
            return;
        }
        let Ok(Some(item)) = self.history.react(id, uid, &by.address, emoji, on) else {
            return;
        };
        if live
            && on
            && item.own
            && by.address != self.address
            && let Some(conversation) = self.conversation_of(id)
        {
            let who = self.display(&by.address);
            let place = match &conversation {
                Target::Channel(name) => format!(" in {name}"),
                Target::Contact(_) => String::new(),
            };
            self.say(format!(
                "{who} reacted {emoji} to your message{place}: {}",
                item.excerpt()
            ));
            if self.wants_alerts(id) {
                self.speaker.tone(Tone::Reaction);
                self.notify(
                    &format!("{who} reacted {emoji}"),
                    &format!("To your message{place}: {}", item.excerpt()),
                );
            }
        }
        self.item_changed(id, item, false);
    }

    /// Reacts to an item, or takes the reaction back: kept here, and
    /// sent to the others sealed like a message.
    pub(super) fn react(&mut self, of: Target, item: i64, emoji: &str, on: bool) -> Vec<Out> {
        let Some(id) = self.room_of(&of) else {
            return Vec::new();
        };
        let Ok(Some(found)) = self.history.item(item) else {
            return Vec::new();
        };
        if found.room != id {
            return Vec::new();
        }
        let Some(emoji) = reaction_text(emoji) else {
            self.say("Type an emoji or a short word to react with.");
            return Vec::new();
        };
        let note = Note::React {
            id: found.uid.clone(),
            emoji: emoji.clone(),
            on,
        };
        let Some(data) =
            Self::text_plain(&note).and_then(|plain| self.keys.seal_text(&id, &plain).ok())
        else {
            self.say("Encryption for this conversation is not ready. Try again in a moment.");
            return Vec::new();
        };
        let me = self.address.clone();
        if let Ok(Some(changed)) = self.history.react(&id, &found.uid, &me, &emoji, on) {
            self.item_changed(&id, changed, false);
        } else if on {
            self.say(format!(
                "You can keep at most {MAX_REACTIONS_EACH} reactions on one message."
            ));
            return Vec::new();
        }
        vec![room(RoomRequest::Message {
            room: id,
            data,
            owner: None,
        })]
    }

    /// A note deleting a message or turn for everyone, from the member
    /// MLS says sealed it: done here if they sent the item, or their
    /// account is one of the channel's admins.
    fn removal(&mut self, id: &str, uid: &str, by: &Member) {
        let kept = self.history.by_uid(id, uid).ok().flatten();
        let by_sender = kept.as_ref().is_some_and(|i| i.from == by.address);
        let by_admin =
            self.admin_keys(id).contains(&by.identity_key) && self.policy(id).trusted(by);
        if !by_sender && !by_admin {
            tracing::debug!("a deletion by someone who may not");
            return;
        }
        let _ = self.history.forget(id, uid);
        let Some(item) = kept else {
            return;
        };
        let _ = self.history.remove(item.id);
        if self.replay.as_ref().is_some_and(|r| r.item == item.id) {
            self.stop_replay();
        }
        if let Some(conversation) = self.conversation_of(id) {
            self.emit(Event::ItemRemoved {
                conversation,
                id: item.id,
            });
        }
        self.answers_changed(id, uid);
        if item.is_missed() {
            self.missed_changed();
        }
    }

    /// The item `uid` of a room is gone: the messages that answer it now
    /// say so, where they are shown.
    fn answers_changed(&mut self, id: &str, uid: &str) {
        for answer in self.history.replies_to(id, uid).unwrap_or_default() {
            self.item_changed(id, answer, false);
        }
    }

    /// Stored turns this device has not heard: they wait to be played.
    pub(super) fn missed_turns(
        &mut self,
        id: String,
        turns: Vec<TurnInfo>,
        more: bool,
    ) -> Vec<Out> {
        let (_, before) = self.history.cursor(&id);
        let mut new = 0;
        let mut last = None;
        for t in turns {
            last = Some(t.seq);
            if self.stored_turn(&id, &t).is_some_and(|i| i.is_missed()) {
                new += 1;
            }
        }
        let last = last.filter(|l| *l > before);
        if let Some(last) = last {
            let _ = self.history.advance(&id, 0, last);
        }
        if new > 0 {
            if self.wants_alerts(&id) {
                self.speaker.tone(Tone::Missed);
            }
            if let Some(conversation) = self.conversation_of(&id) {
                let name = super::target_name(&conversation).to_string();
                self.say(match new {
                    1 => format!("1 missed voice message in {name}."),
                    n => format!("{n} missed voice messages in {name}."),
                });
            }
            self.missed_changed();
        }
        match (more, last) {
            (true, Some(after)) => vec![room(RoomRequest::Missed { room: id, after })],
            _ => Vec::new(),
        }
    }

    /// A turn the server stored: numbered here if this device heard it,
    /// otherwise kept as missed. Returns the item if it is new here.
    fn stored_turn(&mut self, id: &str, t: &TurnInfo) -> Option<HistoryItem> {
        let (member, (turn, codec), at) = self.open_turn_note(id, t.epoch, &t.note)?;
        if !self.policy(id).trusted(&member) {
            return None;
        }
        let uid = to_b64(&turn);
        if self.history.has(id, &uid) {
            if let Ok(Some(item)) = self.history.number(id, &uid, t.seq) {
                self.item_changed(id, item, false);
            }
            return None;
        }
        let own = member.address == self.address;
        self.keep(
            id,
            NewItem {
                room: id,
                seq: t.seq,
                at: Self::sent_at(at),
                from: &member.address,
                own,
                uid: &uid,
                reply_to: None,
                content: NewContent::Voice {
                    millis: t.millis,
                    frames: None,
                    heard: own,
                    codec,
                },
            },
            false,
        )
    }

    /// The server stored a turn just relayed.
    pub(super) fn turn_stored(&mut self, id: String, t: TurnInfo) {
        if !self.rooms.get(&id).is_some_and(|r| r.opened) {
            return;
        }
        let missed = self.stored_turn(&id, &t).is_some_and(|i| i.is_missed());
        if self.rooms.get(&id).is_some_and(|r| r.caught_up) {
            let _ = self.history.advance(&id, 0, t.seq);
        }
        if missed {
            self.missed_changed();
        }
    }

    /// A turn heard live, or our own, is over: kept with its audio.
    pub(super) fn keep_turn(
        &mut self,
        id: &str,
        from: &str,
        (turn, codec): (&Turn, crate::audio::Codec),
        at: u64,
        millis: u32,
        mut frames: Vec<(u64, Vec<u8>)>,
    ) {
        if frames.is_empty() {
            return;
        }
        frames.sort_by_key(|(n, _)| *n);
        let frames: Vec<Vec<u8>> = frames.into_iter().map(|(_, f)| f).collect();
        let uid = to_b64(turn);
        // The server may say it stored the turn before it is over here
        // (playout runs behind the relay): kept then as missed, with no
        // audio. It was heard, and this is its audio.
        if let Ok(Some(kept)) = self.history.by_uid(id, &uid) {
            if let ItemKind::Voice {
                heard, downloaded, ..
            } = kept.kind
                && (!heard || !downloaded)
            {
                if !downloaded {
                    let _ = self.history.set_frames(kept.id, &frames);
                }
                if !heard {
                    let _ = self.history.set_heard(kept.id, true);
                }
                if let Ok(Some(item)) = self.history.item(kept.id) {
                    self.item_changed(id, item, false);
                }
                if !heard {
                    self.missed_changed();
                }
            }
            return;
        }
        self.keep(
            id,
            NewItem {
                room: id,
                seq: 0,
                at: Self::sent_at(at),
                from,
                own: from == self.address,
                uid: &uid,
                reply_to: None,
                content: NewContent::Voice {
                    millis,
                    frames: Some(&frames),
                    heard: true,
                    codec,
                },
            },
            false,
        );
    }

    /// The server deleted a stored item. A turn not downloaded can no
    /// longer be played, so it goes; anything this device has a copy of
    /// stays, unless its sender or an admin says otherwise in a signed note
    /// (see [`Session::removal`]).
    pub(super) fn removed(&mut self, id: String, seq: u64) {
        let Ok(Some(item)) = self.history.by_seq(&id, seq) else {
            return;
        };
        if !matches!(
            item.kind,
            ItemKind::Voice {
                downloaded: false,
                ..
            }
        ) {
            return;
        }
        let _ = self.history.remove(item.id);
        if self.replay.as_ref().is_some_and(|r| r.item == item.id) {
            self.stop_replay();
        }
        if let Some(conversation) = self.conversation_of(&id) {
            self.emit(Event::ItemRemoved {
                conversation,
                id: item.id,
            });
        }
        if item.is_missed() {
            self.missed_changed();
        }
    }

    pub(super) fn retention_changed(&mut self, id: String, retention: Retention) {
        let Some(r) = self.rooms.get_mut(&id) else {
            return;
        };
        if r.retention == retention {
            return;
        }
        r.retention = retention;
        let conversation = r.conversation.clone();
        self.emit(Event::Retention {
            conversation,
            retention,
        });
    }

    // --- sending ----------------------------------------------------------

    /// The room of a conversation that can take messages now, or why not.
    fn ready_room(&mut self, to: &Target) -> Result<String, String> {
        let name = super::target_name(to).to_string();
        let Some(id) = self.room_of(to) else {
            return Err(format!("{name} is not in your lists."));
        };
        if let Target::Contact(_) = to
            && let Some(c) = self.contact(&name).cloned()
        {
            if !self.mutual(&c) {
                return Err(format!("{name} has not accepted your contact request yet."));
            }
            if c.new_key.is_some() {
                return Err(format!(
                    "{name}'s keys changed since you verified them. Verify or accept the new keys first."
                ));
            }
        }
        if !self.keys.is_ready(&id)
            || self.keys.is_waiting(&id)
            || !self.rooms.get(&id).is_some_and(|r| r.opened)
        {
            return Err(format!(
                "Encryption for {name} is still being set up. Try again in a moment."
            ));
        }
        if !self.room_clean(&id) {
            return Err(format!(
                "Checking who is in {name} and removing anyone who should not be there. Try again in a moment."
            ));
        }
        Ok(id)
    }

    pub(super) fn send_message(
        &mut self,
        to: Target,
        text: String,
        reply_to: Option<i64>,
    ) -> Vec<Out> {
        let text = one_line(&text, usize::MAX);
        if text.is_empty() {
            return Vec::new();
        }
        if text.chars().count() > MAX_TEXT_CHARS {
            self.say(format!(
                "That message is too long: at most {MAX_TEXT_CHARS} characters."
            ));
            return Vec::new();
        }
        let id = match self.ready_room(&to) {
            Ok(id) => id,
            Err(why) => {
                self.speaker.tone(Tone::Busy);
                self.say(why);
                return Vec::new();
            }
        };
        // What it answers: an item of this conversation still kept here.
        // One that is gone (deleted meanwhile, say) is not pointed at; the
        // message goes all the same, as the user wrote it to be sent.
        let answered = reply_to.and_then(|item| {
            self.history
                .item(item)
                .ok()
                .flatten()
                .filter(|found| found.room == id)
        });
        if reply_to.is_some() && answered.is_none() {
            self.say("The message you are answering is no longer on this computer, so yours is sent as a message of its own.");
        }
        let reply_uid = answered.map(|found| found.uid);
        let uid = uuid::Uuid::now_v7().to_string();
        let note = Note::Text {
            id: uid.clone(),
            body: text.clone(),
            reply_to: reply_uid.clone(),
        };
        let Some(data) =
            Self::text_plain(&note).and_then(|plain| self.keys.seal_text(&id, &plain).ok())
        else {
            self.say(format!(
                "Encryption for {} is not ready.",
                super::target_name(&to)
            ));
            return Vec::new();
        };
        // This device cannot open its own message when it comes back with
        // its number: it is known again by the hash of its sealed bytes.
        {
            use sha2::Digest;
            if let Err(e) = self
                .history
                .keep_sent(&id, &sha2::Sha256::digest(&data), &uid)
            {
                tracing::warn!("remembering a sent message: {e:#}");
            }
        }
        let address = self.address.clone();
        self.keep(
            &id,
            NewItem {
                room: &id,
                seq: 0,
                at: unix_now() as i64,
                from: &address,
                own: true,
                uid: &uid,
                reply_to: reply_uid.as_deref(),
                content: NewContent::Text(&text),
            },
            true,
        );
        self.speaker.tone(Tone::MessageSent);
        self.count_sent(&id);
        let owner = Some(self.owner(&id, &uid));
        vec![room(RoomRequest::Message {
            room: id,
            data,
            owner,
        })]
    }

    pub(super) fn nudge(&mut self, to: Target) -> Vec<Out> {
        let name = super::target_name(&to).to_string();
        let id = match self.ready_room(&to) {
            Ok(id) => id,
            Err(why) => {
                self.say(why);
                return Vec::new();
            }
        };
        let admin = match &to {
            Target::Channel(_) => match self.admin_signature(&id, "nudge") {
                Some(sig) => Some(sig),
                None => {
                    self.say(format!("Only {name}'s staff can nudge the whole channel."));
                    return Vec::new();
                }
            },
            Target::Contact(_) => None,
        };
        let Some(data) = self.seal(&id, &Note::Nudge) else {
            return Vec::new();
        };
        self.say(format!("Nudged {name}."));
        vec![room(RoomRequest::Nudge {
            room: id,
            data,
            admin,
        })]
    }

    pub(super) fn nudged(&mut self, id: String, data: Vec<u8>) {
        let Some(conversation) = self
            .rooms
            .get(&id)
            .filter(|r| r.opened)
            .map(|r| r.conversation.clone())
        else {
            return;
        };
        let Some((Note::Nudge, member)) = self.open_note(&id, &data) else {
            return;
        };
        if member.address == self.address {
            return;
        }
        let now = std::time::Instant::now();
        self.nudges
            .retain(|_, at| now.duration_since(*at) < NUDGE_QUIET);
        // One ignored does not make the quiet time longer.
        if self.nudges.contains_key(&member.address) {
            return;
        }
        self.nudges.insert(member.address.clone(), now);
        // Solo on another conversation, or this one muted: kept quiet.
        if self.solo.as_ref().is_some_and(|s| *s != conversation) || self.muted(&id) {
            return;
        }
        let from = self.display(&member.address);
        if self.vault.status.availability != heimdall_proto::Availability::Busy {
            self.speaker.tone(Tone::Nudge);
        }
        self.say(match &conversation {
            Target::Channel(c) => format!("{from} nudged {c}."),
            Target::Contact(_) => format!("{from} nudged you."),
        });
        let body = match &conversation {
            Target::Channel(c) => format!("{from} nudged {c}."),
            Target::Contact(_) => format!("{from} nudged you."),
        };
        self.notify("Nudge", &body);
        self.emit(Event::Nudged { conversation, from });
    }

    pub(super) fn set_retention(&mut self, to: Target, retention: Retention) -> Vec<Out> {
        match &to {
            Target::Channel(c) => {
                let c = c.clone();
                self.moderate(&c, super::Moderate::History(retention))
            }
            Target::Contact(name) => {
                let Some(id) = self.room_of(&to) else {
                    self.say(format!("{name} is not in your lists."));
                    return Vec::new();
                };
                vec![room(RoomRequest::SetRetention {
                    room: id,
                    retention,
                })]
            }
        }
    }

    // --- this device's history ---------------------------------------------

    pub(super) fn show_history(&mut self, of: Target) {
        let Some(id) = self.room_of(&of) else {
            return;
        };
        match self.history.items(&id, self.history_shown) {
            Ok(items) => {
                let items = items.into_iter().map(|i| self.named(i)).collect();
                self.emit(Event::History {
                    conversation: of,
                    items,
                })
            }
            Err(e) => self.say(format!("Could not read the history: {e:#}")),
        }
    }

    /// Deletes an item from this device and, with `everywhere`, from the
    /// server: one's own, or anyone's for a channel's admins.
    pub(super) fn delete_item(&mut self, of: Target, item: i64, everywhere: bool) -> Vec<Out> {
        let Some(id) = self.room_of(&of) else {
            return Vec::new();
        };
        let Ok(Some(found)) = self.history.item(item) else {
            return Vec::new();
        };
        if found.room != id {
            return Vec::new();
        }
        let mut out = Vec::new();
        if everywhere {
            // Others' devices are told in a note sealed as a message is,
            // which says who sent it: they take it from the item's sender,
            // or from one of the channel's admins.
            let admin = matches!(&of, Target::Channel(c) if self.is_admin_of(c));
            if !found.own && !admin {
                self.say("Only its sender, or the channel's staff, can delete it for everyone.");
                return out;
            }
            let note = Note::Remove {
                id: found.uid.clone(),
            };
            match Self::text_plain(&note).and_then(|plain| self.keys.seal_text(&id, &plain).ok()) {
                Some(data) => out.push(room(RoomRequest::Message {
                    room: id.clone(),
                    data,
                    owner: None,
                })),
                None => {
                    self.say(
                        "Encryption for this conversation is not ready. Try again in a moment.",
                    );
                    return out;
                }
            }
            // And the server deletes its copy.
            if found.seq > 0 {
                let token = found.own.then(|| self.deletion_token(&id, &found.uid));
                let admin = (!found.own)
                    .then(|| self.admin_signature(&id, &format!("remove {}", found.seq)))
                    .flatten();
                out.push(room(RoomRequest::Remove {
                    room: id.clone(),
                    seq: found.seq,
                    admin,
                    token,
                }));
            }
        }
        let _ = self.history.remove(item);
        if self.replay.as_ref().is_some_and(|r| r.item == item) {
            self.stop_replay();
        }
        self.emit(Event::ItemRemoved {
            conversation: of,
            id: item,
        });
        self.answers_changed(&id, &found.uid);
        if found.is_missed() {
            self.missed_changed();
        }
        out
    }

    pub(super) fn clear_history(&mut self, of: Option<Target>) {
        let room = match &of {
            Some(t) => match self.room_of(t) {
                Some(id) => Some(id),
                None => return,
            },
            None => None,
        };
        if room.is_none() || self.replay.as_ref().map(|r| &r.room) == room.as_ref() {
            self.stop_replay();
        }
        match self.history.clear(room.as_deref()) {
            Ok(()) => {
                self.say(match &of {
                    Some(t) => format!("Cleared the history of {}.", super::target_name(t)),
                    None => "Cleared the history of every conversation.".into(),
                });
                // Lists showing it are emptied.
                let cleared: Vec<Target> = match &of {
                    Some(t) => vec![t.clone()],
                    None => self
                        .rooms
                        .values()
                        .map(|r| r.conversation.clone())
                        .collect(),
                };
                for conversation in cleared {
                    self.emit(Event::History {
                        conversation,
                        items: Vec::new(),
                    });
                }
                self.missed_changed();
            }
            Err(e) => self.say(format!("Could not clear the history: {e:#}")),
        }
    }

    pub(super) fn mark_heard(&mut self, of: Target, item: i64, heard: bool) {
        let Some(id) = self.room_of(&of) else {
            return;
        };
        if let Ok(Some(found)) = self.history.item(item)
            && found.room == id
            && let ItemKind::Voice { .. } = found.kind
        {
            let _ = self.history.set_heard(item, heard);
            if let Ok(Some(found)) = self.history.item(item) {
                self.emit(Event::Item {
                    conversation: of,
                    item: self.named(found),
                    live: false,
                });
            }
            self.missed_changed();
        }
    }

    // --- playing stored turns ---------------------------------------------

    /// Plays the next missed turn of a conversation, then the ones after.
    pub(super) fn play_missed(&mut self, of: Target) -> Vec<Out> {
        let Some(id) = self.room_of(&of) else {
            return Vec::new();
        };
        match self.history.next_missed(&id, 0) {
            Ok(Some(item)) => self.play(id, item, true, false),
            _ => {
                self.say(format!(
                    "No missed voice messages in {}.",
                    super::target_name(&of)
                ));
                Vec::new()
            }
        }
    }

    pub(super) fn play_item(&mut self, of: Target, item: i64) -> Vec<Out> {
        let Some(id) = self.room_of(&of) else {
            return Vec::new();
        };
        match self.history.item(item) {
            Ok(Some(found)) if found.room == id => self.play(id, found, false, false),
            _ => Vec::new(),
        }
    }

    pub(super) fn play_again(&mut self) -> Vec<Out> {
        let Some((id, item)) = self.last_played.clone() else {
            self.say("Nothing played yet.");
            return Vec::new();
        };
        match self.history.item(item) {
            Ok(Some(found)) => self.play(id, found, false, false),
            _ => Vec::new(),
        }
    }

    /// Plays a stored turn, downloading it first if need be.
    fn play(&mut self, id: String, item: HistoryItem, chain: bool, paused: bool) -> Vec<Out> {
        self.play_frames(id, item, chain, paused, None)
    }

    /// Plays a stored turn: `frames` if given (just downloaded), else those
    /// kept here, else downloads them.
    fn play_frames(
        &mut self,
        id: String,
        item: HistoryItem,
        chain: bool,
        paused: bool,
        fetched: Option<Vec<Vec<u8>>>,
    ) -> Vec<Out> {
        let ItemKind::Voice { millis, .. } = item.kind else {
            return Vec::new();
        };
        self.stop_replay();
        // Downloaded already: never asked for again from here.
        let paused_download = fetched.is_some();
        let kept = match fetched {
            Some(frames) => Ok(Some(frames)),
            None => self.history.frames(item.id),
        };
        let frames = match kept {
            Ok(Some(frames)) => frames,
            _ if item.seq > 0 && !paused_download => {
                self.say("Downloading the voice message.");
                self.replay = Some(Replay {
                    room: id.clone(),
                    item: item.id,
                    frames: VecDeque::new(),
                    codec: crate::audio::Codec::Opus,
                    speed: 100,
                    pushed: 0,
                    next: Instant::now(),
                    started: false,
                    chain,
                    asked: Some(Instant::now()),
                });
                self.downloading = Some((id.clone(), item.seq));
                return vec![room(RoomRequest::FetchTurn {
                    room: id,
                    seq: item.seq,
                })];
            }
            _ => {
                self.say("That voice message is no longer available.");
                return Vec::new();
            }
        };
        let who = if item.own {
            "You".to_string()
        } else {
            self.display(&item.from)
        };
        self.say(format!("{who}, {}, {}.", ago(item.at), seconds(millis)));
        self.last_played = Some((id.clone(), item.id));
        let wait = if paused { NEXT_PAUSE } else { Duration::ZERO };
        self.replay = Some(Replay {
            room: id,
            item: item.id,
            frames: frames.into(),
            codec: self.history.codec(item.id),
            speed: 100,
            pushed: 0,
            next: Instant::now() + wait + LEAD,
            started: false,
            chain,
            asked: None,
        });
        Vec::new()
    }

    /// A downloaded turn: kept, and played if it was asked for.
    pub(super) fn turn_fetched(
        &mut self,
        id: String,
        seq: u64,
        epoch: u64,
        note: Vec<u8>,
        frames: Vec<Vec<u8>>,
    ) -> Vec<Out> {
        if self.downloading.as_ref() != Some(&(id.clone(), seq)) {
            return Vec::new();
        }
        self.downloading = None;
        let Ok(Some(item)) = self.history.by_seq(&id, seq) else {
            self.stop_replay();
            return Vec::new();
        };
        // It must be the turn asked for: the same id and talker as the one
        // listed, not another the server swapped in.
        let Some((member, (turn, _), _)) = self
            .open_turn_note(&id, epoch, &note)
            .filter(|(m, (t, _), _)| to_b64(t) == item.uid && m.address == item.from)
        else {
            self.say("That voice message could not be opened.");
            self.stop_replay();
            return Vec::new();
        };
        let mut opened: Vec<(u64, Vec<u8>)> = frames
            .iter()
            .filter_map(|f| self.keys.open_stored_audio(&id, epoch, &turn, f))
            // Only the talker the note named.
            .filter(|o| {
                o.sender
                    .as_ref()
                    .is_some_and(|s| s.address == member.address && s.device == member.device)
            })
            .map(|o| (o.counter, o.payload))
            .collect();
        // In order, each frame once.
        opened.sort_by_key(|(n, _)| *n);
        opened.dedup_by_key(|(n, _)| *n);
        let frames: Vec<Vec<u8>> = opened.into_iter().map(|(_, f)| f).collect();
        if frames.is_empty() {
            self.say("That voice message could not be opened.");
            self.stop_replay();
            return Vec::new();
        }
        if let Err(e) = self.history.set_frames(item.id, &frames) {
            tracing::warn!("could not keep a downloaded turn: {e:#}");
        }
        let chain = self.replay.as_ref().is_some_and(|r| r.chain);
        if self.replay.as_ref().is_some_and(|r| r.item == item.id) {
            let item = self.history.item(item.id).ok().flatten().unwrap_or(item);
            return self.play_frames(id, item, chain, false, Some(frames));
        }
        Vec::new()
    }

    pub(super) fn stop_replay(&mut self) {
        if let Some(r) = self.replay.take()
            && r.started
        {
            self.speaker.voice_ended(REPLAY_STREAM);
        }
        self.downloading = None;
    }

    /// When the replay next needs the engine.
    pub(super) fn replay_due(&self) -> Option<Instant> {
        let r = self.replay.as_ref()?;
        if let Some(asked) = r.asked {
            // Waiting for its download, but not for ever.
            return Some(asked + DOWNLOAD_WAIT);
        }
        if r.frames.is_empty() {
            // All sent to the speakers: done when the last is heard.
            return Some(r.next);
        }
        Some(r.next.checked_sub(LEAD).unwrap_or(r.next))
    }

    /// Feeds the speakers the next frames of a stored turn.
    pub(super) fn replay_tick(&mut self) -> Vec<Out> {
        // Live talk comes first: the turn waits until it is over.
        let live = self.streams.values().any(|i| !i.ignored);
        let Some(r) = self.replay.as_mut() else {
            return Vec::new();
        };
        let now = Instant::now();
        if let Some(asked) = r.asked {
            if now >= asked + DOWNLOAD_WAIT {
                self.stop_replay();
                self.say("The voice message could not be downloaded.");
            }
            return Vec::new();
        }
        if live {
            r.next = now + LEAD + FRAME;
            return Vec::new();
        }
        if !r.started {
            r.started = true;
            r.next = now;
            r.speed = crate::audio_settings::get().replay_speed;
            self.speaker.voice_started(REPLAY_STREAM, r.codec);
            if r.speed != 100 {
                self.speaker
                    .voice_speed(REPLAY_STREAM, f32::from(r.speed) / 100.0);
            }
        }
        let Some(r) = self.replay.as_mut() else {
            return Vec::new();
        };
        while r.next <= now + LEAD {
            let Some(frame) = r.frames.pop_front() else {
                break;
            };
            self.speaker.voice_frame(REPLAY_STREAM, r.pushed, &frame);
            r.pushed += 1;
            // Faster, it is heard sooner.
            r.next += crate::audio::packet_duration(r.codec, &frame) * 100 / u32::from(r.speed);
        }
        if !r.frames.is_empty() || r.next > now {
            return Vec::new();
        }
        // All of it played.
        let Some(done) = self.replay.take() else {
            return Vec::new();
        };
        self.speaker.voice_ended(REPLAY_STREAM);
        let _ = self.history.set_heard(done.item, true);
        if let Ok(Some(item)) = self.history.item(done.item)
            && let Some(conversation) = self.conversation_of(&done.room)
        {
            let item = self.named(item);
            self.emit(Event::Item {
                conversation,
                item,
                live: false,
            });
        }
        self.missed_changed();
        if done.chain {
            match self.history.next_missed(&done.room, done.item) {
                Ok(Some(next)) => return self.play(done.room, next, true, true),
                _ => self.say("No more missed voice messages."),
            }
        }
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_lengths_read_well() {
        assert_eq!(seconds(800), "1 second");
        assert_eq!(seconds(8_100), "9 seconds");
        let now = unix_now() as i64;
        assert_eq!(ago(now), "just now");
        assert_eq!(ago(now - 120), "2 minutes ago");
        assert_eq!(ago(now - 7200), "2 hours ago");
        assert_eq!(ago(now - 60), "1 minute ago");
        assert_eq!(ago(now - 3600), "1 hour ago");
        assert_eq!(ago(now - 86_400), "1 day ago");
        assert_eq!(days(u32::MAX), Duration::from_secs(36_500 * 86_400));
    }

    #[test]
    fn notes_keep_their_shape() {
        let nudge = serde_json::to_string(&Note::Nudge).unwrap();
        assert_eq!(nudge, r#"{"kind":"nudge"}"#);
    }
}
