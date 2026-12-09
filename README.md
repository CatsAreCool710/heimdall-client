# Heimdall client

The apps for Heimdall, a privacy-first push-to-talk app: channels and
contacts, live voice with talk tones, end-to-end encrypted, on a server you
can host yourself that does not know who talks to whom. Early version.

## Layout

- `crates/heimdall-core`: what every client shares: the engine
  (connections, encryption, talk turns, moderation), audio, saved logins
  and the diagnostic log. Front ends send it commands and show or speak its
  events.
- `crates/heimdall-gui`: the desktop app, made with native controls
  (wxWidgets through wxDragon) so screen readers work with it out of the
  box. The program is called `heimdall`.
- `scripts/`: building on Windows, installing build dependencies on Linux,
  running the tests.
- `packaging/`: the Arch package and the Linux menu entry.
- `protocol/`: the wire protocol and encryption shared with the server, a
  git submodule (the heimdall-protocol repository). How the encryption
  works is in `protocol/docs/encryption.md`, what the server can and cannot
  see in `protocol/docs/privacy.md`.

A terminal client for Linux, built on `heimdall-core`, is planned.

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

## Building on Linux

`scripts/install-deps.sh` installs what the build needs (GTK 3, ALSA,
Speech Dispatcher, OpenSSL, OpenGL, clang, cmake, ninja, pkg-config) with
pacman, apt, dnf or zypper. Then:

```
cargo build --release -p heimdall-gui
```

The program is `target/release/heimdall`.

On Arch, make a package instead: `cd packaging/arch && makepkg -si`. It
installs `heimdall` with a menu entry that also opens `heimdall://` login
links.

## Using it

Log in with your address (`kim@example.org`) and password. The app finds
the server from the address. The Server box is only for when it cannot, such
as a test server: it takes a host, `host:port`, or a full `ws://` or `wss://`
URL, and then a bare name works too.

With "Stay logged in on this computer" ticked, the server gives the app a
device token, kept in the system's credential store (Windows Credential
Manager, or the Secret Service on Linux), and the app logs in by itself
next time. Closing the window keeps it; File, Log out revokes it. You can
also log out any device from your account page.

You can skip typing altogether: on the account web page, "Make a login link"
gives a `heimdall://` link that opens the app logged in. The app registers
itself for these links when it first runs (per user, no admin rights
needed). If the app is already running, the link goes to it, and it asks
before switching accounts.

Admins get an Admin menu: sign-up requests, who may sign up, accounts, and a
shortcut to the admin page.

The window lists your conversations: channels first, then contacts, with
Echo, the test contact, always there. Talk to Echo and it plays back what you
said.

- Hold the backtick key (`` ` ``, left of 1) to talk to the selected
  conversation; let go to stop. Ctrl+T starts and stops talking instead.
- Ctrl+E selects Echo. Ctrl+N new channel, Ctrl+Shift+A add a channel,
  Ctrl+K add a contact, Ctrl+D remove, Ctrl+W who is online.
- Ctrl+Shift+V shows the safety words for the selected contact, to verify
  them. Ctrl+Shift+L links a new device with the code it shows.
- Ctrl+1, Ctrl+2 and Ctrl+3 set your status to available, away or busy;
  Ctrl+Shift+M sets a status message.
- Ctrl+Shift+S turns spoken announcements on or off. They go through your
  screen reader (NVDA, JAWS and others, via Tolk) and are on by default when
  one is running. Everything announced also lands in the activity log.
- Ctrl+Shift+O turns solo on or off: only the selected conversation is
  heard.
- The Channel menu: Ctrl+I says a channel's admins and rules. Its admins
  can set the longest turn, kick, ban, make others admins, and choose which
  servers' accounts may join. An admin who talks while someone else is
  talking takes the floor.
- F1 lists the keys. Ctrl+L logs out, Ctrl+Q quits.

Your address, and the server if you gave one, are remembered for next time.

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
