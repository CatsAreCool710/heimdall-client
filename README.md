# Heimdall client

The apps for Heimdall, a privacy-first push-to-talk app: channels and
contacts, live voice with talk tones, end-to-end encrypted, on a server you
can host yourself that cannot hear what is said.

## Very experimental

Heimdall is very experimental. It has not been released, its encryption
and login code have not had an independent security audit, and its
protocol, database and saved files still change in ways that break what
came before: an update can mean setting passwords again, linking devices
again and losing local history. Don't rely on it yet to keep anything
private or to reach anyone when it matters. It's written with AI help; see
[How Heimdall is made](#how-heimdall-is-made).

## Layout

- `crates/heimdall-core`: what every client shares: the engine
  (connections, encryption, talk turns, moderation), audio, saved logins
  and the diagnostic log. Front ends send it commands and show or speak its
  events.
- `crates/heimdall-gui`: the desktop app, made with native controls
  (wxWidgets through wxDragon) so screen readers work with it out of the
  box. The program is called `heimdall`.
- `crates/heimdall-cli`: the terminal client for Linux, `heimdall-cli`.
- `crates/heimdall-tui`: the full-screen terminal app for Linux,
  `heimdall-tui`.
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

The app keeps each account's keys and history in two database files
encrypted with SQLCipher, with their key in the Windows Credential Manager
(a portable copy keeps the key in a file in its `data` folder instead).
Building it compiles OpenSSL for SQLCipher, which needs Strawberry Perl
(`winget install StrawberryPerl.StrawberryPerl`) and NASM (`winget install
NASM.NASM`). Git Bash's own Perl cannot build OpenSSL: point the build at
Strawberry's with `OPENSSL_SRC_PERL=C:/Strawberry/perl/bin/perl.exe`, and
put NASM on `PATH`. Files made by an earlier version cannot be opened:
delete the account's `.db` files in the `keys` folder and link the device
again.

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
  run from anywhere, a USB stick say. Its `data` folder, beside the
  program, is what makes it portable: it keeps everything there, the saved
  login included, and writes nothing to the registry, so `heimdall://`
  links do not open it. Keep the folder private: anyone who copies it can
  use your account. It runs alongside an installed copy, or another
  portable one, without the two getting in each other's way. Any copy of
  the program with a `data` folder next to it is portable; remove or
  rename the folder and it behaves like an installed copy.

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
`cargo build --release -p heimdall-cli` makes `target/release/heimdall-cli`
and `-p heimdall-tui` makes `target/release/heimdall-tui`; they need only
ALSA and OpenSSL of those, and no desktop at all.

The terminal clients and the Linux desktop app play and record sound
through OpenAL Soft when it is installed (`openal` on Arch, `libopenal1`
on Debian and Ubuntu), as barnard does: it reaches PipeWire, PulseAudio,
ALSA or OSS, in a text console as well as on a desktop. Without it they use
ALSA directly. `--audio-driver pipewire` (or `pulse`, `alsa`, `oss`, or the
`HEIMDALL_AUDIO_DRIVER` variable) chooses the sound system;
`HEIMDALL_AUDIO=alsa` skips OpenAL.

On Arch, make packages instead. `cd packaging/arch/cli && makepkg -si`
builds and installs only the terminal clients (`heimdall-cli`: the line
client, the terminal UI and the systemd user units), with no desktop build.
`cd packaging/arch/desktop && makepkg -si` builds both and installs
`heimdall-desktop` (the app, with a menu entry that opens `heimdall://`
login links) and `heimdall-cli`; for the app alone, install just its
package file with `pacman -U heimdall-desktop-*.pkg.tar.zst`. The user
units are installed but not enabled: see "In the background" below.

## The terminal client

`heimdall-cli` is Heimdall for a Linux console or terminal, in the spirit
of barnard. It prints every announcement as a plain line, so Speakup,
Fenrir or Orca read it as it comes, and takes commands on one input line.

```
heimdall-cli login kim@example.org
heimdall-cli --server 127.0.0.1:7373 login kim@heimdall.test
heimdall-cli login --link
heimdall-cli --browser login kim@example.org
heimdall-cli account signup kim@example.org
heimdall-cli account signup --invite
heimdall-cli
```

`heimdall-cli login` asks for the password, then stays logged in unless
`--no-remember` is given: in the system keyring, or where there is none,
as on a server or a plain console, in a file only you can read
(`~/.local/share/heimdall/tokens`). `heimdall-cli` on its own, or with
just your address, logs in with that kept login from then on. A login
link from the account page works like a password, so it is never taken
on the command line, where the shell's history keeps it: `heimdall-cli
login --link` asks you to paste it, and does not show it.

`heimdall-cli login` always logs in itself, even when Heimdall already
runs in the background. If it does, the login is kept for it and
`heimdall-cli login` ends; restart the background Heimdall if it was
logged in before (`systemctl --user restart heimdall.service`). Otherwise
it stays as the interactive client.

With `--browser` it never sees the password: it prints a web address and
a short code (OAuth device authorization, RFC 8628). Open the address in
any browser, on a phone if you like, log in there with your password or a
passkey, and type the code; `heimdall-cli` logs in by itself once you
approve it. The code works for 15 minutes; Control+C gives up. The app
then shows on your account page, where you can log it out. With
`--no-remember` too, it gives its login back when you quit. A server whose
web pages are off says so, and you log in with the password instead.

Passwords never leave the app: logging in, signing up and changing the
password use OPAQUE (RFC 9807), so the server keeps only a record it
cannot guess passwords from, and learns nothing it could log in with.
If your account has a second factor on, logging in with the password
then asks for a code: the 6-digit code from your authenticator app, or a
backup code. With passkeys only, use a backup code or `--browser`.

`heimdall-cli account signup [ADDRESS]` makes a new account, then logs in
and keeps the login as `heimdall-cli login` does. It asks for the address
if not given, the password twice (not shown), and a note for the server's
admins, for servers where they approve new accounts. If the account must
wait for approval, it says so and ends; log in with `heimdall-cli login`
once it is approved. With `--invite` it first asks for an invitation from
the server, its code or link, without showing it: an invitation works
like a password, so it is never taken on the command line. An invitation
link also says which server it is for, so a bare name will do for the
address.

Wherever `heimdall-cli` asks for your address, you may paste a Heimdall
link instead. A login link logs in as its account, once you say yes to
what it names; an invitation link starts a sign-up with it; a channel link
is kept and the channel added once you are logged in. A login link or
invitation shows as stars while it is on the line, and is never kept in
the input line's history. `heimdall-cli login --link` takes any of the
three, pasted where it is not shown.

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
    `changekeys`, `login`, `logout`; `password` asks for the current and
    the new password (twice), unseen, and logs out your other devices;
    `devices` numbers the devices that stay logged in as you, and
    `forget-device N` logs out number N, after asking; `paste` asks for a
    Heimdall link, unseen: a channel link adds the channel, and a login
    link or invitation says what it is for. Second factors: `security`
    shows what is on; `totp on` shows a secret (as text and an
    `otpauth://` link) to add to an authenticator app, `totp confirm
    CODE` turns it on with a code the app shows (backup codes are shown
    then, once), `totp off CODE` turns it off; `backup-codes CODE` makes
    new backup codes; `passkeys` lists passkeys and `passkey remove N`
    removes one (they are added on the account web page); `code CODE`
    answers a login that asks for one; `approve CODE` logs in a browser
    whose "log in with the app" page shows that code.
  - `server invite create [PEOPLE] [DAYS]` makes an invitation that lets
    someone sign up even when sign-ups are closed, and shows its link and
    code this once; `server invite list` and `server invite revoke ID`.
    Members may make them for one person each if the server allows it.
  - `server` for server admins: `signups`, `approve`, `announce`, `motd`
    and more.
  - `sounds`.
- `help` lists them all.

### One-shot commands

Any of those commands can follow the program's name instead. It then
works the Heimdall already running here (the daemon below, the terminal
UI, another `heimdall-cli` or the desktop app), prints what comes of it
(and nothing else going on meanwhile) and ends, with exit status 1 if it
could not: Heimdall is not running or not connected, the command was
wrong, `talk` did not get the floor, or the command is one only the
program running Heimdall may do. A refusal the server gives in words is
printed, but does not yet change the exit status.

```
heimdall-cli talk Lobby
heimdall-cli stop
heimdall-cli msg Sam: running late
heimdall-cli status away at lunch
heimdall-cli --yes contact remove sam@example.org
```

Options go before the command, as `--yes`, which answers yes to a
command's question. Recovery words, login links and invitations are never
taken as one-shot commands, where the shell's history and other programs
would see them. `account devices` and `server invite` work as one-shot
commands; changing the password and logging out a device are only done in
the program running Heimdall; `account paste` asks for the link unseen. Started with no command while Heimdall already runs, `heimdall-cli`
is interactive and works that one too, with no login of its own; it opens
its input line once that Heimdall says it is connected, and throws away
what was typed before, so a password typed for a prompt that never came
goes nowhere.

### In the background

`heimdall-cli daemon` runs Heimdall with no terminal or desktop: it logs in
with the saved login (log in once with `heimdall-cli login` first, or it
asks for the password if it has a terminal), serves the control socket,
prints what happens, and connects again if the connection drops or the
server turns it away for now (too many attempts, a server error). Control+C
or SIGTERM stops it. It ends with exit status 3, and tells the program
that started it through the socket why, when starting it again would not
help: it has no login, the login is no longer good (it is then
forgotten), the server turned the account away (disabled, or waiting for
approval), or another Heimdall already runs.

`crates/heimdall-cli/systemd` has a systemd user service and socket for
it; the Arch packages install them. Otherwise copy both to
`~/.config/systemd/user/`. Then:

```
systemctl --user daemon-reload
systemctl --user enable --now heimdall.socket
```

Heimdall then starts the first time anything uses the socket. Enable
`heimdall.service` as well to start it when you log in. The service is
not restarted after exit status 3: log in with `heimdall-cli login`, and
the next use of the socket starts it again. To stop Heimdall and keep it
stopped, stop the socket too, or the next program to use the socket starts
it again:

```
systemctl --user stop heimdall.socket heimdall.service
```
 To keep it running
while you are not logged in, turn on lingering for your user yourself
with `loginctl enable-linger`. If `heimdall-cli` is not in `/usr/bin` or
`/usr/local/bin`, change `ExecStart` in `heimdall.service` to its full
path.

## Terminal UI

`heimdall-tui` is a full-screen terminal app for Linux, for a console, a
terminal, a Raspberry Pi or SSH; it needs no desktop. Build it with
`cargo build --release -p heimdall-tui`.

```
heimdall-tui kim@example.org
heimdall-tui --server 127.0.0.1:7373 --address kim@heimdall.test
heimdall-tui --plain
```

Started without an address while another Heimdall program already runs
on this computer (the desktop app, the line client, `heimdall-cli
daemon`), it works that one through the control socket and skips logging
in; that program keeps the login. Otherwise, or given an address, it shows
a login screen (address and password, or the saved login), runs Heimdall
itself and, once logged in, serves the control socket for other programs
(until it logs out). If the session ends, it says why; `account login`
connects again. A saved login that cannot get through (the server cannot
be reached, too many attempts) is tried again by itself, waiting longer
each time; Enter on the address tries it at once.

On the login screen:

- A Heimdall link may be pasted at the address. A login link names its
  account and server, and Enter logs in with it (Escape leaves it); an
  invitation link opens the sign-up with the invitation filled in; a
  channel link is kept, and the channel added once you are logged in. A
  login link or invitation at the address shows as stars.
- **F2** signs up for a new account: the address (a bare name will do
  with an invitation link), the password twice, an invitation's code or
  link if you have one, and a note for the server's admins. Enter goes on
  line by line and signs up on the last. The passwords and the invitation
  show as stars. If the account must wait for an admin's approval, it
  says so and goes back to logging in. F2 again or Escape goes back.
- **F3** logs in with your browser instead of the password, as the
  address typed: it shows a web address and a short code. Open the
  address on this or any other device (with a desktop, `DISPLAY` or
  `WAYLAND_DISPLAY` set, the browser opens too), log in there with your
  password or a passkey, and type the code; the app logs in once you
  approve it. A server whose web pages are off says so. Escape gives up.
- An account with a second factor asks for a code after the password, on
  the command line (not shown): the authenticator app's code or a backup
  code. Escape gives up the login.

In the command line, `account password` and `account paste` ask on the
command line itself, which shows stars until they are answered (Escape
leaves them); a login link or invitation typed or pasted there shows as
stars too, and is never brought back by Up.

The screen, top to bottom, one full-width pane above another and no
borders: a status line (connected or not, your status, talking or not,
invitations and missed turns waiting), the conversation list, the chosen
conversation's history, the activity log (everything said, newest last)
and the command line, which takes the same commands as `heimdall-cli`. The
terminal's cursor sits on the focused row, so screen readers follow it, and
the selected row starts with `> ` as well as being shown in reverse.
`--plain` leaves out reverse and bold text. The screen is only redrawn when
a key or an event comes.

- **Tab** and **Shift+Tab** move between the list, the history, the
  activity log and the command line; arrows, Home, End, Page Up and Page
  Down move in a list.
- **Enter** on a conversation chooses it; on a voice turn in the history
  plays it; on a message starts a reply.
- **F1** or **Control+T** starts talking to the chosen conversation, and
  stops on the next press (terminals do not report a key being let go).
- **F2** goes to the command line, **Escape** stops playback, **F12** (or
  `help`) shows the keys and commands in a pane to scroll through, and
  **F10**, **Control+Q** or **Control+C** quits.
- `--audio-driver pipewire|pulse|alsa|oss` chooses the sound system.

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

The app opens every kind of `heimdall://` link, from the system or pasted:
into the Address box, into Create a new account, or with File, Paste a
link (Ctrl+Shift+K), which reads the clipboard. A pasted link is taken out
of the box at once and never shown or logged, as login links and
invitations work like passwords.

- A login link logs in, after the same question as above.
- A server invitation (`heimdall://invite?...`) opens Create a new account
  with the server and the code filled in. While you are logged in, the app
  says the invitation is for a new account and offers to log out to make
  one.
- A channel link adds the channel. Before you are logged in, it is kept
  and added once you are; one the system opens is added only after asking.

Your password never leaves the app: logging in, signing up and changing
it use OPAQUE (RFC 9807), so the server keeps only a record it cannot
guess passwords from. If your account has a second factor on, the app
asks for a code after the password: the 6-digit code from your
authenticator app, or a backup code. Cancel gives up the login.

Log in with your browser, on the login page, logs in through the server's
web page instead of typing the password into the app, with your password
or a passkey there. Type your address, choose it, then one of two ways:

- In the browser on this computer: the server's page opens; log in and
  allow Heimdall, and the browser comes back to the app by itself (to a
  one-off address on this computer, `http://127.0.0.1:PORT`, as RFC 8252
  describes). The page's address is there to copy if the browser did not
  open.
- Show a code to approve on another device: the app shows a web address
  and a short code. Open the address on your phone, say, log in, and type
  the code; the app logs in once you approve it. The code works for 15
  minutes.

A server with its web pages off says it does not offer this; log in with
your password there.

Create a new account, on the login page, asks for the address you want, a
password typed twice (checked before anything is sent), an invitation code
or link if you have one, and a note for the server's admins. With an
invitation link the name alone will do: its domain completes the address.
Then one of three things happens: you are logged in; the account waits for
an admin to approve it, and the app says so; or the server says why not
(sign-ups closed, the name taken, the password too short, the invitation
used up), and the dialog opens again at the box concerned.

Once logged in, the File menu also has:

- Change password: the current one, then the new one twice, all hidden.
  This device stays logged in (its saved login is replaced); your other
  devices and browsers are logged out.
- Login security: what is on (authenticator app, passkeys, backup codes
  left). Set up an authenticator app shows the secret as text, with a Copy
  button, and the `otpauth://` link; type a code the app shows to turn it
  on, and the backup codes are shown once, to copy and keep. Turn it off,
  or make new backup codes, with a code from the app or a backup code.
  Passkeys are listed, to remove one; Add a passkey opens your account
  page, where browsers make them. Approve a browser's login logs in a
  browser whose "log in with the app" page shows a code.
- Devices: the devices and browsers that stay logged in as you, this one
  marked. Forget device logs the selected one out, after asking; it is not
  offered for this device, which File, Log out is for.
- Invite someone to this server: makes an invitation that lets someone
  create an account, even when sign-ups are closed. Admins may say how many
  people and for how many days; others make one for one person, if the
  server allows it, and hear why not if it does not. The link and the code
  are shown once, each in a read-only box with a Copy button. The
  invitations still waiting are listed below, to withdraw one.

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
  them: two rows of twelve words, one for each of you, which you both see
  in the same order. Ctrl+Shift+L links a new device with the code it shows.
  Ctrl+Shift+K opens the Heimdall link on the clipboard.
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
  copy only if it comes from the sender or from one of the channel's
  admins, never on the server's word alone.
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
  talking takes the floor. Admins act under their own account's keys:
  there is no channel password or shared key, and an admin who is taken
  off can do nothing more.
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

## Scripting and the control socket

While you are logged in, the app serves a control socket: a local
connection that scripts and other programs of yours use to work it. They
can press and release talk, send messages and follow everything the app
hears, such as a foot pedal script or a status light. Only your own user
account can open it.

- On Windows it is the named pipe `\\.\pipe\heimdall-control-SID`,
  where SID is your account's security id, such as `S-1-5-21-...`
  (`whoami /user` shows it). Only your account can open it, and Heimdall
  checks that whoever serves it runs as you before sending anything.
  There is no background service on Windows: the socket is there only
  while the desktop app runs and is logged in.
- On Linux it is `$XDG_RUNTIME_DIR/heimdall/control.sock`, readable and
  writable by you only.
- `HEIMDALL_SOCKET` set to another pipe name or path moves it.

Each line is one JSON value: a command from your program, or an event
from Heimdall. As soon as you connect, Heimdall sends the current state
(who you are, your lists, your status, waiting invitations, whether you
are talking), then every event as it happens, such as
`{"Talking":{"on":true,"to":{"kind":"channel","name":"Lobby"},"scripted":true}}`
or `{"Say":"kim@example.org talking in Lobby."}`. In `Talking`, `to` is
the conversation of the turn and `scripted` says a program connected to the
socket asked for it rather than the app. The commands are the ones the app
itself sends:

```
{"TalkStart":{"kind":"channel","name":"Lobby"}}
{"TalkStart":{"kind":"contact","name":"kim@example.org"}}
"TalkStop"
{"SendMessage":{"to":{"kind":"channel","name":"Lobby"},"text":"Back in five."}}
```

Everyday commands are taken: talking, messages, nudges, history and
playing, status, lists, invitations, links, solo, moderation and server
administration. Linking a device, new keys, recovery and logging out are
not: they are done in the program running Heimdall, which alone shows the
codes and recovery words they involve. A refused command gets
`{"Say":"That can only be done in the program running Heimdall."}` back.

A turn a script starts shows in the app too, and the app says so; Ctrl+T
stops it, and so does turning scripting off. This PowerShell script talks
in Lobby for three seconds, then lets go:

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

On Linux, `heimdall-cli talk Lobby` and `heimdall-cli stop` do the same
from a shell, through whichever Heimdall serves the socket: the desktop
app, the terminal UI, the line client or `heimdall-cli daemon`.

Options, "Let scripts and other programs control Heimdall" turns the
socket off (it is on unless you turn it off). Only one program serves it
at a time: if another Heimdall already does, this app says so once and
scripts reach that one.

## Tests

```
scripts/test.sh        (or scripts\test.ps1 on Windows)
```

The engine tests run the client engine against a real server with a fake
microphone and speaker; they check, among other things, that what crosses
the wire is not the audio. They start the server program from the
heimdall-server repository, so the script builds it there first; clone it
next to this one, or set `HEIMDALL_SERVER` to a server program.

## How Heimdall is made

Much of Heimdall's code and documentation is written with AI coding tools,
mainly Claude, directed by its maintainer, a programmer who uses a screen
reader every day. The maintainer reviews the AI's changes before they go in,
and changes are formatted, linted and tested on Windows and Linux before
they're committed. Security-sensitive parts are built on established
libraries (OpenMLS, SFrame, OPAQUE, WebAuthn, SQLCipher and others) rather
than written from scratch, and AI reviews of the design and code are run
along the way, but none of that replaces an independent audit.

AI can get things wrong in ways that aren't obvious, including in security
code. If something looks wrong, reads oddly or doesn't work with your screen
reader, please report it.

If software made with AI isn't for you, that's completely fine, and no hard
feelings.

## Contributing

See `CONTRIBUTING.md`: setting up (`scripts/setup-dev.sh`), the `dev` and
`main` branches, commit messages, the checks that run before each push and
in CI, versions, the changelog and releases.
