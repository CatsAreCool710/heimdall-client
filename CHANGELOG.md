# Changelog

All notable changes are listed here, newest first. It is written from the
commit messages by [git-cliff](https://git-cliff.org); versions follow
[Semantic Versioning](https://semver.org).

## [Unreleased]

The first version of the apps:

- heimdall-core, the engine every front end shares, and the desktop app,
  built with native controls so screen readers work with it, speaking
  announcements through them.
- Channels and contacts, Echo to test with, talk tones, solo mode, status,
  safety words to verify contacts, linking devices, recovery keys, and the
  Channel menu for channel admins. Everything goes over one logged-in
  connection, so bans hold: a banned account is told and the channel comes
  off its list.
- A Windows installer (NSIS, for the current user, no administrator rights)
  and a portable zip that keeps all its data in its own folder, both
  built by CI.
- The talk key can be changed (Options, Talk key); keys the screen reader
  needs are refused.
- Connections over QUIC first, so lost audio is skipped instead of
  stalling and phones keep the connection across networks, falling back
  to the WebSocket when UDP is blocked.
- heimdall-cli, a terminal client for Linux in the spirit of barnard:
  plain lines for console screen readers, F1 to talk, F10 to quit.
  `--browser` logs in by allowing it on the server's web page instead of
  typing the password into the terminal (OAuth with PKCE, in
  heimdall-core for every front end).
- A Windows build script that finds the build tools, a Linux script for
  the build dependencies, and an Arch package.
