# Scripting and the control socket

While it is logged in, the program running Heimdall serves a control
socket: a local connection that your scripts and other programs use to
control it. They can start and stop talking, send messages and follow
everything the app announces: a foot pedal script, say, or a status
light. Only your own user account can open it.

Whichever program runs Heimdall serves the socket: the desktop app,
`heimdall-tui`, `heimdall-cli` or `heimdall-cli daemon` (see [the terminal
clients](terminal-clients.md)). Only one program serves it at a time. If
another Heimdall already serves it, the desktop app says once "Another
Heimdall already serves the control socket, so scripts reach that one, not
this app.", and scripts reach that one.

## Turning it on

In the desktop app, the socket is served while you are logged in and
**Let scripts and other programs control Heimdall**, in **Settings** >
**Scripting**, is on. It is on to start with. Turn it off, and nothing can
control the desktop app this way. See [settings](settings.md).

The terminal programs always serve it while they run Heimdall themselves.

## Where it is

| System | Socket |
|--------|--------|
| Windows | The named pipe `\\.\pipe\heimdall-control-SID`, where SID is your account's security id, such as `S-1-5-21-...` (`whoami /user` shows it). Only you and the system can open it. |
| Linux | `$XDG_RUNTIME_DIR/heimdall/control.sock`, in a folder only you can open. Without `XDG_RUNTIME_DIR`, it is in Heimdall's data folder. |

`HEIMDALL_SOCKET` set to another pipe name or path moves it; set it the
same for the program serving it and the programs using it.

Both sides check that the other runs as the same user before sending
anything. There is no background service on Windows: the pipe is there
only while the desktop app runs and is logged in.

## The format

Each line is one JSON value: a request from your program, or an event
from Heimdall. Lines from your program may be up to 64 KiB. A line that
is not a request is ignored.

As soon as you connect, Heimdall sends the current state, then every
event as it happens. The current state is the newest of each of these, as
far as there are any: `Connected` (or `Reconnecting`), `OwnStatus`,
`OwnProfile`, `OwnBot`, `Deafened`, `ServerName`, `Vox`, `Admin` or
`AdminChanged`, `Sort`, `Lists`, `Invitations`, `ContactRequests`,
`Missed`, `Talking`, `TalkTargets`, `Motd` and `Keep`.

For example:

```json
{"Talking":{"on":true,"to":{"kind":"channel","name":"Lobby"},"scripted":true}}
{"Say":"kim@example.org talking in Lobby."}
```

In `Talking`, `to` is the conversation being talked to, and `scripted`
says a program connected to the socket asked for it rather than the app.
`Say` carries what the app announces, as it appears in the activity log.

A conversation is written `{"kind":"channel","name":"Lobby"}` or
`{"kind":"contact","name":"kim@example.org"}`. Below, TARGET stands for
one of these.

If the connection to the server drops, Heimdall sends `"Reconnecting"`
and keeps trying by itself; a program that connects to the socket
meanwhile is told so too. When it is back it sends `Connected` with
`"resumed":true`, and the session carries on. Until then, `TalkStart` and
other requests that need the server are answered with a `Say` of "Not
connected. Reconnecting.".

The requests and events are the `Command` and `Event` types in
`crates/heimdall-core/src/engine.rs`, which give every field. They are
still changing as Heimdall develops: do not rely on them staying the same
between versions.

## Talking

```json
{"TalkStart":{"kind":"channel","name":"Lobby"}}
"TalkStop"
"Talk"
"TalkToggle"
"TalkReply"
{"Select":{"kind":"channel","name":"Lobby"}}
{"SetTalkMode":"last_heard"}
{"SetTalkMode":"selected"}
```

| Request | What it does |
|---------|--------------|
| `{"TalkStart":TARGET}` | Starts talking to that conversation. |
| `"TalkStop"` | Stops talking, whoever started it. |
| `"Talk"` | Talks where the program running Heimdall says: to the conversation selected there, or with `SetTalkMode` `last_heard`, to whoever talked last (the selected one until someone has). |
| `"TalkToggle"` | Stops talking if you are talking, else is `Talk`. |
| `"TalkReply"` | Talks to whoever talked last, whatever the mode. |
| `{"Select":TARGET}` | Selects a conversation in the program running Heimdall, as if picked there; the desktop app and the terminal programs move to it. `{"Select":null}` selects none. |
| `{"SetTalkMode":"selected"}`, `{"SetTalkMode":"last_heard"}` | Where `Talk` goes. `selected` is the mode to start with. |

The program running Heimdall sends `TalkTargets` when any of this
changes, and on connecting, to say where talking goes:

```json
{"TalkTargets":{"mode":"selected","selected":{"kind":"channel","name":"Lobby"},"last_heard":{"kind":"contact","name":"kim@example.org"}}}
```

Talking a script starts shows in the app too, which says "A script
started talking to Lobby." and, when it stops, "Stopped talking.". In the
desktop app, Ctrl+T stops it. Always send `"TalkStop"` when your script
ends, even when it is interrupted.

## Messages and history

```json
{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"Back in five."}}
{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"Yes.","reply_to":41}}
```

| Request | What it does |
|---------|--------------|
| `{"SendMessage":{"to":TARGET,"text":"...","reply_to":ID}}` | Sends a message. `reply_to` is optional: it makes the message a reply to item ID. Short codes such as `:thumbsup:` become emoji. |
| `{"History":TARGET}` | Asks for a conversation's history on this computer, which comes as a `History` event. |
| `{"React":{"conversation":TARGET,"id":ID,"emoji":"👍","on":true}}` | Reacts to item ID with an emoji or a short word, or with `"on":false` takes the reaction back. |
| `{"DeleteItem":{"conversation":TARGET,"id":ID,"everywhere":false}}` | Deletes item ID from this computer; with `"everywhere":true`, for everyone (your own, or anyone's for a channel's staff). |
| `{"MarkHeard":{"conversation":TARGET,"id":ID,"heard":true}}` | Marks a voice message heard, or not. |
| `{"PlayMissed":TARGET}` | Plays a conversation's missed voice messages, one after another. |
| `{"PlayItem":{"conversation":TARGET,"id":ID}}` | Plays one voice message of the history. |
| `"PlayAgain"` | Plays the last one played again. |
| `"StopPlaying"` | Stops playing. |
| `{"ClearHistory":TARGET}` | Deletes a conversation's history from this computer. `{"ClearHistory":null}` deletes every conversation's. |
| `{"SetRetention":[TARGET,{"text_days":7,"text_count":1000,"voice_hours":24,"voice_count":100}]}` | How long the server keeps a conversation's history. All four are needed. |
| `{"HistoryLimits":{"texts":10000,"turns":1000,"total_bytes":209715200}}` | How much this computer keeps: messages and voice messages per conversation, and bytes in all. These numbers are the ones to start with. |
| `"Motd"` | Says the server's message of the day again. |

An item's `id` is its number on this computer, from an `Item` or
`History` event; an item's `reply` field says what it answers in turn.

## Conversations and people

| Request | What it does |
|---------|--------------|
| `{"AddChannel":"Lobby"}` | Joins a channel by name. |
| `{"JoinLink":"LINK"}` | Joins a channel from its link. |
| `{"CreateChannel":"NAME"}`, `{"CreatePrivateChannel":"NAME"}` | Creates a public or an invite-only channel. |
| `{"NewChannel":{"name":"NAME","invite_only":true,"rules":[],"invite":[]}}` | Creates a channel and sets it up: `invite_only` is `false` for a public channel, `rules` are moderation requests to make once it exists (see `Moderate` below), and `invite` the contacts to invite. Only `name` is needed; without `invite_only`, the channel is invite-only. |
| `{"ChannelLink":"Lobby"}` | Asks for a channel's link, which comes as a `ChannelLink` event. |
| `{"InviteToChannel":{"channel":"Lobby","who":"sam@example.org"}}` | Invites a contact to a channel. |
| `{"AcceptInvitation":"ID"}`, `{"DeclineInvitation":"ID"}` | Answers a channel invite, by its `id` from the `Invitations` event. |
| `{"SetAutoJoin":true}` | Joins invites from verified contacts at once, or with `false` has them wait. Off to start with. |
| `{"AddContact":"sam@example.org"}` | Adds a contact, or accepts someone who added you. |
| `{"DeclineContact":"sam@example.org"}` | Declines a contact request. They are not told. |
| `{"Remove":TARGET}` | Leaves a channel, or removes a contact; a contact's conversation is closed for both of you. |
| `{"Who":"Lobby"}` | Says who is online in a channel. |
| `{"WhoCanHear":TARGET}` | Says who can hear a conversation, as an `Audience` event. |
| `{"SafetyWords":"sam@example.org"}` | Shows the safety words to compare with a contact, as a `SafetyWords` event. |
| `{"Nudge":TARGET}` | Gets a contact's attention, or a whole channel's if you are on its staff. |
| `{"Solo":TARGET}` | Hears only that conversation. `{"Solo":null}` hears them all again. |
| `{"SetMuted":[TARGET,true]}` | Mute notifications, or with `false` unmute them. |
| `{"SetVoiceMuted":[TARGET,true]}` | Mute voice, or with `false` unmute it. |
| `{"SetReadAloud":[TARGET,true]}` | Reads its messages aloud, or not; `null` follows the app's own setting. |
| `{"SetVolume":[TARGET,150]}` | A conversation's volume on every device of your account, 0 to 200; 100 plays it as it comes. A contact's is their voice everywhere, channels included. |
| `{"SetLocalVolume":[TARGET,150]}` | This computer's own volume for a conversation, 0 to 200; `null` follows the account's. |
| `{"SetPinned":[TARGET,true]}` | Pins a conversation on every device of your account, or not. |
| `{"SetLocalPinned":[TARGET,true]}` | Pins it on this computer only, or not; `null` follows the account's. |
| `{"SetSort":"added"}` | Orders the lists on every device: `added`, `name`, `online_first` or `recent`. `added` is the order to start with. |
| `{"SetLocalSort":"name"}` | Orders them on this computer only; `null` follows the account's. |
| `{"ChannelStaff":"Lobby"}` | Asks for a channel's staff and rules, as a `ChannelStaff` event, and says nothing. |
| `{"Report":{"who":"sam@example.org","conversation":TARGET,"reason":"...","quoted":"..."}}` | Tells the server's moderators about someone. `conversation` and `quoted` are optional. |

## You and this computer

| Request | What it does |
|---------|--------------|
| `{"SetStatus":{"availability":"away","message":"at lunch"}}` | Sets your status: `available`, `away`, `busy` or `invisible`, with an optional status message. |
| `{"SetDisplayName":"Sam Jones"}` | Sets your display name; `""` for none. |
| `{"SetIdle":true}` | Says this computer is idle (`true`) or in use again (`false`); see [idle](#idle). |
| `{"SetDeafened":true}` | Deafens you, or with `false` hears everyone again. |
| `{"SetVox":true}` | Turns voice activity on, or with `false` off, on this computer. Off to start with. |
| `{"UseDevices":{"microphone":"NAME","speakers":null}}` | The microphone and speakers to use, by name; `null` for the default. |
| `{"SayListeners":true}` | Says who can hear as you start talking, or not. |
| `{"Log":"Detailed"}` | Sets the diagnostic log's level: `"Off"`, `"Normal"`, `"Detailed"` or `"Everything"`, until Heimdall next starts. |
| `{"AskBot":"..."}` | Asks for the bot label; see [bots](#bots). |
| `{"PushSubscribe":{...}}`, `"PushUnsubscribe"` | Push for phones and other devices; see [push](#push). |

## Channel staff and server staff

```json
{"Moderate":{"channel":"Lobby","what":{"Kick":"sam@example.org"}}}
{"ServerChannel":["Close","Lobby"]}
{"Send":{"type":"admin","action":"approve","name":"sam"}}
```

`{"Moderate":{"channel":"NAME","what":WHAT}}` acts as a channel's staff,
as the `channel` commands do. WHAT is one of:

| WHAT | What it does |
|------|--------------|
| `"Show"` | Says the staff and the rules. |
| `{"Kick":"ADDRESS"}` | Removes someone; they can rejoin. |
| `{"Ban":"ADDRESS"}`, `{"Unban":"ADDRESS"}` | Bans someone, or lets them rejoin. |
| `{"TalkLimit":60}` | The talk time limit in seconds; 0 for the server's. |
| `{"Staff":["ADDRESS","moderator"]}` | Sets someone's level: `owner`, `admin` or `moderator`; `null` removes them from the staff. |
| `{"History":{"text_days":7,"text_count":1000,"voice_hours":24,"voice_count":100}}` | How long the server keeps the channel's history. |
| `{"Quality":{"lowest":"low","highest":"high"}}` | The voice quality members may send, from `ultra_low`, `very_low`, `low`, `medium`, `standard` and `high`; `null` for any. |
| `{"Welcome":"TEXT"}` | The welcome message; `""` for none. |
| `"MakePrivate"`, `"MakePublic"`, `"Close"` | Makes the channel invite-only or public, or deletes it for everyone. These do not ask first here. |

`{"ServerChannel":[ACTION,"CHANNEL"]}` acts on one of the server's
channels as server staff, by its name or its ID: ACTION is `"Close"`,
`{"Remove":"NAME"}` or `{"Allow":"NAME"}`.

`{"Send":{"type":"admin","action":ACTION,...}}` sends one of the server's
administration requests, as the `server` commands do: `state`,
`set_settings`, `set_role`, `approve`, `reject`, `approve_bot`,
`reject_bot`, `disable`, `enable`, `announce`, `set_motd`, `plan_restart`,
`cancel_restart`, `channels`, `close_channel`, `remove_from_channel`,
`allow_in_channel`, `block_name`, `unblock_name` and `dismiss_report`.
Their fields are the `AdminRequest` type in
`protocol/crates/heimdall-proto/src/lib.rs`. The answer comes as an
`Admin` or `ServerChannels` event.

`{"Send":{"type":"invite","request":{"action":"list"}}}` lists server
invites, and `{"action":"revoke","id":3}` revokes one;
`{"action":"create","uses":1,"days":7}` creates one. Its code and link
come back as an `InviteCreated` event to your program only: no other
program connected to the socket gets them, and the desktop app, when it
runs Heimdall, says only "Created invite N."
`{"Send":{"type":"list_devices"}}` lists your devices, as a `Devices`
event.

## What the socket does not take

Not taken: linking a device, new keys, recovery, changing the password,
logging out a device, logging out, two-step verification, and any other
account request. Marking a contact verified and accepting a contact's new
keys are not taken either: trusting someone's keys is for you to decide,
after comparing safety words, not for a script. These are done in the
program running Heimdall, which alone shows the codes and recovery key
words they involve. A refused
request gets this back, to your program only:

```json
{"Say":"That can only be done in the program running Heimdall."}
```

Some events stay with the program running Heimdall too: the login token,
a new recovery key, a login link for another device, and two-step
verification's setup key and backup codes. A new server invite's code
and link go to no program on the socket unless it asked for that invite.
On a device not linked yet, a program connected to the socket
gets this instead of the code to link it:

```json
{"Say":"This device is not linked to your account yet. Link it, recover the account or start over in the program running Heimdall. For Heimdall running in the background, stop it, then run heimdall-cli on its own."}
```

## Events

Each event is one line. Those with nothing in them are a JSON string,
such as `"Reconnecting"`; the others an object with the event's name, such
as `{"Say":"..."}`.

| Event | What it says |
|-------|--------------|
| `Connected` | Logged in: `name`, `address`, `server`, `role` (your place on the server's staff, if any), `quic`, `web` (the server has its web pages) and `resumed` (back after a lost connection). |
| `"Reconnecting"` | The connection was lost or the server is restarting; Heimdall is getting it back. |
| `Closed` | The session is over; the text says why. When the program serving the socket stops, the socket closes. |
| `LoginRefused` | The server turned the login down: `"Invalid"`, `"Blocked"` or `"ForNow"`. `Closed` follows. |
| `SecondFactorNeeded` | The login asks for a two-step verification code: `totp` (an authenticator app is on) and `problem` (what was wrong with the code before). |
| `SignupPending` | A new account waits for an admin's approval: `address`. |
| `"PasswordChanged"` | The password was changed from the program running Heimdall. |
| `"Linked"` | This device has the account's keys now. |
| `"LinkRequested"` | A new device of the account waits to be linked. |
| `Say` | What the app announces, as text. |
| `Warning` | Something important enough to stop and tell you, such as someone who should not be in a conversation. |
| `Notify` | What would make a desktop notification: `title` and `body`. It comes for a message, a reaction to your own, a nudge, a contact request or an invite; never for a conversation with notifications muted, nor while you are busy. |
| `OwnStatus` | Your status: `availability` and `message`. |
| `OwnProfile` | Your `display_name`. |
| `OwnBot` | Whether your account has the bot label (`bot`), and whether it asked and waits (`pending`). |
| `Lists` | Your conversations, in the lists' order: `channels` and `contacts`, each with its name, who is online, mute, volume and pin. |
| `Invitations` | Channel invites `waiting` (each with `id`, `from`, `channel`, `private`, `contact` and `verified`), and `auto_join`. |
| `ContactRequests` | People who added you and wait for an answer: `waiting`, each with `name`, `address`, `display_name` and `since`. |
| `Deafened`, `Vox` | Whether you are deafened, and whether voice activity is on: `true` or `false`. |
| `Sort` | How the lists are ordered: `account`, and `here` for this computer's own order, or `null`. |
| `Talking` | Whether you are talking: `on`, `to` and `scripted`. |
| `TalkTargets` | Where talking goes: `mode`, `selected` and `last_heard`. |
| `Secured` | A conversation's encryption is set up on this computer: TARGET. |
| `Item` | A history item came or changed: `conversation`, `item` and `live` (it arrived now, rather than coming with the history). |
| `History` | A conversation's history on this computer, oldest first: `conversation` and `items`. |
| `ItemRemoved` | A history item is gone: `conversation` and `id`. |
| `Missed` | Missed voice messages, per conversation: a list of `[TARGET, count]`. |
| `Nudged` | Someone nudged you or a channel you are in: `conversation` and `from`. |
| `Announcement` | From the server's admins, to everyone: `text` and `at`. |
| `Motd` | The server's message of the day, or `null`. |
| `ServerName` | The server's name, as its owners set it, or `null`. |
| `Keep`, `Retention` | How long the server keeps history for you, and for a conversation. |
| `Audience` | Who can hear a conversation: `conversation`, `hearers` (each with `address`, `display_name`, `devices`, `bot`, `verified` and `online`), `online` and `strangers`. |
| `ChannelLink` | A channel's link: `channel`, `link` and `private`. |
| `ChannelStaff` | A channel's staff, owners first, and its rules in words: `channel`, `staff` and `summary`. |
| `SafetyWords` | The safety words to compare with a contact: `contact` and `words`. |
| `KeysChanged` | A contact's keys changed: `contact`, and `verified`. If they were verified, their audio is held until you accept the new keys. |
| `AdminChanged` | Your place on the server's staff changed: `role`. |
| `Admin` | For server staff, what their role lets them see: `pending`, `accounts`, `bots`, `settings`, `reports` and `blocked_names`. |
| `ServerChannels` | For server staff, the server's channels. |
| `InviteCreated` | To your program only, the server invite it asked for: `invite` (with `id`, `uses_left`, `used`, `created_at`, `expires_at` and `by`), `code`, `link` and `scripted`. The code and link are shown this once. |
| `Devices` | Your logged-in devices, newest first. |
| `Invites` | The server invites you may see. |
| `PushKey` | The server's push key, or `null`; see [push](#push). |

## Idle

A program that knows when its computer is idle can say so with
`{"SetIdle":true}`, and `{"SetIdle":false}` when it is in use again:
while your status is available, this device then shows as away. Busy and
invisible stay as they are. The desktop app does this itself, with **Away
when idle...** in the **Status** menu (see [the desktop
app](desktop-app.md)).

## Bots

A program built on Heimdall, such as a bridge to another service, a voice
assistant or an agent, asks for the bot label on its account, saying what
it does and who runs it:

```json
{"AskBot":"A bridge to the weather radio, run by Kim."}
```

The request waits for a server admin, who reads that and approves or
rejects it. Once approved, people see ", bot" after the account's name in
their lists and in who can hear. `{"AskBot":null}` removes the bot label,
or withdraws the request. The apps people use offer no way to ask: it is
for programs, so people know when they are talking to one.

## Push

A phone or another device woken by push (UnifiedPush or Web Push) sends
`PushSubscribe` each time it starts, before or after logging in, with
what its push distributor gave it; the login must be saved on the device.
Heimdall then watches every conversation on the device, so talking there
wakes it while it is not connected, and the server also pushes when a
contact request or invite arrives. The push names no one and nothing
that was said. `PushKey` comes after each login with the server's key for
the distributor, or `null` when the server sends no pushes. Waking needs
no request: start and log in as usual, and missed voice messages come as
always.

```json
{"PushSubscribe":{"endpoint":"https://push.example.org/up/abc","p256dh":"BASE64URL","auth":"BASE64URL"}}
"PushUnsubscribe"
{"PushKey":"BASE64URL"}
```

## From a shell on Linux

`heimdall-cli` one-shot commands work through the socket, whichever
Heimdall serves it:

```sh
heimdall-cli talk Lobby
sleep 3
heimdall-cli stop
```

`heimdall-cli talk status` says whether you are talking and where talking
goes, one `name: value` line each:

```sh
if heimdall-cli talk status | grep -q '^talking: no$'; then
    echo "Not talking."
fi
```

See [talk commands](terminal-clients.md#talk-commands),
[one-shot commands](terminal-clients.md#one-shot-commands), and
[talking with your desktop's keys](terminal-clients.md#talking-with-your-desktops-keys)
for binding keys under Wayland. With the systemd user socket enabled, the
first use starts `heimdall-cli daemon` by itself; see [running in the
background](terminal-clients.md#running-in-the-background).

## From PowerShell on Windows

This script talks in Lobby for three seconds, then stops:

```powershell
$sid = [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$name = "heimdall-control-$sid"
$pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', $name, 'InOut')
$pipe.Connect(2000)   # fails if Heimdall is not running
$writer = New-Object System.IO.StreamWriter($pipe)
$writer.NewLine = "`n"
$writer.AutoFlush = $true
try {
    $writer.WriteLine('{"TalkStart":{"kind":"channel","name":"Lobby"}}')
    Start-Sleep -Seconds 3
} finally {
    # Runs on Ctrl+C too, so the microphone is never left on.
    $writer.WriteLine('"TalkStop"')
    $pipe.WaitForPipeDrain()
    $pipe.Dispose()
}
```

Always send `"TalkStop"` when your script ends, even when it is
interrupted, as above.
