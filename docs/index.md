# Heimdall apps documentation

Heimdall is a privacy-first push-to-talk app: channels and contacts, live
voice with talk tones, text messages and missed voice, all end-to-end
encrypted, on a server that cannot hear or read what is said. This is the
documentation for the apps:

- `heimdall`, the desktop app for Windows and Linux, made with native
  controls so screen readers work with it;
- `heimdall-cli`, the line-by-line terminal client for Linux;
- `heimdall-tui`, the full-screen terminal app for Linux.

Heimdall is very experimental. It has not been released, its encryption
and login code have not had an independent security audit, and updates
can still mean logging in again, linking devices again and losing local
history. Read the "Very experimental" section of the
[README](../README.md#very-experimental) before relying on it.

## Guides

- [Installing and building](install.md): the Windows installer and
  portable copy, the Arch packages, and building from source on Windows
  and Linux.
- [The desktop app](desktop-app.md): the login window, the main window
  and what is where in it, talking, the history list and replies, every
  menu and dialog with its shortcut, verifying contacts, and settings.
- [Logging in](logging-in.md): servers, passwords, login links and invite
  links, logging in through the browser, two-step verification, and new
  devices.
- [Keys and devices](keys-and-devices.md): safety words and verifying
  contacts, the recovery key, linking devices, changing keys, starting
  over, and logging devices out.
- [The terminal client](terminal-client.md): `heimdall-cli`, its commands,
  one-shot commands, messages and history, and running it in the
  background.
- [The terminal UI](tui.md): `heimdall-tui`, its screen and keys.
- [Scripting and the control socket](scripting.md): controlling Heimdall
  from scripts and other programs.
- [Settings, profiles and who can hear](settings.md): the Account and
  Settings dialogs and the `settings` commands, display names, being
  invisible, who can hear a conversation, mute notifications, mute voice,
  volume and read aloud.
- [Sounds and sound packs](sounds.md).
- [Making a sound pack](making-sound-packs.md).
- [Troubleshooting](troubleshooting.md): logs and common problems.

## Elsewhere

- The design documents are in the protocol repository, a git submodule at
  `protocol/`: [how the encryption works](../protocol/docs/encryption.md),
  [what the server can and cannot see](../protocol/docs/privacy.md) and
  [logging in](../protocol/docs/login.md).
- Running a server is documented in the heimdall-server repository.
- Contributing: [CONTRIBUTING.md](../CONTRIBUTING.md).
