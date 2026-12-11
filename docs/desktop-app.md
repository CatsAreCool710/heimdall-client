# The desktop app

`heimdall` is the desktop app for Windows and Linux. It is made with
native controls: every control has a visible label and can be reached
with the keyboard, everything it announces is also written in the window,
and everything it does has a menu item. This guide goes through the
window from top to bottom, then each menu and dialog.

For installing it, see [installing and building](install.md). The
`heimdall-cli` and `heimdall-tui` terminal clients have their own guides:
[the terminal client](terminal-client.md) and [the terminal UI](tui.md).

## The login window

When you are not logged in, the window shows a form in its middle, under
the heading "Log in to Heimdall". From top to bottom, which is also the
Tab order:

| Control | What it is for |
|---------|----------------|
| Address, like kim@example.org (Alt+A) | Your whole address. The app finds the server from it. |
| Password (Alt+P) | Enter here logs in. |
| Server, only if it cannot be found from your address (Alt+V) | Usually empty. See [logging in](logging-in.md#your-address-and-the-server). |
| Stay logged in on this computer (Alt+R) | Checked by default. The app then logs in by itself next time. |
| Log in (Alt+L) | The default button. |
| Log in with your browser... (Alt+B) | Logs in on the server's web page, with your password or a passkey there. |
| Create a new account... (Alt+W) | Opens the sign-up dialog. |

A line of text under the buttons says what is happening ("Connecting",
why a login was refused), and the status bar at the bottom of the
window says "Not logged in". The same is spoken.

- **Create a new account** asks for the address you want, a password
  twice, an invite code or link if you have one, and a note for the
  server's admins. If something is wrong (the name is taken, the password
  too short, the invite used up), the dialog opens again at the box
  concerned. If the account must wait for an admin's approval, the app
  says so.
- **Log in with your browser** asks how: in the browser on this computer,
  which opens the server's page and comes back by itself; or with a code
  to approve on another device, where the dialog shows a web address and a
  short code that works for 15 minutes.
- **Two-step verification.** If your account has an authenticator app on,
  a dialog asks for its 6-digit code or a backup code after the password.
  Cancel stops the login.
- **Links.** A `heimdall://` link pasted into the Address box is taken out
  of the box at once, never shown, and opened: a login link logs in after
  asking, an invite link opens Create a new account with the server and
  code filled in, and a channel link is saved and joined once you are
  logged in. Links opened from a browser or another program arrive the
  same way, and the app always asks before logging in with one.

[Logging in](logging-in.md) has the details of each.

## The main window

Once logged in, the window has, from top to bottom:

1. **The menu bar**: File, Talk, Conversations, Channel, Status, Admin
   (for the server's admins only) and Help.
2. **Conversations beside their history.** On the left, "Conversations"
   (Alt+V), with two tabs: Channels and Contacts. Each has a list labeled
   "Channels (hold ` to talk)" or "Contacts (hold ` to talk)", naming your
   push-to-talk key. Ctrl+Tab and Ctrl+Shift+Tab move between them;
   the selected row of the tab shown is the conversation you talk to. It
   starts on Contacts, with Echo, until you have a channel. Under each
   list are its tab's own buttons: on Channels, New channel, Join channel,
   Invite someone and Leave channel; on Contacts, Add contact, Invites and
   requests, Who is online and Remove contact. On the right, "History
   of the selected conversation", the wider one, and under it what to do
   in that conversation: Talk (in bold), Message, Nudge and Conversation
   settings. Buttons wrap onto another row in a narrow window. Each does
   what the menu item of the same name does.
3. **Activity**, a read-only text box that keeps a line for everything
   the app announced, newest at the bottom.
4. **The status bar**, in two parts: on the left who you are logged in as
   and your status; on the right who you are talking to while you talk.

The window's title is "Heimdall -" and your address.

If the connection drops or the server restarts, the window stays as it
is. Heimdall says "Connection lost. Reconnecting." once, with a sound;
the title becomes "Heimdall - your address (not connected,
reconnecting)" and the status bar "Not connected. Reconnecting as" your
address. It keeps trying by itself. When it is back it says
"Reconnected.", the title and status bar go back, and the focus stays
where it was. Meanwhile the push-to-talk key and anything else that
needs the server say "Not connected. Reconnecting.". See
[troubleshooting](troubleshooting.md#connection-lost-reconnecting).

Just after logging in, or reconnecting, your contacts who are online are
counted in one sentence, as in "2 contacts online.", with no sound; Echo
counts while it is on your list. After
that, each contact coming online or going is said, with a sound.

Tab goes through them in that order: the conversation list and its
buttons, the history and its buttons, activity. Alt+V goes to the conversations, Alt+Y to the history and
Alt+A to the activity log.

Everything the app says through your screen reader is also written in
the activity log, so nothing is only spoken or only a sound.

### The conversation list

Channels come first, then contacts. Echo, a test contact that plays back
what you say, is in your list by default. Remove it like any contact
(Ctrl+D), and
add a contact named echo to bring it back. A row reads like:

- `Testers: channel, 4 can hear, 2 online`
- `Sam Jones (sam@example.org): contact, online, available`

A channel whose staff you are on says your level, as in `Testers:
channel, you are a moderator, 4 can hear, 2 online`. Rows come
with `, 2 unread` and `, 1 missed` added for messages not read aloud and
voice messages not heard, and `, pinned`, `, notifications muted` or
`, voice muted` when those are on. "Can hear" counts everyone with a device in the
conversation's encrypted group, online or not; see
[who can hear](settings.md#who-can-hear).

Selecting a conversation shows its history on the right and makes it the
one you talk and write to. Typing a letter moves to the next row starting
with it.

The Applications key, Shift+F10 or a right-click opens the selected
conversation's menu: Talk, Write a message, Play missed voice messages,
Who can hear, Mute notifications or Unmute notifications, Mute voice or
Unmute voice, Pin to the top or Unpin, Conversation settings, Verify (a
contact), Report (to the server's moderators: a contact, or someone in a
channel), and Leave channel or Remove contact.
A right-click acts on the row that is selected, so select the row first.

### Talking

- **Hold the push-to-talk key** (the backtick, `` ` ``, left of 1, unless
  you changed it) anywhere in the main window to talk to the selected
  conversation, and let go to stop. Double-tap it (press again within 200
  milliseconds of letting go) to lock talking on; it says "Talk lock on",
  and the next press stops. In File, Settings, Talking, "Push-to-talk key
  mode" can instead make it a toggle: press to start, press again to stop.
- **The global push-to-talk key**, if you choose one in File, Settings,
  Talking, talks to the selected conversation from any app, even with
  Heimdall in the background or in the notification area. None is set by
  default. It works as the push-to-talk key does, double-tap and toggle
  included.
  It needs Control, Alt or both with the key, as in Control+Alt+T, or one
  of F13 to F24, Pause or Scroll Lock alone, since every other app stops
  getting it. Under Wayland, where apps may not watch keys, your desktop
  sets it instead, through its global shortcuts portal (KDE Plasma,
  GNOME 48 and later, Hyprland and others): Settings, Talking, Global
  push-to-talk key, Set in the desktop asks it for the key. Where the desktop has
  no such portal, bind keys to `heimdall-cli talk on` and `talk off`; see
  [talking with your desktop's keys](terminal-client.md#talking-with-your-desktops-keys).
- **Ctrl+R** (Talk, Reply) talks to whoever talked to you last; again
  stops. **Talk, Reply mode** makes the push-to-talk key, the global
  push-to-talk key and Ctrl+T talk to whoever talked last too, or to the selected
  conversation until someone has.
- **Ctrl+T**, the Talk button or Talk, Talk or stop talking starts
  talking; the same again stops.
- While you talk, the right part of the status bar says "Talking to" and
  the conversation's name, and a tone plays when you can start talking.
- Starting to talk says who can hear, as in "To Testers, 4 can hear",
  unless you turn that off in File, Settings, Talking.
- If someone you have not verified has joined an invite-only
  conversation since you last talked there, a message box names them
  before you talk. Press the push-to-talk key again to talk anyway.
- In a channel, an admin can interrupt: talking while someone else talks
  cuts them off.
- Talking stops by itself, and says so, when the window loses focus
  (switching to another window, minimizing, a dialog opening). Talking
  with a held push-to-talk key also stops when a menu opens. The
  microphone is never left on behind your back. Talking started with the
  global push-to-talk key is the exception: it is meant for when you are in another app, and goes on
  until you let go, or press it again after a double tap.

### The notification area

Heimdall can keep running in the notification area (the system tray,
beside the clock on Windows; on Linux, the panel's status icons, through
Ayatana AppIndicator), with its window hidden, so it stays logged in and
plays incoming voice. In File, Settings, Window:

- "Closing the window (Alt+F4) puts Heimdall in the notification area".
  File, Quit (Ctrl+Q) still quits.
- "Minimizing puts Heimdall in the notification area".
- "Start in the notification area when the login is saved": Heimdall
  logs in by itself and stays out of the way.

All are off by default. Going there says so.

"Start Heimdall when I log in", on the same page, starts it at login,
off by default; with the login saved and starting in the notification
area on too, it is there and logged in without a window. On Windows it
is the usual startup entry, so Settings, Apps, Startup and Task Manager
list it too, and switching it off there is the same. The installer
offers it on a first install. On Linux it is an autostart file,
`~/.config/autostart/Heimdall.desktop`, that GNOME, KDE, Xfce, Cinnamon,
MATE and LXQt run at login; it starts the program where it is now, so
move Heimdall to where it will stay (such as `~/.local/bin`) before
turning it on. A window manager without autostart, such as i3 or sway,
needs `exec heimdall` (or the full path) in its own configuration
instead. To bring the window back,
start Heimdall again (from the Start menu or a shortcut), or use its
icon's menu: Show Heimdall, Talk or stop talking, and Quit. On Windows,
Windows+B moves to the notification area; Enter on Heimdall's icon shows
the window, and the Applications key opens its menu. On Linux the icon
has only the menu.

### The history list

The history list shows what this computer saved of the selected
conversation: messages, and voice messages heard, sent or missed. The oldest
is at the top and the list opens at the newest. Lines read like:

- `Kim, 14:02, voice, 8 seconds, missed`
- `Kim, 14:05: on my way`
- `Sam, 14:06, replying to Kim, "on my way": see you there`

| Key or click | What it does |
|--------------|--------------|
| Enter, or a double-click | On a voice message, plays it. On a message, opens a box to write a reply to it. |
| Escape | Stops playing. |
| Ctrl+O | On a reply, goes to the message it answers. |
| Applications key, Shift+F10, or a right-click | Opens the selected item's menu. |

The item's menu has Play and Stop playing and Mark heard or unheard (a
voice message), Reply and Copy text (a message), Reply in text (a voice
message), Go to the original (a reply), React, Reply by talking, Report
(someone else's items), Delete from this computer, Delete for everyone
(your own items, or any item for a channel's staff) and Clear this
conversation's history.

Report asks why, and tells the server's moderators about whoever sent the
item, with its line (as the list shows it) copied in as plain text. The
copy is not the signed message, so it proves nothing outside the server;
the moderators see it as what you copied. "Reported." says the server
has it.

React offers common emoji, each with what it means, and Find another
emoji, which finds one by name, as in [messages and nudges](#messages-and-nudges); one you already gave says so, and choosing
it takes it back. Reactions read at the end of the item, such as
"Reactions: 👍 from Sam and You", and a reaction to your own message is
announced as it arrives. They are encrypted like messages: the server does not
learn who reacted to what.

Deleting for everyone sends a signed note. Other devices delete their
copy only if the note comes from the item's sender or one of the
channel's staff, never on the server's word alone.

### Replies

A reply is a message that says which message or voice message it
answers. Which message it answers is encrypted inside the reply, so the
server cannot tell a reply from any other message.

- To reply, select the item in the history list and press Enter (for a
  voice message, choose Reply in text from its menu). The box names who you
  are answering and quotes the start of their message.
- A reply is read aloud, and listed, with a lead-in: `Sam in Testers,
  replying to Kim, "on my way": see you there`. The quote is at most the
  first 60 characters of the original.
- If the original was deleted, the lead-in is "replying to a deleted
  message". If this computer never had it, because you joined later or
  its history limits dropped it, it is "replying to a message this
  computer does not have".
- Ctrl+O on a reply moves the selection to the original when it is in
  the list. Otherwise the app says what it knows of it, in the activity
  log too.

### Messages and nudges

- **Ctrl+M** (Talk, Write a message) writes a message to the selected
  conversation. Messages are at most 2,000 characters on one line.
  Emoji... (Alt+E) beside Send asks for a word, such as heart or thumbs,
  lists the emoji whose names have it, each read with its name, and puts
  the chosen one where the cursor was. Short codes work too, in messages
  and reactions, from any Heimdall app: `:thumbsup:` is sent as 👍.
- While Heimdall's window is not in front, a message, a reaction to
  yours, a nudge, a contact request or an invite also shows as a
  desktop notification: a Windows notification, or one from the Linux
  desktop's notification service. None come for a conversation with
  notifications muted, nor while your status is Busy. File, Settings,
  Notifications turns them off.
- An incoming message plays a sound and is read aloud, as in "Kim in
  Testers: on my way", and is written in the activity log and the
  history. The conversation list counts it as unread until you select
  the conversation.
- **Ctrl+Shift+R** (Talk, Read the newest unread message) reads the
  newest message that was not read aloud.
- **Ctrl+G** (Talk, Nudge) gets the selected contact's attention with a
  sound and "Kim nudged you". In a channel, only its staff can nudge.
- File, Settings, Speech, "Read messages aloud as they arrive" turns reading
  off for all conversations; Conversations, Conversation settings sets it
  for one.

### Missed voice

Voice you missed is stored on the server, encrypted, for as long as the
conversation's settings allow, and counts as missed in the conversation
list.

- **Ctrl+P** (Talk, Play missed voice messages) plays the selected
  conversation's missed voice messages one after another. Live talk comes first: playing pauses
  for it.
- **Ctrl+Shift+P** (Talk, Play again) replays the last one played, and **Ctrl+Shift+X**
  stops playing.

## The menus

Every shortcut works from anywhere in the main window. F1 (Help, Keys)
lists them.

### File

| Item | Shortcut | What it does |
|------|----------|--------------|
| Account... | | Your display name, status, invites, security, keys and devices. See [the Account dialog](#the-account-dialog). |
| Settings... | Ctrl+, | What this computer does. See [the Settings dialog](#the-settings-dialog). |
| Speak announcements | Ctrl+Shift+S | A check box: whether announcements are spoken: through your screen reader on Windows, through Speech Dispatcher on Linux. On by default when a screen reader is running. |
| Paste a link | Ctrl+Shift+K | Opens the Heimdall link on the clipboard: a channel link joins the channel, a login link logs in after asking, an invite link opens Create a new account. |
| Log in on a phone... | | Shows a QR code that Heimdall on your phone scans to log in as you, and the link itself to copy. It works once, for ten minutes; anyone who has it can log in as you. Then link the phone with Link a device. |
| Link a device... | Ctrl+Shift+L | Gives a new device your account's keys, with the code it shows. See [keys and devices](keys-and-devices.md). |
| Log out | Ctrl+L | Logs out. If this computer stays logged in, it asks first: logging out then also deletes this computer's encryption keys and history for the account, so using the account here again needs another of your devices or your recovery key. |
| Quit | Ctrl+Q | Closes Heimdall. Closing the window does the same; both keep a saved login. |

### Talk

| Item | Shortcut | What it does |
|------|----------|--------------|
| Talk or stop talking | Ctrl+T | Talks to the selected conversation, or in reply mode to whoever talked last. |
| Reply: talk to whoever talked last | Ctrl+R | Talks to the conversation you last heard; again stops. |
| Reply mode: the push-to-talk key talks to whoever talked last | | A check box: the push-to-talk keys talk to whoever talked last. Off by default. |
| Select Echo test | Ctrl+E | Selects Echo, which plays back what you say. |
| Solo: hear only the selected conversation | Ctrl+Shift+O | A check box. While on, only that conversation is heard and only its messages are read aloud; the rest count as missed. |
| Deafen | Ctrl+Shift+D | A check box. While on, you hear no one, nor the sounds of others starting and stopping; who is talking is still announced, as in "Kim talking in General, not heard: you are deafened". The status bar says "Deafened". It stays on when Heimdall starts again, and holds for every Heimdall app on this computer. |
| Voice activity | Ctrl+Shift+H | A check box. While on, talking starts when you speak and stops when you go quiet, with no key: see [voice activity](settings.md#voice-activity). If you start talking with the push-to-talk key, voice activity does not stop you. |
| Write a message... | Ctrl+M | |
| Nudge | Ctrl+G | |
| Play missed voice messages | Ctrl+P | |
| Play again | Ctrl+Shift+P | Replays the last voice message played. |
| Stop playing | Ctrl+Shift+X | |
| Read the newest unread message | Ctrl+Shift+R | |

### Conversations

| Item | Shortcut | What it does |
|------|----------|--------------|
| New channel... | Ctrl+N | One dialog: its name; who can join, anyone on the server (they find it by name; the server can see who is in it) or only people its members invite (the server does not know its name); the talk time limit; how much history the server keeps for offline members; a welcome message for people who join; and contacts to invite. Everything but the name can be left as it is and changed later in Channel, Channel settings. Its rules are set, and then the invites sent, as soon as the channel is created. |
| Join channel... | Ctrl+Shift+A | Joins an existing channel by its name, or by a link to it. |
| Add contact... | Ctrl+K | Adds a person by name or address, as in `kim` or `kim@example.org`. You can talk once they accept. |
| Invites and requests... | Ctrl+Shift+J | Lists contact requests and the channel invites waiting for you. Accept or decline a contact request, join or decline an invite. Declining a contact request does not tell them. |
| Leave or remove... | Ctrl+D | Leaves the selected channel, or removes the selected contact, after asking. Removing a contact closes the conversation for both of you. Removing Echo, the test contact, takes it off every device until a contact named echo is added again. |
| Verify contact... | Ctrl+Shift+V | Shows the safety words to compare with the selected contact. See [verifying](#verifying-a-contact). |
| Server history... | | For the selected contact: how long the server keeps messages and voice for whoever was offline. The shorter of your two choices counts. |
| Clear history... | | Deletes the selected conversation's history from this computer, after asking. |
| Who is online | Ctrl+W | Says who is in the selected channel now. |
| Who can hear | Ctrl+Shift+W | Lists everyone who can hear the selected conversation, from its encryption: display name, address, devices and whether you verified them. |
| Mute notifications | Ctrl+Shift+U | A check box: the selected conversation's messages and nudges make no sound and are not spoken. They are still saved in the history. |
| Mute voice | | A check box: nobody in the selected conversation is heard, and their talking is not announced. Muting a contact's voice mutes it everywhere, channels included; muting a channel's voice mutes everyone in it. |
| Pin to the top | Ctrl+Shift+T | A check box: the selected conversation stays at the top of its list. This computer's own pin changes if it has one, otherwise the account's. See [pinning and sorting](settings.md#pinning-and-sorting). |
| Conversation settings... | | Pinned on every device of your account; pinned on this computer: the same as the account's, pinned here, or not pinned here; Mute notifications; Mute voice; the volume, a slider from 0% to 200%, and whether it applies to all your devices or this device only (only while volumes are synced, in Settings, Output); and whether its messages are read aloud: on, off, or the app's setting. A contact's volume is their voice everywhere, channels included; in a channel, its volume and the talker's multiply. |
| Clear activity log | | Empties the activity log. |

Pins, Mute notifications, Mute voice, volume and read aloud go to every device of your
account; the pin and volume for this device only stay on this device.

### Channel

These act on the selected channel.

| Item | Shortcut | What it does |
|------|----------|--------------|
| Channel info | Ctrl+I | Says its staff (owners, admins and moderators), rules, welcome message and bans, and the most history the server lets channels keep. |
| Invite someone... | Ctrl+Shift+I | Invites a contact, or `name@server`. They choose whether to join. |
| Copy invite link | | Copies the channel's invite link, to share. Pasting it in Join channel joins it. |
| Report someone... | | Asks who and why, and tells the server's moderators. |
| Channel settings... | | Only for the channel's staff: see below. |

A channel's staff are its owners, admins and moderators. Each level may
do what the levels below it may, and nobody acts on someone above them.
Channel settings shows what your level allows and nothing else: a line
saying what you may do, a read-only summary of the channel (staff,
rules, bans, welcome message, how long its history is kept and the most
the server allows), the staff list with each one's level, and buttons:

| Button | Who | What it does |
|--------|-----|--------------|
| Kick someone... | Moderators | Removes someone from the channel; they can rejoin. |
| Ban someone... | Admins | Removes someone and stops them rejoining. In an invite-only channel this also changes the channel's key, so old invite links stop working. |
| Unban someone... | Admins | Lets someone rejoin. |
| Talk time limit... | Admins | How long one person may talk at a time, in seconds; 0 uses the server's limit. |
| Server history... | Admins | How long the server keeps the channel's messages and voice. |
| Voice quality... | Admins | The lowest and highest voice quality members may send in this channel, or no limit. Their apps follow it. |
| Welcome message... | Admins | What people joining are told. It is encrypted, for members only. |
| Add to staff... | Admins | Asks who, then their level. Admins add moderators; owners add anyone. |
| Change level... | Admins | For the person selected in the staff list: admins change moderators only. |
| Remove from staff... | Admins | Takes the selected person off the staff, after asking; they stay a member. |
| Make invite-only... or Make public... | Owners | Changes who can join. The channel's key changes either way. |
| Delete channel... | Owners | Deletes it for everyone, after asking: its history and settings are deleted on the server, and this cannot be undone. |

Moderators also delete anyone's message for everyone from the history
list. The staff list follows changes as they come. Staff act under their
own account's keys. There is no channel password, someone removed from
the staff loses all staff rights at once, and a channel always keeps an
owner.

### Status

| Item | Shortcut | What your contacts see |
|------|----------|------------------------|
| Available | Ctrl+1 | |
| Away | Ctrl+2 | |
| Busy, do not disturb | Ctrl+3 | |
| Invisible | Ctrl+4 | Offline, with no status message. |
| Away when idle... | | Away, while your status is available and nobody has used this computer for the time you choose: 5, 10 (the default), 15, 30 or 60 minutes, or never. |
| Status message... | Ctrl+Shift+M | A short message, up to 100 characters; empty for none. |

The one in force is checked, and the status bar shows it. Invisible does
not hide everything: the server still knows you are connected, and the
members of your conversations still see that you are in them. See
[being invisible](settings.md#being-invisible).

Each of your devices says for itself how available it is, and your
contacts see the most available: busy on any device, then available on
any, and away only if every device is. So an idle computer does not hide
that you are using your phone. Away when idle never changes Busy or
Invisible, and your status as you set it stays as it is.

### Admin

Only the server's staff have this menu: its moderators, admins and
owners. Each role sees what it may do, and what the roles below it may.

| Item | Who | What it does |
|------|-----|--------------|
| Reports... | Moderators | What people told the moderators, oldest first, each with who reported whom, where, when, why, and what they quoted. Quoted words are what the reporter copied, not proof of what was said. Dismiss deletes a report once it is dealt with. New reports are announced as they arrive. |
| Channels... | Moderators | The server's channels: each one's name (invite-only ones have none the server knows), owners, members, who is in it now and who is kept out. Delete channel deletes one for everyone, after asking, with its history and settings; Keep someone out removes an account from it and stops it rejoining; Let someone back in undoes that. |
| Sign-up requests... | Admins | Approve or reject sign-up requests. |
| Bot requests... | Admins | Lists accounts asking for the bot label, with what each says it does and who runs it; approve or reject one. |
| Accounts... | Admins | Disable or enable accounts, or remove an account's bot label. An owner's account is not disabled from here. |
| Invite someone to this server... | Admins | Creates an invite link that lets someone sign up, even when sign-ups are closed. The link and the code are shown once, each in a read-only box with a Copy button; unused invites are listed below; select one to revoke it. |
| Blocked channel names... | Admins | Public channel names nobody may use: Add blocks one, Remove allows it again. A channel that has one already stays until it is deleted. |
| Send an announcement... | Admins | A message to everyone on the server. |
| Message of the day... | Admins | A message everyone sees when they next log in, and again only when it changes. |
| Server settings... | Owners | One dialog: the server's name, shown when people log in and in the title bar; who can sign up (closed, by approval or open; invites still work when closed); the talk time limit for the whole server, from 15 seconds to 10 minutes (channels can set a shorter one); how long the server keeps text and voice, and how much per conversation; whether any member can create invites, how long invites last and how many unused ones each member may have; how long announcements are kept for people who are offline; and the channel rules: who may make public channels and who may make invite-only ones (everyone, the server's staff, or nobody), the most channels one account may make and the most members a channel may have (0 for no limit), and the public channels everyone joins, one a line. That last list is optional and empty by default; each person joins each once, and one they leave stays left. Keeping less history asks first, as older history is then deleted for everyone. The rest, such as the server's domain, addresses and storage, is set in its configuration file. |
| Staff... | Owners | Choose an account, then its role: moderator, admin, or none. Owners are made on the server itself, and are not listed. |
| Schedule a restart... | Owners | Restarts the server later: asks how long (5m, 1h30m, 90s) and, optionally, why. Everyone is warned now, ten minutes, one minute and ten seconds before. Type off to cancel a planned restart. |
| Open the admin page | Moderators | The admin page, in the browser. |

The server's staff manage accounts and channels, never content: nothing
here reads or hears a conversation, and the server's staff never act as
a channel's staff.

### Help

| Item | Shortcut | What it does |
|------|----------|--------------|
| Keys | F1 | Lists the keys in a message box. |
| Message of the day | | Announces the server's message of the day again, and writes it in the activity log. |
| Save a diagnostic report... | | Asks where to save a zip file with the version and build, the system, this computer's settings and the last two log files, to send with a bug report. Nothing is sent. See [troubleshooting](troubleshooting.md#a-diagnostic-report). |
| Open the log folder | | Opens the folder with the diagnostic logs and crash reports. |
| About Heimdall | | Says the version, such as 0.1.1-dev.57 for a dev build, and the build: the commit it was made from and its date, and the protocol commit. A bug report should name it. |

If Heimdall closed unexpectedly the last time, a dialog says so once
when it starts: "Heimdall closed unexpectedly last time. A crash report
is in the log folder." It has two buttons, "Open the log folder"
(Alt+O) and Close, which Enter and Escape press.

## The Account dialog

File, Account holds what goes with your account to every device. It has
a tab for each category, and OK, Cancel and Apply at the bottom.
Ctrl+Tab and Ctrl+Shift+Tab move between the tabs. The dialog can be made
larger by dragging its edge; the controls grow with it.

| Category | What is in it |
|----------|---------------|
| Profile | Display name; status; status message. People see your display name with your address after it. Both are encrypted so the server cannot read them. |
| Invites | "Auto-join channels when a verified contact invites you"; Invites waiting. Inviting someone to the server itself is in Admin, Invite someone to this server. |
| Security | Change password; Authenticator app, backup codes and passkeys; Open my account page (if the server has web pages). |
| Keys and devices | Devices; Link a device; Create a new recovery key; Change keys and unlink other devices; Start over with new keys. |
| Lists | Sort conversations, on every device: in the order added, by name, online first, or most recent first. Pinned conversations come first. |

If a display name or status message is too long, OK says so and leaves
the dialog open at that box.

- **Change password** asks for the current password and the new one
  twice, all hidden. This device stays logged in; your other devices and
  browsers are logged out.
- **Authenticator app, backup codes and passkeys** opens Login security,
  which shows the two-step verification status. Setting up an
  authenticator app shows the setup key as text, with a Copy button, and
  its `otpauth://` setup link; enter a code from the app to turn it on.
  The backup codes are then shown once, to copy and save. Passkeys are listed, to remove one; adding one is done
  on your account page, in the browser. "Approve a browser's login" logs
  in a browser that shows a code.
- **Devices** lists the devices and browsers logged in to your account,
  with this one marked. Log out device logs the selected one out, after
  asking.

[Keys and devices](keys-and-devices.md) explains the recovery key,
linking, changing keys and starting over.

## The Settings dialog

File, Settings (Ctrl+comma) holds what this computer does, laid out like
the Account dialog.

| Category | What is in it |
|----------|---------------|
| Talking | Push-to-talk key; the global push-to-talk key (none by default); push-to-talk key mode: hold to talk (double-tap to lock on), or press to start and stop; "Announce who can hear when I talk". |
| Input | Microphone, "The system's default" or one by name, and its volume; "Voice activity: talk when I speak, with no key", off by default, "Voice activity sensitivity" (medium by default) and how long it waits after you stop speaking (1 second by default); "Noise suppression": off (the default), low, medium or high; "Echo cancellation" and "Automatic gain", off by default; "If this device is too slow for these effects": turn them off until you stop talking (the default), warn, or nothing; "Voice quality I send": auto (the default: standard, lowered automatically on a poor connection), ultra low, very low, low, medium, standard or high. |
| Output | Speakers, "The system's default" or one by name, and the volume of everything Heimdall plays; "Deafen"; "Hear others while talking": full duplex (the default) or half duplex, which silences every voice and sound while you talk; "Other conversations while you talk": play as usual, play quieter (the default) or silent; "Hear yourself when you talk from another device of your account", off by default; "Sync conversation volumes across your devices", on by default; "Speed of missed voice messages": normal speed (the default), or 1.25 to 2 times as fast. See [audio on this computer](settings.md#audio-on-this-computer). Input and Output hold for every Heimdall app on this computer, and change at once. |
| Sounds | The sound pack, and each sound to play, turn on or off, or change. See [the Sounds page](#the-sounds-page). |
| Speech | "Speak announcements through the screen reader"; "Read messages aloud as they arrive". |
| Notifications | "Show desktop notifications when Heimdall is not in front", on by default. See [messages and nudges](#messages-and-nudges). |
| History | Most messages per conversation (10,000 by default), most voice messages per conversation (1,000), most space in all (200 megabytes); Clear all history. |
| Scripting | "Let scripts and other programs control Heimdall". See [scripting](scripting.md). |
| Diagnostics | The diagnostic log: off, normal, detailed, or "Everything (trace), until Heimdall next starts"; Open the log folder. |
| Lists | Sort conversations on this computer: the same as your account, or an order of its own. |
| Window | Closing, minimizing or starting puts Heimdall in [the notification area](#the-notification-area); "Start Heimdall when I log in". Windows and Linux. |

### The Sounds page

- **Built-in sound style**: Dispatch radio (the default), Handheld radio,
  Digital radio, Soft or Classic beeps, each with what it sounds like.
  The radio styles have their own sounds for talking and use Soft's for
  the rest. Choosing one uses it at once and plays its "You can talk".
- **Sound pack**: "Built-in sounds" or a pack by name. Choosing one uses
  it at once; a pack's own sounds play instead of the style's.
- **Sound volume (not voices)**: 0% to 100%, 50% by default. Choosing one
  plays a sound at that volume.
- **Sounds (checked ones play)**: a list with a check box for each
  sound, as in "Someone starts talking (built in)" or "(the pack's own)".
  Space turns the selected one on or off; Enter or a double click plays
  it.
- **Play** plays the selected sound, even when it is off. **Play all**
  plays every sound, one after another.
- **Change...** asks for a WAV, OGG, FLAC or MP3 file and makes it the
  selected sound, then plays it. Your file goes into the pack in use. With
  the built-in sounds, Change first offers to make a pack of your own from
  them, as "My sounds".
- **Use built-in** takes the pack's own file for the selected sound out,
  so the built-in one plays.
- **New pack...** makes a pack from the built-in sounds and uses it.
  **Open the packs folder** opens the folder they are in.

What the Sounds page changes takes effect at once; OK and Cancel are for
the other pages. Turned-off sounds hold for every Heimdall app on this
computer.

**Push-to-talk key** asks you to press the key you want. Keys that
screen readers or navigation need are refused, with the reason: Insert,
Caps Lock, Tab, Enter, Space, Escape, the arrows, Home, End, Page Up,
Page Down, letters and digits, F1, F10, lock keys and modifier keys on
their own. Escape cancels.

**Global push-to-talk key** asks the same way, for a key with Control, Alt or
both (Shift may be added), or F13 to F24, Pause or Scroll Lock alone.
Insert and Caps Lock are refused, and so is a key alone that typing
needs. "No global key" removes it; Escape keeps what there was. If
another app already uses the key, it says so.

## Verifying a contact

Conversations, Verify contact (Ctrl+Shift+V) shows two rows of twelve
safety words, one row for each of you. You both see the same two rows in
the same order. Read them to each other in person or by phone; if they
match, answer Yes and the contact is marked verified. If they do not, the
app says so and the contact stays unverified.

When a verified contact's keys change, the app holds the conversation
until you compare the words again and accept the new keys.
[Keys and devices](keys-and-devices.md#verifying-contacts) has more.

## Announcements from the server

Announcements from the server's admins and the message of the day are
spoken and written in the activity log. The message of the day is shown
when you log in only if it changed since this computer last showed it to
you, and when it changes while you are logged in. Help, Message of the
day reads it again.

When the admins schedule a restart, it is announced the same way ("The server
restarts in 5 minutes: Updating."), again ten minutes, one minute and ten
seconds before, and at login while one is scheduled. When it comes, the
app says the connection was lost and reconnects by itself.

## What is saved on this computer

- Your address, the server if you gave one, and this computer's settings.
- With "Stay logged in on this computer" checked, a device token in the
  system's credential store (Windows Credential Manager, or the Secret
  Service on Linux). File, Log out revokes it.
- This device's encryption keys and its history of each conversation,
  encrypted with a key in the same credential store. File, Log out
  deletes them, after asking; closing the window or Quit keeps them.

[Troubleshooting](troubleshooting.md) says where the logs are and what
to do about common problems.
