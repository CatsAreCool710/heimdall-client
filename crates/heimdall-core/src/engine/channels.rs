//! Invite-only channels and channels' sealed welcome messages.
//!
//! An invite-only channel's room key is random, kept in the vault with the
//! channel's name, and handed on in invitations; the server keeps it as a
//! channel without knowing its name. A welcome message is sealed with the
//! channel's keys and pinned by its hash in the signed rules; members seal
//! it again as the group changes, so whoever joins can read it.

use heimdall_e2ee::{ChannelAdmin, Invite, RoomKey};
use heimdall_proto::{ChannelLink, MoveNote, RoomRequest, Target, WelcomeNote, from_b64, to_b64};
use sha2::Digest;

use super::moderation::RuleChange;
use super::{InvitationInfo, Mic, Out, Session, Speaker, one_line, room};
use crate::audio::Tone;

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    // --- invite-only channels ----------------------------------------------

    /// The room key of a channel in the lists: its own if it is
    /// invite-only, else the one made from its name.
    pub(super) fn channel_room(&self, name: &str) -> RoomKey {
        self.vault
            .private_channels
            .get(&heimdall_proto::name_key(name))
            .and_then(|k| from_b64(k))
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
            .map(RoomKey::from_bytes)
            .unwrap_or_else(|| RoomKey::for_channel(name, &self.domain))
    }

    /// Whether a channel in the lists is invite-only.
    pub(super) fn is_private(&self, name: &str) -> bool {
        self.vault
            .private_channels
            .contains_key(&heimdall_proto::name_key(name))
    }

    /// Whether room `id` is an invite-only channel's.
    pub(super) fn private_room(&self, id: &str) -> bool {
        matches!(
            self.rooms.get(id).map(|r| &r.conversation),
            Some(Target::Channel(name)) if self.is_private(name)
        )
    }

    /// Makes an invite-only channel: a random key, and this device its
    /// admin. The server is told only its room and admin key.
    pub(super) fn create_private_channel(&mut self, name: String) -> Vec<Out> {
        let name = one_line(&name, 64);
        if name.is_empty() {
            return Vec::new();
        }
        if self.has_channel(&name) {
            self.say(format!("{name} is already in your channels."));
            return Vec::new();
        }
        let key = RoomKey::random();
        let admin = ChannelAdmin::generate();
        let id = key.id();
        let admin_key = admin.public();
        self.creating_private.insert(id.clone(), (name, key, admin));
        vec![room(RoomRequest::PrivateChannelCreate {
            room: id,
            admin_key,
        })]
    }

    pub(super) fn has_channel(&self, name: &str) -> bool {
        self.vault
            .channels
            .iter()
            .any(|c| c.eq_ignore_ascii_case(name.trim()))
    }

    /// The server made the invite-only channel.
    pub(super) fn private_channel_created(&mut self, id: &str) -> Vec<Out> {
        let Some((name, key, admin)) = self.creating_private.remove(id) else {
            return Vec::new();
        };
        self.say(format!(
            "Created the invite-only channel {name}. Invite people to it from the Channel menu."
        ));
        let k = heimdall_proto::name_key(&name);
        let room_key = to_b64(&key.to_bytes());
        let seed = to_b64(&admin.to_bytes());
        let public = to_b64(&admin.public());
        self.edit(move |v| {
            v.private_channels.insert(k.clone(), room_key.clone());
            v.admin_keys.insert(k.clone(), seed.clone());
            v.channel_keys.insert(k.clone(), public.clone());
            if !v.channels.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                v.channels.push(name.clone());
            }
        })
    }

    /// Invites someone to a channel: its name and key, sealed to their
    /// inbox. They join only if they choose to (or, if they set it, at once
    /// when they verified you). Any member may, as anyone holding the key
    /// could pass it on anyway.
    pub(super) fn invite_to_channel(&mut self, channel: &str, who: &str) -> Vec<Out> {
        if !self.has_channel(channel) {
            self.say(format!("{channel} is not in your channels."));
            return Vec::new();
        }
        let address = self.contact_address(who);
        let Some(identity) = self
            .directory
            .get(&address)
            .and_then(|l| l.identity.clone())
        else {
            self.say(format!("Looking up {who}. Try again in a moment."));
            return self.lookup(&address, true).into_iter().collect();
        };
        let Some(secret) = self.keys.secret() else {
            return Vec::new();
        };
        let room_key = self.channel_room(channel).to_bytes();
        match secret.invite(
            &self.address,
            &address,
            &identity,
            &room_key,
            None,
            Some(channel),
        ) {
            Ok(data) => {
                self.say(format!("Invited {who} to {channel}."));
                vec![room(RoomRequest::Deliver { to: address, data })]
            }
            Err(e) => {
                self.say(format!("Could not invite {who}: {e}."));
                Vec::new()
            }
        }
    }

    /// An invitation to a channel from `from` (their name as the directory
    /// gives it). It waits for the user, unless they chose to join
    /// invitations from verified contacts at once and `from` is one.
    pub(super) fn channel_invitation(&mut self, from: &str, invite: &Invite) -> Vec<Out> {
        let (Some(channel), Some(bytes)) = (invite.channel.clone(), invite.room_key()) else {
            return Vec::new();
        };
        let channel = one_line(&channel, 64);
        if channel.is_empty() {
            return Vec::new();
        }
        let key = RoomKey::from_bytes(bytes);
        if self
            .vault
            .channels
            .iter()
            .any(|c| self.channel_room(c).id() == key.id())
        {
            return Vec::new();
        }
        let contact = self.contact(from).cloned();
        if self.vault.auto_join && contact.as_ref().is_some_and(|c| c.added && c.verified) {
            self.speaker.tone(Tone::Invitation);
            return self.join_channel(&channel, bytes, Some(from));
        }
        let public = RoomKey::for_channel(&channel, &self.domain).to_bytes() == bytes;
        self.speaker.tone(Tone::Invitation);
        let kind = if public {
            ""
        } else {
            "the invite-only channel "
        };
        let stranger = if contact.is_some_and(|c| c.added) {
            String::new()
        } else {
            format!(" {from} is not in your contacts.")
        };
        self.say(format!(
            "{from} invites you to {kind}{channel}.{stranger} Join or decline it in Invitations."
        ));
        let invitation = Invitation {
            from: self.contact_address(from),
            channel,
            key: to_b64(&bytes),
            at: invite.time,
        };
        self.edit(move |v| {
            v.invitations.retain(|i| i.key != invitation.key);
            v.invitations.push(invitation.clone());
            let over = v.invitations.len().saturating_sub(MOST_INVITATIONS);
            v.invitations.drain(..over);
        })
    }

    // --- welcome messages ----------------------------------------------------

    /// Sets or clears a channel's welcome message, as its admin: the hash
    /// goes in the signed rules, the message sealed to the server.
    pub(super) fn set_welcome(
        &mut self,
        channel: &str,
        id: &str,
        text: String,
        admin: &ChannelAdmin,
        challenge: &[u8],
    ) -> Vec<Out> {
        let text = one_line(&text, heimdall_proto::MAX_WELCOME_CHARS);
        if text.is_empty() {
            self.say(format!("{channel} has no welcome message now."));
            let _ = self.history.set_welcome(id, None);
            return self.publish(id, RuleChange::Welcome(None));
        }
        let note = WelcomeNote {
            text: text.clone(),
            // Random, so a short message cannot be guessed from its hash.
            nonce: RoomKey::random().to_bytes().to_vec(),
        };
        let Ok(json) = serde_json::to_vec(&note) else {
            return Vec::new();
        };
        let Ok((epoch, data)) = self.keys.seal_welcome(id, &json) else {
            self.say(format!(
                "Encryption for {channel} is still being set up. Try again in a moment."
            ));
            return Vec::new();
        };
        let hash = sha2::Sha256::digest(&json).to_vec();
        if let Err(e) = self.history.set_welcome(id, Some(&json)) {
            tracing::warn!("keeping a welcome message: {e:#}");
        }
        self.say(format!("People joining {channel} are now told: {text}"));
        let mut out = self.publish(id, RuleChange::Welcome(Some(hash)));
        out.push(room(RoomRequest::SetWelcome {
            room: id.to_string(),
            epoch,
            data,
            admin: Some(admin.sign_action(challenge, id, "welcome")),
        }));
        out
    }

    /// The server's sealed copy of a channel's welcome message.
    pub(super) fn welcome_copy(&mut self, id: &str, epoch: u64, data: Vec<u8>) -> Vec<Out> {
        if let Some(r) = self.rooms.get_mut(id) {
            r.welcome = Some((epoch, data));
        }
        self.check_welcome(id)
    }

    /// The welcome message the rules pin, as kept here, if any.
    pub(super) fn welcome_text(&mut self, id: &str) -> Option<String> {
        let want = self.channel_rules(id)?.welcome?;
        let json = self.history.welcome(id).ok().flatten()?;
        if sha2::Sha256::digest(&json).as_slice() != want.as_slice() {
            return None;
        }
        serde_json::from_slice::<WelcomeNote>(&json)
            .ok()
            .map(|n| one_line(&n.text, heimdall_proto::MAX_WELCOME_CHARS))
    }

    /// Brings a channel's welcome message up to date: reads the server's
    /// copy if it is the one the rules pin, says it the first time it is
    /// seen here, and seals it again for the group's current epoch if the
    /// server's copy is from an older one, so those who join next can read
    /// it. Run when the copy, the rules or the group change.
    pub(super) fn check_welcome(&mut self, id: &str) -> Vec<Out> {
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        let Some(rules) = self.channel_rules(id) else {
            return Vec::new();
        };
        let Some(want) = rules.welcome else {
            // None now: nothing to keep.
            let _ = self.history.set_welcome(id, None);
            return Vec::new();
        };
        let kept = self.history.welcome(id).ok().flatten();
        let have = kept
            .as_ref()
            .filter(|json| sha2::Sha256::digest(json).as_slice() == want.as_slice())
            .cloned();
        let copy = self.rooms.get(id).and_then(|r| r.welcome.clone());
        let json = match have {
            Some(json) => json,
            None => {
                // Read the server's copy, if it is the one pinned.
                let Some(json) = copy
                    .as_ref()
                    .and_then(|(epoch, data)| self.keys.open_welcome(id, *epoch, data))
                    .filter(|json| sha2::Sha256::digest(json).as_slice() == want.as_slice())
                else {
                    return Vec::new();
                };
                let Ok(note) = serde_json::from_slice::<WelcomeNote>(&json) else {
                    return Vec::new();
                };
                if let Err(e) = self.history.set_welcome(id, Some(&json)) {
                    tracing::warn!("keeping a welcome message: {e:#}");
                }
                let text = one_line(&note.text, heimdall_proto::MAX_WELCOME_CHARS);
                self.say(if kept.is_some() {
                    format!("New welcome message in {name}: {text}")
                } else {
                    format!("Welcome to {name}: {text}")
                });
                json
            }
        };
        // Sealed again for this epoch, if the server's copy is older.
        let current = self.keys.epoch(id);
        let stale = match (&copy, current) {
            (_, None) => false,
            (None, Some(_)) => true,
            (Some((epoch, _)), Some(now)) => *epoch < now,
        };
        if !stale || !self.rooms.get(id).is_some_and(|r| r.secured) {
            return Vec::new();
        }
        match self.keys.seal_welcome(id, &json) {
            Ok((epoch, data)) => vec![room(RoomRequest::SetWelcome {
                room: id.to_string(),
                epoch,
                data,
                admin: None,
            })],
            Err(_) => Vec::new(),
        }
    }
}

/// A move of a channel to a new room that this device, as an admin, is
/// making: to shut out someone banned who holds the old key, or to make the
/// channel invite-only or public.
pub(super) struct PendingMove {
    key: RoomKey,
    public: bool,
    sent: bool,
}

/// An invitation to a channel, waiting for the user to join or decline.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Invitation {
    /// Who sent it, as an address.
    from: String,
    channel: String,
    /// The channel's room key, base64.
    key: String,
    at: u64,
}

impl Invitation {
    fn id(&self) -> String {
        let hash = sha2::Sha256::digest(self.key.as_bytes());
        to_b64(&hash[..6])
    }
}

/// Most invitations kept waiting; older ones go first.
const MOST_INVITATIONS: usize = 50;

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    // --- moving a channel to a new key -------------------------------------

    /// Starts moving channel `id` to a new room: with a new random key, or
    /// for `public` the key its name gives. Made as soon as the group no
    /// longer holds anyone the rules shut out and the rules are settled.
    pub(super) fn start_move(&mut self, id: &str, channel: &str, public: bool) -> Vec<Out> {
        let key = if public {
            RoomKey::for_channel(channel, &self.domain)
        } else {
            RoomKey::random()
        };
        self.moves.insert(
            id.to_string(),
            PendingMove {
                key,
                public,
                sent: false,
            },
        );
        self.try_move(id)
    }

    /// Sends the move, if it is waiting and can go now.
    pub(super) fn try_move(&mut self, id: &str) -> Vec<Out> {
        let Some(m) = self.moves.get(id) else {
            return Vec::new();
        };
        if m.sent {
            return Vec::new();
        }
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            self.moves.remove(id);
            return Vec::new();
        };
        if !self.rooms.get(id).is_some_and(|r| r.secured) {
            return Vec::new();
        }
        let Some(admin) = self.admin_of(&name) else {
            self.moves.remove(id);
            return Vec::new();
        };
        let Some(challenge) = self.challenge.clone() else {
            return Vec::new();
        };
        // Rule changes on their way first, so the new room gets them.
        if self.pending_rules.get(id).is_some_and(|p| p.is_busy()) {
            return Vec::new();
        }
        let Some(mut rules) = self.channel_rules(id) else {
            return Vec::new();
        };
        // Whoever the rules shut out must be out of the group first: the
        // new key is sealed for the group as it is.
        let policy = self.policy(id);
        if self.keys.members(id).iter().any(|m| !policy.keep(m)) {
            return Vec::new();
        }
        let (key, public) = {
            let m = &self.moves[id];
            (m.key.clone(), m.public)
        };
        let new_room = key.id();
        let note = MoveNote {
            key: key.to_bytes().to_vec(),
            room: new_room.clone(),
            signature: admin.sign_move(id, &new_room),
        };
        let Ok(json) = serde_json::to_vec(&note) else {
            return Vec::new();
        };
        let Ok((epoch, data)) = self.keys.seal_move(id, &json) else {
            return Vec::new();
        };
        rules.version += 1;
        rules.room = new_room.clone();
        rules.private = !public;
        let policy = admin.sign_policy(&rules);
        if let Some(m) = self.moves.get_mut(id) {
            m.sent = true;
        }
        vec![room(RoomRequest::MoveChannel {
            room: id.to_string(),
            new_room: new_room.clone(),
            auth_key: key.auth_key(),
            name: public.then_some(name),
            policy,
            epoch,
            data,
            signature: admin.sign_action(&challenge, id, &format!("move {new_room}")),
        })]
    }

    /// The server could not make a move: the error said why.
    pub(super) fn moves_failed(&mut self) {
        self.moves.retain(|_, m| !m.sent);
    }

    /// The server says channel `id` moved.
    pub(super) fn moved(
        &mut self,
        id: &str,
        new_room: String,
        epoch: u64,
        data: Vec<u8>,
    ) -> Vec<Out> {
        if let Some(r) = self.rooms.get_mut(id) {
            r.moved = Some((new_room, epoch, data));
        }
        self.check_moved(id)
    }

    /// Follows a channel's move, once the note can be read: the group must
    /// have caught up to the epoch it is sealed in.
    pub(super) fn check_moved(&mut self, id: &str) -> Vec<Out> {
        let Some((new_room, epoch, data)) = self.rooms.get(id).and_then(|r| r.moved.clone()) else {
            return Vec::new();
        };
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        // Our own move: we know the key.
        if let Some(m) = self
            .moves
            .get(id)
            .filter(|m| m.sent && m.key.id() == new_room)
        {
            let key = m.key.to_bytes();
            self.moves.remove(id);
            return self.follow_move(id, &name, &new_room, key);
        }
        match self.keys.epoch(id) {
            Some(now) if now < epoch => return Vec::new(),
            None => return Vec::new(),
            _ => {}
        }
        let Some(note) = self
            .keys
            .open_move(id, epoch, &data)
            .and_then(|json| serde_json::from_slice::<MoveNote>(&json).ok())
        else {
            return self.move_unreadable(id);
        };
        let admin_key = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.as_ref())
            .and_then(|c| c.admin_key.clone());
        let key = <[u8; 32]>::try_from(note.key.as_slice()).ok();
        let good = note.room == new_room
            && key.is_some_and(|k| RoomKey::from_bytes(k).id() == new_room)
            && admin_key.is_some_and(|k| {
                heimdall_proto::keys::verify(
                    &k,
                    &heimdall_proto::keys::channel_move_message(id, &new_room),
                    &note.signature,
                )
            });
        let (true, Some(key)) = (good, key) else {
            tracing::warn!(channel = %name, "a move not signed by the channel's admin key");
            if let Some(r) = self.rooms.get_mut(id) {
                r.moved = None;
            }
            self.say(format!(
                "{name} was said to move, but not by its admins, so it was ignored."
            ));
            return Vec::new();
        };
        self.follow_move(id, &name, &new_room, key)
    }

    /// The room moved somewhere this device cannot learn: it was not in the
    /// group when the move was sealed, so its key or invitation is out of
    /// date. Called once the room's state has come.
    pub(super) fn move_unreadable(&mut self, id: &str) -> Vec<Out> {
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        self.say(format!(
            "{name} moved to a new key that you were not given. Ask a member for a new invitation. It was taken off your channels."
        ));
        self.forget_history(id);
        self.edit(move |v| {
            v.channels.retain(|c| !c.eq_ignore_ascii_case(&name));
            v.private_channels.remove(&heimdall_proto::name_key(&name));
        })
    }

    fn follow_move(&mut self, id: &str, name: &str, new_room: &str, key: [u8; 32]) -> Vec<Out> {
        let was_private = self.is_private(name);
        let public = RoomKey::for_channel(name, &self.domain).to_bytes() == key;
        if let Err(e) = self.history.move_room(id, new_room) {
            tracing::warn!("moving a channel's history: {e:#}");
        }
        self.say(match (was_private, public) {
            (_, true) => format!("{name} is public now: anyone can add it by its name."),
            (false, false) => format!(
                "{name} is invite-only now: its members moved to a new key, and others need an invitation."
            ),
            (true, false) => format!(
                "{name} moved to a new key, so anyone shut out cannot come back with the old one."
            ),
        });
        let k = heimdall_proto::name_key(name);
        let room_key = to_b64(&key);
        self.edit(move |v| {
            if public {
                v.private_channels.remove(&k);
            } else {
                v.private_channels.insert(k.clone(), room_key.clone());
            }
        })
    }

    // --- invitations and links -----------------------------------------------

    /// Adds a channel by its name and key: a public one if the key is the
    /// one its name gives. A name taken by another channel gets a number.
    pub(super) fn join_channel(
        &mut self,
        channel: &str,
        key: [u8; 32],
        from: Option<&str>,
    ) -> Vec<Out> {
        let room = RoomKey::from_bytes(key);
        let k64 = to_b64(&key);
        let drop_invites = move |v: &mut super::Vault| v.invitations.retain(|i| i.key != k64);
        if self
            .vault
            .channels
            .iter()
            .any(|c| self.channel_room(c).id() == room.id())
        {
            self.say(format!("{channel} is already in your channels."));
            return self.edit(drop_invites);
        }
        let public = RoomKey::for_channel(channel, &self.domain).to_bytes() == key;
        let mut name = channel.to_string();
        let mut n = 2;
        while self.has_channel(&name) {
            name = format!("{channel} ({n})");
            n += 1;
        }
        self.say(match (from, public) {
            (Some(from), true) => format!("{from} added you to {name}."),
            (Some(from), false) => format!("{from} added you to the invite-only channel {name}."),
            (None, true) => format!("Added {name}."),
            (None, false) => format!("Added the invite-only channel {name}."),
        });
        let k = heimdall_proto::name_key(&name);
        let room_key = to_b64(&key);
        self.edit(move |v| {
            drop_invites(v);
            if !public {
                v.private_channels.insert(k.clone(), room_key.clone());
            }
            if !v.channels.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                v.channels.push(name.clone());
            }
        })
    }

    /// The invitations waiting, for the lists.
    pub(super) fn invitations(&self) -> Vec<InvitationInfo> {
        self.vault
            .invitations
            .iter()
            .map(|i| {
                let public = from_b64(&i.key).is_some_and(|k| {
                    RoomKey::for_channel(&i.channel, &self.domain)
                        .to_bytes()
                        .as_slice()
                        == k
                });
                InvitationInfo {
                    id: i.id(),
                    from: self.display(&i.from),
                    channel: i.channel.clone(),
                    private: !public,
                    contact: self
                        .vault
                        .contacts
                        .iter()
                        .any(|c| c.added && self.contact_address(&c.name) == i.from),
                }
            })
            .collect()
    }

    pub(super) fn answer_invitation(&mut self, id: &str, join: bool) -> Vec<Out> {
        let Some(invite) = self
            .vault
            .invitations
            .iter()
            .find(|i| i.id() == id)
            .cloned()
        else {
            self.say("That invitation is no longer waiting.");
            return Vec::new();
        };
        if !join {
            self.say(format!("Declined the invitation to {}.", invite.channel));
            let key = invite.key.clone();
            return self.edit(move |v| v.invitations.retain(|i| i.key != key));
        }
        let Some(key) = from_b64(&invite.key).and_then(|k| <[u8; 32]>::try_from(k).ok()) else {
            return Vec::new();
        };
        self.join_channel(&invite.channel, key, None)
    }

    /// Joins a channel from a link someone shared.
    pub(super) fn join_link(&mut self, text: &str) -> Vec<Out> {
        let link = match text.parse::<ChannelLink>() {
            Ok(link) => link,
            Err(e) => {
                self.say(e);
                return Vec::new();
            }
        };
        if link.domain != self.domain {
            self.say(format!(
                "That link is for a channel on {}, not on your server.",
                link.domain
            ));
            return Vec::new();
        }
        let key = link
            .key
            .unwrap_or_else(|| RoomKey::for_channel(&link.name, &self.domain).to_bytes());
        self.join_channel(&link.name, key, None)
    }

    /// A link to a channel, for the user to share.
    pub(super) fn channel_link(&mut self, channel: &str) {
        if !self.has_channel(channel) {
            self.say(format!("{channel} is not in your channels."));
            return;
        }
        let link = ChannelLink {
            domain: self.domain.clone(),
            name: channel.to_string(),
            key: self
                .is_private(channel)
                .then(|| self.channel_room(channel).to_bytes()),
        };
        self.emit(super::Event::ChannelLink {
            channel: channel.to_string(),
            private: link.key.is_some(),
            link: link.to_string(),
        });
    }

    pub(super) fn set_auto_join(&mut self, on: bool) -> Vec<Out> {
        self.say(if on {
            "Invitations from verified contacts now join you at once."
        } else {
            "Invitations now wait for you to join or decline them."
        });
        self.edit(move |v| v.auto_join = on)
    }
}
