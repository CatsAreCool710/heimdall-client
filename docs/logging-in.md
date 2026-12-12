# Logging in

This page covers logging in with every Heimdall app: your address and the
server, passwords, staying logged in, creating an account, `heimdall://`
links, logging in through the browser, two-step verification, and what
happens the first time you log in on a new device. Accounts and servers
work the same in every Heimdall app, the Android app included.

The desktop app's whole window is described in
[the desktop app](desktop-app.md), and the terminal clients' login in
[the terminal clients](terminal-clients.md#logging-in).

## Your address and the server

You log in with your address, such as `kim@example.org`, and your
password. Type your whole address, with the part after the `@`.

The app finds the server from your address. For `kim@example.org`, it
reads `https://example.org/.well-known/heimdall`, which says where the
server is. The server can be on another host, such as
`heimdall.example.org`. Once it is found, the app says "Found the server
for example.org at" and the server's address.

Give the server yourself only when it cannot be found from your address,
such as a test server, or when the server's admin tells you to. In the
desktop app, type it in **Server, only if it cannot be found from your
address**. In the terminal clients, use `--server` (or `-s`). It takes:

- a host, such as `heimdall.example.org`, reached with encryption
  (`wss://`) on the standard port;
- a host and port, such as `heimdall.example.org:8443`;
- a whole `ws://` or `wss://` address.

A host typed without `ws://` or `wss://` is reached without encryption
only when it is this computer or the local network: `localhost`, a name
ending in `.localhost` or `.test`, or a private IP address, such as
`heimdall.test` or `192.168.1.20`. Those are reached with plain `ws://` on
port 7373, unless you type another port. For any other server without
encryption, type `ws://` yourself.

A server's own discovery document that gives a plain `ws://` address for
anything but this computer or the local network is refused, so your
password never crosses the internet unencrypted.

Type your whole address even when you give the server. The computer keeps
its keys for the account under that address. If the server logs you in as
anyone else, the app ends the session and says "The server logged you in
as" the other address, "not as" yours, "The session was ended so nothing
is kept for the wrong account."

The apps connect over QUIC, which uses UDP, when the server offers it,
and over a WebSocket when UDP is blocked. The diagnostic log says which.

## Passwords

Your password never leaves the app. Logging in, creating an account and
changing your password use OPAQUE, so the server keeps only a record it
cannot work out your password from, and learns nothing it could log in
with. A password is 8 to 256 characters. The details are in the
protocol's [logging in](../protocol/docs/login.md).

To change your password, see [login security](keys-and-devices.md#login-security).

## Logging in on the desktop app

When you are not logged in, the window shows the heading **Log in to
Heimdall** and, from top to bottom:

- **Address, like kim@example.org**: your whole address. It keeps the
  address you last logged in with.
- **Password**. Enter here logs in.
- **Server, only if it cannot be found from your address**: empty to start
  with. See [your address and the server](#your-address-and-the-server).
- **Stay logged in on this computer**: on to start with. See
  [staying logged in](#staying-logged-in).
- **Log in**.
- **Log in with your browser...**: see
  [logging in through the browser](#logging-in-through-the-browser).
- **Create a new account...**: see [creating an account](#creating-an-account).
- A line of text that says what is happening, such as "Connecting...", or
  why logging in did not work. It is also spoken.

To log in:

1. Type your address in **Address, like kim@example.org**.
2. Type your password in **Password**.
3. Choose **Log in**.

If a box is empty, the app says "Fill in your address and password." If
the address has no `@`, it says "Type your full address, such as
name@example.org." Once you are in, it says "Logged in to" the server
"as" your address, and the window shows your conversations.

When the app starts and this computer stays logged in as the address in
**Address, like kim@example.org**, it logs in by itself. With **Start in
the notification area when the login is saved** on, in **File** >
**Settings** > **Window**, it then goes straight to the notification area.
See [the notification area](desktop-app.md#the-notification-area).

Only one copy of the desktop app runs for each Windows or Linux user.
Starting it again brings the running copy to the front.

## Logging in on the terminal clients

```sh
heimdall-cli login kim@example.org
heimdall-cli --server 127.0.0.1:7373 login kim@heimdall.test
heimdall-cli --no-remember login kim@example.org
heimdall-tui kim@example.org
```

- `heimdall-cli login` asks for your password without showing it, then
  logs in and saves the login. From then on, `heimdall-cli` on its own, or
  with your address, logs in with the saved login.
- `heimdall-tui` opens its login screen with the address filled in. Type
  your password, or press Enter on the address to use the saved login.

Every option and key is in
[the terminal clients](terminal-clients.md#logging-in) and
[the login screen](terminal-clients.md#the-login-screen).

## Staying logged in

Unless you say not to, the server gives the app a login for this
computer, and the app logs in with it by itself next time. The password
itself is never saved.

- The desktop app saves it when **Stay logged in on this computer** is
  on, which it is to start with.
- The terminal clients save it unless you start them with
  `--no-remember`.

Where it is saved:

- on Windows, in Windows Credential Manager;
- on Linux, in the Secret Service keyring, such as GNOME Keyring or
  KWallet, when one is running, or else in a file only you can read, in
  `~/.local/share/heimdall/tokens/`;
- in a portable copy, in its `data` folder.

Each saved login shows in your list of devices as "Heimdall on" and the
computer's name. See [devices](keys-and-devices.md#devices-that-stay-logged-in).

If the login cannot be saved, the desktop app says "Could not save the
login on this computer:" and why. You are still logged in, until the app
closes.

When you do not stay logged in, the app still does not ask for your
password again after a lost connection. It holds a login for that session
in memory only, never on disk. That login shows in your devices list as
"Heimdall on" and the computer's name, then "(until it closes)", and is
ended on the server when you log out or quit. If the app is stopped
without the chance to end it, that login runs out by itself after a time,
and you can log it out sooner from your devices list.

## Logging out

- In the desktop app, choose **File** > **Log out** (Ctrl+L).
- In the terminal clients, type `account logout`.

When this computer stays logged in, logging out first asks. The desktop
app says "Log out? This computer's encryption keys and history for the
account are deleted too, so using the account here again needs another of
your devices or your recovery key. To keep them, choose No and close the
window instead." Logging out then gives the saved login back to the
server and deletes this computer's keys and history for the account.
When this computer does not stay logged in, logging out ends the session
without asking, and keeps the keys and history.

Closing the window, or **File** > **Quit**, keeps the saved login, the
keys and the history.

You can also log out any of your devices from another one, or from the
server's account web page. See
[devices](keys-and-devices.md#devices-that-stay-logged-in).

## Creating an account

Whether you can create an account depends on the server. Sign-ups may be
open to anyone, need an admin to approve each new account, or be closed,
in which case you need an invite.

In the desktop app, choose **Create a new account...** in the login
window. The **Create an account** dialog has:

- **Address you want, like kim@example.org**.
- **Password**.
- **Confirm password**.
- **Invite code or link (optional)**: an invite code, or a whole invite
  link. Pasting an invite link fills in the server and the domain.
- **Note to the admins (if sign-ups need approval)**.
- **Server, only if it cannot be found from your address**.
- **Create account** and **Cancel**.

The app checks what you typed before anything is sent, and says what is
wrong, such as "Type the address you want, such as kim@example.org.", "A
password needs 8 to 256 characters. A long phrase works best." or "The
passwords do not match. Type the password again."

When you choose **Create account**, one of three things happens:

- You are logged in. The app says "Your account" and your address, "is
  created, and you are logged in."
- The account waits for an admin to approve it. The app says "Your
  account" and your address, "is created and is waiting for an admin to
  approve it. Log in once they have."
- The server says why not, such as sign-ups being closed, the name being
  taken, or the invite being used up. The dialog opens again, with the
  reason and the box it is about.

In the terminal clients, use `heimdall-cli account signup`, or F2 on the
`heimdall-tui` login screen. See
[the terminal clients](terminal-clients.md#logging-in).

A new account makes your account's keys and a recovery key. See
[your recovery key](keys-and-devices.md#your-recovery-key).

## Heimdall links

There are three kinds of `heimdall://` link:

| Link | What it does |
|------|--------------|
| A login link, `heimdall://login?...` | Logs the app in as its account. It works once, for a few minutes. It works like a password. |
| An invite link, `heimdall://invite?...` | Opens account creation with the server and the invite code filled in. It works like a password until it is used up. |
| A channel link, `heimdall://channel/...` | Joins the channel. For an invite-only channel, it lets you join. |

Login links are made on the server's account web page, or by **File** >
**Log in on a phone...** in the desktop app (see
[logging in on a phone](#logging-in-on-a-phone)). Invite links come from
the server's staff, or from members if the server lets them invite. See
[channels and staff](channels-and-staff.md).

Login links and invite links are never shown, saved in history or
written to the log, and never taken on a shell's command line, where the
shell's history and other programs would see them.

### Opening a link in the desktop app

- An installed copy opens `heimdall://` links from your browser and other
  programs. If the app is already running, the link goes to it.
- To open a link you copied, choose **File** > **Paste a link**
  (Ctrl+Shift+K), which reads the clipboard. If the clipboard has no link,
  it says "The clipboard has no Heimdall link. Copy one first."
- You can also paste a link into **Address, like kim@example.org** in the
  login window, or into the **Create an account** dialog. The link is
  taken out of the box and opened.

What happens next depends on the link:

- **A login link** never logs you in by itself. The app first asks, in a
  dialog named **Login link**: "Log in as" the link's address, "on the
  server at" its host, "from a login link? Say yes only if you just asked
  for this link on your own account page." If you are logged in, it adds
  that this ends that login. If this computer already stays logged in as
  that address, it adds that logging in from the link replaces that.
  **Yes** logs in. **No** says "Did not use the login link." **Stay logged
  in on this computer** decides whether the link's login is kept.
- **An invite link** opens **Create an account** with the invite filled
  in, and says "An invite to sign up on" the server's domain, "Type the
  name you want, and a password." If you are logged in, the app first asks
  whether to log out and create a new account with it. This computer keeps
  its saved login.
- **A channel link** pasted while you are logged in joins the channel.
  One opened from a browser or another program first asks, in a dialog
  named **Channel link**: "Join" the channel's name. Before you are logged
  in, the app says "Got a link to the channel" with its name, "You will
  join the channel once you are logged in."

### Opening a link in the terminal clients

- Paste a link wherever `heimdall-cli` asks for your address, or use
  `heimdall-cli login --link`, which asks for it without showing it.
- Once logged in, type `account paste`, which asks for a link without
  showing it.
- In `heimdall-tui`, paste a link at the address on the login screen.

A login link or invite link typed or pasted on the input line shows as
stars and is kept out of its history. See
[questions and secrets](terminal-clients.md#questions-and-secrets).

### Links that are refused

A login link that would connect without encryption to anything but this
computer is refused: "The link would connect to" its host "without
encryption, so it was not used." A link this version does not know says
"That Heimdall link is incomplete or not supported by this version, so it
was ignored."

## Logging in through the browser

You can log in on the server's own web page instead of typing your
password into the app. Your password, a passkey and a password manager
all work there, and the app never sees them. This needs the server's web
pages. A server without them says "This server does not offer logging in
through the browser. Log in with your password instead."

In the desktop app:

1. Type your whole address in **Address, like kim@example.org**. Without
   it, the app says "Type your full address first, such as
   name@example.org, then choose Log in with your browser."
2. Choose **Log in with your browser...**. A dialog asks which way:
   - **In the browser on this computer**: the server's login page opens in
     your browser. Log in there as your address and allow Heimdall. The
     browser then returns you to the app, which logs in by itself. If the
     browser did not open, the dialog says so and shows the page's address
     in **Login page address**, with **Copy address**. The app waits up to
     15 minutes.
   - **Show a code to approve on another device**: the dialog shows
     **Address to open** and **Code to type**, each with a copy button,
     and **Open in the browser here instead**. Open the address on any
     device, such as your phone, log in there as your address, and type
     the code. The app logs in by itself once you approve it. The dialog
     says how many minutes the code works for.
   - **Cancel**.
3. While it waits, the app says "Waiting for the login to be approved."
   **Cancel** stops waiting, and the app says "Did not log in through the
   browser."

If **Stay logged in on this computer** was off, the app asks once you are
approved: "Logged in through the browser. Stay logged in on this
computer, so Heimdall logs in by itself next time?"

In the terminal clients, use `heimdall-cli --browser login`, or F3 on the
`heimdall-tui` login screen. Both show the address and the code. See
[the terminal clients](terminal-clients.md#logging-in).

The app then shows in your devices list, and on the server's account web
page, where you can log it out.

The other way round, the app can log a browser in to your account: see
**Approve a browser's login...** in
[login security](keys-and-devices.md#login-security).

## Logging in on a phone

In the desktop app, choose **File** > **Log in on a phone...**. The app
asks the server for a login link and shows the **Log in on a phone**
dialog, with:

- a QR code of the login link, to scan with Heimdall on your phone, from
  its login page;
- **Login link, to send to your phone**, with **Copy link**;
- **Close**.

The link works once, for the number of minutes the dialog says. Anyone
who has it can log in as you, so do not show it to anyone else. Then link
the phone, as on any new device: see [on a new device](#on-a-new-device).

## Two-step verification

If your account has an authenticator app or passkeys turned on, logging
in with your password then asks for a second step. Logging in through
the browser asks for it on the server's page instead.

- With an authenticator app, type the 6-digit code it shows now, or one of
  your backup codes.
- With passkeys only, type one of your backup codes, or cancel and log in
  through the browser, where the passkey works.

In the desktop app, a dialog named **Two-step verification** asks, with
**Code**, **Log in** and **Cancel**. If the code is wrong, it opens again
with the server's reason above. **Cancel** ends the login, and the app
says "Login canceled."

In the terminal clients, the prompt asks for the code. See
[the terminal clients](terminal-clients.md#logging-in).

Turning two-step verification on and off, and new backup codes, are in
[login security](keys-and-devices.md#login-security).

## On a new device

The first device you log in on makes your account's keys. Every device
after that needs those keys before it can open your lists and
conversations. The first time you log in on it, a new device says "This
device is not linked to your account yet." and shows an 8-digit code.
Echo, the test contact, works meanwhile.

You have three choices:

1. **Link it** from a device you already use: type the code there.
   - In the desktop app, choose **File** > **Link a device...**
     (Ctrl+Shift+L), type the code, and choose **OK**.
   - In the terminal clients, type `account link CODE`.
   - In the Android app, choose to link a device and type the code.

   The keys go across encrypted with the code, so the server cannot read
   them. The new device then says "This device is linked to your
   account."
2. **Restore with your recovery key**, the 12 words you kept when you
   made the account.
3. **Start over** with new keys, if you have neither another device nor
   your recovery key.

In the desktop app, the new device shows a dialog named **Link this
device**, with the code, **Restore with recovery key**, **Start over** and
**Cancel**. Once you have typed the code on your other device, choose
**Cancel**. **Restore with recovery key** asks you to "Type your recovery
key: the twelve words, in order, with spaces between them."

In the terminal clients, type `account recover` or `account startover`.

More on each choice is in [keys and devices](keys-and-devices.md).

## When a login ends

The app says why a session ended. In the desktop app, the login window
comes back, with the reason under the buttons. In the terminal clients,
see [when the connection drops](terminal-clients.md#when-the-connection-drops).

- A login that is no longer good, because the password was changed, this
  device was logged out, or the account's keys were changed, is
  forgotten. Log in again with your password.
- A disabled account, or one waiting for an admin to approve it, keeps
  its saved login. Ask the server's admins.
- When there have been too many attempts, or the server is busy, the
  login fails and says why, and a saved login is kept. Try again later.
  `heimdall-cli daemon`, and `heimdall-tui` logging in with a saved
  login, try again by themselves, waiting longer each time.

Once you are logged in, every app keeps the session through a lost
connection or a server restart, and logs in again by itself. See
[connection lost](troubleshooting.md#connection-lost-reconnecting).
