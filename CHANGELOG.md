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
  Channel menu for channel admins. Public channels use their own signed-in
  connection, so bans hold: a banned account is told and the channel comes
  off its list.
- A Windows build script that finds the build tools, a Linux script for
  the build dependencies, and an Arch package.
