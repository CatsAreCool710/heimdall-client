# Heimdall client

The apps for Heimdall, a privacy-first push-to-talk app: channels and
contacts, live voice with talk tones, end-to-end encrypted, on a server you
can host yourself that cannot hear what is said.

## Very experimental

Heimdall is very experimental. It has not been released, its encryption
and login code have not had an independent security audit, and its
protocol, database and saved files still change in ways that break what
came before: an update can mean setting passwords again, linking devices
again and losing local history. Do not rely on it yet to keep anything
private or to reach anyone when it matters. It is written with AI help; see
[How Heimdall is made](#how-heimdall-is-made).

## Layout

- `crates/heimdall-core`: what every client shares: the engine
  (connections, encryption, talking, moderation), audio, saved logins
  and the diagnostic log.
- `crates/heimdall-gui`: the desktop app for Windows and Linux, made with
  native controls (wxWidgets, through wxDragon). The program is called `heimdall`.
- `crates/heimdall-cli`: the terminal client for Linux, `heimdall-cli`.
- `crates/heimdall-tui`: the full-screen terminal app for Linux,
  `heimdall-tui`.
- `crates/heimdall-mobile`: the engine for the Android app
  (heimdall-android), made callable from Kotlin with UniFFI.
- `scripts/`: building and packaging on Windows and Linux, installing
  build dependencies, running the tests.
- `packaging/`: the Windows installer, the Arch packages and the Linux
  menu entry.
- `protocol/`: the wire protocol and encryption shared with the server, a
  git submodule (the heimdall-protocol repository).
- `docs/`: the documentation.

## Getting it

- **Windows:** the installer, or the portable zip, made by
  `scripts\package-windows.ps1`.
- **Arch Linux:** `cd packaging/arch/cli && makepkg -si` for the terminal
  clients, or `cd packaging/arch/desktop && makepkg -si` for the desktop
  app as well.
- **From source:** clone with `git clone --recursive`, then
  `scripts\build-windows.ps1` on Windows, or `scripts/install-deps.sh` and
  `cargo build --release -p heimdall-gui` on Linux.

The [installation guide](docs/install.md) has the details, including the
tools Windows builds need.

## Using it

Log in with your address, such as `kim@example.org`, and password; the
app finds the server from the address. The main window has your
conversations, on a **Channels** tab and a **Contacts** tab, beside the
history of the selected one, its buttons, and **Activity**, a log of
everything the app announced. Echo, a test contact, is in your list to
start with: talk to it and it plays back what you said. Remove it when you
are done with it; adding a contact named echo brings it back.

- Hold the push-to-talk key, the backtick (`` ` ``), to talk to the
  selected conversation, and let it go to stop. Ctrl+T starts talking,
  and Ctrl+T again stops.
- Ctrl+M writes a message. Enter on a message in the history list replies
  to it, and Enter on a voice message plays it.
- Ctrl+N creates a channel, Ctrl+Shift+A joins one, and Ctrl+K adds a
  contact.
- **File** > **Account...** holds what goes with your account to every
  device; **File** > **Settings...** (Ctrl+,) holds what this computer
  does.
- F1 lists the keys.

[The desktop app](docs/desktop-app.md) describes the window, every menu
and dialog, and every setting. `heimdall-cli` and `heimdall-tui` have
[the terminal clients](docs/terminal-clients.md).

## Documentation

Start at the [documentation index](docs/index.md). In it:

- [Installing and building](docs/install.md)
- [The desktop app](docs/desktop-app.md)
- [The terminal clients](docs/terminal-clients.md)
- [Logging in](docs/logging-in.md)
- [Keys and devices](docs/keys-and-devices.md)
- [Settings, profiles and who can hear](docs/settings.md)
- [Channels and staff](docs/channels-and-staff.md)
- [Sounds and sound packs](docs/sounds.md)
- [Making a sound pack](docs/making-sound-packs.md)
- [Scripting and the control socket](docs/scripting.md)
- [Troubleshooting](docs/troubleshooting.md)

How the encryption works and what the server can see are in the protocol
repository: [encryption](protocol/docs/encryption.md) and
[privacy](protocol/docs/privacy.md).

## How Heimdall is made

Much of Heimdall's code and documentation is written with AI coding
tools, directed by its maintainer, a programmer who uses a screen reader
every day. The maintainer reviews the AI's changes before they go in, and
changes are formatted, linted and tested on Windows and Linux before they
are committed. Security-sensitive parts are built on established
libraries instead of being written from scratch, and AI reviews of the
design and code are run along the way, but none of that replaces an
independent audit.

AI can get things wrong in ways that are not obvious, including in
security code. If something looks wrong, reads oddly or does not work
with your screen reader, please report it.

If software made with AI is not for you, that is completely fine, and no
hard feelings.

## Getting help

[Report problems on GitHub](https://github.com/CatsAreCool710/heimdall-client/issues).
See [reporting a problem](docs/troubleshooting.md#reporting-a-problem)
for what to include.

## License

The desktop app, terminal client and terminal UI are free software under
the GNU Affero General Public License, version 3 only
([LICENSE](LICENSE)). You may use, change and share them. If you share a
changed version, or let people use a changed one over a network, you
must offer them its source code under the same license.

The engine, `crates/heimdall-core` and `crates/heimdall-mobile`, and the
protocol crates are under
the Apache License, version 2.0
([crates/heimdall-core/LICENSE](crates/heimdall-core/LICENSE)), so
anyone may build their own app on them, keeping the copyright and
license notices.

The documentation, in `docs/`, is under the Creative Commons Attribution
4.0 International license ([docs/LICENSE](docs/LICENSE)): anyone may share and adapt it,
crediting Jeremiah Ticket and the Heimdall contributors. Code examples in
it, such as commands and scripts, may also be used under the license of
the code they work with.

Copyright 2026 Jeremiah Ticket and the Heimdall contributors.

## Contributing

See `CONTRIBUTING.md`: setting up (`scripts/setup-dev.sh`), the `dev` and
`main` branches, commit messages, the checks that run before each push and
in CI, versions, the changelog and releases.
