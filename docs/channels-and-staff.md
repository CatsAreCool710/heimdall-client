# Channels and staff

This guide covers creating and joining channels, a channel's staff and
their settings, and the server's staff. Each part names the desktop app's
menus and dialogs; the terminal clients' commands are in [the terminal
clients](terminal-clients.md#channel) under `channel` and `server`.

## Public and invite-only channels

A channel is either:

- **Public**: anyone on the server can find it by its name and join it.
  The server knows its name and can see who is in it.
- **Invite-only**: only people with an invite or its link can join. The
  server does not know its name.

A new channel is invite-only to start with, in the desktop app and the
terminal clients. Make it public when you create it, or later in [Channel
settings](#channel-settings).

What is said in either kind is end-to-end encrypted. The server cannot
hear or read it.

## Creating a channel

**Conversations** > **New channel...** (Ctrl+N) opens **New channel**:

- **Name**.
- **Who can join**: **Only people with an invite: the server does not
  know its name** (to start with), or **Anyone on the server: they find
  it by its name**.
- **Talk time limit**: **The server's limit** (to start with), or 15
  seconds, 30 seconds, 1 minute, 2 minutes or 5 minutes.
- **History kept on the server for offline members**: **The server's
  default** (to start with), **Keep no history**, **A day of messages, an
  hour of voice**, **A week of messages, a day of voice**, **A month of
  messages, a day of voice**, or **As long as the server allows**.
- **Welcome message for people who join, if any**.
- **Invite these contacts**: your contacts, to check the ones to invite.

Choose **Create**. You are the channel's owner. Everything but the name
can be changed later in [Channel settings](#channel-settings). The
server's owners decide who may create public and invite-only channels,
and how many each account may create.

## Joining a channel

- **Conversations** > **Join channel...** (Ctrl+Shift+A) asks for the
  channel's name or link.
- A channel link opened from a browser or another program, or with
  **File** > **Paste a link** (Ctrl+Shift+K), joins the channel. See
  [Heimdall links](logging-in.md#heimdall-links).
- An invite waits in **Conversations** > **Invites and requests...**
  (Ctrl+Shift+J), where you choose **Join** or **Decline**. With
  **Account** > **Invites** > **Auto-join channels when a verified contact
  invites you** on, invites from verified contacts join at once. It is off
  to start with.

To invite someone, select the channel and choose **Channel** > **Invite
someone...** (Ctrl+Shift+I). Type a contact's name, or `name@server`.
They choose whether to join. **Channel** > **Copy invite link** copies a
link to share. For an invite-only channel, anyone with the link can join
until the channel's key changes.

**Channel** > **Channel info** (Ctrl+I) says the channel's staff, rules,
welcome message and bans, and the most history the server lets channels
keep.

To leave, choose **Leave channel...** (Ctrl+D) in the channel's context
menu, or **Conversations** > **Leave or remove...**.

## Channel staff

A channel's staff have three levels: **Owner**, **Admin** and
**Moderator**. Each level can do everything the one below it can. Nobody
can act on someone above them, but people at the same level can act on
each other. A channel always keeps at least one owner. A channel's staff
act with their own account's keys; there is no channel password, and
someone taken off the staff loses every staff right at once.

- **Moderators** kick people, delete anyone's message for everyone, nudge
  the whole channel, and interrupt whoever is talking.
- **Admins** also ban and unban people, change the channel's settings,
  and choose its moderators. An admin can only add, change or remove
  moderators.
- **Owners** also choose admins and owners, make the channel invite-only
  or public, and delete it.

A channel whose staff you are on says your level in the conversation
list, as in "Testers: channel, you are a moderator, 4 can hear, 2
online".

### Channel settings

**Channel** > **Channel settings...** is there only for the channel's
staff. It opens **Channel settings:** and the channel's name, with a line
saying what your level lets you do, then:

- **Summary**: the channel's staff, rules, bans, welcome message, how
  long its history is kept, and the most the server allows.
- **Staff**: each person on the staff with their level. It follows
  changes as they come.

Then these buttons, each only for the levels shown, and **Done**:

- **Add to staff...** (admins): asks who, then what they can do:
  **Owner: everything, including deleting the channel**, **Admin: bans,
  settings and moderators**, or **Moderator: kicks people, deletes
  messages**. Admins add moderators only.
- **Change level...** (admins): for the person selected in **Staff**.
- **Remove from staff...** (admins): for the person selected in
  **Staff**, after asking. They stay a member.
- **Kick someone...** (moderators): asks who. They can rejoin.
- **Ban someone...** (admins): removes someone and stops them rejoining.
  In an invite-only channel, the channel's key changes, so old links stop
  working.
- **Unban someone...** (admins).
- **Talk time limit...** (admins): how long one person can talk at a
  time, in seconds; 0 uses the server's limit.
- **Server history...** (admins): how long the server keeps the channel's
  messages and voice for members who are offline, with the same choices
  as for a contact.
- **Voice quality...** (admins): the lowest and the highest voice quality
  members send in the channel, or **Any quality: each member's own
  choice**. Their apps follow it.
- **Welcome message...** (admins): what people joining are shown. It is
  encrypted, for members only. Leave it empty for none.
- **Make invite-only...** or **Make public...** (owners): after asking.
  Making it invite-only gives the channel a new key, and the server
  forgets its name. Making it public lets the server learn its name.
- **Delete channel...** (owners): deletes it for everyone, after asking.
  Its history and settings are deleted on the server, and this cannot be
  undone.

## Reporting someone

Reports go to the server's moderators, with who you are.

- **Channel** > **Report someone...** asks who in the selected channel,
  and why.
- In a contact's context menu, **Report to the server's moderators...**
  asks why.
- In the history list's context menu, **Report...** reports whoever sent
  that item. Its words are copied into the report as plain text, so they
  are what you copied, not proof of what was said.

## Server staff

A server's staff have three roles: **Owner**, **Admin** and
**Moderator**. Each role can do everything the one below it can. The
server's staff manage accounts and channels, never what is said: nothing
they can do reads or hears a conversation, and the server's staff are not
a channel's staff.

Owners are made on the server itself, by whoever runs it. Owners choose
admins and moderators in the app.

In the desktop app, the **Admin** menu holds the server staff's tools.
New reports, sign-up requests and bot requests are announced as they
arrive, as in "A new report is waiting for the server's moderators: see
Admin, Reports."

### For moderators

- **Reports...**: opens **Reports**, what people told the server's
  moderators, oldest first, each with who reported whom, where, when,
  why, and what they quoted. **Dismiss...** deletes the selected report
  once it is dealt with, after asking.
- **Channels...**: opens **Channels on this server**: each channel's name
  (the server does not know the names of invite-only ones), owners,
  members, who is in it now, and who is blocked from it. Its buttons:
  - **Delete channel...**: deletes it for everyone, after asking, with
    its history and settings. This cannot be undone.
  - **Block someone...**: asks for an account's name, removes it from the
    channel now, and stops it opening the channel again until unblocked.
  - **Unblock someone...**.
  - **Refresh**.

### For admins

- **Sign-up requests...**: the people waiting for an account, each with
  their note. Choose one, then **Approve** or **Reject**. Rejecting asks
  first, and deletes the request.
- **Bot requests...**: accounts asking for the bot label, each with what
  it says it does. Choose one, then approve or reject it.
- **Accounts...**: every account, as in "Sam, admin, bot, disabled".
  Choosing one disables it, after asking, and logs it out on every device
  at once; choosing a disabled one enables it again. For an account with
  the bot label, it first offers to remove the label. You cannot disable
  your own account, and an owner's account can only be disabled from the
  server's command line.
- **Invite someone to this server...**: opens **Invite someone to this
  server**. An invite lets people create an account on this server, even
  when sign-ups are closed or need approval. Everyone else has **Invite
  someone to this server...** in the **File** menu, for one person at a
  time, if the server lets members invite.
  - **How many people** and **For how many days**: leave them empty for
    one person and the server's default time.
  - **Create invite**: shows the **Invite link** and **Invite code** this
    once, each with **Copy link** or **Copy code**.
  - **Unused invites**, with **Revoke...** for the one selected.
- **Blocked channel names...**: public channel names nobody can create.
  **Add...** blocks one and **Remove** allows it again. A channel that
  already has one stays until it is deleted.
- **Send an announcement...**: a message to everyone on the server.
- **Message of the day...**: shown to everyone as they log in, and again
  when it changes. Leave it empty for none.

### For owners

- **Server settings...**: opens **Server settings**, with the server's
  current values:
  - **Server name, shown when people log in (empty for none)**.
  - **Who can sign up**: **Closed: only admins create accounts (invites
    still work)**, **By approval: anyone can ask, an admin approves**, or
    **Open: anyone can sign up**.
  - **Talk time limit (channels can set a shorter one)**: 15 seconds to
    10 minutes.
  - **Days text messages are kept**, **Maximum text messages per
    conversation**, **Hours voice messages are kept** and **Maximum voice
    messages per conversation**.
  - **Any member can create invites**, **Days an invite lasts** and
    **Unused invites per member, at most**.
  - **Days announcements are kept for offline people**.
  - **Who can create public channels** and **Who can create invite-only
    channels**: **Everyone**, **The server's staff: moderators, admins and
    owners**, or **Nobody**.
  - **Most channels one account can create (0 for no limit; staff have
    none)** and **Most members per channel (0 for no limit)**.
  - **Channels everyone joins, one per line (optional; each joins once
    and can leave)**.

  **Save** saves them. Keeping less history deletes what is older or over
  the new limits from the server, for everyone, within a minute, so the
  app asks first. The rest, such as the server's domain and storage, is
  in the server's configuration file.
- **Staff...**: choose an account, then its role: **Moderator: reports,
  the server's channels, blocking someone from one**, **Admin: that, and
  accounts, sign-ups, bots, announcements and blocked channel names**, or
  **None: not on the server's staff**.
- **Schedule a restart...**: asks how long, such as `5m`, `1h30m` or
  `90s`, and a reason, which is optional and not end-to-end encrypted.
  Everyone is warned now, and again ten minutes, one minute and ten
  seconds before. Type `off` to cancel a planned restart.

### For everyone on the staff

- **Open the admin page**: the server's admin page, in the browser.
