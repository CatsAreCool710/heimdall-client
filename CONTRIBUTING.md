# Working on Heimdall client

## Setting up

Clone, then run the setup script once (on Windows, in Git Bash):

```
git clone --recursive <url>
scripts/setup-dev.sh
```

It turns on the git hooks in `.githooks`, fetches the protocol submodule and switches to `dev`.

For the lint checks, install [gitleaks](https://github.com/gitleaks/gitleaks),
[shellcheck](https://www.shellcheck.net) and
[actionlint](https://github.com/rhysd/actionlint) if you can; the hooks and
`scripts/check.sh` use them when they are there.

## Trying the apps

Start the local test server from heimdall-server (`scripts/dev.sh setup`
and `scripts/dev.sh run` there). Then run the apps as test people, each a
portable copy in `dev/NAME/` (ignored by git) with its own keys and
history:

```
scripts/dev.sh gui kim     # the desktop app as Kim
scripts/dev.sh gui sam     # a second window, as Sam
scripts/dev.sh tui ana     # the terminal UI as Ana (Linux)
scripts/dev.sh cli ana     # the line client as Ana (Linux)
scripts/dev.sh reset kim --yes
```

Log in as `kim@heimdall.test` with the password from
`../heimdall-server/scripts/dev.sh accounts`. Each run rebuilds the
program and copies it in, keeping the data folder.

## Licence

Contributions are under the licence of what they change: the Apache
License, version 2.0, in `crates/heimdall-core` and
`crates/heimdall-mobile`, and the GNU Affero
General Public License, version 3 only, everywhere else. See the README.

## Branches

- `dev` is where work happens. Branch from it, and open pull requests into
  it.
- `main` only ever holds releases: `dev` is merged into it by pull request
  when it is time for one.
- On GitHub, protect both: pull requests only, CI must pass, no force
  pushes.

## Commits

Commit messages are [Conventional Commits](https://www.conventionalcommits.org):
`TYPE(SCOPE): what changed`, such as `feat(rooms): let channel admins take
the floor` or `fix: keep the talk key working after reconnecting`. Types:
`feat` `fix` `perf` `refactor` `docs` `test` `build` `ci` `chore` `style`
`revert`. A `!` after the type marks a breaking change. The changelog and
the next version number come from these, so the commit-msg hook and CI
check them.

## Checks

Nothing broken or private should get pushed, so the same checks run in
three places:

- **Before each commit** (`.githooks/pre-commit`): nothing that looks like
  local data or a secret is staged (`dev/`, databases, keys, `.env`
  files), gitleaks finds no secret in the staged changes (when gitleaks is
  installed), and the code is formatted (`cargo fmt --all` fixes it).
- **Before each push:** `scripts/check.sh` (on Windows it runs `scripts\check.ps1`): formatting, clippy with
  warnings as errors, every test, and `scripts/lint-repo.sh`: gitleaks
  over the whole history, shellcheck on the scripts and hooks, and
  actionlint on the workflows. A lint tool that is not installed is
  skipped with a note; CI always runs it.
- **CI** (GitHub Actions, `.github/workflows/ci.yml`): the same check on
  Linux and Windows, a build with the oldest supported Rust, `cargo deny`
  (security advisories, licenses, where crates come from), the secrets,
  scripts and workflows check, and the commit messages of each pull
  request.

`git push --no-verify` skips the hook, for emergencies only: CI still runs.

## Versions

Versions follow [Semantic Versioning](https://semver.org). The repository
has one version, in `[workspace.package]` in `Cargo.toml`, which every crate
inherits; release tags are `vX.Y.Z`. Before 1.0, a breaking change or a new
feature raises the minor version and a fix the patch version.
`rust-version` there is the oldest Rust it builds with; CI checks it.

A build names itself from git, with `heimdall-build` from the protocol
repository. A dev build is `X.Y.Z-dev.N`: N, the build number, is the
number of commits, and X.Y.Z is the version in `Cargo.toml`, or the next
patch version once that one is released. Only `HEIMDALL_RELEASE=1` makes a
release build, named `X.Y.Z`. Every build also records its commit, that
commit's date, whether files had changes on top, and the protocol commit:
`heimdall --version` and Help, About Heimdall show them, and crash
reports, the log and diagnostic reports include them.

`protocol/` is the heimdall-protocol repository, pinned to one commit.
Change the protocol there first, then move the pin here
(`git -C protocol pull`, commit `protocol` as `build(protocol): ...`).
Pushing refuses a pin to a protocol commit that is not pushed yet.

## Changelog and releases

`CHANGELOG.md` is written from the commits by
[git-cliff](https://git-cliff.org) (`cargo install --locked git-cliff`).
`git cliff --unreleased` shows what the next release will list. To
release, merge `dev` into `main` by pull request, then on `main`:

```
scripts/release.sh            # or scripts/release.sh 0.2.0
git push --follow-tags
git switch dev && git merge main && git push
```

The script runs the checks, sets the version, adds the release to the
changelog, commits and tags.

CI builds the Windows downloads on every push, to check the packaging
(`scripts/package-windows.ps1`: the installer and the portable zip).

Every push to `dev` that passes CI becomes a dev build: a pre-release on
GitHub tagged `vX.Y.Z-dev.N`, with the Windows installer, the portable zip
and the Linux download (`scripts/package-linux.sh`). The newest three are
kept. For a release, build the downloads (and the Arch packages) on `main`
once it is tagged, with `HEIMDALL_RELEASE=1` set, and attach them to the
release.

Anything worth saying that commit messages do not, write by hand under
`## [Unreleased]` at the top of `CHANGELOG.md`; at release it joins that
release's entry.

## Dependencies

Use well-known, maintained crates rather than writing our own, above all
for cryptography. `cargo deny check` vets new ones; Dependabot proposes
updates as pull requests into `dev` each week.

## Using AI tools

Heimdall itself is written with a lot of help from AI coding tools; see the
[README](README.md#how-heimdall-is-made). Contributions made with them are
welcome too, on the same terms as any other:

- Say in the pull request that you used one, and which.
- You're responsible for the change: read all of it, build it, test it, and
  be ready to explain it.
- Changes to encryption, login or what the server can see need a clear
  explanation of why they're safe, whoever or whatever wrote them.
- Coding agents: see [AGENTS.md](AGENTS.md) for the layout, commands and
  rules they most often need.

## Privacy and accessibility

Two rules hold for every change:

- The server must not be able to hear or read what is said, or anyone's
  lists or keys: those stay end-to-end encrypted. It must not log
  conversations. Admins cannot snoop, by design.
- The apps must work fully with a screen reader: native controls with
  labels, and announcements spoken through it.
- The apps must also be clear to sighted people: a tidy layout, visible
  focus, and visible text for anything spoken or played as a sound.
