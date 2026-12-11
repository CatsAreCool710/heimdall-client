# Logging in

This page covers logging in with every Heimdall app: finding the server,
passwords, `heimdall://` links, logging in through the browser, two-step
verification, and what happens on a new device. The desktop app's login window
is described briefly here, and in full in [the desktop app](desktop-app.md).

## Your address and the server

You log in with your address, such as `kim@example.org`, and your
password. The app finds the server from the address: it reads
`https://example.org/.well-known/heimdall`, which says where the server
is, so the server can live on another host, such as
`heimdall.example.org`.

Give a server only when it cannot be found that way, such as a test
server. The desktop app has a Server box; the terminal clients take
`--server` (or `-s`). It takes:

- a host, reached over TLS (`wss://`) on the standard port: `heimdall.example.org`;
- `host:port`;
- a full `ws://` or `wss://` URL.

A bare host is reached without TLS only when it is this computer or the
local network: `localhost`, a name ending in `.localhost` or `.test`, or a
private IP address. Those get plain `ws://` on port 7373. Type `ws://`
yourself for any other server without TLS; a server's own discovery
document that points to `ws://` anywhere else is refused, so the password
never goes in the clear.

Type your address in full even with a server given: the computer keeps
its keys for the account under that address, and the app ends the
session if the server logs it in as anyone else.

The apps connect over QUIC (UDP) when the server offers it, and over the
WebSocket when UDP is blocked; the log says which.

## Passwords

Your password never leaves the app: logging in, signing up and changing
it use OPAQUE (RFC 9807), so the server keeps only a record it cannot
guess passwords from, and learns nothing it could log in with. Passwords
are 8 to 256 characters. The details are in the protocol's
[logging in](../protocol/docs/login.md).

### Staying logged in

Unless you say not to, the server gives the app a device token, and the
app logs in by itself next time:

- the desktop app keeps it in the system's credential store (Windows
  Credential Manager, or the Secret Service on Linux) when "Stay logged in
  on this computer" is checked;
- the terminal clients keep it in the keyring, or, where there is none, as
  on a server or a plain console, in a file only you can read under
  `~/.local/share/heimdall/tokens/`; `--no-remember` saves nothing;
- a portable copy keeps it in its `data` folder.

Logging out (File, Log out in the desktop app; `account logout`
in the terminal clients) gives the token back and deletes this computer's
keys for the account. You can also log out any device from another one,
or from the server's account web page; see
[devices](keys-and-devices.md#devices-that-stay-logged-in).

### In the terminal client

```sh
heimdall-cli login kim@example.org
heimdall-cli --server 127.0.0.1:7373 login kim@heimdall.test
heimdall-cli --no-remember login kim@example.org
```

`heimdall-cli login` asks for the password without showing it, and saves
the login. From then on `heimdall-cli` on its own, or with just your
address, logs in with the saved login. See
[the terminal client](terminal-client.md#logging-in).

### In the terminal UI

`heimdall-tui kim@example.org` opens the login screen with the address
filled in; type the password, or Enter to use the saved login. See
[the terminal UI](tui.md#the-login-screen).

## Creating an account

Whether you can create an account depends on the server: sign-ups may be
open, need an admin's approval, or be closed, in which case you need an
invite. Each app asks for the address you want, the password twice
(checked before anything is sent), an invite code or link if you have
one, and a note for the server's admins.

Then one of three things happens: you are logged in; the account waits
for an admin to approve it, and the app says so (log in once it is
approved); or the server says why not, such as sign-ups closed, the name
taken, or the invite used up.

```sh
heimdall-cli account signup kim@example.org
heimdall-cli account signup --invite
```

With `--invite`, `heimdall-cli` asks for the invite without showing it. In the terminal UI, F2 on the login screen signs up; in the desktop
app, Create a new account on the login window.

## Heimdall links

Three kinds of `heimdall://` link:

| Link | What it does |
|------|--------------|
| A login link, `heimdall://login?...` | Logs the app in as its account. Made on the server's account web page, with "Get a login link"; works once, within ten minutes. It works like a password. |
| An invite link, `heimdall://invite?...` | Opens sign-up with the server and invite code filled in. It works like a password until used up. |
| A channel link, `heimdall://channel/...` | Joins the channel; for an invite-only channel, lets you join it. |

Since any web page can open a link, the apps always ask before using a
login link, naming the address and the server's host, and say if it would
replace the saved login or end the current session. Links
that would connect without encryption to anything but this computer or
the local network are refused.

Login links and invite links are never shown, saved in history or logged,
and never taken on a shell's command line, where its history and other
programs would see them. Instead:

- **Desktop app:** an installed copy opens `heimdall://` links from the
  browser and other programs; if it is already running, the link goes to
  it. You can also paste a link into the Address box, into Create a new
  account, or with File, Paste a link (Ctrl+Shift+K), which reads the
  clipboard.
- **Terminal client:** paste a link wherever it asks for your address, or
  use `heimdall-cli login --link`, which asks for it without showing it.
  Once logged in, `account paste` asks for a link without showing it. A
  login link or invite link typed on the input line shows as stars and is
  kept out of its history.
- **Terminal UI:** paste a link at the address on the login screen, or
  use `account paste` on the command line.

A channel link pasted before you are logged in is saved, and the channel
joined once you are.

## Logging in through the browser

Instead of typing your password into the app, you can log in on the
server's web page, with your password or a passkey there, and approve the
app. The app never sees the password. This needs the server's web pages;
a server without them says so, and you log in with your password.

- **On another device, with a code.** The app shows a web address and a
  short code. Open the address on any device, a phone say, log in, type
  the code and approve the app. The code works for 15 minutes.
  - `heimdall-cli --browser login kim@example.org`; Control+C cancels.
  - F3 on the terminal UI's login screen; with a desktop, the browser
    opens too. Escape cancels.
  - The desktop app offers this as "Show a code to approve on another
    device".
- **In the browser on this computer** (desktop app only). The server's
  page opens; log in and allow Heimdall; the browser then returns you to
  the app.

The app then shows on your account web page, where you can log it out.
With `--no-remember`, `heimdall-cli` logs out when you quit.

## Two-step verification

If your account has an authenticator app or passkeys turned on, logging
in with the password then asks for a code: the 6-digit code from your
authenticator app, or one of your backup codes. A wrong code is asked for
again; after the third wrong one, the login attempt ends.

- The terminal client asks for it; `account code CODE` also answers.
- The terminal UI asks on its command line, without showing it; Escape
  cancels the login.
- The desktop app asks in a dialog; Cancel cancels the login.

With passkeys only, use a backup code, or log in through the browser,
where the passkey works. Turning two-step verification on and off, and
new backup codes, are in [login security](keys-and-devices.md#login-security).

## On a new device

The first device you log in on makes your account's keys. Every device
after that must get those keys before it can open your lists and
conversations. On its first login a new device shows an 8-digit code, and
you have three choices:

1. **Link it** from a device you already have: type the code there.
   In the terminal clients, `account link CODE`; in the desktop app, File,
   Link a device (Ctrl+Shift+L). The keys go across encrypted, so the
   server cannot read them.
2. **Recover** with your recovery key, the 12 words you wrote down:
   in `heimdall-cli`, type `account recover` on the new device and give
   the words when asked (they are not shown); in the terminal UI, type
   `account recover` followed by the words. The desktop app offers the
   same when it shows the code.
3. **Start over** with new keys, if you have neither: `account startover`.
   Your contacts are told your keys changed, your lists start empty, and
   other devices must be linked again.

See [keys and devices](keys-and-devices.md).

## When a login ends

The app says why a session ended. A login that is no longer valid (the
password was changed, the device was logged out, the account was disabled
or deleted) is forgotten, and you log in again with your password. If the
server cannot be reached for now, or there have been too many attempts,
a login typed in just now fails and says why, while the terminal UI with
a saved login and `heimdall-cli daemon` try again by themselves, waiting
longer each time.

Once you are logged in, every app keeps the session through a lost
connection or a server restart, and logs in again by itself with the
login it saved. If you did not check "Stay logged in on this computer"
(or used `--no-remember` in the terminal clients), nothing is saved on the computer
and you are still not asked for the password again: the app holds a
login for that session in memory only, never on disk. It shows in your
devices list as this computer's name with "(until it closes)", and is
ended on the server when you log out or quit. If the app is stopped
without the chance to end it, that login runs out by itself like any
other unused one, and you can end it sooner from the devices list.
