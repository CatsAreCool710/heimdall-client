# Troubleshooting

## Logs

Each app keeps a diagnostic log, a file per day, for a week, in the `logs`
folder of its data folder:

| System | Folder |
|--------|--------|
| Windows | `%APPDATA%\Heimdall\logs` |
| Linux | `~/.local/share/heimdall/logs` |
| A portable copy | `data\logs` beside the program |

The files are named `heimdall.` followed by the date and `.log`. The log
never holds keys, passwords, login links, recovery key words, audio or what
was said or written, at any level. From the detailed level up it does
name conversations and contacts, so it stays on your computer unless you
send it to someone; read it before you do. Nothing is ever sent anywhere
by itself.

There are four levels:

| Level | What it holds |
|-------|---------------|
| Off | Nothing. |
| Normal (the default) | Connections, problems and warnings. |
| Detailed | Also each time someone talks, each conversation and key change: for bug reports. |
| Everything | Also every message to and from the server by kind, every command, and each step of connecting and encrypting. It grows fast. |

- In the desktop app: File, Settings, Diagnostics.
- In the terminal clients, `log off`, `log normal`, `log detailed` or
  `log everything` (or `settings set log ...`) changes it at once, also
  in a Heimdall running in the background.
- Off, normal and detailed are saved for next time. Everything lasts until
  Heimdall next starts, then it is normal again, so it is not left on by
  mistake.
- The `HEIMDALL_LOG` environment variable, a filter such as `debug`, wins
  over all of these, for that run.

Lines that belong together carry the same short random id: `conn` for a
connection, `room` for a conversation, `turn` for one time someone talks.
To follow one through the log, search for its id.

### A diagnostic report

A diagnostic report is a zip file to send with a bug report. It holds:

- `report.txt`: the app's version and build (the commit it was made
  from), the system (Windows or Linux, and the processor type), the log
  level, and this computer's settings (such as
  speech, sounds, history limits and, in the desktop app, the push-to-talk key
  and whether it is connected). It does not hold your address, server,
  display name, status, contacts or channels;
- the last two log files;
- the newest crash report, if there is one.

It never holds keys, passwords, logins, history or audio. The log files
in it do name conversations and contacts if the level was detailed or
everything, so read them before sending. Heimdall only writes the file
where you say; sending it is up to you.

- Desktop app: Help, Save a diagnostic report..., then choose where to
  save it. The app says where it was saved.
- Terminal clients: `settings report FILE`, as in
  `settings report ~/heimdall-report.zip`.

To catch a problem that can be made to happen again: set the log to
everything, make it happen, then save a report.

### "Heimdall closed unexpectedly last time"

If the program stopped because of a fault in it, it wrote a crash report
first: a file named `crash-` followed by the date and time and `.txt`,
in the log folder. It holds the version and build, what went wrong, where in the
program, and the path the program took there; nothing of yours. The ten
newest are kept.

The next time it starts, Heimdall says so once. The desktop app shows a
dialog with the text, an "Open the log folder" button and Close; the
terminal clients print a line with the folder. Please send the crash
file, or a diagnostic report, which includes it, with a bug report.

If only the part of Heimdall that talks to the server stops, the app
stays open, says "Heimdall's connection to the server stopped
unexpectedly. A crash report is in the log folder. Reconnecting.", and
connects again. If it happens three times within two minutes,
the session ends and says why.

`heimdall-cli daemon` also prints what happens; under systemd, follow it
with `journalctl --user -u heimdall -f`.

## Finding the server

### "Could not find the Heimdall server for example.org"

The app could not read `https://example.org/.well-known/heimdall`. Check
the address is typed in full, and that whoever runs the server has set
up discovery. For a test server, give the server yourself; see
[your address and the server](logging-in.md#your-address-and-the-server).

### "the server gives an unencrypted address ..., so the app will not connect"

The server's discovery document points at a plain `ws://` address on
something other than this computer or the local network. The app refuses,
so your password never goes in the clear. Whoever runs the server needs
to fix the server's `websocket_url`.

### "The server uses protocol version N and this app uses version M"

Heimdall is unreleased, and its protocol still changes. Update the app,
or ask the server's admins to update the server, so both match.

## Connecting

### It always uses the WebSocket, not QUIC

The log says which it connected over. QUIC needs UDP to get through to the
server's QUIC port (7373 by default); a firewall on your network, or the
server's, may block it. The WebSocket works without it; only lost audio is
handled less well.

### "Connection lost. Reconnecting."

The connection to the server dropped, or the server is restarting. You
stay logged in and the window stays as it was. Heimdall says this once,
with a sound, and shows "not connected, reconnecting" in the title or
status line. It tries again after 1 second, then 2, 4 and so on up to
every 30 seconds, for as long as it runs. When the server said it is
restarting, it waits as long as the server said first. Once back it says
"Reconnected.", and you are in your channels again.

While it is down, talking and anything else that needs the server fails
with "Not connected. Reconnecting.". A message written
meanwhile is not sent later: write it again once reconnected.

It can take up to 20 seconds to notice a connection that died without a
word, such as a cable pulled out.

It does not try again when the server refuses the login (see the next
section), or uses a different protocol version: then the session ends
and says why.

### The session ends and the app says the login is no longer valid

The password was changed, this device was logged out from another one or
from the web page, or the account was disabled or deleted. Log in again
with your password. If the account was disabled, ask the server's admins.

## Logging in on Linux

### It asks for the password every time

The terminal clients save the login in the Secret Service keyring when one
is running, or else in a file only you can read under
`~/.local/share/heimdall/tokens/`. The desktop app on Linux needs a
Secret Service keyring (GNOME Keyring, KWallet) to stay logged in. Check
one is running in your session, and that you did not use `--no-remember`.

### "This device is not linked to your account yet"

This computer does not have the account's keys. Link it from another
device, recover with your recovery key, or start over; see
[on a new device](logging-in.md#on-a-new-device). When Heimdall runs in the
background, do that in the program running it: stop the background
Heimdall, then run `heimdall-cli` on its own.

## The terminal client and the background service

### "Heimdall is not running here"

A one-shot command found no Heimdall to control. Start one: `heimdall-cli
daemon`, `systemctl --user start heimdall.service`, or `heimdall-cli` on
its own to log in.

### "That can only be done in the program running Heimdall"

Linking devices, new keys, recovery, changing the password and logging
out devices are not done through the control socket or one-shot commands.
Stop the background Heimdall and run `heimdall-cli` on its own:

```sh
systemctl --user stop heimdall.socket heimdall.service
heimdall-cli
```

### The service does not restart

`heimdall-cli daemon` ends with exit status 3 when starting it again would
not help: it has no login, the login is no longer valid, the account was
refused (disabled or awaiting approval), or another Heimdall already runs. systemd then leaves it
stopped. Log in with `heimdall-cli login`, and the next use of the socket
starts it again. `journalctl --user -u heimdall` says why it stopped.

### Heimdall starts again after I stop it

The socket starts it whenever a program uses it. Stop the socket as well:

```sh
systemctl --user stop heimdall.socket heimdall.service
```

### It stops when I log out

User services stop when you log out, unless lingering is on for your user:
`loginctl enable-linger`.

## Sound

### No sound in a terminal client on Linux

- Install OpenAL Soft (`openal` on Arch, `libopenal1` on Debian and
  Ubuntu), which reaches PipeWire, PulseAudio, ALSA or OSS.
- Choose the sound system with `--audio-driver pipewire` (or `pulse`,
  `alsa`, `oss`), or `HEIMDALL_AUDIO_DRIVER`.
- `HEIMDALL_AUDIO=alsa` skips OpenAL and uses ALSA directly.
- A user service starts after PipeWire when it can; if sound fails under
  systemd but works in a terminal, check your sound server runs as your
  user.

### A sound pack's sound does not play

The file must be named after the sound, be WAV, OGG Vorbis, FLAC or MP3,
and be under 16 MB. The app names any file it could not load. See
[sounds](sounds.md).

## Speech on Windows

The desktop app speaks through your screen reader with
`nvdaControllerClient64.dll` and `SAAPI64.dll`, which must be beside
`heimdall.exe`. The installer and the portable copy include them; a copy
you built has them in `target\release`.

## Files from an earlier version

When an update changes the layout of the key store or the history file,
Heimdall first saves a copy of it beside it, in the `keys` folder of the
data folder. The copy is named like the file (your address, then `.db`
for the keys or `.db.history` for the history) with `.before-` and a
number at the end. Only the newest copy of each is kept, encrypted like
the file itself. If the update goes wrong, close Heimdall, put each copy
in the place of its file (remove the ending), and start the version you
had before. Logging out deletes the copies with the files.

The key and history files are encrypted with SQLCipher. Files made by an
earlier version from before that cannot be opened: delete the
account's `.db` files in the `keys` folder of the data folder, then log in
and link the device again. Heimdall is very experimental, and an update
can also ask you to log in or link devices again for other reasons; the
changelog says when.

## Links do not open the app

- A portable copy writes nothing to the registry, so `heimdall://` links
  do not open it: paste them into the app instead.
- On Linux, the desktop app registers itself for links when it first runs;
  the Arch package's menu entry does it too. Run the app once.
- Login links work once, within ten minutes. Get a new one on the account
  web page.
