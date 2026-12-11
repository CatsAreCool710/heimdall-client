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
  and the diagnostic log.
- `crates/heimdall-gui`: the desktop app for Windows and Linux, made with
  native controls (wxWidgets through wxDragon) so screen readers work with
  it out of the box. The program is called `heimdall`.
- `crates/heimdall-cli`: the terminal client for Linux, `heimdall-cli`.
- `crates/heimdall-tui`: the full-screen terminal app for Linux,
  `heimdall-tui`.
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

Once logged in, File, Account holds what goes with your account to every
device, in a dialog laid out like NVDA's settings: a list of categories on
the left, the chosen one's controls on the right, then OK, Cancel and
Apply.

- Profile: your display name and status message, which people see instead
  of your address, sealed so the server cannot read them (only your
  contacts and the members of your conversations get the key); and your
  status, including Invisible: shown offline to your contacts, though the
  server still knows you are connected and the members of your
  conversations still see you in them.
- Invitations: join invitations from verified contacts at once, the
  invitations waiting, and inviting someone to this server.
- Security: change password, login security, your account page.
- Keys and devices: devices, linking a device, a new recovery key,
  changing keys, starting over.

File, Settings (Ctrl+comma) holds what this computer does, laid out the
same way: the talk key and whether to say who can hear when you talk;
speaking announcements and reading messages out; sounds; how much history
this computer keeps (10,000 messages and 1,000 turns per conversation,
200 MB in all, unless you change it) and clearing it; letting scripts
control Heimdall; and the diagnostic log.

What the Account dialog opens:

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
  Settings, Talking, Talk key picks another key: press it in the dialog. Keys the
  screen reader or moving around needs (Insert, Caps Lock, Tab, Enter,
  Space, the arrows, Home, End, Page Up, Page Down, letters and digits, F1,
  F10) are turned down. Talking stops by itself, and says so, when the
  window loses focus (another window, minimising, a dialog opening), and a
  held talk key's turn stops when a menu opens.
- Ctrl+E selects Echo. Ctrl+N new channel (public or invite-only),
  Ctrl+Shift+A add a channel, Ctrl+K add a contact, Ctrl+D remove, Ctrl+W
  who is online. Ctrl+Shift+I invites a contact to the selected channel.
- The conversation list reads "Testers: channel, 4 can hear, 2 online":
  can hear counts everyone with a device in the conversation's encrypted
  group, online or not, visible or not, worked out on this computer;
  online is who said they are there. Ctrl+Shift+W lists them, each with
  their display name, address, devices and whether you verified them.
  Joins and leaves are said as the group changes ("Sam joined Testers"),
  and, unless you turn it off in Settings, starting to talk says "To
  Testers, 4 can hear". Before you talk in an invite-only conversation
  that someone unverified joined since you last spoke there, a message box
  says who; talking again goes ahead. In a contact's conversation, anyone
  besides the two of you is named in a warning.
- Ctrl+Shift+U mutes the selected conversation: its messages and nudges
  make no sound and are not read out. Conversations, Mute and read aloud
  also chooses whether its messages are read out, whatever the app's
  setting. Both go to every device of your account. The Applications key
  or Shift+F10 on the conversation list opens the conversation's menu.
- Ctrl+Shift+V shows the safety words for the selected contact, to verify
  them: two rows of twelve words, one for each of you, which you both see
  in the same order. Ctrl+Shift+L links a new device with the code it shows.
  Ctrl+Shift+K opens the Heimdall link on the clipboard.
- Ctrl+1, Ctrl+2, Ctrl+3 and Ctrl+4 set your status to available, away,
  busy or invisible; Ctrl+Shift+M sets a status message.
- Ctrl+Shift+S turns spoken announcements on or off. They go through your
  screen reader (NVDA, JAWS and others, via Tolk) and are on by default when
  one is running. Everything announced also lands in the activity log.
- Ctrl+Shift+O turns solo on or off: only the selected conversation is
  heard, and only its messages are read out.
- Ctrl+M writes a message to the selected conversation. Incoming messages
  play a sound and are read out ("Kim in General: on my way"); the
  conversation list counts unread messages and missed turns. Settings,
  Speech, Read messages out turns reading off; Ctrl+Shift+R reads the
  newest.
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
- Settings, Sounds chooses a sound pack, plays every sound in turn, or makes
  a new pack from the built-in sounds (see [sounds](docs/sounds.md)).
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
  Invitations (Ctrl+Shift+J) to be joined or declined. Account,
  Invitations, "Join invitations from verified contacts at once" skips
  that for contacts you verified.
- Welcome messages are sealed for members in every channel; you hear one
  when you first join, and Channel info reads it again.
- F1 lists the keys. Ctrl+L logs out, Ctrl+Q quits.

Your address, and the server if you gave one, are remembered for next time.

## Documentation

Start at the [documentation index](docs/index.md). In it:

- [Installing and building](docs/install.md)
- [Logging in](docs/logging-in.md)
- [Keys and devices](docs/keys-and-devices.md)
- [The terminal client](docs/terminal-client.md)
- [The terminal UI](docs/tui.md)
- [Scripting and the control socket](docs/scripting.md)
- [Sounds and sound packs](docs/sounds.md)
- [Troubleshooting](docs/troubleshooting.md)

The desktop app's guide is still to come; until then it is described in
[Using it](#using-it) above. How the encryption works and what the server
can see are in the protocol repository:
[encryption](protocol/docs/encryption.md) and
[privacy](protocol/docs/privacy.md).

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
