# The desktop app

`heimdall` is the desktop app for Windows and Linux. This guide goes
through the login window, then the main window from top to bottom, then
each menu in the menu bar's order, and then the **Account** and
**Settings** dialogs, setting by setting.

To install it, see [installing and building](install.md). The terminal
apps, `heimdall-cli` and `heimdall-tui`, have their own guide:
[the terminal clients](terminal-clients.md).

## The login window

When you are not logged in, the window shows **Log in to Heimdall** and
these controls, in this order:

- **Address, like kim@example.org**: your whole address. The app finds
  the server from it.
- **Password**. Enter here logs in.
- **Server, only if it cannot be found from your address**: usually
  empty. See [your address and the server](logging-in.md#your-address-and-the-server).
- **Stay logged in on this computer**: on to start with. The app then
  logs in by itself the next time it starts.
- **Log in**.
- **Log in with your browser...**: logs in on the server's web page, with
  your password or a passkey there. It asks how: **In the browser on this
  computer**, or **Show a code to approve on another device**.
- **Create a new account...**: opens **Create an account**.

A line of text under the buttons says what is happening, such as why a
login was refused, and the status bar says "Not logged in".

If your account has two-step verification on, the app asks for a code
after the password. A `heimdall://` link pasted into the **Address** box
is opened instead of being typed there. [Logging in](logging-in.md)
describes each of these.

## The main window

Once you are logged in, the window has, from top to bottom:

1. **The menu bar**: **File**, **Talk**, **Conversations**, **Channel**,
   **Status**, **Admin** (only for the server's staff) and **Help**.
2. **Conversations** (Alt+V), with two tabs, **Channels** and
   **Contacts**. Each tab has a list named after your push-to-talk key,
   such as "Channels (hold ` to talk)", and its own buttons under it:
   - on **Channels**: **New channel...**, **Join channel...**, **Invite
     someone...**, **Who is online** and **Leave channel**;
   - on **Contacts**: **Add contact...**, **Invites and requests...** and
     **Remove contact**.

   Ctrl+Tab and Ctrl+Shift+Tab move between the tabs. The selected row of
   the tab shown is the conversation you talk and write to. The first
   time the lists fill, the window shows **Contacts**, with Echo, if you
   have no channels yet.
3. **History of the selected conversation** (Alt+Y), and under it the
   buttons for that conversation: **Talk**, **Message...**, **Nudge** and
   **Conversation settings...**. Each button does what the menu item of
   the same name does.
4. **Activity** (Alt+A): a read-only box with a line for everything the
   app announced, newest at the bottom. Nothing is only spoken or only a
   sound.
5. **The status bar**: who you are logged in as and your status, and,
   while you talk, "Talking to" and the conversation's name.

The window's title is "Heimdall -" and your address, followed by "on" and
the server's name when the server has one.

Right after you log in or reconnect, the app says how many of your contacts
are online, as in "2 contacts online.", with no sound. After that, each
contact coming online or going is announced, with a sound.

### When the connection drops

If the connection drops or the server restarts, the window stays as it
is. The app says "Connection lost. Reconnecting." once, with a sound. The
title gets "(not connected, reconnecting)" at the end, and the status bar
says "Not connected. Reconnecting as" and your address. The app keeps
trying by itself. When it is back, it says "Reconnected.". Until then,
the push-to-talk key and anything else that needs the server say "Not
connected. Reconnecting.". See
[troubleshooting](troubleshooting.md#connection-lost-reconnecting).

### The conversation list

Channels are on one tab and contacts on the other. A row reads like
these:

- `Testers: channel, 4 can hear, 2 online`
- `Lab: invite-only channel, you are a moderator, nobody else can hear, nobody online`
- `Sam Jones (sam@example.org): contact, online`
- `Kim (kim@example.org): contact, online, away, back at 3, verified`
- `Echo: test contact, plays back what you say`

A row can also end with:

- `, notifications muted` or `, voice muted`;
- `, volume 150%`, or `, volume 150% here` for this computer's own volume;
- `, pinned`, `, pinned here` or `, not pinned here`;
- `, 2 unread` for messages not read aloud, and `, 1 missed` for voice
  messages not heard.

A contact's row also says `request pending` until they accept you,
`offline`, `, bot` after the name of a bot, and `, someone else is in
this conversation` if a device that is not theirs or yours joined it.

**Can hear** counts every other account with a device in the
conversation's encryption, online or not. **Online** is who is connected
now. See [who can hear](settings.md#who-can-hear).

Echo is a test contact that plays back what you say. It is in your list
to start with. Remove it like any contact; adding a contact named echo
brings it back.

The context menu of a row has:

- **Talk** (Ctrl+T)
- **Write a message...** (Ctrl+M)
- **Play missed voice messages** (Ctrl+P)
- **Who can hear** (Ctrl+Shift+W)
- **Mute notifications** or **Unmute notifications** (Ctrl+Shift+U)
- **Mute voice** or **Unmute voice**
- **Pin to the top** or **Unpin** (Ctrl+Shift+T)
- **Conversation settings...**
- **Verify...** (Ctrl+Shift+V), for a contact other than Echo
- **Report to the server's moderators...** for a contact, or **Report
  someone to the server's moderators...** for a channel
- **Leave channel...** or **Remove contact...** (Ctrl+D)

### Talking

- **The push-to-talk key**: hold it anywhere in the main window to talk
  to the selected conversation, and let it go to stop. It is the backtick
  (`` ` ``), left of 1, to start with. Press it twice quickly (within 200
  milliseconds of letting go) to lock talking on; the app says "Talk lock
  on. Press backtick (`) to stop.", naming your key, and the next press
  stops.
  **Settings** > **Talking** > **Push-to-talk key mode** can make it a
  toggle instead: press to start, press again to stop.
- **The global push-to-talk key** talks to the selected conversation from
  any app, with Heimdall in the background or in the notification area.
  There is none to start with. It works as the push-to-talk key does,
  locking and toggle mode included. Choose it in **Settings** >
  **Talking** > **Global push-to-talk key...**.
- **Talk** > **Talk or stop talking** (Ctrl+T), or the **Talk** button,
  starts talking, and the same again stops.
- **Talk** > **Reply: talk to whoever talked last** (Ctrl+R) talks to the
  conversation you last heard; again stops.
- **Talk** > **Reply mode** makes the push-to-talk key, the global
  push-to-talk key and Ctrl+T talk to whoever talked last, or to the
  selected conversation until someone has.

While you talk, a sound plays when you can start, and the status bar
says "Talking to" and the conversation's name. Starting to talk says who
can hear, as in "To Testers, 4 can hear", unless **Settings** >
**Talking** > **Announce who can hear when I talk** is off.

If someone you have not verified joined an invite-only conversation since
you last talked there, a warning names them before you talk. Press the
push-to-talk key again to talk anyway.

In a channel, its staff can interrupt: talking while someone else talks
cuts them off. A talk time limit, set by the server or the channel, ends
long talking.

Talking stops by itself, and the app says why, when the window loses
focus, when the menu bar or a menu opens, or when Heimdall goes to the
notification area. Talking started with the global push-to-talk key is
the exception: it goes on until you let go, or press the key again after
locking it.

### The history list

**History of the selected conversation** shows what this computer saved
of the selected conversation: messages, and voice messages heard, sent or
missed. The oldest is at the top, and the list opens at the newest. Items
read like these:

- `Kim, 14:02, voice, 8 seconds, missed`
- `Kim, 14:05: on my way`
- `Sam, 14:06, replying to Kim, "on my way": see you there`

Enter on a voice message plays it, and Escape stops it. Enter on a message
opens **Reply**, to write a reply to it. Ctrl+O on a reply goes to the
message it answers.

The context menu of an item has:

- for a voice message: **Play**, **Stop playing**, **Reply in text**, and
  **Mark heard** or **Mark unheard**;
- for a message: **Reply** and **Copy text**;
- for a reply: **Go to the original** (Ctrl+O);
- **React...**;
- **Reply by talking**;
- **Delete from this computer**;
- **Report...**, for someone else's item;
- **Delete for everyone...**, for your own items, and for any item if you
  are on the channel's staff;
- **Clear this conversation's history...**.

**Report...** asks why, and tells the server's moderators who sent the
item. The item's words are copied into the report as plain text, so they
are what you copied, not proof of what was said.

**React...** lists common emoji, each with what it means, and **Find
another emoji...**, which finds one by name. Choosing one you already gave
takes it back. Reactions are read at the end of the item, as in
"Reactions: 👍 from Sam and You", and a reaction to your own message is
announced as it arrives. The server does not learn who reacted to what.

**Delete for everyone...** asks first, then deletes the item on the
server and on every device. Other devices delete their copy only if the
request comes from the item's sender or from the channel's staff.

### Replies

A reply is a message that says which message or voice message it
answers. That is encrypted inside the reply, so the server cannot tell a
reply from any other message.

- To reply to a message, choose it and press Enter. For a voice message,
  choose **Reply in text** in its context menu. The box names who you are
  answering and quotes the start of their message.
- A reply is read aloud and listed with a lead-in, as in `Sam in Testers,
  replying to Kim, "on my way": see you there`. The quote is at most the
  first 60 characters of the original.
- If the original was deleted, the lead-in is "replying to a deleted
  message". If this computer never had it, it is "replying to a message
  this computer does not have".
- Ctrl+O on a reply selects the original when it is in the list.
  Otherwise the app says what it knows of it.

### Messages and nudges

- **Talk** > **Write a message...** (Ctrl+M), or the **Message...**
  button, writes to the selected conversation. A message is one line of
  up to 2,000 characters. **Emoji...**, beside **Send**, asks for a word
  such as thumbs, heart or smile, lists the emoji whose names have it, and
  puts the one you choose at the cursor. Short codes also work, in
  messages and reactions from every Heimdall app: `:thumbsup:` is sent as
  👍.
- An incoming message plays a sound, is read aloud, as in "Kim in
  Testers: on my way", and is written in **Activity** and the history.
  The conversation counts it as unread until you select the
  conversation.
- **Talk** > **Read the newest unread message** (Ctrl+Shift+R) reads the
  newest message that was not read aloud.
- **Talk** > **Nudge** (Ctrl+G), or the **Nudge** button, plays a sound for
  the selected contact and tells them "Kim nudged you.", with your name.
  In a channel, only its staff can nudge.
- While Heimdall's window is not in front, a message, a reaction to one of
  yours, a nudge, a contact request or an invite also shows as a desktop
  notification. None come for a conversation with notifications muted, or
  while your status is **Busy, do not disturb**.

### Missed voice messages

Voice you missed is kept on the server, encrypted, for as long as the
conversation's history settings allow, and the conversation counts it as
missed.

- **Talk** > **Play missed voice messages** (Ctrl+P) plays the selected
  conversation's missed voice messages, one after another. Live talking
  comes first: playing pauses for it.
- **Talk** > **Play again** (Ctrl+Shift+P) plays the last one again.
- **Talk** > **Stop playing** (Ctrl+Shift+X) stops.

### The notification area

Heimdall can keep running in the notification area, with its window
hidden, so it stays logged in and plays voice. In **Settings** >
**Window**, each off to start with:

- **Closing the window (Alt+F4) puts Heimdall in the notification
  area**. **File** > **Quit** still quits.
- **Minimizing puts Heimdall in the notification area**.
- **Start in the notification area when the login is saved**.
- **Start Heimdall when I log in to Windows**, or **Start Heimdall when I
  log in** on Linux. The app says "Heimdall starts when you log in." On
  Windows this is your own startup entry, which the Windows installer
  also offers. On Linux it is an autostart file for the program where it
  is now, so move Heimdall to where it will stay before turning it on.

The app says so when it goes to the notification area. To bring the
window back, start Heimdall again, or choose **Show Heimdall** in its
icon's menu. The menu also has **Talk or stop talking**, to the selected
conversation, and **Quit**.

## The menus

Every shortcut works from anywhere in the main window. **Help** >
**Keys** (F1) lists them.

### File

- **Account...**: what goes with your account to every device. See
  [the Account dialog](#the-account-dialog).
- **Settings...** (Ctrl+,): what this computer does. See [the Settings
  dialog](#the-settings-dialog).
- **Speak announcements** (Ctrl+Shift+S): whether announcements are
  spoken, through your screen reader on Windows and through Speech
  Dispatcher on Linux. On to start with when a screen reader is running.
- **Paste a link** (Ctrl+Shift+K): opens the Heimdall link on the
  clipboard. A channel link joins the channel, a login link logs in after
  asking, and an invite link opens **Create an account**.
- **Log in on a phone...**: shows a QR code that Heimdall on your phone
  scans from its login page, and **Login link, to send to your phone**,
  with **Copy link**. It works once, for a few minutes. Anyone who has it
  can log in as you, so show it to no one else. Then give the phone your
  keys with **Link a device...**.
- **Link a device...** (Ctrl+Shift+L): asks for the 8-digit code a new
  device shows, and gives it your account's keys. See [keys and
  devices](keys-and-devices.md).
- **Invite someone to this server...**, for everyone but the server's
  admins and owners, who have it in the **Admin** menu: opens **Invite
  someone to this server**, which makes an invite for one person. The
  server decides whether members can create invites, and if it does not
  let them, it says why. See [server
  staff](channels-and-staff.md#for-admins) for the dialog.
- **Log out** (Ctrl+L): logs out. If this computer stays logged in, it
  asks first, because logging out then also deletes this computer's
  encryption keys and history for the account. To keep them, close the
  window instead.
- **Quit** (Ctrl+Q): closes Heimdall, keeping a saved login.

### Talk

- **Talk or stop talking** (Ctrl+T).
- **Reply: talk to whoever talked last** (Ctrl+R).
- **Reply mode: the push-to-talk key talks to whoever talked last**: off
  to start with. The app says "Reply mode on: talking goes to whoever
  talked last." or "Reply mode off: talking goes to the selected
  conversation."
- **Select Echo test** (Ctrl+E): selects Echo.
- **Solo: hear only the selected conversation** (Ctrl+Shift+O): while it
  is on, only that conversation is heard and only its messages are read
  aloud; the rest count as missed. Choose it again to hear them all.
- **Deafen** (Ctrl+Shift+D): you hear no one, nor the sounds of others
  starting and stopping, until you turn it off. Who is talking is still
  announced, as in "Kim talking in General, not heard: you are
  deafened.", and the status bar says "Deafened". It stays on when
  Heimdall starts again, and holds for every Heimdall app on this
  computer. Off to start with.
- **Voice activity** (Ctrl+Shift+H): talks when you speak and stops when
  you go quiet, with no key. Off to start with. See [voice
  activity](settings.md#voice-activity).
- **Write a message...** (Ctrl+M).
- **Nudge** (Ctrl+G).
- **Play missed voice messages** (Ctrl+P).
- **Play again** (Ctrl+Shift+P).
- **Stop playing** (Ctrl+Shift+X).
- **Read the newest unread message** (Ctrl+Shift+R).

### Conversations

- **New channel...** (Ctrl+N): see [creating a
  channel](channels-and-staff.md#creating-a-channel).
- **Join channel...** (Ctrl+Shift+A): joins a channel by its name, or by
  a link to it.
- **Add contact...** (Ctrl+K): asks for a name or address, as in `kim` or
  `kim@example.org`. You can talk once they accept.
- **Invites and requests...** (Ctrl+Shift+J): lists contact requests and
  channel invites waiting for you, or says "No invites or contact
  requests waiting.". **Accept** or **Decline** a contact request;
  declining does not tell them. **Join** or **Decline** an invite.
- **Leave or remove...** (Ctrl+D): leaves the selected channel, or
  removes the selected contact, after asking. Removing a contact closes
  your conversation with them for both of you.
- **Verify contact...** (Ctrl+Shift+V): shows the safety words to compare
  with the selected contact. See [verifying a
  contact](#verifying-a-contact).
- **Server history...**: for the selected contact, how long the server
  keeps your messages and voice for whichever of you is offline: **Keep no
  history**, **A day of messages, an hour of voice**, **A week of
  messages, a day of voice**, **A month of messages, a day of voice**, or
  **As long as the server allows**. The shorter of your two choices
  counts. A channel's is set by its staff.
- **Clear history...**: deletes the selected conversation's history from
  this computer, after asking. What the server still keeps can be fetched
  again.
- **Who is online** (Ctrl+W): says who is in the selected channel now.
- **Who can hear** (Ctrl+Shift+W): lists everyone who can hear the
  selected conversation, from its encryption, with display name, address,
  devices and whether you verified them.
- **Mute notifications** (Ctrl+Shift+U): the selected conversation's
  messages and nudges make no sound and are not spoken. They are still
  saved in the history.
- **Mute voice**: nobody in the selected conversation is heard, and their
  talking is not announced. Muting a contact's voice mutes them
  everywhere, channels included; muting a channel's voice mutes everyone
  in it.
- **Pin to the top** (Ctrl+Shift+T): keeps the selected conversation at
  the top of its list. See [pinning and
  sorting](settings.md#pinning-and-sorting).
- **Conversation settings...**: see [conversation
  settings](#conversation-settings).
- **Clear activity log**: empties **Activity**.

#### Conversation settings

**Conversation settings...** opens the selected conversation's settings.
All but **Pinned on this computer** and **Volume applies to** go to every
device of your account.

- **Pinned to the top of the list, on every device of your account**.
- **Pinned on this computer**: **Same as your account** (to start with),
  **Pinned here** or **Not pinned here**.
- **Mute notifications**.
- **Mute voice**.
- **Volume**, in percent, from 0 to 200; 100 is unchanged. A contact's
  volume is their voice everywhere, channels included. A channel's volume
  is everyone in it, and multiplies with each contact's own.
- **Volume applies to**: **All your devices** or **This device only**.
  It is there only while **Sync conversation volumes across your
  devices** is on, in **Settings** > **Output**.
- **Read its messages aloud**: **Use app setting** (to start with),
  **Always read aloud** or **Never read aloud**.

### Channel

These act on the selected channel.

- **Channel info** (Ctrl+I): says its staff, rules, welcome message and
  bans, and the most history the server lets channels keep.
- **Invite someone...** (Ctrl+Shift+I): asks for a contact's name, or
  `name@server`. They choose whether to join.
- **Copy invite link**: copies a link to the channel, to share.
- **Report someone...**: asks who and why, and tells the server's
  moderators.
- **Channel settings...**: only for the channel's staff. See
  [channels and staff](channels-and-staff.md#channel-settings).

### Status

- **Available** (Ctrl+1).
- **Away** (Ctrl+2).
- **Busy, do not disturb** (Ctrl+3): no desktop notifications come while
  it is on.
- **Invisible** (Ctrl+4): your contacts see you as offline, with no
  status message. See [being invisible](settings.md#being-invisible).
- **Away when idle...**: shows you as away while your status is Available
  and nobody has used this computer for **After 5 minutes**, **After 10
  minutes** (to start with), **After 15 minutes**, **After 30 minutes**,
  **After 60 minutes**, or **Never**.
- **Status message...** (Ctrl+Shift+M): a short message for your
  contacts, up to 100 characters. Leave it empty for none.

The status in force is checked, and the status bar shows it. Each of your
devices says how available it is, and your contacts see the most
available: busy on any device, then available on any, and away only if
every device is. **Away when idle** never changes Busy or Invisible.

### Admin

Only the server's staff have this menu. See [server
staff](channels-and-staff.md#server-staff) for each item.

- For moderators, admins and owners: **Reports...** and **Channels...**.
- For admins and owners: **Sign-up requests...**, **Bot requests...**,
  **Accounts...**, **Invite someone to this server...**, **Blocked channel
  names...**, **Send an announcement...** and **Message of the day...**.
- For owners: **Server settings...**, **Staff...** and **Schedule a
  restart...**.
- For everyone on the staff: **Open the admin page**, the server's admin
  page in the browser.

### Help

- **Keys** (F1): lists the keys.
- **Message of the day**: announces the server's message of the day
  again.
- **Save a diagnostic report...**: asks where to save a zip file with the
  version and build, this computer's settings and recent logs, to attach
  to a bug report. Nothing is sent. See
  [troubleshooting](troubleshooting.md#a-diagnostic-report).
- **Open the log folder**: opens the folder with the diagnostic log and
  crash reports.
- **About Heimdall**: the version and the build. A bug report should name
  the build.

If Heimdall closed unexpectedly the last time, **Heimdall closed
unexpectedly** opens once when it starts, saying "Heimdall closed
unexpectedly last time. A crash report is in the log folder.", with
**Open the log folder** and **Close**.

## The Account dialog

**File** > **Account...** holds what goes with your account to every
device. It has a page for each subject, and **OK**, **Cancel** and
**Apply**.

### Profile

Your display name and status message are encrypted with your profile
key, which only your contacts and the members of your conversations
have. The server sees only your address.

- **Display name**: up to 64 characters. People see it with your address
  after it, as in "Sam Jones (sam@example.org)".
- **Status**: **Available**, **Away**, **Busy, do not disturb** or
  **Invisible, shown offline to contacts**.
- **Status message**: up to 100 characters.

### Invites

- **Auto-join channels when a verified contact invites you**: off to
  start with. Otherwise each invite waits in **Conversations** >
  **Invites and requests...**.
- **Invites waiting...**: opens **Invites and requests**.

### Security

- **Change password...**: asks for your current password and the new one
  twice. This device stays logged in; your other devices and browsers
  are logged out.
- **Authenticator app, backup codes and passkeys...**: opens **Login
  security**, for two-step verification, backup codes, passkeys, and
  **Approve a browser's login...**.
- **Open my account page**, when the server has web pages: your account
  on the server's web page.

See [login security](keys-and-devices.md#login-security).

### Keys and devices

- **Devices...**: the devices and browsers logged in to your account,
  with this one marked. **Log out device...** logs the selected one out,
  after asking.
- **Link a device...**.
- **Create a new recovery key...**: your current one stops working.
- **Change keys and unlink other devices...**: for a lost or stolen
  device.
- **Start over with new keys...**: only on a device that is not linked
  yet, for when you have no other device to link it with.

[Keys and devices](keys-and-devices.md) explains each of them.

### Lists

- **Sort conversations**: on every device of your account. Pinned
  conversations come first, then the rest in this order. See [pinning
  and sorting](settings.md#pinning-and-sorting).

## The Settings dialog

**File** > **Settings...** (Ctrl+,) holds what this computer does. It has
a page for each subject, and **OK**, **Cancel** and **Apply**.
**Input**, **Output** and **Sounds** hold for every Heimdall app on this
computer.

### Talking

- **Push-to-talk key...**: asks you to press the key you want. Keys that
  screen readers or moving around the app need are refused, with the
  reason: Insert, Caps Lock, Tab, Enter, Space, Escape, the arrow keys,
  Home, End, Page Up, Page Down, letters and digits, F1, F10, lock keys,
  and Shift, Control, Alt or Windows on their own. Escape cancels. The
  backtick (`` ` ``) to start with.
- **Push-to-talk key mode**: **Hold to talk; double-tap to lock talking on
  until the next press** (to start with), or **Press to start talking,
  press again to stop**.
- **Global push-to-talk key...**: none to start with. It asks for a key
  with Control, Alt or Windows (Shift may be added), or F13 to F24,
  Pause or Scroll Lock alone. Insert and Caps Lock are refused, and so is
  a key alone that typing needs. **No global key** removes it; **Cancel**
  keeps what there was. Where the desktop sets global keys itself, as
  under Wayland, **Set in the desktop...** asks the desktop for the key.
  Where it has no way to, bind keys to `heimdall-cli talk on` and `talk
  off`: see [talking with your desktop's
  keys](terminal-clients.md#talking-with-your-desktops-keys).
- **Announce who can hear when I talk, as in To Testers, 4 can hear**: on
  to start with.

### Input

- **Microphone**: **The system's default** (to start with), or one by
  name.
- **Microphone volume**: 0% to 200%; **100% (unchanged)** to start with.
- **If this device is too slow for these effects**: **Turn them off
  until I stop talking, and tell me** (to start with), **Keep them on, and
  warn that my voice may lag**, or **Keep them on silently**.
- **Voice activity: talk when I speak, with no key (Ctrl+Shift+H)**: off
  to start with.
- **Voice activity sensitivity**: from **Lowest: only clear, steady
  speech, for a loud room** to **Very high: quiet speech too, for a quiet
  room**; **Medium** to start with.
- **Stop talking after silence of**: half a second to 3 seconds; 1 second
  to start with.
- **Noise suppression: removes background noise from your microphone**:
  **Off** (to start with), **Low: removes some noise, keeps room sound**,
  **Medium: removes as much noise as it can**, or **High: also silences
  gaps between words**.
- **Echo cancellation: stops your speakers being heard through your
  microphone**: off to start with.
- **Automatic gain: evens out how loud your voice is sent**: off to start
  with.
- **Voice quality I send**: **Auto: standard, lowered automatically on a
  poor connection** (to start with), or **Ultra low**, **Very low**,
  **Low**, **Medium**, **Standard** or **High**, each with about how much
  data it uses.

[Audio on this computer](settings.md#audio-on-this-computer) explains
each of them.

### Output

- **Speakers**: **The system's default** (to start with), or one by name.
- **Volume of everything Heimdall plays**: 0% to 100%; **100%
  (unchanged)** to start with.
- **Deafen: hear no one (Ctrl+Shift+D)**: off to start with.
- **Hear others while talking (duplex)**: **Full duplex: hear others and
  sounds while you talk** (to start with), or **Half duplex: hear nothing
  while you talk**.
- **Other conversations while you talk**: **Play as usual**, **Play
  quieter** (to start with) or **Silent**.
- **Hear yourself when you talk from another device of your account**:
  off to start with.
- **Sync conversation volumes across your devices**: on to start with.
- **Speed of missed voice messages**: **Normal speed** (to start with), or
  1.25 to 2 times as fast.

A device that is not connected is remembered, and used again when it is
back; the system's default plays meanwhile.

### Sounds

The built-in sound style, the sound pack, the sound volume, and each
sound. See [the Sounds page](sounds.md#the-sounds-page-in-the-desktop-app).

### Speech

- **Speak announcements through the screen reader (Ctrl+Shift+S)**: on to
  start with when a screen reader is running.
- **Read messages aloud as they arrive**: on to start with. A
  conversation can have its own, in its [conversation
  settings](#conversation-settings).

### Notifications

- **Show desktop notifications when Heimdall is not in front**: on to
  start with. For messages, reactions to your messages, nudges, contact
  requests and invites; never for conversations with notifications
  muted, or while your status is Busy.

### History

How much this computer saves of your conversations. Older items go first
when a limit is reached.

- **Most messages per conversation**: 10,000 to start with.
- **Most voice messages per conversation**: 1,000 to start with.
- **Most space in all, in megabytes**: 200 to start with.
- **Clear all history...**: deletes the history of every conversation
  from this computer, after asking.

### Scripting

- **Let scripts and other programs control Heimdall**: on to start with.
  Programs of yours on this computer can then talk, send messages and
  follow events while you are logged in. See [scripting](scripting.md).

### Diagnostics

- **Diagnostic log**: **Off**, **Normal** (to start with), **Detailed,
  for bug reports**, or **Everything (trace), until Heimdall next
  starts**. The log stays on this computer. A detailed log names your
  conversations, so share it only with someone you trust.
- **Open the log folder**.

### Lists

- **Sort conversations on this computer**: **Same as your account** (to
  start with), or an order of its own. A conversation can be pinned on
  this computer only in its [conversation
  settings](#conversation-settings).

### Window

On Windows and Linux: closing, minimizing and starting in the
notification area, and starting Heimdall when you log in. See [the
notification area](#the-notification-area).

## Verifying a contact

**Conversations** > **Verify contact...** (Ctrl+Shift+V) shows two rows of
twelve safety words, one row for each of you. You both see the same rows
in the same order. Read them to each other in person or on a call. If
they match, answer **Yes**, and the contact is marked verified. If they do
not, the app says so and the contact stays unverified.

When a verified contact's keys change, the app holds the conversation
until you compare the words again and accept the new keys. [Verifying
contacts](keys-and-devices.md#verifying-contacts) has more.

## Announcements from the server

Announcements from the server's admins and the message of the day are
spoken and written in **Activity**. The message of the day is shown when
you log in only if it changed since this computer last showed it, and
when it changes while you are logged in. **Help** > **Message of the
day** reads it again.

When the server's owners schedule a restart, the app announces it, as in
"The server restarts in 5 minutes: Updating.", and again ten minutes, one
minute and ten seconds before, and at login while one is scheduled. When
it comes, the app reconnects by itself.

## What is saved on this computer

- Your address, the server if you gave one, and this computer's
  settings.
- With **Stay logged in on this computer** on, a device token in the
  system's credential store. **File** > **Log out** revokes it.
- This device's encryption keys and its history of each conversation,
  encrypted with a key kept in the same credential store. **File** >
  **Log out** deletes them, after asking; closing the window or **Quit**
  keeps them.

[Troubleshooting](troubleshooting.md) says where the logs are and what to
do about common problems.
