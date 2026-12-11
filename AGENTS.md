# Notes for AI coding agents: Heimdall client

Read [README.md](README.md) and [CONTRIBUTING.md](CONTRIBUTING.md) first.
This file adds what an agent needs most often. Heimdall is a privacy-first,
end-to-end encrypted push-to-talk system, and very experimental.

## Layout

- `crates/heimdall-core`: the engine every app shares: connection, MLS
  and SFrame, audio, history (SQLCipher), the control socket, links.
- `crates/heimdall-gui`: the desktop app (`heimdall`, wxDragon), for
  Windows and Linux.
- `crates/heimdall-cli` and `crates/heimdall-tui`: the line client and
  the full-screen terminal UI, Linux only.
- `crates/heimdall-mobile`: the engine for heimdall-android through
  UniFFI (Apache-2.0). Commands and events cross as the control socket's
  JSON; voice as Opus frames through Kotlin's Mic and Speaker. Built with
  cargo-ndk; on Windows its OpenSSL needs MSYS2's perl and make.
- `protocol/`: the heimdall-protocol repository as a submodule, pinned to
  one commit. Change the protocol there first, then move the pin here.
- `docs/`: user docs, including `desktop-app.md` (every menu and key).

## Commands

| What | Command |
|------|---------|
| Set up a clone | `scripts/setup-dev.sh` (Linux packages: `scripts/install-deps.sh`) |
| Everything CI checks | `scripts/check.sh` (on Windows it runs `check.ps1`) |
| Tests only | `scripts/test.sh`; the engine tests build heimdall-server next to this repository |
| The apps as test people | `scripts/dev.sh gui NAME`, `tui NAME`, `cli NAME` |

Each test person is a portable copy in `dev/NAME/` (ignored by git) with
its own keys. Log in as `NAME@heimdall.test` against the test server from
heimdall-server's `scripts/dev.sh`.

Windows builds need Strawberry Perl and NASM for SQLCipher's OpenSSL (see
the README). Agents build and test; do not start the desktop app unless the
maintainer asks.

Terminal commands go in subject groups (`channel`, `contact`, `history`,
`account`, `server`, `sounds`, `settings`), not at the top level. Login
links, invitation links and recovery words are never taken on the command
line or kept in shell history.

## Rules that hold for every change

- **Privacy.** The server must never be able to hear or read what people
  say, or see their lists or keys. It knows who talks to whom and when,
  like a Matrix server; content stays end-to-end encrypted (MLS for
  groups, SFrame for audio). Admins cannot snoop, by design. Never log
  conversation content, keys, passwords, tokens or login links.
- **Deniability as in other MLS apps.** Voice is deniable; text and notes
  are signed. Add nothing that proves who said what to a third party, and
  never put signatures in abuse reports.
- **Accessibility, both ways.** Everything works with a screen reader
  (native controls with labels, announcements spoken) and looks right to
  sighted people (clear layout, visible focus, visible text for anything
  spoken or played as a sound, contrast at WCAG 2.2 AA or better).
- **Libraries, not hand-rolled code.** Use well-known, maintained crates,
  above all for cryptography, formats and protocols. Write code by hand
  only where no library fits, and say why in the commit. sqlx stays on
  0.8.
- **Unreleased.** The protocol version stays 1 and there are no
  compatibility shims: change the format and the code together.
- **Names in examples and tests.** Only `example.org`, `example.net`,
  `*.example`, `heimdall.test` and other reserved names, and test people
  such as Kim, Sam and Ana. Never real domains, real people, personal
  details or local paths. Do not name other push-to-talk products.
- **Never commit local data.** `dev/`, databases, `.env` files, keys and
  passwords stay out; the pre-commit hook refuses them.

## How to work here

- Conventional Commits (`feat(rooms): ...`, `fix: ...`, `!` for breaking).
  The hooks check formatting, secrets and commit messages before each
  commit and run the full check before each push. Never bypass them
  (`--no-verify` is not allowed); fix what they report.
- Commit locally on `dev`. Do not push, tag or open pull requests unless
  the maintainer asks.
- Run `scripts/check.sh` before saying something is done. It is what CI
  runs: formatting, clippy with warnings as errors, every test, and
  `scripts/lint-repo.sh` (gitleaks, shellcheck, actionlint).
- Say plainly what you ran and what you did not.
- Docs are for people who already use their tools: do not explain how to
  use a screen reader, a terminal or git. Describe what is on screen as
  well as the keys and what is spoken.
- AI-assisted work follows CONTRIBUTING.md, "Using AI tools".
