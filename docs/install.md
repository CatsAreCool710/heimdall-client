# Installing and building

## Windows

There are two downloads, made by `scripts\package-windows.ps1` (see
[making the Windows downloads](#making-the-windows-downloads)):

- `heimdall-VERSION-windows-setup.exe`, an installer;
- `heimdall-VERSION-windows-portable.zip`, a portable copy.

Both include `nvdaControllerClient64.dll` and `SAAPI64.dll`, which let the
app speak through NVDA and other screen readers, and their licences in a
`licenses` folder: NVDA's controller client (LGPL 2.1) and Tolk (LGPL 3).

### The installer

The installer installs for the current user only, without administrator
rights, into `%LOCALAPPDATA%\Programs\Heimdall`, with a Start menu
shortcut, an optional desktop shortcut and an entry in Installed apps.
It can also start Heimdall when you log in to Windows, off at first;
the app's File, Settings, Window changes that later, as do Settings,
Apps, Startup and Task Manager.

| What | Where |
|------|-------|
| The program | `%LOCALAPPDATA%\Programs\Heimdall\heimdall.exe` |
| Settings, encryption keys, history, sound packs and logs | `%APPDATA%\Heimdall` |
| The saved login, and the key that encrypts the key files | Windows Credential Manager |

Uninstalling keeps your data in `%APPDATA%\Heimdall`, so reinstalling
picks up where you left off; delete that folder to remove it too.

#### Updating

Heimdall never checks for updates, downloads them or installs them by
itself. To update, get the newer `heimdall-VERSION-windows-setup.exe`
and run it. There is no need to uninstall first.

- The first page says "Update Heimdall from" the installed version "to"
  the new one, and where it is installed.
- It does not ask for a folder or about shortcuts: it updates Heimdall
  where it is, and leaves your shortcuts as they are. A Start menu or
  desktop shortcut you removed is not put back.
- If Heimdall is running, Setup asks before it closes it: OK closes
  Heimdall, Cancel leaves it running and stops Setup. Closing it this way
  is the same as File, Quit, so a talk turn in progress ends. If Heimdall
  has not closed after 15 seconds (a dialog may be open in it), Setup
  asks you to close it yourself, then choose Retry.
- The program files are replaced. Your settings, encryption keys,
  history, sound packs, logs and saved login are not touched, so you stay
  logged in with the same device.
- The last page offers to start Heimdall again.

Running the installer of the version already installed says so, and
installs it again, which repairs the program files.

Running an older installer over a newer Heimdall warns first, with No as
the default answer: going back is not supported, and the older version
may not be able to open what the newer one saved. Before the first start
after an update that changes the layout of the history, Heimdall keeps a
copy of it (see [troubleshooting](troubleshooting.md#files-from-an-earlier-version)).

A silent install (`/S`) updates in the same way, but stops instead of
asking if Heimdall is running or the installed version is newer.

The uninstaller also asks before it closes a running Heimdall.

A portable copy is updated by unpacking the new zip and moving your
`data` folder into it.

The app makes `heimdall://` links open it, for the current user, when it
first runs.

### The portable copy

The zip holds a `Heimdall` folder to run from anywhere, a USB stick say.
Its `data` folder, beside `heimdall.exe`, is what makes it portable:

- everything is kept in `data`: settings, keys, history, sound packs,
  logs, and the saved login, which is a file there instead of in the
  Credential Manager;
- it writes nothing to the registry, so `heimdall://` links do not open
  it; paste them into the app instead (see
  [links](logging-in.md#heimdall-links));
- it runs alongside an installed copy, or another portable one, without
  the two getting in each other's way.

Keep the folder private: anyone who copies it can use your account. Any
copy of the program with a `data` folder next to it is portable; remove or
rename the folder and it behaves like an installed copy.

## Linux

### Arch Linux packages

From a clone made with `git clone --recursive`:

- **Terminal clients only**, with no desktop build:

  ```sh
  cd packaging/arch/cli
  makepkg -si
  ```

  This installs the `heimdall-cli` package: `heimdall-cli`,
  `heimdall-tui` and the systemd user units.
- **The desktop app and the terminal clients**:

  ```sh
  cd packaging/arch/desktop
  makepkg -si
  ```

  This builds both packages: `heimdall-desktop` (the app, with a menu
  entry that opens `heimdall://` links) and `heimdall-cli`. For the app
  alone, run `makepkg` and install just its package file:

  ```sh
  sudo pacman -U heimdall-desktop-*.pkg.tar.zst
  ```

The first desktop build compiles wxWidgets and takes a while. Optional
packages: `openal` for sound through PipeWire or PulseAudio, also in a
text console; `gnome-keyring` (or any Secret Service provider) to keep the
login in a keyring rather than a private file; `orca` for the desktop.

The systemd user units are installed but not enabled; see
[running in the background](terminal-client.md#running-in-the-background).

### The Linux archive

`scripts/package-linux.sh` builds `dist/heimdall-VERSION-linux-ARCH.tar.gz`
with the desktop app, `heimdall-cli`, a menu entry and a short README. Run
either program from the unpacked folder, or copy them somewhere on your
`PATH`, such as `~/.local/bin`. For a menu entry, copy `heimdall.desktop`
to `~/.local/share/applications`. To start it when you log in, turn on
File, Settings, Window, "Start Heimdall when I log in" once it is where
it will stay; see [the desktop app](desktop-app.md#the-notification-area).
They need GTK 3, ALSA (or PipeWire's
ALSA support), Speech Dispatcher and OpenSSL:

```sh
sudo pacman -S --needed gtk3 alsa-lib speech-dispatcher openssl
```

```sh
sudo apt install libgtk-3-0 libasound2 libspeechd2 libssl3
```

To stay logged in, a Secret Service keyring (GNOME Keyring, KWallet) must
be running; without one, the login is kept in a file only you can read.

### Where things are kept on Linux

| What | Where |
|------|-------|
| Settings, encryption keys, history, sound packs and logs | `~/.local/share/heimdall` (or `$XDG_DATA_HOME/heimdall`) |
| The saved login | The Secret Service keyring, or `~/.local/share/heimdall/tokens/` where there is none |
| The terminal clients' last address and log level | `~/.local/share/heimdall/cli.json` |
| The control socket | `$XDG_RUNTIME_DIR/heimdall/control.sock` |

## Building from source

The protocol is a git submodule, so clone with it:

```sh
git clone --recursive https://git.example.org/heimdall-client.git
```

or, in a clone made without it, `git submodule update --init`. You need
Rust 1.91 or newer.

The apps keep each account's keys and history in database files
encrypted with SQLCipher, and building it compiles OpenSSL from source.

### On Windows

You need:

- Rust: `winget install Rustlang.Rustup`
- Visual Studio 2022 or newer, or its Build Tools, with "Desktop
  development with C++", which brings CMake and Ninja
- LLVM, for libclang: `winget install LLVM.LLVM`
- Strawberry Perl and NASM, for OpenSSL:
  `winget install StrawberryPerl.StrawberryPerl` and
  `winget install NASM.NASM`

Git Bash's own Perl cannot build OpenSSL. Point the build at Strawberry's
with `OPENSSL_SRC_PERL`, and put the folder NASM was installed to on
`PATH`, for example:

```powershell
$env:OPENSSL_SRC_PERL = 'C:/Strawberry/perl/bin/perl.exe'
$env:PATH = "C:\path\to\NASM;$env:PATH"
```

Then build:

```powershell
scripts\build-windows.ps1
```

The script finds the Visual Studio tools, CMake, Ninja and libclang, says
which are missing with the `winget` command that installs each, fetches
the protocol submodule if needed, and builds `target\release\heimdall.exe`.
`-Debug` builds faster but runs slower; `-Run` starts the app afterwards.
The first build compiles wxWidgets and takes a while. Keep
`nvdaControllerClient64.dll` and `SAAPI64.dll` next to the program for
screen reader speech; the build puts them there.

`scripts\windows-env.ps1`, dot-sourced, sets up a PowerShell session the
same way for running `cargo` yourself:

```powershell
. scripts\windows-env.ps1
```

The terminal clients run on Linux only.

### Making the Windows downloads

With NSIS 3 installed (`winget install NSIS.NSIS`):

```powershell
scripts\package-windows.ps1
```

It builds the release app (skip that with `-SkipBuild`) and writes the
installer and the portable zip to `dist\`.

### On Linux

`scripts/install-deps.sh` installs what the build needs with pacman, apt,
dnf or zypper: GTK 3, ALSA, OpenAL, Speech Dispatcher, OpenSSL, OpenGL,
libjpeg, libtiff, Ayatana AppIndicator, clang, cmake, ninja and pkg-config, and Rust if
there is none. Then:

```sh
cargo build --release -p heimdall-gui
```

The program is `target/release/heimdall`. The terminal clients:

```sh
cargo build --release -p heimdall-cli -p heimdall-tui
```

make `target/release/heimdall-cli` and `target/release/heimdall-tui`. Of
those dependencies they need only ALSA and OpenSSL (and OpenAL, if you
want it), and no desktop.

### Sound on Linux

The terminal clients and the Linux desktop app play and record through
OpenAL Soft when it is installed (`openal` on Arch, `libopenal1` on Debian
and Ubuntu). It reaches PipeWire, PulseAudio, ALSA or OSS, in a text
console as well as on a desktop. Without it they use ALSA directly.

- `--audio-driver pipewire` (or `pulse`, `alsa`, `oss`) on the terminal
  clients, or the `HEIMDALL_AUDIO_DRIVER` environment variable, chooses
  the sound system OpenAL uses.
- `HEIMDALL_AUDIO=alsa` skips OpenAL and uses ALSA directly.

## Running the tests

```sh
scripts/test.sh
```

```powershell
scripts\test.ps1
```

The engine tests run the client engine against a real server program from
the heimdall-server repository, with a fake microphone and speaker. The
scripts expect that repository cloned next to this one, or
`HEIMDALL_SERVER` set to a server program.
