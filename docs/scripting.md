# Scripting and the control socket

While it is logged in, the program running Heimdall serves a control
socket: a local connection that your scripts and other programs use to
control it. They can start and stop talking, send messages and follow
everything the app announces: a foot pedal script, say, or a status light.
Only your own user account can open it.

Whichever program runs Heimdall serves the socket: the desktop app, the
terminal UI, `heimdall-cli`, or `heimdall-cli daemon`. Only one program
serves it at a time; if another Heimdall already does, the desktop app
says so once and scripts reach that one. In the desktop app, scripting can
be turned off in Settings, Scripting (see [settings](settings.md)).
It is on unless you turn it off.

## Where it is

| System | Socket |
|--------|--------|
| Windows | The named pipe `\\.\pipe\heimdall-control-SID`, where SID is your account's security id, such as `S-1-5-21-...` (`whoami /user` shows it). |
| Linux | `$XDG_RUNTIME_DIR/heimdall/control.sock`, in a folder only you can open. |

`HEIMDALL_SOCKET` set to another pipe name or path moves it; set it the
same for the program serving it and the programs using it.

Both sides check that the other runs as the same user before sending
anything. There is no background service on Windows: the pipe is there
only while the desktop app runs and is logged in.

## The format

Each line is one JSON value: a command from your program, or an event
from Heimdall. Lines from your program may be up to 64 KiB.

As soon as you connect, Heimdall sends the current state (who you are,
your lists, your status, waiting invites, whether you are talking),
then every event as it happens. For example:

```json
{"Talking":{"on":true,"to":{"kind":"channel","name":"Lobby"},"scripted":true}}
{"Say":"kim@example.org talking in Lobby."}
```

In `Talking`, `to` is the conversation being talked to, and `scripted` says a
program connected to the socket asked for it rather than the app. `Say`
carries what the app announces, as it appears in the activity log.

If the connection to the server drops, Heimdall sends `"Reconnecting"`
and keeps trying by itself; a program that connects to the socket
meanwhile is told so too. When it is back it sends `Connected` with
`"resumed":true`, and the session carries on. Until then, `TalkStart` and
other commands that need the server are answered with a `Say` of "Not
connected. Reconnecting.".

The commands are the ones the apps themselves send. A conversation is
`{"kind":"channel","name":"..."}` or `{"kind":"contact","name":"..."}`:

```json
{"TalkStart":{"kind":"channel","name":"Lobby"}}
{"TalkStart":{"kind":"contact","name":"kim@example.org"}}
"TalkStop"
{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"Back in five."}}
{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"Yes.","reply_to":41}}
```

Talking where the program running Heimdall says, as a key binding does:

```json
"Talk"
"TalkToggle"
"TalkReply"
{"Select":{"kind":"channel","name":"Lobby"}}
{"SetTalkMode":"last_heard"}
{"SetTalkMode":"selected"}
```

`Talk` talks to the conversation selected in the program running
Heimdall, or with `SetTalkMode` `last_heard`, to whoever talked last (the
selected one until someone has). `TalkToggle` stops talking if you are
talking, else is `Talk`. `TalkReply` talks to whoever talked last, whatever the mode.
`Select` selects a conversation in that program, as if picked there; the
desktop app and terminal clients move to it. They send `TalkTargets`
when any of this changes, and on connecting, to know where talking goes:

```json
{"TalkTargets":{"mode":"selected","selected":{"kind":"channel","name":"Lobby"},"last_heard":{"kind":"contact","name":"kim@example.org"}}}
```

`reply_to` makes the message a reply. Its value is the `id` of an item of
that conversation as this computer numbers it, taken from an `Item` or
`History` event; an item's `reply` field says what it answers in turn.

A `Notify` event, with a `title` and a `body`, comes for what would make
a desktop notification: a message, a reaction to your own, a nudge, a
contact request or an invite, never for a conversation with
notifications muted, nor while busy. Messages and reactions sent turn
short codes such as `:thumbsup:` into emoji.

A phone or another device woken by push (UnifiedPush or Web Push) sends
`PushSubscribe` each time it starts, before or after logging in, with
what its push distributor gave it; the login must be saved on the device.
Heimdall then watches every conversation on the device, so talking there
wakes it while it is not connected, and the server also pushes when a
contact request or invite arrives. The push names no one and nothing that was said.
`PushKey` comes after each login with the server's key for the
distributor, or `null` when the server sends no pushes. Waking needs no
command: start and log in as usual, and missed voice messages come as always.

```json
{"PushSubscribe":{"endpoint":"https://push.example.net/up/abc","p256dh":"BASE64URL","auth":"BASE64URL"}}
"PushUnsubscribe"
{"PushKey":"BASE64URL"}
```

The full list of commands and events is the `Command` and `Event` types
in `crates/heimdall-core/src/engine.rs`. They are still changing as
Heimdall develops: do not rely on them staying the same between versions.

## What the socket takes

Everyday commands are taken: talking, contacts and channels, channel
invites, channel links, solo, nudges, messages, history and playing
missed voice messages, stored-history settings, status, display name,
who can hear, Mute notifications, Mute voice and read aloud, announcing
who can hear, safety words, channel moderation, server administration,
server invites,
and listing your devices.

Not taken: linking a device, new keys, recovery, changing the password,
logging out a device, logging out, two-step verification, and any other account
request. Marking a contact verified and accepting a contact's new keys are
not taken either: trusting someone's keys is for you to decide, after
comparing safety words, not for a script. These are done in the program running Heimdall, which alone shows
the codes and recovery key words they involve. A refused command gets this
back:

```json
{"Say":"That can only be done in the program running Heimdall."}
```

Talking a script starts shows in the app too, and the app says so. In the
desktop app, Ctrl+T stops it.

## Idle

A program that knows when its computer is idle can say so with
`{"SetIdle":true}`, and `{"SetIdle":false}` when it is in use again:
while your status is available, this device then shows as away. The
desktop app does this itself (Status, Away when idle).

## Bots

A program built on Heimdall, such as a bridge to another service, a voice
assistant or an agent, asks for the bot label on its account, saying what
it does and who runs it:

```json
{"AskBot":"A bridge to the weather radio, run by Kim."}
```

The request waits for a server admin, who reads that and approves or
rejects it. Once approved, people see ", bot" after the account's name
in their lists and in who can hear. `{"AskBot":null}` removes the bot label,
or withdraws the request. The apps people use offer no way to ask: it is for
programs, so people know when they are talking to one.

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

See [talk commands](terminal-client.md#talk-commands), and
[talking with your desktop's keys](terminal-client.md#talking-with-your-desktops-keys)
for binding keys under Wayland.

See [one-shot commands](terminal-client.md#one-shot-commands). With the
systemd user socket enabled, the first use starts `heimdall-cli daemon`
by itself; see [running in the background](terminal-client.md#running-in-the-background).

## From PowerShell on Windows

This script talks in Lobby for three seconds, then lets go:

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
