//! Invite-only channels and channels' sealed welcome messages.
//!
//! An invite-only channel's room key is random, kept in the vault with the
//! channel's name, and handed on in invitations; the server keeps it as a
//! channel without knowing its name. A welcome message is sealed with the
//! channel's keys and pinned by its hash in the signed rules; members seal
//! it again as the group changes, so whoever joins can read it.

use heimdall_e2ee::{ChannelAdmin, Invite, RoomKey};
use heimdall_proto::{RoomRequest, Target, WelcomeNote, from_b64, to_b64};
use sha2::Digest;

use super::moderation::RuleChange;
use super::{Mic, Out, Session, Speaker, one_line, room};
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

    /// Invites someone to an invite-only channel: its key and name, sealed
    /// to their inbox. Any member may, as anyone holding the key could.
    pub(super) fn invite_to_channel(&mut self, channel: &str, who: &str) -> Vec<Out> {
        if !self.has_channel(channel) {
            self.say(format!("{channel} is not in your channels."));
            return Vec::new();
        }
        if !self.is_private(channel) {
            self.say(format!(
                "{channel} is public: anyone can add it by its name, no invitation needed."
            ));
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

    /// An invitation to an invite-only channel, from `from` (their name as
    /// the directory gives it). Only from a contact you added yourself:
    /// anyone else could fill your lists with channels.
    pub(super) fn channel_invitation(&mut self, from: &str, invite: &Invite) -> Vec<Out> {
        let (Some(channel), Some(bytes)) = (invite.channel.clone(), invite.room_key()) else {
            return Vec::new();
        };
        let channel = one_line(&channel, 64);
        if channel.is_empty() {
            return Vec::new();
        }
        let key = RoomKey::from_bytes(bytes);
        // In the lists already, by this key: nothing to do.
        if self
            .vault
            .channels
            .iter()
            .any(|c| self.channel_room(c).id() == key.id())
        {
            return Vec::new();
        }
        if !self.contact(from).is_some_and(|c| c.added) {
            self.say(format!(
                "{from} invited you to the invite-only channel {channel}. Add {from} as a contact, then ask them again."
            ));
            return Vec::new();
        }
        // A name taken by another channel here gets a number.
        let mut name = channel.clone();
        let mut n = 2;
        while self.has_channel(&name) {
            name = format!("{channel} ({n})");
            n += 1;
        }
        self.speaker.tone(Tone::Invitation);
        self.say(format!(
            "{from} added you to the invite-only channel {name}."
        ));
        let k = heimdall_proto::name_key(&name);
        let room_key = to_b64(&bytes);
        self.edit(move |v| {
            v.private_channels.insert(k.clone(), room_key.clone());
            if !v.channels.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                v.channels.push(name.clone());
            }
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
