# Changelog

What changed in each release of the Heimdall desktop app and terminal clients. Each version starts with Breaking changes, what stops working with older apps or servers, and Upgrading, what to do when moving to it, when it has any. Its changes are then grouped as Added, Changed, Removed, Fixed and Security, in the style of [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), one line each; the [user guide](docs/index.md) has the details. Dev builds also list their own commits. Versions follow [Semantic Versioning](https://semver.org).

## [0.1.0] Unreleased

### Breaking changes

- The apps need a Heimdall server of the same release. Before version 1.0, the protocol changes between releases while its version on the wire stays 1, so an older server or app may refuse to connect, or work only in part.

### Upgrading

- Update the server first, then the apps. Settings and sound packs are kept. Before 1.0, an update may still mean logging in again, linking a device again, or losing the history kept on it.

### Added

- The desktop app, built with native controls so screen readers work with it, speaking announcements through them; heimdall-cli, a terminal client made for console screen readers, with plain lines, F1 to talk and F10 to quit; and heimdall-tui, a terminal app with heading and status bars.
- Push-to-talk in channels and with contacts, end-to-end encrypted, with talk tones, Reply to talk back to whoever talked last, and Talk or stop talking.
- The push-to-talk key, the backtick by default, changeable in File, Settings; keys the screen reader needs are refused. A global push-to-talk key that works from any app, none by default, and a choice of holding it to talk or pressing it to start and stop.
- Voice activity, off by default: talking starts when you speak and stops when you go quiet, with six sensitivities and how long a pause ends it.
- Logging in with a password, a login link, two-step verification, or Log in with your browser through your server's web page, where passkeys and password managers work; `--browser` in the terminal client. A phone logs in with a QR code from the desktop app.
- Creating an account, inviting people, changing the password, linking devices with a code, managing devices, and a recovery key, from every app.
- Channels and Contacts on their own tabs, with who's online, unread messages and missed voice, pins on the account or this computer only, a choice of order, contact requests, and Echo to test with.
- Messages, nudges, replies, reactions, the history of each conversation, and Play missed voice messages, which can play faster with their pitch kept.
- Mute voice and Mute notifications for each conversation, its own volume on this computer, Deafen, and Who can hear.
- Status: Available, Away, Busy or Invisible, with a profile, and Away when idle.
- Safety words to verify a contact.
- Settings, Input and Output: the microphone and output devices and their volumes, noise suppression, echo cancellation and automatic gain, off by default, six voice qualities from Ultra low to High, what happens when this device is too slow, and full or half duplex.
- Sounds: built-in sound styles, Dispatch radio by default, sound packs, each sound changeable or turned off, and sounds for replies, reactions, contact requests and deafening.
- Desktop notifications, the notification area, emoji, and starting at login.
- Server roles, Owner, Admin and Moderator, each with the server's tools they may use under Admin: Reports, channels, sign-ups, accounts and their roles, bot requests, announcements and the message of the day, and restarts; Server settings for owners, with the server's name and its talk time limit.
- Channel staff levels, Owner, Admin and Moderator, and the Channel menu for them: kick, ban, the channel's settings with its own talk time limit, invite-only or public, its staff, and Delete channel for its owner.
- Report someone to the server's moderators, from a contact or their message.
- A control socket that scripts and other programs use to work a running Heimdall.
- A Windows installer, for the current user with no administrator rights, that updates an installed Heimdall in place; a portable zip that keeps all its data in its own folder; a Linux download; and Arch packages.
- Connecting over QUIC first, so lost audio is skipped instead of stalling, falling back to the WebSocket when UDP is blocked, and keeping the session through a lost connection.
- Each build's version, commit and protocol, in `heimdall --version` and Help, About Heimdall.
- A user guide, in docs/, with a guide to making sound packs.

### Changed

- Every built-in sound, in every style, plays equally loud.
- New channels are invite-only to start with: in the desktop app's New channel, Who can join starts at Only people with an invite; in the terminal clients, `channel create NAME` creates an invite-only channel and `channel create public NAME` a public one; and a script's `NewChannel` without `invite_only` is invite-only.

### Fixed

- A browser login stays logged in when Stay logged in is checked, asks whether to stay logged in when it wasn't, and sets up a first device's keys.
- A terminal program controlling another Heimdall, a one-shot command and a script can set a conversation's volume for the account and turn voice activity on or off: `channel volume`, `contact volume`, `audio vox` and F7 in heimdall-tui are no longer refused.
- `server invite create` from a terminal program controlling another Heimdall, or from a script, gets the new invite's link and code, and only the program that asked gets them.
- `sounds off` with nothing after it turns every sound off, as the help says, instead of going back to the built-in sounds; `sounds on` turns every sound on again. The help lists `sounds style`, and says all that `settings report` saves.
- In Settings, Sounds, Enter on the list of sounds plays the selected one, as the page says, instead of closing Settings. The list says "(built in)" and Use built-in says "built in again.", as the terminal clients do.
- In the desktop app, members, and moderators, can invite someone to the server from File, Invite someone to this server..., when the server lets members invite; it was only in the Admin menu for admins.
- In the desktop app, Start over with new keys... is offered only on a device that is not linked yet, the only time it works, and Add a passkey in the browser only when the server has web pages, as Open my account page is.
- A program connecting to the control socket is told the contact requests waiting, whether you are deafened, whether voice activity is on, the lists' order and the server's name.
