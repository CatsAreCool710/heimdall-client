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
never holds keys, passwords, audio or what was said. At the detailed level
it does name conversations and contacts, so it stays on your computer
unless you send it to someone; read it before you do.

There are three levels:

| Level | What it holds |
|-------|---------------|
| Off | Nothing. |
| Normal (the default) | Connections, problems and warnings. |
| Detailed | Also every talk turn, room and key change: for bug reports. |

- In the terminal clients, `log off`, `log normal` or `log detailed`
  changes it at once, and it is kept for next time.
- In the desktop app it is in the settings (see the settings guide, to
  come).
- The `HEIMDALL_LOG` environment variable, a filter such as `debug`, wins
  over both, for that run.

`heimdall-cli daemon` also prints what happens; under systemd, follow it
with `journalctl --user -u heimdall -f`.

## Finding the server

### "Could not find the Heimdall server for example.org"

The app could not read `https://example.org/.well-known/heimdall`. Check
the address is typed in full, and that the server's operator has set up
discovery. For a test server, give the server yourself; see
[your address and the server](logging-in.md#your-address-and-the-server).

### "the server gives an unencrypted address ..., so the app will not connect"

The server's discovery document points at a plain `ws://` address on
something other than this computer or the local network. The app refuses,
so your password never goes in the clear. The server's operator needs to
fix the server's `websocket_url`.

### "the server speaks protocol version N, and this app speaks version M"

Heimdall is unreleased, and its protocol still changes. Update the app,
or ask the server's operator to update the server, so both match.

## Connecting

### It always uses the WebSocket, not QUIC

The log says which it connected over. QUIC needs UDP to get through to the
server's QUIC port (7373 by default); a firewall on your network, or the
server's, may block it. The WebSocket works without it; only lost audio is
handled less well.

### The session ends and the app says the login is no longer good

The password was changed, this device was logged out from another one or
from the web page, or the account was disabled or deleted. Log in again
with your password. If the account was disabled, ask the server's admins.

## Logging in on Linux

### It asks for the password every time

The terminal clients keep the login in the Secret Service keyring when one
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

A one-shot command found no Heimdall to work. Start one: `heimdall-cli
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
not help: it has no login, the login is no longer good, the account was
turned away, or another Heimdall already runs. systemd then leaves it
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
- Login links work once, within ten minutes. Make a new one on the account
  web page.
