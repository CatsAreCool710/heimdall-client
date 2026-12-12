//! People: encrypted profiles (display names and status messages), being
//! invisible, who can hear each conversation, and per-conversation mute
//! and read-aloud switches.
//!
//! A profile is sealed with the account's profile key (in the vault, so
//! every device has it) and kept by the server, which cannot open it. The
//! key goes to contacts in invitations, and to the members of each
//! conversation in the presence notes sealed for its group. Devices keep
//! the profiles they opened, with the key and newest version, so a name
//! shows while its owner is offline, and an older profile is refused.
//!
//! Who can hear is counted from the conversation's MLS group on this
//! device: the accounts with a device in it that passes the membership
//! checks, online or not, visible or not. Joins and leaves are told from
//! the commits that change the group, never from the server's word on who
//! has the room open.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use heimdall_e2ee::audience::{self, Listener};
use heimdall_e2ee::{Profile, ProfileShare, open_profile};
use heimdall_proto::{
    Availability, ChannelInfo, ClientMessage, ContactInfo, MAX_DISPLAY_NAME, MAX_STATUS_MESSAGE,
    RoomRequest, SortOrder, Target, is_echo,
};
use serde::{Deserialize, Serialize};

use super::{Event, Mic, Out, Session, Speaker, account, one_line, room, target_name};

/// The account's own profile, in its vault: the display name, and the
/// profile key with the version of the profile now. The status message is
/// the vault's status.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct OwnProfile {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(super) display_name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) share: Option<ProfileShare>,
}

/// One conversation's switches, kept in the vault, so every device of the
/// account follows them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct ConversationPrefs {
    /// Its messages and nudges make no sound and are not spoken.
    #[serde(default)]
    pub(super) muted: bool,
    /// Read its messages aloud, or not, whatever the app's own setting.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) read_aloud: Option<bool>,
    /// How loud its voices play, in percent; `None` is 100.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) volume: Option<u16>,
    /// Its voices are not played: turns there are dropped unheard. For a
    /// contact, their voice everywhere.
    #[serde(default)]
    pub(super) voice_muted: bool,
    /// Pinned to the top of the lists.
    #[serde(default)]
    pub(super) pinned: bool,
}

impl ConversationPrefs {
    fn is_default(&self) -> bool {
        *self == ConversationPrefs::default()
    }
}

/// Someone else's profile as this device knows it: the key and version
/// they shared, and the newest profile opened with it.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct KnownProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    share: Option<ProfileShare>,
    /// The version of `profile`; 0 before one opened.
    #[serde(default)]
    version: u64,
    #[serde(default)]
    profile: Profile,
}

/// One account that can hear a conversation ([`Event::Audience`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hearer {
    /// Their address, `name@domain`.
    pub address: String,
    /// The name they chose, if they shared their profile.
    pub display_name: Option<String>,
    /// How many of their devices are in the group.
    pub devices: u32,
    /// Their profile says the account is a bot.
    #[serde(default)]
    pub bot: bool,
    /// A contact you verified, with the keys you verified.
    pub verified: bool,
    /// Online here right now, as their devices said.
    pub online: bool,
}

impl Hearer {
    /// How the row reads: "Sam Jones (sam@example.org), 2 devices,
    /// verified, online".
    pub fn line(&self) -> String {
        let mut text = match &self.display_name {
            Some(name) => format!("{name} ({})", self.address),
            None => self.address.clone(),
        };
        if self.bot {
            text.push_str(", bot");
        }
        text.push_str(&match self.devices {
            1 => ", 1 device".to_string(),
            n => format!(", {n} devices"),
        });
        text.push_str(if self.verified {
            ", verified"
        } else {
            ", not verified"
        });
        if self.online {
            text.push_str(", online");
        }
        text
    }
}

/// How a conversation's audience reads in one sentence: "3 can hear, 1
/// online".
pub fn describe_audience(can_hear: u32, online: u32) -> String {
    let hear = match can_hear {
        0 => "nobody else can hear".to_string(),
        n => format!("{n} can hear"),
    };
    match online {
        0 => format!("{hear}, nobody online"),
        n => format!("{hear}, {n} online"),
    }
}

/// The key a conversation's switches are kept under.
pub(super) fn prefs_key(target: &Target, address: impl FnOnce(&str) -> String) -> String {
    match target {
        Target::Channel(name) => format!("channel:{}", heimdall_proto::channel_key(name)),
        Target::Contact(name) => format!("contact:{}", address(name)),
    }
}

/// What this device keeps of others' profiles and of who was in its
/// conversations, in its key store.
#[derive(Default, Serialize, Deserialize)]
pub(super) struct Kept {
    #[serde(default)]
    profiles: BTreeMap<String, KnownProfile>,
    /// For each invite-only conversation, the accounts in it when this
    /// account last spoke there (or first joined it).
    #[serde(default)]
    spoke: BTreeMap<String, BTreeSet<String>>,
    /// This device's own pins, by conversation, whatever the account says.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pins: BTreeMap<String, bool>,
    /// This device's own order for the lists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sort: Option<SortOrder>,
}

/// Where [`Kept`] is kept.
const KEPT: &str = "people";

impl<M: Mic, S: Speaker> Session<'_, M, S> {
    // --- what this device keeps --------------------------------------------

    /// Reads what this device kept of others' profiles and audiences.
    pub(super) async fn load_people(&mut self) -> anyhow::Result<()> {
        let kept: Kept = self
            .keys
            .recall(KEPT)
            .await?
            .and_then(|json| serde_json::from_str(&json).ok())
            .unwrap_or_default();
        self.profiles = kept.profiles.into_iter().collect();
        self.spoke = kept.spoke.into_iter().collect();
        self.local_pins = kept.pins.into_iter().collect();
        self.local_sort = kept.sort;
        Ok(())
    }

    /// Writes it back, if it changed.
    pub(super) async fn save_people(&mut self) -> anyhow::Result<()> {
        if !std::mem::take(&mut self.people_changed) {
            return Ok(());
        }
        let kept = Kept {
            profiles: self
                .profiles
                .iter()
                .map(|(a, p)| (a.clone(), p.clone()))
                .collect(),
            spoke: self
                .spoke
                .iter()
                .map(|(r, s)| (r.clone(), s.clone()))
                .collect(),
            pins: self
                .local_pins
                .iter()
                .map(|(k, p)| (k.clone(), *p))
                .collect(),
            sort: self.local_sort,
        };
        self.keys
            .remember(KEPT, &serde_json::to_string(&kept)?)
            .await
    }

    // --- display names ------------------------------------------------------

    /// The display name someone shared, made safe to show.
    pub(super) fn display_name_of(&self, address: &str) -> Option<String> {
        let p = self.profiles.get(address)?;
        let name = one_line(&p.profile.display_name, MAX_DISPLAY_NAME);
        (!name.is_empty()).then_some(name)
    }

    /// Whether the server's admins marked someone's account as a bot.
    pub(super) fn is_bot(&self, address: &str) -> bool {
        self.bots.contains(address)
    }

    /// The status message someone's profile gives, made safe to show.
    /// None while a newer profile than the one opened is being fetched:
    /// the old message may be one they took away while offline.
    pub(super) fn status_message_of(&self, address: &str) -> String {
        self.profiles
            .get(address)
            .filter(|p| p.share.as_ref().is_none_or(|s| s.version <= p.version))
            .map(|p| one_line(&p.profile.status, MAX_STATUS_MESSAGE))
            .unwrap_or_default()
    }

    /// Someone gave us their profile key, in a presence note or an
    /// invitation. A newer version than the profile we have means it
    /// changed: the directory is asked for it.
    pub(super) fn profile_shared(&mut self, address: &str, share: ProfileShare) -> Option<Out> {
        if address == self.address || !share.is_valid() {
            return None;
        }
        let known = self.profiles.entry(address.to_string()).or_default();
        if known
            .share
            .as_ref()
            .is_some_and(|old| share.version <= old.version)
        {
            return None;
        }
        known.share = Some(share.clone());
        self.people_changed = true;
        (share.version > known.version)
            .then(|| self.lookup(address, true))
            .flatten()
    }

    /// The directory gave someone's sealed profile: opened with the key
    /// they shared, if it is theirs and not older than the one we have.
    pub(super) fn profile_listed(&mut self, address: &str, identity_key: &[u8], sealed: &[u8]) {
        let Some(known) = self.profiles.get_mut(address) else {
            return;
        };
        let Some(share) = known.share.clone() else {
            return;
        };
        match open_profile(address, identity_key, &share, sealed) {
            Ok((version, profile)) if version >= known.version => {
                let changed = known.profile != profile;
                known.version = version;
                known.profile = profile;
                self.people_changed = true;
                if changed {
                    self.lists_changed();
                }
            }
            Ok((version, _)) => {
                tracing::warn!(version, "the server handed back an older profile");
            }
            // A key we were given before the newest: the next presence
            // note brings the new one.
            Err(e) => tracing::debug!("a profile that does not open: {e:#}"),
        }
    }

    // --- our own profile ----------------------------------------------------

    /// Whether this account shows as offline.
    pub(super) fn invisible(&self) -> bool {
        self.vault.status.availability == Availability::Invisible
    }

    /// The account's profile key and version, if it has one yet.
    pub(super) fn own_share(&self) -> Option<ProfileShare> {
        self.vault.profile.share.clone()
    }

    /// Our profile as others are to see it. The status message stays
    /// while invisible: apps never show an offline contact's message, and
    /// a profile that changed as we vanished would tell the server and
    /// key holders we went invisible rather than offline.
    fn own_profile(&self) -> Profile {
        Profile {
            display_name: self.vault.profile.display_name.clone(),
            status: self.vault.status.message.clone(),
        }
    }

    /// After the vault changed: makes the profile key if the account has
    /// none, and publishes the profile if its version is not the one sent.
    /// Says so in the rooms too, so members fetch the new version.
    pub(super) fn profile_changed(&mut self) -> Vec<Out> {
        if !self.vault_loaded || self.keys.secret().is_none() {
            return Vec::new();
        }
        if self.vault.profile.share.is_none() {
            return self.edit(|v| {
                if v.profile.share.is_none() {
                    v.profile.share = Some(ProfileShare::generate(1));
                }
            });
        }
        let profile = self.own_profile();
        let name = self.vault.profile.display_name.clone();
        if self.own_shown.as_ref() != Some(&name) {
            self.own_shown = Some(name.clone());
            self.emit(Event::OwnProfile { display_name: name });
        }

        let Some(share) = self.own_share() else {
            return Vec::new();
        };
        // Sent already, unless another device's key took the place of
        // ours meanwhile.
        if self.profile_sent.as_ref() == Some(&share) {
            return Vec::new();
        }
        let Some(secret) = self.keys.secret() else {
            return Vec::new();
        };
        let data = match secret.seal_profile(&self.address, &share, &profile) {
            Ok(data) => data,
            Err(e) => {
                tracing::warn!("sealing the profile: {e:#}");
                return Vec::new();
            }
        };
        self.profile_sent = Some(share);
        let mut out = vec![account(ClientMessage::SetProfile { data })];
        out.extend(self.announce_all(false));
        out
    }

    /// Changes the display name. A new version goes out to the server and
    /// to the rooms.
    pub(super) fn set_display_name(&mut self, name: String) -> Vec<Out> {
        let name = one_line(&name, usize::MAX);
        if name.chars().count() > MAX_DISPLAY_NAME {
            self.say(format!(
                "A display name is at most {MAX_DISPLAY_NAME} characters."
            ));
            return Vec::new();
        }
        if name == self.vault.profile.display_name {
            return Vec::new();
        }
        self.say(if name.is_empty() {
            "Your display name is cleared: people see your address.".to_string()
        } else {
            format!("Your display name is {name}.")
        });
        self.edit(move |v| {
            v.profile.display_name = name.clone();
            bump(v);
        })
    }

    /// Asks the server's admins to mark the account as a bot, saying
    /// what it does (`Some`), or takes the mark or the request away
    /// (`None`): for programs built on the engine, such as bridges and
    /// voice models.
    pub(super) fn ask_bot(&mut self, about: Option<String>) -> Vec<Out> {
        let about = about.map(|a| a.trim().to_string());
        if about.as_ref().is_some_and(|a| a.is_empty()) {
            self.say("Describe what the bot does and who runs it, for the server's admins.");
            return Vec::new();
        }
        vec![super::account(ClientMessage::BotRequest {
            bot: about.is_some(),
            about: about.unwrap_or_default(),
        })]
    }

    /// Where the account stands as a bot, from the server.
    pub(super) fn bot_state(&mut self, bot: bool, pending: bool) {
        let now = (bot, pending);
        if self.own_bot == Some(now) {
            return;
        }
        let first = self.own_bot.is_none();
        self.own_bot = Some(now);
        if !first || bot || pending {
            self.say(match now {
                (true, _) => "This account has the bot label: people see that it is a program.",
                (false, true) => {
                    "Asked for the bot label. It shows once a server admin approves it."
                }
                (false, false) => "This account does not have the bot label.",
            });
        }
        self.emit(Event::OwnBot { bot, pending });
    }

    /// A contact is gone: a new profile key, so they cannot read what the
    /// profile says from now on. Those who remain get it in our rooms'
    /// presence notes and, for contacts, in a new invitation to the room
    /// we share.
    pub(super) fn rotate_profile_key(&mut self, gone: &str) -> Vec<Out> {
        if self.own_share().is_none() {
            return Vec::new();
        }
        let gone = gone.to_string();
        // Made once, outside the edit: an edit is done again on top of
        // another device's vault, and must give the same key.
        let key = ProfileShare::generate(1);
        let mut out = self.edit(move |v| {
            let next = v.profile.share.as_ref().map_or(1, |s| s.version + 1);
            v.profile.share = Some(key.at(next));
        });
        let Some(share) = self.own_share() else {
            return out;
        };
        let Some(secret) = self.keys.secret().cloned() else {
            return out;
        };
        for c in self.vault.contacts.clone() {
            if !c.added || c.name.eq_ignore_ascii_case(&gone) {
                continue;
            }
            let address = self.contact_address(&c.name);
            let (Some(identity), Some(room_key)) = (
                self.directory
                    .get(&address)
                    .and_then(|l| l.identity.clone()),
                c.room_key(),
            ) else {
                continue;
            };
            match secret.invite(
                &self.address,
                &address,
                &identity,
                &room_key.to_bytes(),
                None,
                Some(&share),
            ) {
                Ok(data) => out.push(room(RoomRequest::Deliver { to: address, data })),
                Err(e) => tracing::warn!("passing on the new profile key: {e:#}"),
            }
        }
        out
    }

    // --- invisible ------------------------------------------------------------

    /// Tells the server to hide this connection from the others in its
    /// rooms, or to show it again, when that changed.
    pub(super) fn visibility(&mut self) -> Option<Out> {
        let hidden = self.vault_loaded && self.invisible();
        if hidden == self.hidden_sent {
            return None;
        }
        self.hidden_sent = hidden;
        Some(room(RoomRequest::Visibility { hidden }))
    }

    // --- who can hear -----------------------------------------------------------

    /// Who can hear a room: every other account with a device in its group
    /// that passes the membership checks.
    pub(super) fn listeners(&mut self, id: &str) -> Vec<Listener> {
        let members = self.keys.members(id);
        let policy = self.policy(id);
        audience::listeners(&members, &self.address, |m| policy.belongs(m))
    }

    /// In a contact's room, anyone with a device in the group besides the
    /// two of you, by address.
    pub(super) fn strangers(&mut self, id: &str) -> Vec<String> {
        let Some(Target::Contact(name)) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return Vec::new();
        };
        let contact = self.contact_address(&name);
        let members = self.keys.members(id);
        audience::accounts(&members, &self.address)
            .into_iter()
            .filter(|a| *a != contact)
            .collect()
    }

    /// Other accounts online in a room, as their devices said.
    pub(super) fn online_in(&self, id: &str) -> u32 {
        self.here(id).iter().filter(|a| **a != self.address).count() as u32
    }

    /// Answers "who can hear" for a conversation.
    pub(super) fn who_can_hear(&mut self, to: &Target) {
        let Some(id) = self.room_of(to) else {
            self.say(format!("{} is not in your lists.", target_name(to)));
            return;
        };
        let here = self.here(&id);
        let hearers = self
            .listeners(&id)
            .into_iter()
            .map(|l| Hearer {
                display_name: self.display_name_of(&l.address),
                verified: self
                    .vault
                    .contacts
                    .iter()
                    .any(|c| c.verified && self.contact_address(&c.name) == l.address),
                online: here.contains(&l.address),
                bot: self.is_bot(&l.address),
                devices: l.devices,
                address: l.address,
            })
            .collect();
        let strangers = self.strangers(&id);
        let online = self.online_in(&id);
        self.emit(Event::Audience {
            conversation: to.clone(),
            hearers,
            online,
            strangers,
        });
    }

    /// The group may have changed: says who joined and who left, from the
    /// group itself, and warns of anyone in a contact's room who should
    /// not be. The first time the group is seen this session, it is only
    /// noted.
    pub(super) fn audience_changed(&mut self, id: &str, first: bool) {
        let Some(conversation) = self.rooms.get(id).map(|r| r.conversation.clone()) else {
            return;
        };
        let members = self.keys.members(id);
        let now = audience::accounts(&members, &self.address);
        let before = self.group_accounts.insert(id.to_string(), now.clone());
        // Nobody to compare with until spoken there: the first group seen.
        if !self.spoke.contains_key(id) && matches!(conversation, Target::Channel(_)) {
            let listeners: BTreeSet<String> =
                self.listeners(id).into_iter().map(|l| l.address).collect();
            self.spoke.insert(id.to_string(), listeners);
            self.people_changed = true;
        }
        match (&conversation, before) {
            (Target::Channel(name), Some(before)) if !first => {
                let (joined, left) = audience::changes(&before, &now);
                for a in joined {
                    let who = self.display(&a);
                    self.say(format!("{who} joined {name}."));
                }
                for a in left {
                    let who = self.display(&a);
                    self.say(format!("{who} left {name}."));
                }
            }
            (Target::Contact(name), _) => {
                let strangers: BTreeSet<String> = self.strangers(id).into_iter().collect();
                let told = self.strangers_told.entry(id.to_string()).or_default();
                let new: Vec<String> = strangers.difference(told).cloned().collect();
                *told = strangers;
                if !new.is_empty() {
                    let names: Vec<String> = new
                        .iter()
                        .map(|a| format!("{} ({a})", self.display(a)))
                        .collect();
                    let name = name.clone();
                    self.emit(Event::Warning(format!(
                        "Someone besides you and {name} is in your conversation with {name}: {}. Nothing is sent there or played from there until they are removed.",
                        names.join(", ")
                    )));
                }
            }
            _ => {}
        }
    }

    /// Before talking in an invite-only conversation: the accounts that
    /// joined since this account last spoke there and are not verified
    /// contacts, by address. Telling the user counts as seeing them: the
    /// next press talks.
    /// Who joined `id` since this account last spoke there and is not
    /// verified. With `go_ahead`, the next turn goes on past them: they
    /// count as there when it last spoke.
    pub(super) fn unverified_newcomers(&mut self, id: &str, go_ahead: bool) -> Vec<String> {
        let private = match self.rooms.get(id).map(|r| r.conversation.clone()) {
            Some(Target::Channel(name)) => self.is_private(&name),
            _ => false,
        };
        if !private {
            return Vec::new();
        }
        let now: BTreeSet<String> = self.listeners(id).into_iter().map(|l| l.address).collect();
        let Some(before) = self.spoke.get(id) else {
            return Vec::new();
        };
        let new: Vec<String> = now
            .difference(before)
            .filter(|a| {
                !self
                    .vault
                    .contacts
                    .iter()
                    .any(|c| c.verified && self.contact_address(&c.name) == **a)
            })
            .cloned()
            .collect();
        if !new.is_empty() && go_ahead {
            self.spoke.insert(id.to_string(), now);
            self.people_changed = true;
        }
        new
    }

    /// This account spoke in a room: who is there now is what later
    /// newcomers are told against.
    pub(super) fn spoke_in(&mut self, id: &str) {
        let now: BTreeSet<String> = self.listeners(id).into_iter().map(|l| l.address).collect();
        if self.spoke.get(id) != Some(&now) {
            self.spoke.insert(id.to_string(), now);
            self.people_changed = true;
        }
    }

    /// "To Testers, 4 can hear.", when the setting says to tell.
    pub(super) fn say_listeners(&mut self, id: &str) {
        if !self.say_listeners {
            return;
        }
        let name = self.room_name(id);
        let n = self.listeners(id).len();
        self.say(match n {
            0 => format!("To {name}, nobody else can hear."),
            n => format!("To {name}, {n} can hear."),
        });
    }

    // --- mute and read aloud ----------------------------------------------------

    /// A conversation's switches.
    pub(super) fn prefs(&self, target: &Target) -> ConversationPrefs {
        let key = prefs_key(target, |n| self.contact_address(n));
        self.vault
            .conversations
            .get(&key)
            .cloned()
            .unwrap_or_default()
    }

    /// Whether a conversation is in the lists: one with a room, or Echo
    /// unless it was removed.
    pub(super) fn in_lists(&self, target: &Target) -> bool {
        match target {
            Target::Contact(c) if is_echo(c) => !self.vault.echo_removed,
            _ => self.room_of(target).is_some(),
        }
    }

    /// This device's own pin for a conversation, if it has one.
    pub(super) fn local_pin(&self, target: &Target) -> Option<bool> {
        let key = prefs_key(target, |n| self.contact_address(n));
        self.local_pins.get(&key).copied()
    }

    /// Sets or clears this device's own pin for a conversation, and says
    /// where it is now.
    pub(super) fn set_local_pin(&mut self, target: Target, pinned: Option<bool>) {
        if !self.in_lists(&target) {
            self.say(format!("{} is not in your lists.", target_name(&target)));
            return;
        }
        let key = prefs_key(&target, |n| self.contact_address(n));
        match pinned {
            Some(p) => self.local_pins.insert(key, p),
            None => self.local_pins.remove(&key),
        };
        self.people_changed = true;
        let name = target_name(&target).to_string();
        let account = if self.prefs(&target).pinned {
            "pinned"
        } else {
            "not pinned"
        };
        self.say(match pinned {
            Some(true) => format!("{name}: pinned on this device, whatever your account says."),
            Some(false) => {
                format!("{name}: not pinned on this device, whatever your account says.")
            }
            None => format!("{name}: {account}, as your account says."),
        });
        self.lists_changed();
    }

    /// The order the lists are in here: this device's own, or else the
    /// account's.
    pub(super) fn sort_here(&self) -> SortOrder {
        self.local_sort.unwrap_or(self.vault.sort)
    }

    /// Puts the lists in display order: the pinned first, then the rest
    /// in the order chosen, Echo always first; and tells the app the
    /// order, if it changed.
    pub(super) fn sort_lists(
        &mut self,
        channels: &mut [ChannelInfo],
        contacts: &mut [ContactInfo],
    ) {
        let told = (self.vault.sort, self.local_sort);
        if self.sort_told != Some(told) {
            self.sort_told = Some(told);
            self.emit(Event::Sort {
                account: told.0,
                here: told.1,
            });
        }
        let order = self.sort_here();
        // The latest activity per room, only when it is wanted.
        let latest: HashMap<String, i64> = if order == SortOrder::Recent {
            self.history
                .latest()
                .unwrap_or_default()
                .into_iter()
                .collect()
        } else {
            HashMap::new()
        };
        let channel_keys: Vec<SortKey> = channels
            .iter()
            .map(|c| SortKey {
                unpinned: !c.is_pinned(),
                offline: c.online == 0,
                latest: latest
                    .get(&self.channel_room(&c.name).id())
                    .copied()
                    .unwrap_or(i64::MIN),
                name: c.name.to_lowercase(),
            })
            .collect();
        let contact_keys: Vec<SortKey> = contacts
            .iter()
            .map(|c| SortKey {
                unpinned: !c.is_pinned(),
                offline: !c.online,
                latest: self
                    .contact(&c.name)
                    .and_then(|saved| saved.room_key())
                    .and_then(|k| latest.get(&k.id()).copied())
                    .unwrap_or(i64::MIN),
                name: c.display_name.as_deref().unwrap_or(&c.name).to_lowercase(),
            })
            .collect();
        sort_by_keys(channels, &channel_keys, order);
        sort_by_keys(contacts, &contact_keys, order);
    }

    /// This computer's own volume for a conversation, if it has one.
    pub(super) fn local_volume(&self, target: &Target) -> Option<u16> {
        let key = prefs_key(target, |n| self.contact_address(n));
        crate::audio_settings::get().volume(&self.address, &key)
    }

    /// Sets or clears this computer's own volume for a conversation, and
    /// says what plays now.
    pub(super) fn set_local_volume(&mut self, target: Target, percent: Option<u16>) {
        if !self.in_lists(&target) {
            self.say(format!("{} is not in your lists.", target_name(&target)));
            return;
        }
        let key = prefs_key(&target, |n| self.contact_address(n));
        let account = self.address.clone();
        if let Err(e) = crate::audio_settings::update(|s| s.set_volume(&account, &key, percent)) {
            self.say(format!("Could not keep the volume: {e:#}."));
            return;
        }
        let name = target_name(&target).to_string();
        let account_volume = self.prefs(&target).volume.unwrap_or(100);
        let synced = crate::audio_settings::get().sync_volumes;
        self.say(match percent {
            Some(p) if synced => format!(
                "{name}: volume {p}% on this computer, whatever your account says ({account_volume}%)."
            ),
            Some(p) => format!("{name}: volume {p}% on this computer."),
            None if synced => format!("{name}: volume as your account says, {account_volume}%."),
            None => format!("{name}: volume 100% on this computer."),
        });
        self.lists_changed();
    }

    /// How loud a conversation plays here, in percent: this computer's
    /// own volume, or else the account's, while volumes are synced.
    fn volume_here(&self, target: &Target) -> u16 {
        let synced = crate::audio_settings::get().sync_volumes;
        self.local_volume(target)
            .or(self.prefs(target).volume.filter(|_| synced))
            .unwrap_or(100)
    }

    /// How loud a turn plays, as a gain: the conversation's volume, and in
    /// a channel also the talker's own, if they are a contact. Each is
    /// this computer's own where it has one, else the account's.
    pub(super) fn gain_for(&self, heard: Option<&Target>, talker: Option<&str>) -> f32 {
        let percent = |target: &Target| f32::from(self.volume_here(target)) / 100.0;
        let mut gain = heard.map_or(1.0, percent);
        if let (Some(Target::Channel(_)), Some(address)) = (heard, talker)
            && let Some(c) = self
                .vault
                .contacts
                .iter()
                .find(|c| c.added && self.contact_address(&c.name) == address)
        {
            gain *= percent(&Target::Contact(c.name.clone()));
        }
        gain
    }

    /// Whether a turn is not to be heard: its conversation's voice is
    /// muted, or in a channel the talker's, if they are a contact.
    pub(super) fn voice_muted(&self, heard: &Target, talker: &str) -> bool {
        if self.prefs(heard).voice_muted {
            return true;
        }
        matches!(heard, Target::Channel(_))
            && self
                .vault
                .contacts
                .iter()
                .find(|c| c.added && self.contact_address(&c.name) == talker)
                .is_some_and(|c| self.prefs(&Target::Contact(c.name.clone())).voice_muted)
    }

    /// Whether a room is muted.
    pub(super) fn muted(&self, id: &str) -> bool {
        self.rooms
            .get(id)
            .is_some_and(|r| self.prefs(&r.conversation).muted)
    }

    /// Changes a conversation's switches.
    pub(super) fn set_prefs(
        &mut self,
        target: Target,
        change: impl Fn(&mut ConversationPrefs) + Send + 'static,
    ) -> Vec<Out> {
        if !self.in_lists(&target) {
            self.say(format!("{} is not in your lists.", target_name(&target)));
            return Vec::new();
        }
        let key = prefs_key(&target, |n| self.contact_address(n));
        let mut now = self.prefs(&target);
        change(&mut now);
        let name = target_name(&target).to_string();
        self.say(format!(
            "{name}: {}{}; {}; messages {}; volume {}%.",
            if now.pinned { "pinned; " } else { "" },
            if now.muted {
                "notifications muted"
            } else {
                "notifications on"
            },
            if now.voice_muted {
                "voice muted"
            } else {
                "voice on"
            },
            match now.read_aloud {
                Some(true) => "read aloud",
                Some(false) => "not read aloud",
                None => "read aloud as the app setting says",
            },
            now.volume.unwrap_or(100)
        ));
        self.edit(move |v| {
            let prefs = v.conversations.entry(key.clone()).or_default();
            change(prefs);
            if prefs.is_default() {
                v.conversations.remove(&key);
            }
        })
    }
}

/// A new version of the profile, with the same key.
fn bump(v: &mut super::Vault) {
    v.profile.share = Some(match &v.profile.share {
        Some(s) => s.at(s.version + 1),
        None => ProfileShare::generate(1),
    });
}

/// Whether a status change changes what the profile says: then the
/// profile needs a new version. Going invisible or coming back does not,
/// so it cannot be told from going offline.
pub(super) fn status_bump(v: &mut super::Vault, before: &heimdall_proto::Status) {
    if v.status.message != before.message {
        bump(v);
    }
}

/// Where a conversation goes in the lists.
#[derive(Clone)]
struct SortKey {
    /// Not pinned, so after those that are.
    unpinned: bool,
    /// Nobody there online: after those with someone.
    offline: bool,
    /// When the latest message or turn was sent.
    latest: i64,
    /// Its name, in lower case.
    name: String,
}

/// Orders `items` by their keys: pinned first, then as `order` says. A
/// stable sort, so equal ones keep the order they were added in.
fn sort_by_keys<T: Clone>(items: &mut [T], keys: &[SortKey], order: SortOrder) {
    let mut both: Vec<(&SortKey, T)> = keys.iter().zip(items.iter().cloned()).collect();
    both.sort_by(|(a, _), (b, _)| {
        a.unpinned.cmp(&b.unpinned).then_with(|| match order {
            SortOrder::Added => std::cmp::Ordering::Equal,
            SortOrder::Name => a.name.cmp(&b.name),
            SortOrder::OnlineFirst => a.offline.cmp(&b.offline).then_with(|| a.name.cmp(&b.name)),
            SortOrder::Recent => b.latest.cmp(&a.latest).then_with(|| a.name.cmp(&b.name)),
        })
    });
    for (slot, (_, item)) in items.iter_mut().zip(both) {
        *slot = item;
    }
}

#[cfg(test)]
mod tests {
    use heimdall_proto::Status;

    use super::*;

    /// Going invisible or coming back leaves the profile as it was, so the
    /// server and key holders cannot tell it from going offline; a new
    /// message is a new version.
    #[test]
    fn going_invisible_leaves_the_profile_alone() {
        let mut v = super::super::Vault::default();
        v.profile.share = Some(ProfileShare::generate(3));
        v.status = Status {
            availability: Availability::Available,
            message: "at the bench".into(),
        };
        let version = |v: &super::super::Vault| v.profile.share.as_ref().unwrap().version;

        let before = std::mem::replace(
            &mut v.status,
            Status {
                availability: Availability::Invisible,
                message: "at the bench".into(),
            },
        );
        status_bump(&mut v, &before);
        assert_eq!(version(&v), 3);

        let before = std::mem::replace(
            &mut v.status,
            Status {
                availability: Availability::Available,
                message: "at the bench".into(),
            },
        );
        status_bump(&mut v, &before);
        assert_eq!(version(&v), 3);

        let before = std::mem::replace(
            &mut v.status,
            Status {
                availability: Availability::Available,
                message: "back soon".into(),
            },
        );
        status_bump(&mut v, &before);
        assert_eq!(version(&v), 4);
    }
}
