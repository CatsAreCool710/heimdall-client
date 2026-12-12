# Troubleshooting

## Logging in

### "Could not find the Heimdall server for example.org"

The app could not read `https://example.org/.well-known/heimdall`, which
says where the server for addresses ending in `@example.org` is. What
follows the message says why.

- Check that your address is typed in full, with the part after the `@`.
- Ask whoever runs the server whether they have set it up to be found
  this way.
- For a test server, give the server yourself. See
  [your address and the server](logging-in.md#your-address-and-the-server).

### "the server gives an unencrypted address ..., so the app will not connect"

The server's discovery document gives a plain `ws://` address for a host
that is not this computer or the local network. The app refuses to
connect, so your password never crosses the internet unencrypted. Whoever
runs the server needs to give an encrypted `wss://` address there.

### "the server uses protocol version N and this app uses version M"

The app and the server speak different versions of the protocol.
Heimdall is unreleased, and its protocol still changes. Update the app,
or ask the server's admins to update the server, so that both match.

### "Wrong address or password."

Check your address and password. Passwords are case-sensitive.

### "This server does not offer logging in through the browser"

The server has no web pages to log in on. Log in with your password
instead.

### "This account is open in another Heimdall app on this computer"

Only one Heimdall program can use an account's keys at a time. Close the
other one, or control it instead: `heimdall-cli` on its own and
`heimdall-tui` without an address control the Heimdall already running.
See [the terminal clients](terminal-clients.md).

### It asks for the password every time

- In the desktop app, check that **Stay logged in on this computer** is
  on in the login window.
- In the terminal clients, check that you did not use `--no-remember`.
- If the app says "Could not save the login on this computer", followed
  by why, the login could not be kept. On Linux, the apps keep it in the
  Secret Service keyring, such as GNOME Keyring or KWallet, when one is
  running, or else in a file only you can read, in
  `~/.local/share/heimdall/tokens/`.

### "This device is not linked to your account yet"

This computer does not have your account's keys yet. Link it from
another device, restore with your recovery key, or start over. See
[on a new device](logging-in.md#on-a-new-device).

When Heimdall runs in the background, a terminal client that controls it
says "This device is not linked to your account yet. Link it, recover the
account or start over in the program running Heimdall. For Heimdall
running in the background, stop it, then run heimdall-cli on its own."

### The session ends and the login is no longer good

The password was changed, this device was logged out from another one or
from the account web page, or the account's keys were changed. Log in
again with your password, then link this device again if it asks. If the
account was disabled, ask the server's admins.

## Connecting

### Connection lost. Reconnecting.

The connection to the server dropped, or the server is restarting. You
stay logged in, and the window stays as it was.

- Heimdall says "Connection lost. Reconnecting." once, with the
  `connection_lost` sound.
- The desktop app's title ends with "(not connected, reconnecting)", and
  its status bar says "Not connected. Reconnecting as" your address. The
  `heimdall-tui` status line says so too.
- It tries again after about 1 second, then 2, 4 and so on, up to every
  30 seconds, for as long as it runs. When the server said it is
  restarting, it first waits as long as the server said, up to 5 minutes.
- Once it is back, it says "Reconnected.", and you are in your channels
  again.

While the connection is down, talking and anything else that needs the
server is answered with "Not connected. Reconnecting.". A message written
meanwhile is not sent later: write it again once you are reconnected.

A connection that died without a word, such as when a cable is pulled
out, is noticed within 20 seconds over QUIC, and within 60 seconds over
the WebSocket.

Heimdall does not try again when the server refuses the login, or speaks
a different protocol version. The session then ends and says why. See
[when a login ends](logging-in.md#when-a-login-ends).

### It always uses the WebSocket, not QUIC

QUIC needs UDP to get through to the server's QUIC port. A firewall on
your network, or on the server's, may block it. The app then waits 3
seconds for QUIC and uses the WebSocket. The WebSocket works without UDP,
but voice copes less well with a poor connection.

To see which one it used, look in the diagnostic log (see [logs](#logs)).
At the Normal level and above, it says "connected over QUIC", or why it
used the WebSocket.

## Heimdall in the background

These are about `heimdall-cli daemon` and the systemd user service. See
[running in the background](terminal-clients.md#running-in-the-background).

### "Heimdall is not running here"

A one-shot command found no Heimdall to control. Start one with
`heimdall-cli daemon`, with `systemctl --user start heimdall.service`, or
run `heimdall-cli` on its own to log in.

### "That can only be done in the program running Heimdall"

Linking devices, changing keys, recovery, starting over, changing the
password, logging devices out, two-step verification and verifying
contacts are not done through the control socket or one-shot commands.
Stop the background Heimdall and run `heimdall-cli` on its own:

```sh
systemctl --user stop heimdall.socket heimdall.service
heimdall-cli
```

When you are done, quit it and start the background Heimdall again.

### The service does not restart

`heimdall-cli daemon` ends with exit status 3 when starting it again
would not help: it has no login, its login is no longer good, the server
refused the account (disabled, or waiting for approval), or another
Heimdall already runs. systemd then leaves it stopped. Log in with
`heimdall-cli login`, and the next use of the socket starts it again.
`journalctl --user -u heimdall` says why it stopped.

### Heimdall starts again after I stop it

The socket starts Heimdall whenever a program uses it. Stop the socket as
well:

```sh
systemctl --user stop heimdall.socket heimdall.service
```

### It stops when I log out

User services stop when you log out, unless lingering is on for your
user: `loginctl enable-linger`.

## Sound

### No sound in a terminal client on Linux

- Install OpenAL Soft (`openal` on Arch, `libopenal1` on Debian and
  Ubuntu), which reaches PipeWire, PulseAudio, ALSA or OSS.
- Choose the sound system with `--audio-driver pipewire` (or `pulse`,
  `alsa`, `oss`), or with `HEIMDALL_AUDIO_DRIVER`.
- `HEIMDALL_AUDIO=alsa` skips OpenAL Soft and uses ALSA directly.
- The user service starts after PipeWire when it can. If sound fails
  under systemd but works in a terminal, check that your sound server runs
  as your user.

See [sound on Linux](install.md#sound-on-linux).

### A sound pack's sound does not play

Each file must be named after its sound, be WAV, OGG Vorbis, FLAC or MP3,
and be under 16 MB. The app names any file it could not load. See
[checking a pack](making-sound-packs.md#checking-a-pack).

## Speech on Windows

The desktop app speaks through your screen reader with
`nvdaControllerClient64.dll` and `SAAPI64.dll`, which must be beside
`heimdall.exe`. The installer and the portable copy include them. A copy
you built has them in `target\release`.

## Links do not open the app

- A portable copy writes nothing to the registry, so `heimdall://` links
  do not open it. Paste them into the app instead, with **File** >
  **Paste a link** (Ctrl+Shift+K).
- The desktop app makes `heimdall://` links open it the first time it
  runs. Run it once. On Linux, the Arch package's menu entry does it too.
- A login link works once, for a few minutes. Get a new one.

## Files from an earlier version

When an update changes how the keys or the history are stored, Heimdall
first saves a copy of the file beside it, in the `keys` folder of the data
folder (see [installing](install.md)). Each copy is encrypted like the
file itself.

- The history's copy is named like the history file, such as
  `kim@example.org.db.history`, followed by `.before-` and a number. Only
  the newest copy is kept.
- The keys' copy is named like the key file, such as `kim@example.org.db`,
  followed by `.before-` and a number. It is deleted as soon as the update
  has opened the keys. One that is still there is from an update that did
  not finish.

If an update goes wrong, close Heimdall, put each copy in the place of its
file (take away the `.before-` ending), and start the version you had
before. Logging out deletes the copies with the files.

Heimdall is very experimental, and an update can also ask you to log in
or link devices again for other reasons. The changelog says when. Key and
history files made by a version from before they were encrypted cannot be
opened: delete the account's files in the `keys` folder, then log in and
link the device again.

## Logs

Each app keeps a diagnostic log, a file for each day, for a week, in the
`logs` folder of its data folder:

| System | Folder |
|--------|--------|
| Windows | `%APPDATA%\Heimdall\logs` |
| Linux | `~/.local/share/heimdall/logs` |
| A portable copy | `data\logs` beside the program |

The files are named `heimdall.`, then the date, then `.log`. In the
desktop app, **Help** > **Open the log folder** opens it.

The log never holds keys, passwords, logins, login links, recovery key
words, audio, or what was said or written, at any level. From
**Detailed** up, it does name conversations and contacts, so it stays on
your computer unless you send it to someone. Read it before you do.
Nothing is ever sent anywhere by itself.

There are four levels:

| Level | What it holds |
|-------|---------------|
| Off | Nothing. |
| Normal (to start with) | Connections, problems and warnings. |
| Detailed | Also each time someone talks, each conversation and each key change: for bug reports. |
| Everything | Also each step the app takes. It grows fast. |

- In the desktop app: **File** > **Settings** > **Diagnostics** >
  **Diagnostic log**. See [settings](settings.md).
- In the terminal clients: `log off`, `log normal`, `log detailed` or
  `log everything`. It changes at once, also in a Heimdall running in the
  background.
- Off, Normal and Detailed are kept for next time. Everything lasts until
  Heimdall next starts, then it is Normal again, so it is not left on by
  mistake.
- The `HEIMDALL_LOG` environment variable, a filter such as `debug`, wins
  over all of these, for that run.

Lines that belong together carry the same short random id: `conn` for a
connection to the server, `room` for a conversation, and `turn` for one
time someone talks. To follow one through the log, search for its id.

### A diagnostic report

A diagnostic report is a zip file to send with a bug report. It holds:

- `report.txt`: the app's version and build, the system (Windows or
  Linux, and the processor type), the log level, and this computer's
  settings, such as speech, sounds, history limits and, in the desktop
  app, the push-to-talk key and whether it is connected. It does not hold
  your address, server, display name or status message;
- the last two log files;
- the newest crash report, if there is one.

It never holds keys, passwords, logins, history or audio. The log files
in it name conversations and contacts if the level was Detailed or
Everything, so read them before you send it.

- In the desktop app, choose **Help** > **Save a diagnostic report...**,
  then choose where to save it. The file is named `heimdall-report.zip` to
  start with.
- In the terminal clients, type `settings report FILE`, such as
  `settings report ~/heimdall-report.zip`.

The app then says "Diagnostic report saved to" the file, "Nothing was
sent anywhere: attach the file yourself if you report a bug."

To catch a problem you can make happen again: set the log to Everything,
make it happen, then save a report.

### "Heimdall closed unexpectedly last time"

If the program stopped because of a fault in it, it wrote a crash report
first: a file named `crash-`, then the date and time, then `.txt`, in the
log folder. It holds the version and build, what went wrong, where in the
program, and the path the program took there. It holds nothing of yours.
The ten newest are kept.

The next time Heimdall starts, it says "Heimdall closed unexpectedly last
time. A crash report is in the log folder." once.

- The desktop app shows a dialog named **Heimdall closed unexpectedly**,
  with **Open the log folder** and **Close**.
- The terminal clients print the folder.

Send the crash file, or a diagnostic report, which includes it, with a
bug report.

If only the part of Heimdall that talks to the server stops, the app
stays open and says "Heimdall's connection to the server stopped
unexpectedly. A crash report is in the log folder. Reconnecting.", then
connects again. If that happens three times within two minutes, the
session ends and says why.

`heimdall-cli daemon` also prints what happens. Under systemd, follow it
with `journalctl --user -u heimdall -f`.

## Reporting a problem

Where to report problems is on [the documentation's front page](index.md).
Say which app and version you have (**Help** > **About Heimdall** in the
desktop app, or `heimdall-cli -V`), what you did, and what happened.
Attach a diagnostic report if you can. Never include passwords, login
links, invite links or codes, recovery keys, or what people said.
