//! Channel moderation on this device: who the channel's admins are, its
//! signed rules, and what admins can do with them.
//!
//! A channel's admins are named, with their accounts' identity keys, in a
//! chain of signed rosters. Each admin signs what they do with their own
//! identity key, so another server, or a member, can check it without
//! trusting the server that keeps it, and can tell which admin did it.
//! Bans and server rules are enforced here, by every member: anyone they
//! rule out is taken out of the encrypted group.

use heimdall_e2ee::AccountSecret;
use heimdall_proto::RoomRequest;
use heimdall_proto::moderation::{
    Admin, ChannelState, Level, NextRoster, Policy, RosterPin, SignedRoster,
};

use super::{Mic, Out, Session, Speaker, Target, room};

/// The newest roster of a channel's admins this account accepted: kept in
/// the vault, so every device follows the channel's chain of rosters on
/// from it, and knows the admins' keys before the server says anything.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub(super) struct TrustedRoster {
    pub pin: RosterPin,
    pub admins: Vec<Admin>,
}

/// What this device knows of a channel's moderation in this session. Who
/// its admins are is in the vault ([`TrustedRoster`]).
#[derive(Debug, Clone, Default)]
pub(super) struct ChannelInfo {
    /// The number of the roster the rules must be signed under; 0 while
    /// the channel has no admins that this device knows of.
    pub roster: u64,
    /// Where the next roster goes in the channel's chain. Only there when
    /// the server's chain is the one this device follows: without it no
    /// admin action is signed.
    pub next: Option<NextRoster>,
    /// The server's chain of rosters did not follow from the one this
    /// account accepted, and the user was told.
    pub broken: bool,
    /// The rules, as signed by one of the admins.
    pub rules: Option<Policy>,
    /// The longest turn, in seconds.
    pub talk_limit: u32,
    /// The server gave older rules than this account has seen, or none,
    /// and no newer ones are known here: a ban may be missing from them,
    /// so no audio goes to the channel until they come.
    pub missing: bool,
}

/// A change to a channel's rules. Kept until the server takes it, so
/// that if another admin changed the rules first it can be made again on
/// top of theirs. Each one gives the same result when made twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RuleChange {
    TalkLimit(u32),
    Ban(String),
    Unban(String),
    /// Someone on the staff, new or at a new level: their address,
    /// identity key and level.
    SetStaff(Admin),
    RemoveAdmin(String),
    /// Nothing but a new version: a new channel's first rules.
    Start,
    History(heimdall_proto::Retention),
    Quality(Option<heimdall_proto::moderation::QualityRange>),
    /// The hash of the sealed welcome message, or none.
    Welcome(Option<Vec<u8>>),
}

impl RuleChange {
    /// Makes the change to the rules and to the list of admins.
    fn apply(&self, p: &mut Policy, admins: &mut Vec<Admin>) {
        use heimdall_proto::same_address;
        match self {
            RuleChange::TalkLimit(seconds) => p.talk_limit = *seconds,
            RuleChange::Ban(address) => {
                if !p.banned.iter().any(|b| same_address(b, address)) {
                    p.banned.push(address.clone());
                }
                admins.retain(|a| !same_address(&a.address, address));
            }
            RuleChange::Unban(address) => p.banned.retain(|b| !same_address(b, address)),
            RuleChange::SetStaff(admin) => {
                match admins
                    .iter_mut()
                    .find(|a| a.key == admin.key || same_address(&a.address, &admin.address))
                {
                    Some(a) if a.key == admin.key => a.level = admin.level,
                    // Another key at that address: theirs is the one
                    // checked now.
                    Some(a) => *a = admin.clone(),
                    None => admins.push(admin.clone()),
                }
            }
            RuleChange::RemoveAdmin(address) => {
                admins.retain(|a| !same_address(&a.address, address))
            }
            RuleChange::Start => {}
            RuleChange::History(r) => p.history = Some(*r),
            RuleChange::Quality(range) => p.quality = *range,
            RuleChange::Welcome(hash) => p.welcome = hash.clone(),
        }
    }
}

/// How often changes are made again on top of other admins' newer rules
/// before giving up.
const MAX_RULE_RETRIES: u32 = 5;

/// This device's rule changes for one channel that the server has not
/// taken yet. Only one set is in flight at a time, so a change is never
/// built on rules another admin has already replaced.
#[derive(Debug, Default)]
pub(super) struct PendingRules {
    changes: Vec<RuleChange>,
    /// The rules sent, and how many of `changes` they carry.
    sent: Option<(Vec<u8>, usize)>,
    retries: u32,
}

impl PendingRules {
    /// Changes are waiting or on their way.
    pub(super) fn is_busy(&self) -> bool {
        self.sent.is_some() || !self.changes.is_empty()
    }
}

/// A moderation command, for the channel named.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Moderate {
    /// The longest turn, in seconds; 0 for the server's.
    TalkLimit(u32),
    /// Put someone out now; they can come back.
    Kick(String),
    /// Put someone out and keep them out.
    Ban(String),
    Unban(String),
    /// Put someone on the channel's staff at a level, or change theirs;
    /// `None` takes them off. Their identity key goes on the roster.
    Staff(String, Option<Level>),
    /// Close the channel for everyone: owners only.
    Close,
    /// How long the server keeps the channel's history.
    History(heimdall_proto::Retention),
    /// The least and most voice quality members send at; `None` for any.
    Quality(Option<heimdall_proto::moderation::QualityRange>),
    /// What people joining are told; empty for nothing.
    Welcome(String),
    /// Make the channel invite-only: it moves to a new key, and only those
    /// its members invite can join.
    MakePrivate,
    /// Make an invite-only channel public: anyone can add it by its name.
    MakePublic,
    /// Say who the admins are and what the rules are.
    Show,
}

impl Moderate {
    /// The least level on a channel's staff that may do this. Choosing
    /// staff needs an admin, and an owner for anyone above a moderator.
    pub fn needs(&self) -> Level {
        match self {
            Moderate::Show | Moderate::Kick(_) => Level::Moderator,
            Moderate::TalkLimit(_)
            | Moderate::Ban(_)
            | Moderate::Unban(_)
            | Moderate::History(_)
            | Moderate::Quality(_)
            | Moderate::Welcome(_)
            | Moderate::Staff(..) => Level::Admin,
            Moderate::MakePrivate | Moderate::MakePublic | Moderate::Close => Level::Owner,
        }
    }
}

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    pub(super) fn channel_id(&self, channel: &str) -> String {
        self.channel_room(channel).id()
    }

    fn channel_key(channel: &str) -> String {
        heimdall_proto::channel_key(channel)
    }

    /// The admins this account trusts for `channel`: the newest roster it
    /// accepted.
    pub(super) fn channel_admins(&self, channel: &str) -> Vec<Admin> {
        self.vault
            .channel_rosters
            .get(&Self::channel_key(channel))
            .map(|t| t.admins.clone())
            .unwrap_or_default()
    }

    /// The identity keys of the admins trusted for the channel in room
    /// `id`; none for a contact's room.
    pub(super) fn admin_keys(&self, id: &str) -> Vec<Vec<u8>> {
        match self.rooms.get(id).map(|r| &r.conversation) {
            Some(Target::Channel(name)) => self
                .channel_admins(name)
                .into_iter()
                .map(|a| a.key)
                .collect(),
            _ => Vec::new(),
        }
    }

    /// This account's level on `channel`'s staff: its identity key on the
    /// roster trusted for it.
    pub(super) fn my_level(&self, channel: &str) -> Option<Level> {
        let mine = self.keys.secret().map(|s| s.identity_key())?;
        self.channel_admins(channel)
            .iter()
            .find(|a| a.key == mine)
            .map(|a| a.level)
    }

    /// Whether this account is on `channel`'s staff at any level.
    pub(super) fn is_admin_of(&self, channel: &str) -> bool {
        self.my_level(channel).is_some()
    }

    /// The level of whoever is at `address` on `channel`'s staff.
    fn level_of(&self, channel: &str, address: &str) -> Option<Level> {
        self.channel_admins(channel)
            .iter()
            .find(|a| heimdall_proto::same_address(&a.address, address))
            .map(|a| a.level)
    }

    /// The account secret to sign admin actions in room `id` with: there
    /// when this account is an admin of the channel and the server's chain
    /// of rosters is the one this device follows.
    pub(super) fn acting_admin(&self, id: &str) -> Option<AccountSecret> {
        let r = self.rooms.get(id)?;
        let Target::Channel(name) = &r.conversation else {
            return None;
        };
        r.channel.as_ref()?.next.as_ref()?;
        if !self.is_admin_of(name) {
            return None;
        }
        self.keys.secret().cloned()
    }

    /// The rules this device trusts for the room, if it is a channel's.
    pub(super) fn channel_rules(&self, id: &str) -> Option<Policy> {
        self.rooms.get(id)?.channel.as_ref()?.rules.clone()
    }

    /// For a channel this device is an admin of: the signature that lets
    /// a turn take the floor from whoever has it.
    pub(super) fn takeover(&self, id: &str) -> Option<Vec<u8>> {
        self.admin_signature(id, "talk")
    }

    /// This account's admin signature on `action` in a channel, if it is
    /// an admin there.
    pub(super) fn admin_signature(&self, id: &str, action: &str) -> Option<Vec<u8>> {
        let secret = self.acting_admin(id)?;
        let challenge = self.challenge.as_ref()?;
        Some(secret.sign_admin_action(challenge, id, action))
    }

    /// The first roster of a channel made in `room`, naming this account
    /// as its one admin, with what to remember of it.
    pub(super) fn first_roster(&self, room: &str) -> Option<(SignedRoster, TrustedRoster)> {
        let secret = self.keys.secret()?;
        let admins = vec![Admin {
            address: self.address.clone(),
            key: secret.identity_key(),
            level: Level::Owner,
        }];
        let signed = secret.sign_roster(&NextRoster::first(room).roster(admins.clone()));
        let pin = RosterPin {
            origin: room.to_string(),
            index: 1,
            hash: signed.hash().to_vec(),
        };
        Some((signed, TrustedRoster { pin, admins }))
    }

    /// The channel `name` was made from `query`: this account is its admin.
    pub(super) fn channel_created(&mut self, query: &str, name: &str) -> Vec<Out> {
        let Some(trusted) = self.creating.remove(query) else {
            return Vec::new();
        };
        let key = Self::channel_key(name);
        self.edit(move |v| {
            v.channel_rosters.insert(key.clone(), trusted.clone());
        })
    }

    /// The server told us a channel's admins and rules, on opening its
    /// room or when they changed.
    pub(super) fn channel_state(
        &mut self,
        id: &str,
        state: Option<ChannelState>,
        talk_limit: u32,
    ) -> Vec<Out> {
        if let Some(r) = self.rooms.get_mut(id) {
            r.talk_limit = talk_limit;
        }
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        let key = Self::channel_key(&name);
        let mut out = Vec::new();
        let state = state.unwrap_or_default();
        let before = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.clone())
            .unwrap_or_default();
        let was_level = self.my_level(&name);
        let staff_before = self.channel_admins(&name);
        // The chain of rosters must lead on from the roster this account
        // accepted before. The first one seen for a channel is trusted
        // from then on, as a contact's key is.
        let trusted = self.vault.channel_rosters.get(&key).cloned();
        let found = state.admins(trusted.as_ref().map(|t| &t.pin));
        let mut broken = false;
        let (admins, roster, next) = match (found, trusted) {
            (Some(found), trusted) => {
                if trusted.as_ref().map(|t| &t.pin) != Some(&found.pin) {
                    let newest = TrustedRoster {
                        pin: found.pin.clone(),
                        admins: found.roster.admins.clone(),
                    };
                    let k = key.clone();
                    out.extend(self.edit(move |v| {
                        v.channel_rosters.insert(k.clone(), newest.clone());
                    }));
                }
                let next = found.next();
                (found.roster.admins, found.roster.index, next)
            }
            (None, None) => {
                if !state.rosters.is_empty() {
                    tracing::warn!(channel = %name, "a list of admins that does not check out");
                }
                (Vec::new(), 0, None)
            }
            (None, Some(known)) => {
                broken = true;
                tracing::warn!(channel = %name, "admins that do not follow from the known ones");
                if !before.broken {
                    self.say(format!(
                        "The server gave {name} a staff list that does not follow from the one you knew, so it and its rules are ignored."
                    ));
                }
                (known.admins, known.pin.index, None)
            }
        };
        let rules = next
            .as_ref()
            .zip(state.policy.as_ref())
            .and_then(|(_, p)| p.open(&admins, roster))
            .filter(|p| p.room == id);
        // Rules never go back to an older version: not to one older than
        // this session has, nor than this account has accepted before, on
        // any device (the vault keeps that). Once there were rules, none
        // is not taken either. Otherwise the server could undo a ban.
        let seen = self.vault.rules_versions.get(&key).copied();
        let incoming = rules.as_ref().map(|p| p.version);
        let (rules, rolled_back) = match (rules, before.rules.clone()) {
            (Some(new), old) if seen.is_some_and(|v| new.version < v) => (old, true),
            (None, old) if seen.is_some() => (old, true),
            (Some(new), Some(old)) if new.version < old.version => (Some(old), false),
            (new, old) => (new.or(old), false),
        };
        let missing = seen.is_some_and(|v| rules.as_ref().is_none_or(|r| r.version < v));
        if rolled_back {
            tracing::warn!(channel = %name, ?incoming, ?seen, "channel rules rolled back");
            if missing && !before.missing {
                self.say(format!(
                    "The server gave {name} older rules than you have seen, or none, perhaps to undo a ban. Nothing you say goes to {name} until the newest rules come back."
                ));
            } else if !missing && !before.missing && incoming.is_some() {
                self.say(format!(
                    "The server gave {name} older rules than you have seen, so they are ignored."
                ));
            }
        } else if let Some(version) = incoming
            && rules.as_ref().is_some_and(|r| r.version == version)
            && seen.is_none_or(|v| version > v)
        {
            // The newest rules accepted, remembered for every device.
            let k = key.clone();
            out.extend(self.edit(move |v| {
                let at = v.rules_versions.entry(k.clone()).or_default();
                *at = (*at).max(version);
            }));
        }
        let first_rules = rules.is_none() && seen.is_none();
        if let Some(r) = self.rooms.get_mut(id) {
            r.channel = Some(super::moderation::ChannelInfo {
                roster,
                next,
                broken,
                rules,
                talk_limit,
                missing,
            });
        }
        let quality_now = self.channel_rules(id).and_then(|r| r.quality);
        if let Some(earlier) = &before.rules
            && earlier.quality != quality_now
        {
            self.say(format!(
                "Voice in {name} is now sent at {}.",
                super::describe_quality_range(quality_now)
            ));
        }
        if before.talk_limit != 0 && before.talk_limit != talk_limit {
            self.say(format!(
                "Talk time limit in {name} is now {talk_limit} seconds."
            ));
        }
        // The roster changed who the staff are: perhaps us.
        let level = self.my_level(&name);
        if level != was_level {
            self.say(match level {
                Some(level) => format!("You are now {} of {name}.", article(Some(level))),
                None => format!("You no longer have a role in {name}."),
            });
            // The lists say which channels we admin.
            self.lists_changed();
        }
        // An app showing the channel's staff shows the new ones.
        if self.channel_admins(&name) != staff_before {
            out.extend(self.channel_staff(&name));
        }
        // A channel we made, with no rules yet: its first ones.
        if first_rules && self.acting_admin(id).is_some() {
            out.extend(self.publish(id, RuleChange::Start));
        }
        // A channel just made: how it was asked to start.
        out.extend(self.set_up_channel(id));
        // Changes that waited for the channel's state can go now.
        out.extend(self.send_rules(id));
        // New rules may rule members out.
        out.extend(self.tidy(id));
        // The rules may pin a new welcome message, or none.
        out.extend(self.check_welcome(id));
        // A move said before the admins were known can be checked now.
        out.extend(self.check_moved(id));
        out
    }

    /// Changes the rules of a channel this device is an admin of: sends
    /// them now, or once the change before it is taken.
    pub(super) fn publish(&mut self, id: &str, change: RuleChange) -> Vec<Out> {
        self.pending_rules
            .entry(id.to_string())
            .or_default()
            .changes
            .push(change);
        self.send_rules(id)
    }

    /// Signs and sends the channel's newest known rules with this device's
    /// waiting changes made on top, unless some are on their way already.
    /// A change to who the admins are goes as the channel's next roster,
    /// with the rules signed again under it.
    fn send_rules(&mut self, id: &str) -> Vec<Out> {
        if !self.pending_rules.contains_key(id) {
            return Vec::new();
        }
        // Rules are an admin's or an owner's to sign.
        let name = match self.rooms.get(id).map(|r| r.conversation.clone()) {
            Some(Target::Channel(name)) if self.my_level(&name) >= Some(Level::Admin) => name,
            _ => {
                // No longer an admin, or no longer in the channel.
                self.pending_rules.remove(id);
                return Vec::new();
            }
        };
        // The channel's state must have come, to sign under its roster.
        let Some(secret) = self.acting_admin(id) else {
            return Vec::new();
        };
        let Some((roster, Some(next))) = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.as_ref())
            .map(|c| (c.roster, c.next.clone()))
        else {
            return Vec::new();
        };
        let mut rules = self.channel_rules(id).unwrap_or_else(|| Policy {
            room: id.to_string(),
            ..Policy::default()
        });
        // Made invite-only or not, and it stays so.
        let private = self.private_room(id);
        let before = self.channel_admins(&name);
        let Some(pending) = self.pending_rules.get_mut(id) else {
            return Vec::new();
        };
        if pending.sent.is_some() || pending.changes.is_empty() {
            return Vec::new();
        }
        rules.version += 1;
        rules.private = private;
        let mut admins = before.clone();
        for change in &pending.changes {
            change.apply(&mut rules, &mut admins);
        }
        // A channel is never left without an owner.
        if !admins.iter().any(|a| a.level == Level::Owner)
            || admins.len() > heimdall_proto::moderation::MAX_ADMINS
        {
            admins = before.clone();
        }
        let request = if admins == before {
            rules.roster = roster;
            let policy = secret.sign_policy(&rules);
            pending.sent = Some((policy.policy.clone(), pending.changes.len()));
            RoomRequest::SetPolicy {
                room: id.to_string(),
                policy,
            }
        } else {
            rules.roster = next.index;
            let policy = secret.sign_policy(&rules);
            pending.sent = Some((policy.policy.clone(), pending.changes.len()));
            RoomRequest::SetAdmins {
                room: id.to_string(),
                roster: secret.sign_roster(&next.roster(admins)),
                policy,
            }
        };
        if let Some(info) = self.rooms.get_mut(id).and_then(|r| r.channel.as_mut())
            && rules.roster == roster
        {
            info.rules = Some(rules);
        }
        vec![room(request)]
    }

    /// A channel's rules or admins changed: take them in, and if they
    /// are the ones this device sent, send any changes waiting behind them.
    pub(super) fn rules_changed(
        &mut self,
        id: &str,
        state: ChannelState,
        talk_limit: u32,
    ) -> Vec<Out> {
        let taken = state.policy.as_ref().map(|p| p.policy.clone());
        let mut out = self.channel_state(id, Some(state), talk_limit);
        if let Some(pending) = self.pending_rules.get_mut(id)
            && let Some((sent, count)) = &pending.sent
            && taken.as_ref() == Some(sent)
        {
            let count = *count;
            pending.changes.drain(..count);
            pending.sent = None;
            pending.retries = 0;
            if pending.changes.is_empty() {
                self.pending_rules.remove(id);
                // A new channel's invitations wait for its rules.
                out.extend(self.set_up_channel(id));
            } else {
                out.extend(self.send_rules(id));
            }
        }
        // A move waiting for the rules to settle, such as after a ban, can
        // go once they have.
        out.extend(self.try_move(id));
        out
    }

    /// The rules this device sent were not newer than the channel's:
    /// another admin changed them first. Take theirs and make this
    /// device's changes again on top.
    pub(super) fn rules_outdated(
        &mut self,
        id: &str,
        state: ChannelState,
        talk_limit: u32,
    ) -> Vec<Out> {
        // What this device sent never happened: forget it, so the
        // channel's rules are taken even if their version is no higher.
        if let Some(info) = self.rooms.get_mut(id).and_then(|r| r.channel.as_mut()) {
            info.rules = None;
        }
        let mut out = self.channel_state(id, Some(state), talk_limit);
        let Some(pending) = self.pending_rules.get_mut(id) else {
            return out;
        };
        pending.sent = None;
        pending.retries += 1;
        if pending.retries > MAX_RULE_RETRIES {
            self.pending_rules.remove(id);
            if let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone())
            {
                self.say(format!(
                    "Could not change the rules of {name}: other staff kept changing them at the same time. Try again."
                ));
            }
            return out;
        }
        tracing::debug!("another admin changed the rules first; making ours again on top");
        out.extend(self.send_rules(id));
        out.extend(self.try_move(id));
        out
    }

    /// The server put this connection out of a channel. On its word
    /// alone nothing goes: the channel, its key and its history stay, and
    /// the room is left closed for this session, as for a ban the signed
    /// rules do not show.
    pub(super) fn kicked(&mut self, id: &str) -> Vec<Out> {
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        self.pending_rules.remove(id);
        self.room_gone(id);
        if let Some(r) = self.rooms.get_mut(id) {
            r.opened = false;
        }
        self.say(format!(
            "You were kicked from {name}. It stays in your channels, with its history; it opens again when you next connect, unless you were banned."
        ));
        Vec::new()
    }

    /// The server says the channel's rules do not allow this account, and
    /// closed its room for us. If the admins' signed rules say so too, it
    /// comes off our channels. On the server's word alone nothing goes:
    /// the channel, its key and its history stay, and the room is left
    /// closed for this session.
    pub(super) fn banned(&mut self, id: &str) -> Vec<Out> {
        let Some(Target::Channel(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        let signed = self
            .channel_rules(id)
            .is_some_and(|p| !p.allows(&self.address));
        self.pending_rules.remove(id);
        self.room_gone(id);
        if !signed {
            if let Some(r) = self.rooms.get_mut(id) {
                r.opened = false;
            }
            tracing::warn!(channel = %name, "the server shut us out of a channel its rules do not");
            self.say(format!(
                "The server says you are not allowed in {name}, but the rules its staff signed do not say so. It stays in your channels, with its history; leave it if you no longer want it."
            ));
            return Vec::new();
        }
        self.rooms.remove(id);
        self.keys.forget(id);
        self.say(format!(
            "You are not allowed in {name}: banned, or your server is not allowed there. It was taken off your channels."
        ));
        let room = id.to_string();
        self.edit(move |v| super::channels::forget_channel(v, &name, &room))
    }

    /// Runs a moderation command for `channel`.
    pub(super) fn moderate(&mut self, channel: &str, what: Moderate) -> Vec<Out> {
        let id = self.channel_id(channel);
        if !self.rooms.contains_key(&id) {
            self.say(format!("{channel} is not in your channels."));
            return Vec::new();
        }
        if what == Moderate::Show {
            return self.show_rules(channel, &id);
        }
        let Some(mine) = self.my_level(channel) else {
            self.say(format!(
                "Only {channel}'s owners, admins and moderators can do that."
            ));
            return Vec::new();
        };
        let needs = what.needs();
        if mine < needs {
            self.say(format!(
                "Only {} of {channel} can do that.",
                match needs {
                    Level::Admin => "admins and owners",
                    _ => "owners",
                }
            ));
            return Vec::new();
        }
        // Nobody acts on someone above them.
        if let Moderate::Kick(name) | Moderate::Ban(name) = &what {
            let address = self.contact_address(name);
            if self.level_of(channel, &address) > Some(mine) {
                self.say(format!(
                    "{name} is {} of {channel}, above you.",
                    article(self.level_of(channel, &address))
                ));
                return Vec::new();
            }
        }
        let (Some(admin), Some(challenge)) = (self.acting_admin(&id), self.challenge.clone())
        else {
            self.say("Still connecting for conversations. Try again in a moment.");
            return Vec::new();
        };
        let me = self.address.clone();
        match what {
            Moderate::Show => unreachable!(),
            Moderate::TalkLimit(seconds) => {
                self.say(if seconds == 0 {
                    format!("{channel} now uses the server's talk time limit.")
                } else {
                    format!("Talk time limit in {channel}: {seconds} seconds.")
                });
                self.publish(&id, RuleChange::TalkLimit(seconds))
            }
            Moderate::Kick(name) | Moderate::Ban(name) if self.contact_address(&name) == me => {
                self.say("You cannot kick yourself.");
                Vec::new()
            }
            Moderate::Kick(name) => {
                let address = self.contact_address(&name);
                let mut out = self.put_out(&id, &address, &admin, &challenge);
                if out.is_empty() {
                    self.say(format!("{name} is not in {channel} right now."));
                } else {
                    self.say(format!("Kicked {name} from {channel}."));
                }
                out.extend(self.tidy(&id));
                out
            }
            Moderate::Ban(name) => {
                let address = self.contact_address(&name);
                let mut out = self.publish(&id, RuleChange::Ban(address.clone()));
                out.extend(self.put_out(&id, &address, &admin, &challenge));
                out.extend(self.tidy(&id));
                if self.is_private(channel) {
                    // They may still hold the key: the channel moves on.
                    self.say(format!(
                        "Banned {name} from {channel}. The channel's key changes, so they cannot rejoin with the old key or a link."
                    ));
                    out.extend(self.start_move(&id, channel, false));
                } else {
                    self.say(format!("Banned {name} from {channel}."));
                }
                out
            }
            Moderate::Unban(name) => {
                let address = self.contact_address(&name);
                self.say(format!(
                    "Unbanned {name} from {channel}: they can join again."
                ));
                self.publish(&id, RuleChange::Unban(address))
            }
            Moderate::Staff(name, level) => self.set_staff(channel, &id, &name, level, mine),
            Moderate::Close => {
                self.say(format!("Deleting {channel} for everyone."));
                vec![room(RoomRequest::CloseChannel {
                    room: id.clone(),
                    signature: admin.sign_admin_action(&challenge, &id, "close"),
                })]
            }
            Moderate::History(retention) => {
                self.say(format!(
                    "{channel} now keeps {}.",
                    super::describe_retention(&retention)
                ));
                self.publish(&id, RuleChange::History(retention))
            }
            Moderate::Quality(range) => {
                self.say(format!(
                    "Setting voice in {channel} to {}.",
                    super::describe_quality_range(range)
                ));
                self.publish(&id, RuleChange::Quality(range))
            }
            Moderate::Welcome(text) => self.set_welcome(channel, &id, text, &admin, &challenge),
            Moderate::MakePrivate if self.is_private(channel) => {
                self.say(format!("{channel} is invite-only already."));
                Vec::new()
            }
            Moderate::MakePrivate => {
                self.say(format!(
                    "Making {channel} invite-only: the channel gets a new key, and the server forgets its name."
                ));
                self.start_move(&id, channel, false)
            }
            Moderate::MakePublic if !self.is_private(channel) => {
                self.say(format!("{channel} is public already."));
                Vec::new()
            }
            Moderate::MakePublic => {
                self.say(format!(
                    "Making {channel} public: the server learns its name, and anyone on the server can find and join it by name."
                ));
                self.start_move(&id, channel, true)
            }
        }
    }

    /// Puts `name` on `channel`'s staff at `level`, changes theirs, or
    /// (`None`) takes them off, as someone at level `mine`: an owner any,
    /// an admin only moderators.
    fn set_staff(
        &mut self,
        channel: &str,
        id: &str,
        name: &str,
        level: Option<Level>,
        mine: Level,
    ) -> Vec<Out> {
        let address = self.contact_address(name);
        let now = self.level_of(channel, &address);
        if now == level {
            self.say(match level {
                Some(l) => format!("{name} is {} of {channel} already.", article(Some(l))),
                None => format!("{name} is not on the staff of {channel}."),
            });
            return Vec::new();
        }
        if mine < Level::Owner && (now > Some(Level::Moderator) || level > Some(Level::Moderator)) {
            self.say(format!(
                "Admins choose moderators; only owners of {channel} choose its admins and owners."
            ));
            return Vec::new();
        }
        let admins = self.channel_admins(channel);
        let owners_left = admins
            .iter()
            .filter(|a| {
                a.level == Level::Owner && !heimdall_proto::same_address(&a.address, &address)
            })
            .count();
        if now == Some(Level::Owner) && level != Some(Level::Owner) && owners_left == 0 {
            self.say(format!(
                "{channel} needs at least one owner. Make someone else an owner first."
            ));
            return Vec::new();
        }
        let Some(level) = level else {
            // One more roster, without them: what they sign as staff from
            // now on counts for nothing.
            self.say(format!("{name} is no longer on the staff of {channel}."));
            return self.publish(id, RuleChange::RemoveAdmin(address));
        };
        let key = match admins
            .iter()
            .find(|a| heimdall_proto::same_address(&a.address, &address))
        {
            Some(a) => a.key.clone(),
            None => {
                // Their identity key goes on the roster: never one that
                // is not the key trusted for a contact.
                let (identity, trust) = match self.sealing_identity(&address, name) {
                    Ok(found) => found,
                    Err(out) => return out,
                };
                if trust == super::channels::Trust::Stranger {
                    self.say(format!(
                        "{name} is not in your contacts, so nobody has verified the keys this goes to. Add {name} and compare safety words to be sure."
                    ));
                }
                identity.identity_key
            }
        };
        let mut out = Vec::new();
        // Someone not in the channel yet gets an invitation too.
        if !self.keys.members(id).iter().any(|m| m.address == address) {
            out.extend(self.invite_to_channel(channel, name));
        }
        self.say(format!(
            "{name} is now {} of {channel}.",
            article(Some(level))
        ));
        out.extend(self.publish(
            id,
            RuleChange::SetStaff(Admin {
                address,
                key,
                level,
            }),
        ));
        out
    }

    /// Asks the server to put every connection of `address` out of the
    /// room, and takes their devices out of the group.
    fn put_out(
        &mut self,
        id: &str,
        address: &str,
        admin: &AccountSecret,
        challenge: &[u8],
    ) -> Vec<Out> {
        let subs: Vec<u32> = self
            .rooms
            .get(id)
            .map(|r| {
                r.subs
                    .iter()
                    .filter(|(_, who)| who.as_deref() == Some(address))
                    .map(|(s, _)| *s)
                    .collect()
            })
            .unwrap_or_default();
        let mut out: Vec<Out> = subs
            .iter()
            .map(|sub| {
                room(RoomRequest::Kick {
                    room: id.to_string(),
                    sub: *sub,
                    signature: admin.sign_admin_action(challenge, id, &format!("kick {sub}")),
                })
            })
            .collect();
        let Some(key) = self.rooms.get(id).map(|r| r.key.clone()) else {
            return out;
        };
        let policy = self.policy(id);
        let had = self.keys.members(id).iter().any(|m| m.address == address);
        if had {
            match self
                .keys
                .tidy(&key, &|m| m.address != address && policy.belongs(m))
            {
                Ok(Some(c)) => out.push(Self::commit_message(id, c)),
                Ok(None) => {}
                Err(e) => self.group_failed(id, e),
            }
        }
        if out.is_empty() && !had {
            return Vec::new();
        }
        out
    }

    fn show_rules(&mut self, channel: &str, id: &str) -> Vec<Out> {
        let (_, summary) = self.rules_summary(channel, id);
        self.say(summary);
        Vec::new()
    }

    /// The staff of `channel`, as [`super::Event::ChannelStaff`], without saying
    /// anything: for an app's channel settings, when asked and when the
    /// staff change.
    pub(super) fn channel_staff(&mut self, channel: &str) -> Vec<Out> {
        let id = self.channel_id(channel);
        if !self.rooms.contains_key(&id) {
            self.say(format!("{channel} is not in your channels."));
            return Vec::new();
        }
        let (staff, summary) = self.rules_summary(channel, &id);
        self.emit(super::Event::ChannelStaff {
            channel: channel.to_string(),
            staff,
            summary,
        });
        Vec::new()
    }

    /// Who is on `channel`'s staff, at what level, and its rules in words,
    /// as `channel info` says them.
    fn rules_summary(&mut self, channel: &str, id: &str) -> (Vec<super::StaffMember>, String) {
        let info = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.clone())
            .unwrap_or_default();
        let mut parts = Vec::new();
        let admins = self.channel_admins(channel);
        if admins.is_empty() {
            parts.push("No staff.".into());
        }
        for (level, heading) in [
            (Level::Owner, "Owners"),
            (Level::Admin, "Admins"),
            (Level::Moderator, "Moderators"),
        ] {
            let names: Vec<String> = admins
                .iter()
                .filter(|a| a.level == level)
                .map(|a| self.display(&a.address))
                .collect();
            if !names.is_empty() {
                parts.push(format!("{heading}: {}.", names.join(", ")));
            }
        }
        if let Some(level) = self.my_level(channel) {
            parts.push(format!("You are {}.", article(Some(level))));
        }
        if info.talk_limit > 0 {
            parts.push(format!("Talk time limit: {} seconds.", info.talk_limit));
        }
        if let Some(r) = &info.rules
            && !r.banned.is_empty()
        {
            let names: Vec<String> = r.banned.iter().map(|a| self.display(a)).collect();
            parts.push(format!("Banned: {}.", names.join(", ")));
        }
        if let Some(range) = info.rules.as_ref().and_then(|r| r.quality) {
            parts.push(format!(
                "Voice is sent at {}.",
                super::describe_quality_range(Some(range))
            ));
        }
        if let Some(text) = self.welcome_text(id) {
            parts.push(format!("Welcome message: {text}"));
        }
        if self.is_private(channel) {
            parts.push(
                "Invite-only: members invite others, and the server does not know its name.".into(),
            );
        }
        let kept = self.rooms.get(id).map(|r| r.retention);
        if let Some(kept) = kept {
            parts.push(format!(
                "The server keeps {}.",
                super::describe_retention(&kept)
            ));
        }
        // What the channel may keep at most, the server's own limit: said
        // only when it keeps less than that.
        if kept != Some(self.server_retention) {
            parts.push(format!(
                "Channels here keep at most {}.",
                super::describe_retention(&self.server_retention)
            ));
        }
        let mut staff: Vec<super::StaffMember> = admins
            .iter()
            .map(|a| super::StaffMember {
                address: a.address.clone(),
                name: self.display(&a.address),
                level: a.level,
            })
            .collect();
        staff.sort_by_key(|m| std::cmp::Reverse(m.level));
        (staff, format!("{channel}: {}", parts.join(" ")))
    }
}

/// "an owner", "an admin", "a moderator", or "a member".
pub(super) fn article(level: Option<Level>) -> &'static str {
    match level {
        Some(Level::Owner) => "an owner",
        Some(Level::Admin) => "an admin",
        Some(Level::Moderator) => "a moderator",
        None => "a member",
    }
}
