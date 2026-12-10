# Heimdall client

The apps for Heimdall, a privacy-first push-to-talk app: channels and
contacts, live voice with talk tones, end-to-end encrypted, on a server you
can host yourself that cannot hear what is said. Early version.

## Layout

- `crates/heimdall-core`: what every client shares: the engine
  (connections, encryption, talk turns, moderation), audio, saved logins
  and the diagnostic log. Front ends send it commands and show or speak its
  events.
- `crates/heimdall-gui`: the desktop app, made with native controls
  (wxWidgets through wxDragon) so screen readers work with it out of the
  box. The program is called `heimdall`.
- `crates/heimdall-cli`: the terminal client for Linux, `heimdall-cli`.
- `scripts/`: building on Windows, installing build dependencies on Linux,
  running the tests.
- `packaging/`: the Arch package and the Linux menu entry.
- `protocol/`: the wire protocol and encryption shared with the server, a
  git submodule (the heimdall-protocol repository). How the encryption
  works is in `protocol/docs/encryption.md`, what the server can and cannot
  see in `protocol/docs/privacy.md`.

Clone with the submodule:

```
git clone --recursive <url>
```

or, in a clone made without it, `git submodule update --init`.

## Building on Windows

Needs Rust (`winget install Rustlang.Rustup`), Visual Studio 2022 or newer
or its Build Tools with "Desktop development with C++" (which brings CMake
and Ninja), and LLVM (`winget install LLVM.LLVM`). Then:

```
scripts\build-windows.ps1
```

It finds the tools, says which are missing and how to install them, and
builds `target\release\heimdall.exe`. `-Debug` builds faster but runs
slower; `-Run` starts the app afterwards. The first build compiles
wxWidgets and takes a while. Keep `nvdaControllerClient64.dll` and
`SAAPI64.dll` next to the program: they let it speak through NVDA and
other screen readers.

### Installer and portable copy

With [NSIS](https://nsis.sourceforge.io) 3 installed
(`winget install NSIS.NSIS`):

```
scripts\package-windows.ps1
```

builds the release app and writes two downloads to `dist\` (CI builds
them too, as the `heimdall-windows` artifact):

- `heimdall-<version>-windows-setup.exe` installs for the current user,
  without administrator rights, into `%LOCALAPPDATA%\Programs\Heimdall`,
  with a Start menu shortcut and an entry in Installed apps. Settings, keys
  and logs go in `%APPDATA%\Heimdall`; a saved login goes in the Windows
  Credential Manager. Uninstalling keeps them.
- `heimdall-<version>-windows-portable.zip` holds a `Heimdall` folder to
  run from anywhere, a USB stick say. Its `portable.txt` file makes it
  keep everything, the saved login included, in a `data` folder beside the
  program, and write nothing to the registry, so `heimdall://` login links
  do not open it. It runs alongside an installed copy, or another
  portable one, without the two getting in each other's way. Delete
  `portable.txt` and it behaves like an installed copy.

Both include the licences of the screen reader DLLs they ship, in a
`licenses` folder: NVDA's controller client (LGPL 2.1) and Tolk (LGPL 3).

## Building on Linux

`scripts/install-deps.sh` installs what the build needs (GTK 3, ALSA,
Speech Dispatcher, OpenSSL, OpenGL, clang, cmake, ninja, pkg-config) with
pacman, apt, dnf or zypper. Then:

```
cargo build --release -p heimdall-gui
```

The program is `target/release/heimdall`. For the terminal client,
`cargo build --release -p heimdall-cli` makes `target/release/heimdall-cli`;
it needs only ALSA and OpenSSL of those.

On Arch, make a package instead: `cd packaging/arch && makepkg -si`. It
installs `heimdall` with a menu entry that also opens `heimdall://` login
links.

## The terminal client

`heimdall-cli` is Heimdall for a Linux console or terminal, in the spirit
of barnard. It prints every announcement as a plain line, so Speakup,
Fenrir or Orca read it as it comes, and takes commands on one input line.

```
heimdall-cli kim@example.org
heimdall-cli --server 127.0.0.1:7373 kim@heimdall.test
heimdall-cli 'heimdall://login?...'
heimdall-cli --browser kim@example.org
```

It asks for the password, then stays logged in through the system
keyring unless `--no-remember` is given (with no keyring, as on a plain
console, it says so and asks for the password next time).

With `--browser` it never sees the password: it prints a web address to
open in any browser, on a phone if you like. Log in there and allow the
app; the page shows a code to type back. The app then shows on your
account page, where you can log it out. With `--no-remember` too, it gives
its login back when you quit.

- **F1**, or Enter on an empty line, starts talking to the chosen
  conversation; press again to stop. **F10** or Control+D quits.
- `list` numbers the conversations; `go NAME` or `go NUMBER` chooses one
  (a name can be shortened). It starts on Echo.
- Everyday commands stand alone: `msg TEXT` writes to the chosen
  conversation, `msg NAME: TEXT` to another (incoming messages print as
  lines); `nudge [NAME]`; `play [NAME]`, `play again`, `play stop`,
  `missed`; `solo [NAME]`; `status away [message]`.
- The rest come in groups, each acting on the chosen conversation unless
  you name one:
  - `channel` (or `ch`): `create NAME`, `create private NAME`, `join NAME`
    or a link, `leave`, `who`, `info`, `share` (a link to give out),
    `invite NAME`, `invitations` (`join N`, `decline N`, `auto on` or
    `off`), and for admins `ban NAME`, `private`, `public`, `welcome
    TEXT` and more. End with `in CHANNEL` for another channel.
  - `contact`: `add ADDRESS`, `remove`, `words`, `verify`, `unverify`,
    `accept`.
  - `history [NAME]`, `history clear`, `history keep DAYS HOURS`.
  - `account`: `link CODE`, `recovery`, `recover WORDS`, `startover`,
    `changekeys`, `login`, `logout`.
  - `server` for server admins: `signups`, `approve`, `announce`, `motd`
    and more.
  - `sounds`.
- `help` lists them all.

## Using it

Log in with your address (`kim@example.org`) and password. The app finds
the server from the address. The Server box is only for when it cannot, such
as a test server: it takes a host, `host:port`, or a full `ws://` or `wss://`
URL. A host on its own is reached over TLS (`wss://`), so the password
never goes in the clear; only a server on this computer or the local
network (`localhost`, a name ending in `.localhost` or `.test`, or a private
IP address) gets plain `ws://` on port 7373. Type `ws://` yourself for any
other server without TLS. The address is still typed in full:
this computer keeps its keys for the account under it, and the app ends
the session if the server logs it in as anyone else.

The app connects over QUIC (UDP) when the server offers it, and over the
WebSocket when UDP is blocked; the log says which. Over QUIC a lost bit of
audio is skipped rather than stalling the rest.

With "Stay logged in on this computer" ticked, the server gives the app a
device token, kept in the system's credential store (Windows Credential
Manager, or the Secret Service on Linux), and the app logs in by itself
next time. Closing the window keeps it; File, Log out revokes it. You can
also log out any device from your account page.

You can skip typing altogether: on the account web page, "Make a login link"
gives a `heimdall://` link that opens the app logged in. The app registers
itself for these links when it first runs (per user, no admin rights
needed). If the app is already running, the link goes to it. Since any web
page can open such a link, the app always asks first, naming the address
and the server's host, and says so if the link would replace the login
this computer stays logged in with or end the current one. Links that would
connect without encryption (`ws://`) to anything but this computer are
refused.

Admins get an Admin menu: sign-up requests, who may sign up, accounts,
announcements to everyone, the message of the day, and a shortcut to the
admin page.

This computer keeps its own history of each conversation, sealed with a
key only it has, next to its encryption keys; logging out for good deletes
it.

The window lists your conversations: channels first, then contacts, with
Echo, the test contact, always there. Talk to Echo and it plays back what you
said.

- Hold the backtick key (`` ` ``, left of 1) to talk to the selected
  conversation; let go to stop. Ctrl+T starts and stops talking instead.
  Options, Talk key picks another key: press it in the dialog. Keys the
  screen reader or moving around needs (Insert, Caps Lock, Tab, Enter,
  Space, the arrows, Home, End, Page Up, Page Down, letters and digits, F1,
  F10) are turned down. Talking stops by itself, and says so, when the
  window loses focus (another window, minimising, a dialog opening), and a
  held talk key's turn stops when a menu opens.
- Ctrl+E selects Echo. Ctrl+N new channel (public or invite-only),
  Ctrl+Shift+A add a channel, Ctrl+K add a contact, Ctrl+D remove, Ctrl+W
  who is online. Ctrl+Shift+I invites a contact to the selected channel.
- Ctrl+Shift+V shows the safety words for the selected contact, to verify
  them. Ctrl+Shift+L links a new device with the code it shows.
- Ctrl+1, Ctrl+2 and Ctrl+3 set your status to available, away or busy;
  Ctrl+Shift+M sets a status message.
- Ctrl+Shift+S turns spoken announcements on or off. They go through your
  screen reader (NVDA, JAWS and others, via Tolk) and are on by default when
  one is running. Everything announced also lands in the activity log.
- Ctrl+Shift+O turns solo on or off: only the selected conversation is
  heard, and only its messages are read out.
- Ctrl+M writes a message to the selected conversation. Incoming messages
  play a sound and are read out ("Kim in General: on my way"); the
  conversation list counts unread messages and missed turns. Options, Read
  messages out turns reading off; Ctrl+Shift+R reads the newest.
- Ctrl+G nudges the selected contact, or the selected channel for its
  admins.
- The history list, below the conversations, shows what this computer
  kept of the selected one: messages, and turns heard, sent or missed.
  Enter plays a turn or replies to a message, Escape stops playing, and
  the Applications key or Shift+F10 opens its menu (copy, mark unheard,
  delete from this computer, delete for everyone, clear).
  Deleting for everyone sends a signed note: other devices delete their
  copy only if it comes from the sender or carries a channel admin's
  signature, never on the server's word alone.
- Ctrl+P plays the missed turns of the selected conversation one after
  another, downloading them from the server; live talk comes first.
  Ctrl+Shift+P plays the last one again; Ctrl+Shift+X stops playing.
- Conversations, How long the server keeps history sets it for a contact
  (the shorter of your two choices counts); Clear history deletes what this
  computer kept.
- Options, Sounds chooses a sound pack, plays every sound in turn, or makes
  a new pack from the built-in sounds (see Sounds below).
- The Channel menu: Ctrl+I says a channel's admins and rules. Its admins
  can set the longest turn, kick, ban, make others admins, choose which
  servers' accounts may join, how long its history is kept, and its
  welcome message. An admin who talks while someone else is
  talking takes the floor.
- Invite-only channels: only people with an invitation or a link can
  join, and the server does not know their names. Channel, Copy invite
  link copies a link to share; pasting one in Add channel joins it.
  Admins can make a channel invite-only or public; members move to a new
  key either way. Banning someone from an invite-only channel moves it to
  a new key too, so the old key and old links stop working.
- Invitations never add a channel by themselves: they wait in Lists,
  Invitations (Ctrl+Shift+J) to be joined or declined. Options, "Join
  invitations from verified contacts at once" skips that for contacts you
  verified.
- Welcome messages are sealed for members in every channel; you hear one
  when you first join, and Channel info reads it again.
- F1 lists the keys. Ctrl+L logs out, Ctrl+Q quits.

Your address, and the server if you gave one, are remembered for next time.

## Sounds

Every sound the apps play can be changed. A sound pack is a folder in the
`sounds` folder of the app's data folder (`%APPDATA%\Heimdall\sounds` on
Windows, `~/.local/share/heimdall/sounds` on Linux, `data\sounds` in a
portable copy), with one file per sound, named after it. WAV, OGG Vorbis,
FLAC and MP3 work; up to three seconds of each is played. A sound the pack
has no file for plays the built-in one, so a pack can change only a few.

The easiest start is Options, Sounds, "Make a new pack from the built-in
sounds" (in the terminal client: `sounds new NAME`): it writes the built-in
sounds out as WAV files, with a README listing them, and opens the folder.
Replace the files you want, then choose the pack again to reload it. To
share a pack, zip its folder; to install one, unzip it into `sounds`.

| File | Plays when |
|------|------------|
| `granted` | You can talk |
| `own_end` | You stop talking |
| `busy` | You cannot talk: someone else is, or it was refused |
| `cut_off` | Your turn is ended for you: time limit, admin or room |
| `time_warning` | Five seconds of your turn are left |
| `incoming_start` | Someone starts talking |
| `incoming_end` | Someone stops talking |
| `connected` | Logged in |
| `connection_lost` | The connection is lost or the session ends |
| `contact_online` | A contact comes online |
| `contact_offline` | A contact goes offline |
| `invitation` | Someone adds you as a contact or makes you an admin |
| `keys_changed` | A contact's keys changed |

## Tests

```
scripts/test.sh        (or scripts\test.ps1 on Windows)
```

The engine tests run the client engine against a real server with a fake
microphone and speaker; they check, among other things, that what crosses
the wire is not the audio. They start the server program from the
heimdall-server repository, so the script builds it there first; clone it
next to this one, or set `HEIMDALL_SERVER` to a server program.

## Contributing

See `CONTRIBUTING.md`: setting up (`scripts/setup-dev.sh`), the `dev` and
`main` branches, commit messages, the checks that run before each push and
in CI, versions, the changelog and releases.
