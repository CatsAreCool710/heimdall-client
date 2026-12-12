//! Invite-only channels and channels' sealed welcome messages.
//!
//! An invite-only channel's room key is random, kept in the vault with the
//! channel's name, and handed on in invitations; the server keeps it as a
//! channel without knowing its name. A welcome message is sealed with the
//! channel's keys and pinned by its hash in the signed rules; members seal
//! it again as the group changes, so whoever joins can read it.

use heimdall_e2ee::{AccountSecret, Invite, RoomKey};
use std::collections::HashSet;

use heimdall_proto::{
    ChannelLink, IdentityInfo, MoveNote, RoomRequest, Target, WelcomeNote, from_b64, to_b64,
};
use sha2::Digest;

use super::moderation::{Moderate, RuleChange};
use super::{InvitationInfo, Mic, NewChannel, Out, Session, Speaker, one_line, room};
use crate::audio::Tone;
use heimdall_proto::moderation::{Policy, SignedPolicy};

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    // --- invite-only channels ----------------------------------------------

    /// The room key of a channel in the lists: its own if it is
    /// invite-only, else the one made from its name.
    pub(super) fn channel_room(&self, name: &str) -> RoomKey {
        self.vault
            .private_channels
            .get(&heimdall_proto::channel_key(name))
            .and_then(|k| from_b64(k))
            .and_then(|k| <[u8; 32]>::try_from(k).ok())
            .map(RoomKey::from_bytes)
            .unwrap_or_else(|| RoomKey::for_channel(name, &self.domain))
    }

    /// Whether a channel in the lists is invite-only.
    pub(super) fn is_private(&self, name: &str) -> bool {
        self.vault
            .private_channels
            .contains_key(&heimdall_proto::channel_key(name))
    }

    /// Whether room `id` is an invite-only channel's.
    pub(super) fn private_room(&self, id: &str) -> bool {
        matches!(
            self.rooms.get(id).map(|r| &r.conversation),
            Some(Target::Channel(name)) if self.is_private(name)
        )
    }

    /// Makes a public channel and adds it: anyone on the server can find
    /// it by its name and join. `rules` are what it starts with, if any.
    pub(super) fn create_channel(&mut self, name: String, rules: &[Moderate]) -> Vec<Out> {
        // Its first roster names this account as its admin.
        let id = RoomKey::for_channel(&name, &self.domain).id();
        let Some((roster, trusted)) = self.first_roster(&id) else {
            self.say("This device is not linked to your account yet.");
            return Vec::new();
        };
        let rules = self.first_rules(&id, false, rules);
        self.channel_asks.insert(name.clone(), true);
        self.creating.insert(name.clone(), trusted);
        vec![room(RoomRequest::ChannelCreate {
            name,
            roster: Some(roster),
            rules,
        })]
    }

    /// A new channel's first rules, signed under its first roster, from
    /// the rules asked for that need no keys of the channel's: its longest
    /// turn and its history. None when nothing is asked: the channel's
    /// first admin then signs its first rules once it is made.
    fn first_rules(&self, room: &str, private: bool, asked: &[Moderate]) -> Option<SignedPolicy> {
        let mut policy = Policy {
            room: room.to_string(),
            version: 1,
            roster: 1,
            private,
            ..Policy::default()
        };
        let mut any = false;
        for rule in asked {
            match rule {
                Moderate::TalkLimit(seconds) => policy.talk_limit = *seconds,
                Moderate::History(retention) => policy.history = Some(*retention),
                Moderate::Quality(range) => policy.quality = *range,
                _ => continue,
            }
            any = true;
        }
        any.then(|| self.keys.secret().map(|s| s.sign_policy(&policy)))
            .flatten()
    }

    /// Makes a channel, and keeps how it starts for when it is made.
    pub(super) fn new_channel(&mut self, mut new: NewChannel) -> Vec<Out> {
        new.name = one_line(&new.name, 64);
        if new.name.is_empty() {
            return Vec::new();
        }
        if self.has_channel(&new.name) {
            self.say(format!("{} is already in your channels.", new.name));
            return Vec::new();
        }
        let name = new.name.clone();
        let invite_only = new.invite_only;
        // Its longest turn and history go with it as its first rules; the
        // rest, as its welcome needs the channel's keys, once it is made.
        let (first, later): (Vec<Moderate>, Vec<Moderate>) =
            std::mem::take(&mut new.rules).into_iter().partition(|r| {
                matches!(
                    r,
                    Moderate::TalkLimit(_) | Moderate::History(_) | Moderate::Quality(_)
                )
            });
        let out = if invite_only {
            self.create_private_channel(name.clone(), &first)
        } else {
            self.create_channel(name.clone(), &first)
        };
        if out.is_empty() {
            return out;
        }
        let told = first
            .iter()
            .filter_map(|rule| match rule {
                Moderate::TalkLimit(seconds) if *seconds > 0 => {
                    Some(format!("Talk time limit in {name}: {seconds} seconds."))
                }
                Moderate::History(retention) => Some(format!(
                    "{name} keeps {}.",
                    super::describe_retention(retention)
                )),
                Moderate::Quality(Some(range)) => Some(format!(
                    "Voice in {name} is sent at {}.",
                    super::describe_quality_range(Some(*range))
                )),
                _ => None,
            })
            .collect();
        self.first_rules_told
            .insert(heimdall_proto::channel_key(&name), told);
        new.rules = later;
        if !new.rules.is_empty() || !new.invite.is_empty() {
            self.channel_setup
                .insert(heimdall_proto::channel_key(&name), new);
        }
        out
    }

    /// A channel being made with [`super::Command::NewChannel`]: once
    /// this account is seen to be its admin, its first rules are taken
    /// and its encryption is ready, its welcome and invitations go.
    pub(super) fn set_up_channel(&mut self, id: &str) -> Vec<Out> {
        if self.channel_setup.is_empty() {
            return Vec::new();
        }
        let Some(super::Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone())
        else {
            return Vec::new();
        };
        let key = heimdall_proto::channel_key(&name);
        if !self.channel_setup.contains_key(&key)
            || self.acting_admin(id).is_none()
            // Its first rules taken, so what is set next builds on them.
            || self.channel_rules(id).is_none()
            || !self.keys.is_ready(id)
            || !self.room_clean(id)
        {
            return Vec::new();
        }
        // Its rules first; then, once they are taken, the invitations, so
        // those invited join a channel with its welcome in place.
        if self.pending_rules.contains_key(id) {
            return Vec::new();
        }
        let Some(mut setup) = self.channel_setup.remove(&key) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if !setup.rules.is_empty() {
            for rule in std::mem::take(&mut setup.rules) {
                out.extend(self.moderate(&name, rule));
            }
            if !setup.invite.is_empty() {
                self.channel_setup.insert(key, setup);
            }
            return out;
        }
        for who in setup.invite {
            out.extend(self.invite_to_channel(&name, &who));
        }
        out
    }

    /// Makes an invite-only channel: a random key, and this account its
    /// admin. The server is told only its room, its first roster and the
    /// `rules` it starts with, if any.
    pub(super) fn create_private_channel(&mut self, name: String, rules: &[Moderate]) -> Vec<Out> {
        let name = one_line(&name, 64);
        if name.is_empty() {
            return Vec::new();
        }
        if self.has_channel(&name) {
            self.say(format!("{name} is already in your channels."));
            return Vec::new();
        }
        let key = RoomKey::random();
        let id = key.id();
        let Some((roster, trusted)) = self.first_roster(&id) else {
            self.say("This device is not linked to your account yet.");
            return Vec::new();
        };
        let rules = self.first_rules(&id, true, rules);
        self.creating_private
            .insert(id.clone(), (name, key, trusted));
        vec![room(RoomRequest::PrivateChannelCreate {
            room: id,
            roster,
            rules,
        })]
    }

    /// Whether a channel of this name is in the lists. Names are compared
    /// as [`heimdall_proto::channel_key`] folds them, everywhere.
    pub(super) fn has_channel(&self, name: &str) -> bool {
        self.vault.channels.iter().any(|c| same_channel(c, name))
    }

    /// The server made the invite-only channel.
    pub(super) fn private_channel_created(&mut self, id: &str) -> Vec<Out> {
        let Some((name, key, trusted)) = self.creating_private.remove(id) else {
            return Vec::new();
        };
        if self.has_channel(&name) {
            self.say(format!(
                "Another channel called {name} was added meanwhile, so the new one was not."
            ));
            return Vec::new();
        }
        self.say(format!(
            "Created the invite-only channel {name}. Invite people to it now."
        ));
        let told = self
            .first_rules_told
            .remove(&heimdall_proto::channel_key(&name));
        for line in told.into_iter().flatten() {
            self.say(line);
        }
        let k = heimdall_proto::channel_key(&name);
        let room_key = to_b64(&key.to_bytes());
        self.edit(move |v| {
            // Never over a channel of that name another device added.
            if v.channels.iter().any(|c| same_channel(c, &name))
                || v.private_channels.contains_key(&k)
            {
                return;
            }
            v.private_channels.insert(k.clone(), room_key.clone());
            v.channel_rosters.insert(k.clone(), trusted.clone());
            v.channels.push(name.clone());
        })
    }

    /// How far the identity key `key` can be trusted for the account
    /// `address`, by what this account knows of them.
    pub(super) fn trust(&self, address: &str, key: &[u8]) -> Trust {
        if let Some(c) = self
            .vault
            .contacts
            .iter()
            .find(|c| self.contact_address(&c.name) == address)
        {
            return if c.new_key.is_some() || !c.keys().iter().any(|k| k == key) {
                Trust::Changed
            } else if c.verified {
                Trust::Verified
            } else {
                Trust::Contact
            };
        }
        // Verified once and taken off the list since: other keys now are
        // theirs changing, not someone new.
        let changed = self.vault.removed.iter().any(|r| {
            r.verified
                && self.contact_address(&r.name) == address
                && from_b64(&r.key).is_none_or(|k| k != key)
        });
        if changed {
            Trust::Changed
        } else {
            Trust::Stranger
        }
    }

    /// The identity to seal a channel's keys to for `address` (`who` as
    /// the user named them), with how far it is trusted. Refuses a contact
    /// whose published key is not the one trusted for them, or whose new
    /// keys wait to be accepted: the server could have put its own there.
    pub(super) fn sealing_identity(
        &mut self,
        address: &str,
        who: &str,
    ) -> Result<(IdentityInfo, Trust), Vec<Out>> {
        let Some(identity) = self.directory.get(address).and_then(|l| l.identity.clone()) else {
            self.say(format!("Looking up {who}. Try again in a moment."));
            return Err(self.lookup(address, true).into_iter().collect());
        };
        match self.trust(address, &identity.identity_key) {
            Trust::Changed => {
                tracing::warn!(%address, "not sealing channel keys to a changed key");
                self.say(format!(
                    "{who}'s keys are not the ones you accepted for them, so nothing was sent. Compare safety words with {who}, accept their new keys, then try again."
                ));
                Err(Vec::new())
            }
            trust => Ok((identity, trust)),
        }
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
        let (identity, trust) = match self.sealing_identity(&address, who) {
            Ok(found) => found,
            Err(out) => return out,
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
            Some(channel),
            self.vault.profile.share.as_ref(),
        ) {
            Ok(data) => {
                self.say(if trust == Trust::Stranger {
                    format!(
                        "Invited {who} to {channel}. {who} is not in your contacts, so the invite went to keys nobody has verified: if the server gave the wrong ones, someone else could join. Add {who} and compare safety words to be sure."
                    )
                } else {
                    format!("Invited {who} to {channel}.")
                });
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
    /// invitations from verified contacts at once and `from` is one, with
    /// the invitation signed by the key they verified.
    pub(super) fn channel_invitation(&mut self, from: &str, invite: &Invite) -> Vec<Out> {
        let (Some(channel), Some(bytes)) = (invite.channel.clone(), invite.room_key()) else {
            return Vec::new();
        };
        let address = self.contact_address(from);
        let trust = self.trust(&address, &invite.identity.identity_key);
        if trust == Trust::Changed {
            tracing::warn!("a channel invitation signed with a key not trusted for {from}");
            self.say(format!(
                "A channel invite from {from} was signed with keys you have not accepted for them, so it was ignored."
            ));
            return Vec::new();
        }
        let channel = one_line(&channel, 64);
        if channel.is_empty() {
            return Vec::new();
        }
        let key = RoomKey::from_bytes(bytes);
        let id = key.id();
        if self
            .vault
            .channels
            .iter()
            .any(|c| self.channel_room(c).id() == id)
        {
            return Vec::new();
        }
        // Declined or left since it was sent: the server playing it again.
        if self
            .vault
            .declined
            .iter()
            .any(|d| d.room == id && invite.time <= d.at)
        {
            tracing::debug!("an invitation to a channel declined or left since");
            return Vec::new();
        }
        let contact = self.contact(from).is_some_and(|c| c.added);
        if self.vault.auto_join && contact && trust == Trust::Verified {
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
        let stranger = if contact {
            String::new()
        } else {
            format!(" {from} is not in your contacts.")
        };
        self.say(format!(
            "{from} invites you to {kind}{channel}.{stranger} Join or decline it in Invites and requests."
        ));
        self.notify(
            "Channel invite",
            &format!("{from} invites you to {kind}{channel}."),
        );
        let invitation = Invitation {
            from: address,
            channel,
            key: to_b64(&bytes),
            identity: to_b64(&invite.identity.identity_key),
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
        admin: &AccountSecret,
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
        if !self.room_clean(id) {
            self.say(format!(
                "Checking who is in {channel} and removing anyone who should not be there. Try again in a moment."
            ));
            return Vec::new();
        }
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
        // Not a background copy: if the server refuses it, the admin hears.
        if let Some(r) = self.rooms.get_mut(id) {
            r.resealed = None;
        }
        self.say(format!("People joining {channel} are now told: {text}"));
        let mut out = self.publish(id, RuleChange::Welcome(Some(hash)));
        out.push(room(RoomRequest::SetWelcome {
            room: id.to_string(),
            epoch,
            data,
            admin: Some(admin.sign_admin_action(challenge, id, "welcome")),
        }));
        out
    }

    /// One of the server's sealed copies of a channel's welcome message.
    /// The server keeps a few, and sends each: any may be stale, or not
    /// the message the rules pin.
    pub(super) fn welcome_copy(&mut self, id: &str, epoch: u64, data: Vec<u8>) -> Vec<Out> {
        if let Some(r) = self.rooms.get_mut(id)
            && !r.welcome.iter().any(|(e, d)| *e == epoch && *d == data)
        {
            r.welcome.push((epoch, data));
            // The newest first; older ones are kept only while few.
            r.welcome.sort_by_key(|c| std::cmp::Reverse(c.0));
            r.welcome.truncate(MOST_WELCOME_COPIES);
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

    /// Brings a channel's welcome message up to date: reads a copy from
    /// the server if it is the one the rules pin, says it the first time
    /// it is seen here, and seals it again for the group's current epoch
    /// if no copy the server has for that epoch is the pinned one, so
    /// those who join next can read it. A copy that does not open, or
    /// opens to another message, counts as missing. Run when a copy, the
    /// rules or the group change.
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
        let pinned = |json: &[u8]| sha2::Sha256::digest(json).as_slice() == want.as_slice();
        let kept = self.history.welcome(id).ok().flatten();
        let have = kept.as_ref().filter(|json| pinned(json)).cloned();
        // The epochs of the copies that are the pinned message, and the
        // message from the newest of them.
        let copies = self
            .rooms
            .get(id)
            .map(|r| r.welcome.clone())
            .unwrap_or_default();
        let mut good = Vec::new();
        let mut found = None;
        for (epoch, data) in &copies {
            if let Some(json) = self
                .keys
                .open_welcome(id, *epoch, data)
                .filter(|json| pinned(json))
            {
                good.push(*epoch);
                found.get_or_insert(json);
            }
        }
        let json = match (have, found) {
            (Some(json), _) => json,
            (None, None) => return Vec::new(),
            (None, Some(json)) => {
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
        // Sealed again for this epoch, if no copy for it is the pinned one.
        let Some(now) = self.keys.epoch(id) else {
            return Vec::new();
        };
        if good.iter().any(|e| *e >= now) {
            return Vec::new();
        }
        let Some(r) = self.rooms.get(id) else {
            return Vec::new();
        };
        if !r.secured || r.resealed.is_some_and(|e| e >= now) || !self.reseals_welcome(id, now) {
            return Vec::new();
        }
        // Sealed for the group as it is: not while someone in it does not
        // check out. It is tried again once they are out.
        if !self.room_clean(id) {
            return Vec::new();
        }
        match self.keys.seal_welcome(id, &json) {
            Ok((epoch, data)) => {
                if let Some(r) = self.rooms.get_mut(id) {
                    r.resealed = Some(epoch);
                }
                vec![room(RoomRequest::SetWelcome {
                    room: id.to_string(),
                    epoch,
                    data,
                    admin: None,
                })]
            }
            Err(_) => Vec::new(),
        }
    }

    /// Whether this device seals the welcome message again for `epoch`:
    /// one account among the members online does, the same one as every
    /// other device works out, so the whole channel does not do it at once.
    fn reseals_welcome(&mut self, id: &str, epoch: u64) -> bool {
        let members: HashSet<String> = self
            .keys
            .members(id)
            .into_iter()
            .map(|m| m.address)
            .collect();
        let Some(r) = self.rooms.get(id) else {
            return false;
        };
        let rank = |address: &str| {
            sha2::Sha256::new()
                .chain_update(id.as_bytes())
                .chain_update(epoch.to_be_bytes())
                .chain_update(address.as_bytes())
                .finalize()
        };
        r.subs
            .values()
            .flatten()
            .filter(|a| members.contains(*a))
            .chain(std::iter::once(&self.address))
            .min_by_key(|a| rank(a))
            .is_some_and(|a| *a == self.address)
    }

    /// A request this device made in the background was refused, as the
    /// server's error for room `id` and `request` says. Gives what to send
    /// next if it was one, or none if the error is for the user to hear.
    pub(super) fn background_failed(
        &mut self,
        id: &str,
        request: &str,
        message: &str,
    ) -> Option<Vec<Out>> {
        match request {
            "set_welcome" if self.rooms.get(id).is_some_and(|r| r.resealed.is_some()) => {
                // Another member's copy will do; this one is not tried
                // again this epoch.
                tracing::debug!("a welcome message copy was refused: {message}");
                Some(Vec::new())
            }
            "move_channel" => {
                let m = self.moves.get_mut(id).filter(|m| m.sent)?;
                m.sent = false;
                m.tries += 1;
                if m.tries < MOVE_TRIES {
                    tracing::info!("a channel move was refused, trying again: {message}");
                    return Some(self.try_move(id));
                }
                self.moves.remove(id);
                let name = self.room_name(id);
                self.say(format!(
                    "Could not change {name}'s encryption key: {message}. Anyone it should shut out may still hold the old key. It is tried again when you next connect."
                ));
                Some(Vec::new())
            }
            _ => None,
        }
    }
}

/// How far an account's published identity key can be trusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Trust {
    /// A contact the user verified, and the key they verified.
    Verified,
    /// A contact, and the key trusted for them, not verified.
    Contact,
    /// Not a contact: nobody has checked this key.
    Stranger,
    /// A contact, but not the key trusted for them, or their new keys
    /// wait to be accepted: the server may have put its own there.
    Changed,
}

/// Whether two channel names are the same channel's.
pub(super) fn same_channel(a: &str, b: &str) -> bool {
    heimdall_proto::channel_key(a) == heimdall_proto::channel_key(b)
}

/// Takes a channel off the lists, with everything kept for it by name:
/// its key, the admins trusted for it and its newest rules version, so a
/// different channel given the same name later starts afresh.
pub(super) fn forget_channel(v: &mut super::Vault, name: &str, room: &str) {
    let k = heimdall_proto::channel_key(name);
    v.channels.retain(|c| heimdall_proto::channel_key(c) != k);
    v.private_channels.remove(&k);
    v.channel_rosters.remove(&k);
    v.rules_versions.remove(&k);
    v.pending_moves.remove(room);
}

/// A channel declined or left: invitations to it sent before then are
/// dropped if the server plays them again.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Declined {
    room: String,
    /// When, in seconds since 1970.
    at: u64,
}

/// Most channels remembered as declined or left; older ones go first.
const MOST_DECLINED: usize = 200;

/// Remembers that the channel in `room` was declined or left now. Kept as
/// long as the inbox keeps invitations; older ones are refused anyway.
pub(super) fn decline(v: &mut super::Vault, room: &str) {
    let now = super::unix_now();
    let keep = super::INVITE_DAYS * 86_400;
    v.declined
        .retain(|d| d.room != room && d.at.saturating_add(keep) >= now);
    v.declined.push(Declined {
        room: room.to_string(),
        at: now,
    });
    let over = v.declined.len().saturating_sub(MOST_DECLINED);
    v.declined.drain(..over);
}

/// Copies of a welcome message kept per room.
const MOST_WELCOME_COPIES: usize = 8;

/// Times a refused move is sent again in one session.
const MOVE_TRIES: u32 = 3;

/// A move of a channel to a new room that this device, as an admin, is
/// making: to shut out someone banned who holds the old key, or to make the
/// channel invite-only or public.
pub(super) struct PendingMove {
    key: RoomKey,
    public: bool,
    sent: bool,
    /// Times the server refused it.
    tries: u32,
}

/// Where a channel moved, as the server said.
#[derive(Debug, Clone)]
pub(super) struct Moved {
    pub new_room: String,
    /// The version of the channel's rules in the new room.
    pub version: u64,
    /// The signature of one of the channel's admins over the move.
    pub signature: Vec<u8>,
    /// The epoch the move note is sealed in, and the note.
    pub epoch: u64,
    pub data: Vec<u8>,
    /// The signature is one of the admins trusted for the channel, and
    /// the move is newer than the rules seen: an admin did move it.
    pub checked: bool,
    /// The user was told this device cannot follow it.
    pub told: bool,
}

/// An invitation to a channel, waiting for the user to join or decline.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct Invitation {
    /// Who sent it, as an address.
    from: String,
    channel: String,
    /// The channel's room key, base64.
    key: String,
    /// The identity key it was signed with, base64.
    #[serde(default)]
    identity: String,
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
    /// longer holds anyone the rules shut out and the rules are settled;
    /// until then it is kept in the vault, so it is made even after a
    /// lost connection, by whichever of the account's devices is on.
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
                tries: 0,
            },
        );
        let room = id.to_string();
        let mut out = self.edit(move |v| {
            v.pending_moves.insert(room.clone(), public);
        });
        out.extend(self.try_move(id));
        out
    }

    /// Sends the move, if one is waiting and can go now.
    pub(super) fn try_move(&mut self, id: &str) -> Vec<Out> {
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            self.moves.remove(id);
            return Vec::new();
        };
        if !self.moves.contains_key(id) {
            // Left waiting by an earlier session, or another device.
            let Some(&public) = self.vault.pending_moves.get(id) else {
                return Vec::new();
            };
            let key = if public {
                RoomKey::for_channel(&name, &self.domain)
            } else {
                RoomKey::random()
            };
            self.moves.insert(
                id.to_string(),
                PendingMove {
                    key,
                    public,
                    sent: false,
                    tries: 0,
                },
            );
        }
        if self.moves[id].sent || !self.rooms.get(id).is_some_and(|r| r.secured) {
            return Vec::new();
        }
        // The channel's state must have come, to know who its admins are.
        let Some(roster) = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.as_ref())
            .filter(|c| c.next.is_some() || c.broken)
            .map(|c| c.roster)
        else {
            return Vec::new();
        };
        let admin = self
            .keys
            .secret()
            .filter(|_| self.is_admin_of(&name))
            .cloned();
        let Some(admin) = admin else {
            // No longer an admin: the move is not ours to make.
            self.moves.remove(id);
            let room = id.to_string();
            return self.edit(move |v| {
                v.pending_moves.remove(&room);
            });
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
        // Whoever the rules shut out must be out of the group first, and
        // everyone left in it must check out, as for audio and text: the
        // new key is sealed for the group as it is.
        let policy = self.policy(id);
        if !self.room_clean(id) || self.keys.members(id).iter().any(|m| !policy.trusted(m)) {
            return Vec::new();
        }
        let (key, public) = {
            let m = &self.moves[id];
            (m.key.clone(), m.public)
        };
        let new_room = key.id();
        let note = MoveNote {
            key: key.to_bytes().to_vec(),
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
        rules.roster = roster;
        let version = rules.version;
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
            version,
            move_signature: admin.sign_move(id, &new_room, version),
            epoch,
            data,
            signature: admin.sign_admin_action(&challenge, id, &format!("move {new_room}")),
        })]
    }

    /// The server says channel `id` moved.
    pub(super) fn moved(&mut self, id: &str, moved: Moved) -> Vec<Out> {
        let Some(r) = self.rooms.get_mut(id) else {
            return Vec::new();
        };
        // The same move again keeps what is known of it.
        let same = r.moved.as_ref().is_some_and(|m| {
            m.new_room == moved.new_room
                && m.version == moved.version
                && m.signature == moved.signature
                && m.epoch == moved.epoch
                && m.data == moved.data
        });
        if !same {
            r.moved = Some(moved);
        }
        self.check_moved(id)
    }

    /// Checks that a move the server announced is the admins': signed by
    /// one of the admins trusted for the channel, and newer than the rules
    /// seen. Nothing is done on the server's word alone. Gives whether it
    /// is, or none while the channel's admins are not known yet.
    fn check_move_signature(&self, id: &str, name: &str) -> Option<bool> {
        let r = self.rooms.get(id)?;
        let m = r.moved.as_ref()?;
        if m.checked {
            return Some(true);
        }
        let k = heimdall_proto::channel_key(name);
        // The admins trusted for the channel, as the vault keeps them:
        // the room a channel left has no admins of its own any more.
        let admins = self.channel_admins(name);
        if admins.is_empty() {
            return None;
        }
        let seen = self
            .vault
            .rules_versions
            .get(&k)
            .copied()
            .into_iter()
            .chain(
                r.channel
                    .as_ref()
                    .and_then(|c| c.rules.as_ref())
                    .map(|p| p.version),
            )
            .max()
            .unwrap_or(0);
        let message = heimdall_proto::keys::channel_move_message(id, &m.new_room, m.version);
        let good = m.version > seen
            && admins
                .iter()
                .any(|a| heimdall_proto::keys::verify(&a.key, &message, &m.signature));
        Some(good)
    }

    /// Follows a channel's move, once it checks out and the note can be
    /// read: the group must have caught up to the epoch it is sealed in.
    pub(super) fn check_moved(&mut self, id: &str) -> Vec<Out> {
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        // Followed already, by another of the account's devices: the lists
        // name the new room, and this one is on its way out.
        if self
            .rooms
            .get(id)
            .and_then(|r| r.moved.as_ref())
            .is_some_and(|m| self.channel_room(&name).id() == m.new_room)
        {
            return Vec::new();
        }
        match self.check_move_signature(id, &name) {
            None => return Vec::new(),
            Some(false) => {
                tracing::warn!(channel = %name, "a move not signed by one of the channel's admins, or an old one");
                if let Some(r) = self.rooms.get_mut(id) {
                    r.moved = None;
                }
                self.say(format!(
                    "The server said {name} changed its key, but its staff did not sign that change, or it is an old one, so it was ignored."
                ));
                return Vec::new();
            }
            Some(true) => {}
        }
        let Some(m) = self.rooms.get_mut(id).and_then(|r| r.moved.as_mut()) else {
            return Vec::new();
        };
        m.checked = true;
        let (new_room, epoch, data) = (m.new_room.clone(), m.epoch, m.data.clone());
        // Our own move: we know the key.
        if let Some(m) = self
            .moves
            .get(id)
            .filter(|m| m.sent && m.key.id() == new_room)
        {
            let key = m.key.to_bytes();
            return self.follow_move(id, &name, &new_room, key);
        }
        match self.keys.epoch(id) {
            Some(now) if now < epoch => return Vec::new(),
            None => return Vec::new(),
            _ => {}
        }
        let key = self
            .keys
            .open_move(id, epoch, &data)
            .and_then(|json| serde_json::from_slice::<MoveNote>(&json).ok())
            .and_then(|note| <[u8; 32]>::try_from(note.key.as_slice()).ok())
            .filter(|k| RoomKey::from_bytes(*k).id() == new_room);
        match key {
            Some(key) => self.follow_move(id, &name, &new_room, key),
            None => self.move_unreadable(id),
        }
    }

    /// The channel moved somewhere this device cannot learn: it was not
    /// in the group when the move was sealed, so its key or invitation is
    /// out of date. Nothing is deleted: the channel stays, with its
    /// history, until the user gets a new invitation (which takes its
    /// place if the admins' signature on the move checked out) or removes
    /// it. Without admins to check the move with, as for an account that
    /// never saw the channel's state, the user hears it is the server's
    /// word. Called once the room's state has come.
    pub(super) fn move_unreadable(&mut self, id: &str) -> Vec<Out> {
        let Some(r) = self.rooms.get_mut(id) else {
            return Vec::new();
        };
        let Target::Channel(name) = r.conversation.clone() else {
            return Vec::new();
        };
        let Some(m) = r.moved.as_mut() else {
            return Vec::new();
        };
        if std::mem::replace(&mut m.told, true) {
            return Vec::new();
        }
        let checked = m.checked;
        self.say(if checked {
            format!(
                "{name} changed its key, and this device was not given the new one, so you cannot hear it now. Ask a member for a new invite. Its history stays here."
            )
        } else {
            format!(
                "The server says {name} changed its key, which this device cannot check or follow. Ask a member for a new invite."
            )
        });
        Vec::new()
    }

    fn follow_move(&mut self, id: &str, name: &str, new_room: &str, key: [u8; 32]) -> Vec<Out> {
        self.moves.remove(id);
        let was_private = self.is_private(name);
        let public = RoomKey::for_channel(name, &self.domain).to_bytes() == key;
        if let Err(e) = self.history.move_room(id, new_room) {
            tracing::warn!("moving a channel's history: {e:#}");
        }
        // The keys kept to read the old room's stored history: its items
        // came along, and the server keeps nothing more there.
        self.keys.drop_history_keys(id);
        // Those who were there when this account last spoke are not
        // newcomers in the new room.
        if let Some(spoke) = self.spoke.remove(id) {
            self.spoke.insert(new_room.to_string(), spoke);
            self.people_changed = true;
        }
        self.say(match (was_private, public) {
            (_, true) => {
                format!("{name} is public now: anyone on the server can find and join it by name.")
            }
            (false, false) => format!(
                "{name} is invite-only now: the channel has a new key, and others need an invite."
            ),
            (true, false) => format!(
                "{name} changed its key, so anyone shut out cannot rejoin with the old one."
            ),
        });
        let k = heimdall_proto::channel_key(name);
        let room_key = to_b64(&key);
        let old = id.to_string();
        self.edit(move |v| {
            v.pending_moves.remove(&old);
            if public {
                v.private_channels.remove(&k);
            } else {
                v.private_channels.insert(k.clone(), room_key.clone());
            }
        })
    }

    // --- invitations and links -----------------------------------------------

    /// Adds a channel by its name and key: a public one if the key is the
    /// one its name gives. An invite-only one whose name another channel
    /// has gets a number; nothing in the lists is ever replaced, except a
    /// channel that its admins moved to this very key.
    pub(super) fn join_channel(
        &mut self,
        channel: &str,
        key: [u8; 32],
        from: Option<&str>,
    ) -> Vec<Out> {
        let channel = one_line(channel, 64);
        if channel.is_empty() {
            return Vec::new();
        }
        let id = RoomKey::from_bytes(key).id();
        let k64 = to_b64(&key);
        let joined = id.clone();
        let drop_invites = move |v: &mut super::Vault| {
            v.invitations.retain(|i| i.key != k64);
            v.declined.retain(|d| d.room != joined);
        };
        if self
            .vault
            .channels
            .iter()
            .any(|c| self.channel_room(c).id() == id)
        {
            self.say(format!("{channel} is already in your channels."));
            return self.edit(drop_invites);
        }
        // One of ours that its admins moved here, which this device could
        // not follow: this is its new key.
        let moved_here = self
            .rooms
            .iter()
            .find_map(|(old, r)| match &r.conversation {
                Target::Channel(name)
                    if r.moved
                        .as_ref()
                        .is_some_and(|m| m.checked && m.new_room == id) =>
                {
                    Some((old.clone(), name.clone()))
                }
                _ => None,
            });
        if let Some((old, name)) = moved_here {
            let mut out = self.follow_move(&old, &name, &id, key);
            out.extend(self.edit(drop_invites));
            return out;
        }
        let public = RoomKey::for_channel(&channel, &self.domain).to_bytes() == key;
        if public && self.has_channel(&channel) {
            // Its key comes from its name, so it cannot go under another.
            self.say(format!(
                "You are in another channel called {channel}. Leave it first to join this one."
            ));
            return Vec::new();
        }
        let mut name = channel.clone();
        let mut n = 2;
        while self.has_channel(&name) {
            name = format!("{channel} ({n})");
            n += 1;
        }
        self.say(match (from, public) {
            (Some(from), true) => format!("{from} added you to {name}."),
            (Some(from), false) => format!("{from} added you to the invite-only channel {name}."),
            (None, true) => format!("Joined {name}."),
            (None, false) => format!("Joined the invite-only channel {name}."),
        });
        let k = heimdall_proto::channel_key(&name);
        let room_key = to_b64(&key);
        self.edit(move |v| {
            drop_invites(v);
            // Never over a channel of that name another device added.
            if v.channels.iter().any(|c| same_channel(c, &name))
                || v.private_channels.contains_key(&k)
            {
                return;
            }
            if !public {
                v.private_channels.insert(k.clone(), room_key.clone());
            }
            v.channels.push(name.clone());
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
                let verified = from_b64(&i.identity)
                    .is_some_and(|key| self.trust(&i.from, &key) == Trust::Verified);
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
                    verified,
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
            self.say("That invite is no longer waiting.");
            return Vec::new();
        };
        let Some(key) = from_b64(&invite.key).and_then(|k| <[u8; 32]>::try_from(k).ok()) else {
            return Vec::new();
        };
        if !join {
            self.say(format!("Declined the invite to {}.", invite.channel));
            let room = RoomKey::from_bytes(key).id();
            return self.edit(move |v| {
                v.invitations.retain(|i| i.key != invite.key);
                decline(v, &room);
            });
        }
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
                one_line(&link.domain, 64)
            ));
            return Vec::new();
        }
        // Shown, spoken and kept: one line, as any channel name.
        let name = one_line(&link.name, 64);
        if name.is_empty() {
            self.say("That link has no channel name.");
            return Vec::new();
        }
        let key = link
            .key
            .unwrap_or_else(|| RoomKey::for_channel(&name, &self.domain).to_bytes());
        self.join_channel(&name, key, None)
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

    /// Joins the channels the server has everyone join, each once: one
    /// this account left is not joined again.
    pub(super) fn join_server_channels(&mut self, names: Vec<String>) -> Vec<Out> {
        let mut out = Vec::new();
        let mut joined = Vec::new();
        for name in names.into_iter().take(heimdall_proto::MAX_AUTO_JOIN) {
            let name = one_line(&name, 64);
            let key = heimdall_proto::channel_key(&name);
            if heimdall_proto::validate_channel_name(&name).is_err()
                || self.vault.server_channels_joined.contains(&key)
            {
                continue;
            }
            joined.push(key);
            if !self.has_channel(&name) {
                self.channel_asks.insert(name.clone(), false);
                out.push(room(RoomRequest::ChannelFind { name }));
            }
        }
        if !joined.is_empty() {
            out.extend(self.edit(move |v| v.server_channels_joined.extend(joined.clone())));
        }
        out
    }

    pub(super) fn set_auto_join(&mut self, on: bool) -> Vec<Out> {
        self.say(if on {
            "Invites from verified contacts now join automatically."
        } else {
            "Invites now wait for you to join or decline them."
        });
        self.edit(move |v| v.auto_join = on)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_names_fold_one_way() {
        // Letters outside ASCII fold too, as the protocol folds names.
        assert!(same_channel("ÉCOLE", "école"));
        assert!(same_channel(" Lab ", "lab"));
        assert!(!same_channel("Lab", "Lab (2)"));
    }

    #[test]
    fn declined_channels_are_kept_for_a_while_and_bounded() {
        let mut v = super::super::Vault::default();
        decline(&mut v, "old");
        v.declined[0].at -= super::super::INVITE_DAYS * 86_400 + 1;
        decline(&mut v, "new");
        assert_eq!(
            v.declined.len(),
            1,
            "the one older than the inbox keeps went"
        );
        assert_eq!(v.declined[0].room, "new");
        decline(&mut v, "new");
        assert_eq!(v.declined.len(), 1, "once per room");
        for i in 0..MOST_DECLINED + 20 {
            decline(&mut v, &format!("room {i}"));
        }
        assert_eq!(v.declined.len(), MOST_DECLINED);
        assert!(
            v.declined
                .iter()
                .any(|d| d.room == format!("room {}", MOST_DECLINED + 19))
        );
        assert!(!v.declined.iter().any(|d| d.room == "new"));
    }

    #[test]
    fn forgetting_a_channel_forgets_everything_kept_by_its_name() {
        let mut v = super::super::Vault {
            channels: vec!["Den".into(), "Lab".into()],
            ..Default::default()
        };
        v.private_channels.insert("den".into(), "x".into());
        v.private_channels.insert("lab".into(), "y".into());
        let trusted = |tag: u8| super::super::moderation::TrustedRoster {
            pin: heimdall_proto::moderation::RosterPin {
                origin: "room".into(),
                index: 1,
                hash: vec![tag; 32],
            },
            admins: Vec::new(),
        };
        v.channel_rosters.insert("den".into(), trusted(1));
        v.channel_rosters.insert("lab".into(), trusted(2));
        v.rules_versions.insert("den".into(), 4);
        v.pending_moves.insert("room".into(), false);
        forget_channel(&mut v, "DEN", "room");
        assert_eq!(v.channels, ["Lab"]);
        assert_eq!(v.private_channels.keys().collect::<Vec<_>>(), ["lab"]);
        assert_eq!(v.channel_rosters.keys().collect::<Vec<_>>(), ["lab"]);
        assert!(v.rules_versions.is_empty() && v.pending_moves.is_empty());
    }
}
