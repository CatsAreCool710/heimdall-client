//! Channel moderation on this device: the channel's admin key (held by its
//! admins), its signed rules, and what admins can do with them.
//!
//! Everything is signed with the channel's admin key and names people by
//! full address, so another server, or a member, can check it without
//! trusting the server that keeps it. Bans and server rules are enforced
//! here, by every member: anyone they rule out is taken out of the
//! encrypted group.

use heimdall_e2ee::{ChannelAdmin, Invite};
use heimdall_proto::moderation::{ChannelState, Domains, Policy};
use heimdall_proto::{RoomRequest, from_b64, to_b64};

use super::{Mic, Out, Session, Speaker, Target, room};

/// What this device knows of a channel's moderation.
#[derive(Debug, Clone, Default)]
pub(super) struct ChannelInfo {
    /// The admin key, checked against the one this device knew before.
    pub admin_key: Option<Vec<u8>>,
    /// The rules, as signed by the admin key.
    pub rules: Option<Policy>,
    /// The longest turn, in seconds.
    pub talk_limit: u32,
    /// The server gave older rules than this account has seen, or none,
    /// and no newer ones are known here: a ban may be missing from them,
    /// so no audio goes to the channel until they come.
    pub missing: bool,
    /// Where the next handover of the admin key goes in the channel's
    /// chain, when the server's key is the one this device accepted.
    pub next_handover: Option<heimdall_proto::moderation::NextHandover>,
}

/// A change to a channel's rules. Kept until the server takes it, so
/// that if another admin changed the rules first it can be made again on
/// top of theirs. Each one gives the same result when made twice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum RuleChange {
    TalkLimit(u32),
    Ban(String),
    Unban(String),
    AddAdmin(String),
    RemoveAdmin(String),
    Domains(Domains),
    History(heimdall_proto::Retention),
    /// The hash of the sealed welcome message, or none.
    Welcome(Option<Vec<u8>>),
}

impl RuleChange {
    fn apply(&self, p: &mut Policy) {
        match self {
            RuleChange::TalkLimit(seconds) => p.talk_limit = *seconds,
            RuleChange::Ban(address) => {
                if !p.banned.iter().any(|b| b.eq_ignore_ascii_case(address)) {
                    p.banned.push(address.clone());
                }
                p.admins.retain(|a| !a.eq_ignore_ascii_case(address));
            }
            RuleChange::Unban(address) => p.banned.retain(|b| !b.eq_ignore_ascii_case(address)),
            RuleChange::AddAdmin(address) => {
                if !p.is_admin(address) {
                    p.admins.push(address.clone());
                }
            }
            RuleChange::RemoveAdmin(address) => {
                p.admins.retain(|a| !a.eq_ignore_ascii_case(address))
            }
            RuleChange::Domains(domains) => p.domains = domains.clone(),
            RuleChange::History(r) => p.history = Some(*r),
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
    /// Hand the admin key to someone.
    MakeAdmin(String),
    /// Take someone's admin rights: the key changes, and the other admins
    /// get the new one.
    RemoveAdmin(String),
    /// Which servers' accounts may be in the channel.
    Servers(Domains),
    /// How long the server keeps the channel's history.
    History(heimdall_proto::Retention),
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

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    pub(super) fn channel_id(&self, channel: &str) -> String {
        self.channel_room(channel).id()
    }

    fn channel_key(channel: &str) -> String {
        heimdall_proto::name_key(channel)
    }

    /// The admin key this device holds for `channel`.
    pub(super) fn admin_of(&self, channel: &str) -> Option<ChannelAdmin> {
        let seed = self.vault.admin_keys.get(&Self::channel_key(channel))?;
        let bytes: [u8; 32] = from_b64(seed)?.try_into().ok()?;
        Some(ChannelAdmin::from_bytes(&bytes))
    }

    /// Whether this device is an admin of `channel`: it holds an admin key,
    /// and it is the channel's current one (or the channel's state has
    /// not come yet).
    pub(super) fn is_admin_of(&self, channel: &str) -> bool {
        let Some(mine) = self.admin_of(channel) else {
            return false;
        };
        let id = self.channel_id(channel);
        match self.rooms.get(&id).and_then(|r| r.channel.as_ref()) {
            Some(c) => c.admin_key.as_ref().is_none_or(|k| *k == mine.public()),
            None => true,
        }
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

    /// This device's admin signature on `action` in a channel, if it is
    /// an admin there.
    pub(super) fn admin_signature(&self, id: &str, action: &str) -> Option<Vec<u8>> {
        let Target::Channel(name) = &self.rooms.get(id)?.conversation else {
            return None;
        };
        let admin = self.admin_of(name)?;
        let challenge = self.challenge.as_ref()?;
        // Only if the server knows this key as the channel's.
        let info = self.rooms.get(id)?.channel.as_ref()?;
        (info.admin_key.as_ref() == Some(&admin.public()))
            .then(|| admin.sign_action(challenge, id, action))
    }

    /// This device's admin signature deleting item `uid` of a channel for
    /// everyone, which members check with the channel's admin key.
    pub(super) fn removal_signature(&self, id: &str, uid: &str) -> Option<Vec<u8>> {
        let Target::Channel(name) = &self.rooms.get(id)?.conversation else {
            return None;
        };
        let admin = self.admin_of(name)?;
        let info = self.rooms.get(id)?.channel.as_ref()?;
        (info.admin_key.as_ref() == Some(&admin.public())).then(|| admin.sign_removal(id, uid))
    }

    /// A new channel: its admin key, kept until the server says it exists.
    pub(super) fn new_channel_admin(&mut self, query: &str) -> Vec<u8> {
        let admin = ChannelAdmin::generate();
        let public = admin.public();
        self.creating.insert(query.to_string(), admin);
        public
    }

    /// The channel `name` was made from `query`: this device is its admin.
    pub(super) fn channel_created(&mut self, query: &str, name: &str) -> Vec<Out> {
        let Some(admin) = self.creating.remove(query) else {
            return Vec::new();
        };
        let key = Self::channel_key(name);
        let seed = to_b64(&admin.to_bytes());
        let public = to_b64(&admin.public());
        self.edit(move |v| {
            v.admin_keys.insert(key.clone(), seed.clone());
            v.channel_keys.insert(key.clone(), public.clone());
        })
    }

    /// The server told us a channel's admin key and rules, on opening its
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
        let state = state.unwrap_or(ChannelState {
            admin_key: None,
            handovers: Vec::new(),
            policy: None,
        });
        let pinned = self.vault.channel_keys.get(&key).and_then(|k| from_b64(k));
        let admin_key = match (&state.admin_key, &pinned) {
            (None, None) => None,
            (Some(current), None) => {
                // The first key seen for the channel is trusted from then on.
                let public = to_b64(current);
                let k = key.clone();
                out.extend(self.edit(move |v| {
                    v.channel_keys.insert(k.clone(), public.clone());
                }));
                Some(current.clone())
            }
            (Some(current), Some(known)) if current == known => Some(current.clone()),
            (Some(current), Some(known)) if state.follows_from(id, known) => {
                let public = to_b64(current);
                let k = key.clone();
                out.extend(self.edit(move |v| {
                    v.channel_keys.insert(k.clone(), public.clone());
                }));
                Some(current.clone())
            }
            (_, Some(known)) => {
                tracing::warn!(channel = %name, "admin key that does not follow from the known one");
                self.say(format!(
                    "The server gave {name} admin keys that do not follow from the ones you knew, so its rules are ignored."
                ));
                Some(known.clone())
            }
        };
        let next_handover = state
            .admin_key
            .as_ref()
            .filter(|k| admin_key.as_ref() == Some(*k))
            .and_then(|_| state.next_handover(id));
        let rules = admin_key
            .as_ref()
            .zip(state.policy.as_ref())
            .and_then(|(k, p)| p.open(k))
            .filter(|p| p.room == id);
        let before = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.clone())
            .unwrap_or_default();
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
                    "The server gave {name} older rules than you have seen, or none, perhaps to undo a ban. Your talk does not go to {name} until the newest rules come back."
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
        let was_admin = self.is_admin_of(&name);
        if let Some(r) = self.rooms.get_mut(id) {
            r.channel = Some(super::moderation::ChannelInfo {
                admin_key: admin_key.clone(),
                rules: rules.clone(),
                talk_limit,
                missing,
                next_handover,
            });
        }
        if before.talk_limit != 0 && before.talk_limit != talk_limit {
            self.say(format!(
                "Turns in {name} can now be up to {talk_limit} seconds."
            ));
        }
        // An admin key we hold that is no longer the channel's: our admin
        // rights were taken.
        if let Some(mine) = self.admin_of(&name)
            && admin_key.as_ref().is_some_and(|k| *k != mine.public())
        {
            self.say(format!("You are no longer an admin of {name}."));
            let k = key.clone();
            out.extend(self.edit(move |v| {
                v.admin_keys.remove(&k);
            }));
        }
        let me = self.address.clone();
        // A channel we made, with no rules yet: we are its admin.
        if rules.is_none()
            && let Some(mine) = self.admin_of(&name)
            && admin_key.as_ref() == Some(&mine.public())
        {
            out.extend(self.publish(id, RuleChange::AddAdmin(me.clone())));
        }
        // New rules may rule members out.
        out.extend(self.tidy(id));
        // The lists say which channels we admin.
        if self.is_admin_of(&name) != was_admin {
            self.lists_changed();
        }
        // The rules may pin a new welcome message, or none.
        out.extend(self.check_welcome(id));
        // A move said before the admin key was known can be checked now.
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
    fn send_rules(&mut self, id: &str) -> Vec<Out> {
        let admin = match self.rooms.get(id).map(|r| r.conversation.clone()) {
            Some(Target::Channel(name)) => self.admin_of(&name),
            _ => None,
        };
        let Some(admin) = admin else {
            // No longer an admin, or no longer in the channel.
            self.pending_rules.remove(id);
            return Vec::new();
        };
        let mut rules = self.channel_rules(id).unwrap_or_else(|| Policy {
            room: id.to_string(),
            ..Policy::default()
        });
        let Some(pending) = self.pending_rules.get_mut(id) else {
            return Vec::new();
        };
        if pending.sent.is_some() || pending.changes.is_empty() {
            return Vec::new();
        }
        rules.version += 1;
        // Made invite-only or not, and it stays so.
        let private = self.private_room(id);
        let Some(pending) = self.pending_rules.get_mut(id) else {
            return Vec::new();
        };
        rules.private = private;
        for change in &pending.changes {
            change.apply(&mut rules);
        }
        let policy = admin.sign_policy(&rules);
        pending.sent = Some((policy.policy.clone(), pending.changes.len()));
        if let Some(info) = self.rooms.get_mut(id).and_then(|r| r.channel.as_mut()) {
            info.rules = Some(rules);
        }
        vec![room(RoomRequest::SetPolicy {
            room: id.to_string(),
            policy,
        })]
    }

    /// A channel's rules or admin key changed: take them in, and if they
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
                    "Could not change the rules of {name}: other admins kept changing them at the same time. Try again."
                ));
            }
            return out;
        }
        tracing::debug!("another admin changed the rules first; making ours again on top");
        out.extend(self.send_rules(id));
        out.extend(self.try_move(id));
        out
    }

    /// The server put this connection out of a channel.
    pub(super) fn kicked(&mut self, id: &str) -> Vec<Out> {
        let Some(r) = self.rooms.remove(id) else {
            return Vec::new();
        };
        self.keys.forget(id);
        self.pending_rules.remove(id);
        self.room_gone(id);
        let Target::Channel(name) = r.conversation else {
            return Vec::new();
        };
        self.say(format!(
            "An admin put you out of {name}. You can add it again later, unless they banned you."
        ));
        self.edit(move |v| {
            v.channels
                .retain(|c| !super::channels::same_channel(c, &name))
        })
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
                "The server says you are not allowed in {name}, but the rules its admins signed do not say so. It stays in your channels, with its history; remove it if you no longer want it."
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

    /// An invitation that hands us a channel's admin key.
    pub(super) fn admin_granted(&mut self, from: &str, invite: &Invite) -> Vec<Out> {
        let (Some(grant), Some(seed), Some(room_key)) =
            (invite.admin.as_ref(), invite.admin_key(), invite.room_key())
        else {
            return Vec::new();
        };
        // Admin rights come only on the word of the key trusted for a
        // contact: the directory alone could be lying.
        let address = self.contact_address(from);
        if self.trust(&address, &invite.identity.identity_key) == super::channels::Trust::Changed {
            tracing::warn!("an admin key from a key not trusted for {from}");
            self.say(format!(
                "Admin rights from {from} came signed with keys you have not accepted for them, so they were ignored."
            ));
            return Vec::new();
        }
        let channel = grant.channel.clone();
        if self.channel_room(&channel).to_bytes() != room_key {
            tracing::warn!("an admin key for a channel that does not match its name");
            return Vec::new();
        }
        let admin = ChannelAdmin::from_bytes(&seed);
        let id = self.channel_id(&channel);
        // If we know the channel's admin key, this must be it.
        if let Some(known) = self
            .rooms
            .get(&id)
            .and_then(|r| r.channel.as_ref())
            .and_then(|c| c.admin_key.clone())
            && known != admin.public()
        {
            tracing::warn!(%channel, "an admin key that is not the channel's");
            return Vec::new();
        }
        self.say(format!("{from} made you an admin of {channel}."));
        let key = Self::channel_key(&channel);
        let seed = to_b64(&seed);
        self.edit(move |v| {
            v.admin_keys.insert(key.clone(), seed.clone());
            if !v
                .channels
                .iter()
                .any(|c| super::channels::same_channel(c, &channel))
            {
                v.channels.push(channel.clone());
            }
        })
    }

    /// Hands the admin key to `address`, sealed to their inbox. Refused,
    /// with what to send meanwhile, for a contact whose published key is
    /// not the one trusted for them, or while they are looked up.
    fn grant_admin(
        &mut self,
        channel: &str,
        address: &str,
        admin: &ChannelAdmin,
    ) -> Result<Vec<Out>, Vec<Out>> {
        let who = self.display(address);
        let (identity, trust) = self.sealing_identity(address, &who)?;
        if trust == super::channels::Trust::Stranger {
            self.say(format!(
                "{who} is not in your contacts, so the admin key of {channel} went to keys nobody has verified. Add {who} and compare safety words to be sure."
            ));
        }
        let Some(secret) = self.keys.secret() else {
            return Err(Vec::new());
        };
        let room_key = self.channel_room(channel).to_bytes();
        // For an invite-only channel the name goes too, so they can join.
        let private = self.is_private(channel).then_some(channel);
        match secret.invite(
            &self.address,
            address,
            &identity,
            &room_key,
            Some((channel, &admin.to_bytes())),
            private,
        ) {
            Ok(data) => Ok(vec![room(RoomRequest::Deliver {
                to: address.to_string(),
                data,
            })]),
            Err(e) => {
                self.say(format!("Could not reach {who}: {e}."));
                Err(Vec::new())
            }
        }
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
        let Some(admin) = self.admin_of(channel) else {
            self.say(format!("Only admins of {channel} can do that."));
            return Vec::new();
        };
        let Some(challenge) = self.challenge.clone() else {
            self.say("Still connecting for conversations. Try again in a moment.");
            return Vec::new();
        };
        let me = self.address.clone();
        match what {
            Moderate::Show => unreachable!(),
            Moderate::TalkLimit(seconds) => {
                self.say(if seconds == 0 {
                    format!("Turns in {channel} now follow the server's limit.")
                } else {
                    format!("Turns in {channel} can be up to {seconds} seconds.")
                });
                self.publish(&id, RuleChange::TalkLimit(seconds))
            }
            Moderate::Kick(name) | Moderate::Ban(name) if self.contact_address(&name) == me => {
                self.say("You cannot put yourself out.");
                Vec::new()
            }
            Moderate::Kick(name) => {
                let address = self.contact_address(&name);
                let mut out = self.put_out(&id, &address, &admin, &challenge);
                if out.is_empty() {
                    self.say(format!("{name} is not in {channel} right now."));
                } else {
                    self.say(format!("Put {name} out of {channel}."));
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
                        "Banned {name} from {channel}. It moves to a new key, so they cannot come back with the old one or a link."
                    ));
                    out.extend(self.start_move(&id, channel, false));
                } else {
                    self.say(format!("Banned {name} from {channel}."));
                }
                out
            }
            Moderate::Unban(name) => {
                let address = self.contact_address(&name);
                self.say(format!("{name} may join {channel} again."));
                self.publish(&id, RuleChange::Unban(address))
            }
            Moderate::MakeAdmin(name) => {
                let address = self.contact_address(&name);
                if !self.directory.contains_key(&address) {
                    self.say(format!("Looking up {name}. Try again in a moment."));
                    return self.lookup(&address, true).into_iter().collect();
                }
                let mut out = match self.grant_admin(channel, &address, &admin) {
                    Ok(out) => out,
                    Err(out) => return out,
                };
                out.extend(self.publish(&id, RuleChange::AddAdmin(address.clone())));
                self.say(format!("Made {name} an admin of {channel}."));
                out
            }
            Moderate::RemoveAdmin(name) => {
                let address = self.contact_address(&name);
                let others: Vec<String> = self
                    .channel_rules(&id)
                    .map(|p| p.admins)
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|a| !a.eq_ignore_ascii_case(&address) && !a.eq_ignore_ascii_case(&me))
                    .collect();
                if let Some(missing) = others.iter().find(|a| !self.directory.contains_key(*a)) {
                    let missing = missing.clone();
                    self.say("Looking up the other admins. Try again in a moment.");
                    return self.lookup(&missing, true).into_iter().collect();
                }
                // A new key: the old one, which they hold, stops working.
                // It goes next in the channel's chain of handovers.
                let Some(at) = self
                    .rooms
                    .get(&id)
                    .and_then(|r| r.channel.as_ref())
                    .and_then(|c| c.next_handover)
                else {
                    self.say("Try again once the channel's state has arrived.");
                    return Vec::new();
                };
                let next = ChannelAdmin::generate();
                let mut out = vec![room(RoomRequest::SetAdminKey {
                    room: id.clone(),
                    key: next.public(),
                    signature: admin.hand_over(&id, &at, &next),
                })];
                let key = Self::channel_key(channel);
                let (seed, public) = (to_b64(&next.to_bytes()), to_b64(&next.public()));
                out.extend(self.edit(move |v| {
                    v.admin_keys.insert(key.clone(), seed.clone());
                    v.channel_keys.insert(key.clone(), public.clone());
                }));
                if let Some(info) = self.rooms.get_mut(&id).and_then(|r| r.channel.as_mut()) {
                    info.admin_key = Some(next.public());
                }
                for other in &others {
                    match self.grant_admin(channel, other, &next) {
                        Ok(sent) => out.extend(sent),
                        Err(held) => {
                            out.extend(held);
                            self.say(format!(
                                "{} did not get the new admin key of {channel}. Make them an admin again once their keys check out.",
                                self.display(other)
                            ));
                        }
                    }
                }
                out.extend(self.publish(&id, RuleChange::RemoveAdmin(address.clone())));
                self.say(format!(
                    "{name} is no longer an admin of {channel}. The other admins got the new admin key."
                ));
                out
            }
            Moderate::Servers(domains) => {
                self.say(match &domains {
                    Domains::Open => format!("Anyone may join {channel}."),
                    Domains::Allow(list) => {
                        format!("Only accounts of {} may join {channel}.", list.join(", "))
                    }
                    Domains::Block(list) => {
                        format!("Accounts of {} may not join {channel}.", list.join(", "))
                    }
                });
                let mut out = self.publish(&id, RuleChange::Domains(domains));
                out.extend(self.tidy(&id));
                out
            }
            Moderate::History(retention) => {
                self.say(format!(
                    "{channel} now keeps {}.",
                    super::describe_retention(&retention)
                ));
                self.publish(&id, RuleChange::History(retention))
            }
            Moderate::Welcome(text) => self.set_welcome(channel, &id, text, &admin, &challenge),
            Moderate::MakePrivate if self.is_private(channel) => {
                self.say(format!("{channel} is invite-only already."));
                Vec::new()
            }
            Moderate::MakePrivate => {
                self.say(format!(
                    "Making {channel} invite-only: its members move to a new key, and the server forgets its name."
                ));
                self.start_move(&id, channel, false)
            }
            Moderate::MakePublic if !self.is_private(channel) => {
                self.say(format!("{channel} is public already."));
                Vec::new()
            }
            Moderate::MakePublic => {
                self.say(format!(
                    "Making {channel} public: the server learns its name, and anyone can add it by its name."
                ));
                self.start_move(&id, channel, true)
            }
        }
    }

    /// Asks the server to put every connection of `address` out of the
    /// room, and takes their devices out of the group.
    fn put_out(
        &mut self,
        id: &str,
        address: &str,
        admin: &ChannelAdmin,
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
                    signature: admin.sign_action(challenge, id, &format!("kick {sub}")),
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
                .tidy(&key, &|m| m.address != address && policy.keep(m))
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
        let info = self
            .rooms
            .get(id)
            .and_then(|r| r.channel.clone())
            .unwrap_or_default();
        let mut parts = Vec::new();
        match &info.rules {
            Some(r) if !r.admins.is_empty() => {
                let names: Vec<String> = r.admins.iter().map(|a| self.display(a)).collect();
                parts.push(format!("Admins: {}.", names.join(", ")));
            }
            _ if info.admin_key.is_none() => parts.push("No admins.".into()),
            _ => {}
        }
        if self.admin_of(channel).is_some() {
            parts.push("You are an admin.".into());
        }
        if info.talk_limit > 0 {
            parts.push(format!("Turns up to {} seconds.", info.talk_limit));
        }
        if let Some(r) = &info.rules {
            if !r.banned.is_empty() {
                let names: Vec<String> = r.banned.iter().map(|a| self.display(a)).collect();
                parts.push(format!("Banned: {}.", names.join(", ")));
            }
            match &r.domains {
                Domains::Open => {}
                Domains::Allow(l) => parts.push(format!("Only accounts of {}.", l.join(", "))),
                Domains::Block(l) => parts.push(format!("Not accounts of {}.", l.join(", "))),
            }
        }
        if let Some(text) = self.welcome_text(id) {
            parts.push(format!("Welcome message: {text}"));
        }
        if self.is_private(channel) {
            parts.push(
                "Invite-only: members invite others, and the server does not know its name.".into(),
            );
        }
        if let Some(r) = self.rooms.get(id) {
            parts.push(format!(
                "The server keeps {}.",
                super::describe_retention(&r.retention)
            ));
        }
        self.say(format!("{channel}: {}", parts.join(" ")));
        Vec::new()
    }
}
