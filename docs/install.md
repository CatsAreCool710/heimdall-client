# Installing and building

Heimdall has a desktop app, `heimdall`, for Windows and Linux, and two
terminal clients, `heimdall-cli` and `heimdall-tui`, for Linux only. This
page covers getting each one onto your computer, where each keeps what it
saves, and building them yourself.

Heimdall never checks for updates, downloads them or installs them by
itself, on any system.

## Windows

There are two downloads:

- `heimdall-VERSION-windows-setup.exe`, an installer;
- `heimdall-VERSION-windows-portable.zip`, a portable copy, which runs
  from any folder and keeps everything beside itself.

Both hold `heimdall.exe`, the two libraries that let the app speak through
your screen reader (`nvdaControllerClient64.dll` and `SAAPI64.dll`), and a
`licenses` folder with Heimdall's license and the licenses of those two
libraries. [Making the Windows downloads](#making-the-windows-downloads)
says how they are made.

### The installer

The installer installs Heimdall for your Windows user only. It needs no
administrator rights.

1. Run `heimdall-VERSION-windows-setup.exe`. The first page is **Set up
   Heimdall VERSION**. Choose **Next**.
2. Choose the folder. It is `%LOCALAPPDATA%\Programs\Heimdall` to start
   with. Choose **Next**.
3. Choose the parts to install:
   - **Heimdall (required)**: the app, a Start menu shortcut, and an entry
     in Windows' list of installed apps. It cannot be turned off.
   - **Desktop shortcut**: off to start with.
   - **Start Heimdall when I log in to Windows**: off to start with. You
     can change it later in the app, in **File** > **Settings** >
     **Window**, or in Windows' own list of startup apps. See
     [settings](settings.md).
4. Choose **Install**.
5. The last page has **Start Heimdall now**. Choose **Finish**.

The first time the app runs, it makes `heimdall://` links open it, for
your Windows user. See [Heimdall links](logging-in.md#heimdall-links).

### Updating

To update, download the newer `heimdall-VERSION-windows-setup.exe` and run
it. There is no need to uninstall first.

- The first page is **Update Heimdall from** the installed version **to**
  the new one, and names the folder Heimdall is in.
- It does not ask for a folder or about shortcuts. It updates Heimdall
  where it is, and leaves your shortcuts as they are: a shortcut you
  removed is not put back.
- If Heimdall is running, Setup asks first: "Heimdall is running and has
  to close before it can be updated. If you are talking, the turn ends.
  Your login, settings, keys and history are kept." **OK** closes
  Heimdall, the same as **File** > **Quit**. **Cancel** leaves it running
  and stops Setup.
- If Heimdall has not closed after 15 seconds, perhaps because a dialog is
  open in it, Setup says "Heimdall is still running. Close it (File,
  Quit), then choose Retry." Close Heimdall yourself, then choose
  **Retry**.
- Only the program files are replaced. Your settings, encryption keys,
  history, sound packs, logs and saved login are not touched, so you stay
  logged in as the same device.

Running the installer of the version that is already installed says
**Install Heimdall VERSION again**, and installs it again, which repairs
the program files.

Running an older installer over a newer Heimdall asks first whether to
replace the newer version with the older one anyway. **No** is the
default answer and stops Setup. Going back to an older version is not
supported: it may not be able to open the settings, keys and history the
newer one saved. Before an update changes how the history or the keys are
stored, Heimdall keeps a copy; see
[files from an earlier version](troubleshooting.md#files-from-an-earlier-version).

A silent install (`/S`) updates in the same way, but stops instead of
asking when Heimdall is running or when the installed version is newer.

### Uninstalling

Uninstall Heimdall from Windows' list of installed apps. The uninstaller
asks before it closes a running Heimdall, as Setup does. It removes the
program, its shortcuts, the `heimdall://` link handler and the startup
entry. It keeps your data in `%APPDATA%\Heimdall` and your saved login in
Windows Credential Manager, so installing again picks up where you left
off. To remove your data too, delete that folder after uninstalling.

### The portable copy

The zip holds a `Heimdall` folder that runs from anywhere, such as a USB
drive. Unpack it and run `heimdall.exe`.

What makes it portable is the `data` folder beside `heimdall.exe`:

- Everything is saved in `data`: settings, keys, history, sound packs,
  logs, and the saved login, which is a file there instead of an entry in
  Windows Credential Manager.
- It writes nothing to the registry, so `heimdall://` links do not open
  it. Paste them into the app instead, with **File** > **Paste a link**
  (Ctrl+Shift+K).
- It runs alongside an installed copy, or another portable copy, without
  the two getting in each other's way.

Keep the folder private: anyone who copies it can use your account. Any
copy of `heimdall.exe` with a `data` folder beside it is portable. Remove
or rename the folder and it saves its data where an installed copy does.

To update a portable copy, unpack the new zip, then move your `data`
folder into the new `Heimdall` folder, in place of its empty one.

### Where things are saved on Windows

| What | Where |
|------|-------|
| The program | `%LOCALAPPDATA%\Programs\Heimdall\heimdall.exe` |
| Settings (`settings.ini`), encryption keys and history (`keys`), sound packs and logs (`logs`) | `%APPDATA%\Heimdall` |
| The saved login, and the key that encrypts the key and history files | Windows Credential Manager |
| Everything, in a portable copy | The `data` folder beside `heimdall.exe` |

## Linux

### Arch Linux packages

The Arch packages are built from a copy of the source, made with
`git clone --recursive` (see [building from source](#building-from-source)).

For the terminal clients only, with no desktop build:

```sh
cd packaging/arch/cli
makepkg -si
```

This installs the `heimdall-cli` package: `heimdall-cli`, `heimdall-tui`
and the systemd user units.

For the desktop app and the terminal clients:

```sh
cd packaging/arch/desktop
makepkg -si
```

This builds two packages and installs both: `heimdall-desktop`, the app,
with a menu entry, and `heimdall-cli`. For the app alone, run `makepkg`
without `-si`, then install only its package file:

```sh
sudo pacman -U heimdall-desktop-*.pkg.tar.zst
```

The first desktop build compiles wxWidgets and takes a while.

Optional packages:

- `openal`: sound through PipeWire or PulseAudio, in a text console as
  well as on a desktop. See [sound on Linux](#sound-on-linux).
- `gnome-keyring`, or any other Secret Service provider: keeps the saved
  login in a keyring instead of a private file.
- `orca`: a screen reader for the desktop.

The systemd user units are installed but not turned on. See
[running in the background](terminal-clients.md#running-in-the-background).

### The Linux archive

`scripts/package-linux.sh` builds
`dist/heimdall-VERSION-linux-ARCH.tar.gz`, and a `.sha256` file to check
it against. It holds `heimdall`, `heimdall-cli`, `heimdall-tui`, a menu
entry (`heimdall.desktop`) and a short README.

1. Unpack it.
2. Run the programs from the unpacked folder, or copy them to a folder on
   your `PATH`, such as `~/.local/bin`.
3. For a menu entry, copy `heimdall.desktop` to
   `~/.local/share/applications`. The entry runs `heimdall`, so it must be
   on your `PATH`.
4. To start the app when you log in, put it where it will stay, then turn
   on **File** > **Settings** > **Window** > **Start Heimdall when I log
   in**. See [settings](settings.md).

The desktop app needs GTK 3, ALSA (or the ALSA support of PipeWire),
Speech Dispatcher, OpenSSL, libjpeg, libtiff and Ayatana AppIndicator,
for its icon in the notification area. On Arch:

```sh
sudo pacman -S --needed gtk3 alsa-lib speech-dispatcher openssl \
    libjpeg-turbo libtiff libayatana-appindicator
```

On Debian and Ubuntu:

```sh
sudo apt install libgtk-3-0 libasound2 libspeechd2 libssl3 \
    libjpeg-turbo8 libtiff6 libayatana-appindicator3-1
```

On Debian, install `libjpeg62-turbo` in place of `libjpeg-turbo8`.

The first time the desktop app runs, it makes `heimdall://` links open
it, with a file in `~/.local/share/applications`.

### Where things are saved on Linux

| What | Where |
|------|-------|
| Settings, encryption keys and history (`keys`), sound packs and logs (`logs`) | `~/.local/share/heimdall`, or `$XDG_DATA_HOME/heimdall` |
| The saved login | The Secret Service keyring, or, where there is none, a file only you can read in `~/.local/share/heimdall/tokens/` |
| The key that encrypts the key and history files | The Secret Service keyring, or, where there is none, a file only you can read beside them |
| The terminal clients' last address and settings | `~/.local/share/heimdall/cli.json` |
| The control socket | `$XDG_RUNTIME_DIR/heimdall/control.sock` |

### Sound on Linux

The terminal clients and the desktop app play and record sound through
OpenAL Soft when it is installed (`openal` on Arch, `libopenal1` on Debian
and Ubuntu). It reaches PipeWire, PulseAudio, ALSA or OSS, in a text
console as well as on a desktop. Without it, they use ALSA directly.

- `--audio-driver pipewire` (or `pulse`, `alsa`, `oss`) on the terminal
  clients, or the `HEIMDALL_AUDIO_DRIVER` environment variable, chooses
  the sound system OpenAL Soft uses. Without it, the first that works is
  used.
- The `HEIMDALL_AUDIO=alsa` environment variable skips OpenAL Soft and
  uses ALSA directly.

## Building from source

The protocol is a git submodule, so clone with it:

```sh
git clone --recursive https://git.example.org/heimdall-client.git
```

Use the repository's own address in place of `git.example.org`. In a
clone made without `--recursive`, run `git submodule update --init`.

You need Rust 1.91 or newer.

The apps keep each account's keys and history in database files encrypted
with SQLCipher. On Windows, building SQLCipher compiles OpenSSL from
source. On Linux, it uses the system's OpenSSL.

### On Windows

You need:

- Rust: `winget install Rustlang.Rustup`
- Visual Studio 2022 or newer, or its Build Tools, with **Desktop
  development with C++**, which brings CMake and Ninja
- LLVM, for libclang: `winget install LLVM.LLVM`
- Strawberry Perl and NASM, for OpenSSL:
  `winget install StrawberryPerl.StrawberryPerl` and
  `winget install NASM.NASM`

The Perl that comes with Git Bash cannot build OpenSSL. Point the build at
Strawberry Perl with `OPENSSL_SRC_PERL`, and put the folder NASM was
installed to on `PATH`, for example:

```powershell
$env:OPENSSL_SRC_PERL = 'C:/Strawberry/perl/bin/perl.exe'
$env:PATH = "C:\path\to\NASM;$env:PATH"
```

Then build:

```powershell
scripts\build-windows.ps1
```

The script finds the Visual Studio tools, CMake, Ninja and libclang. For
each one that is missing, it names it with the `winget` command that
installs it. It builds `target\release\heimdall.exe`.

- `-Debug` builds faster, and the app runs slower.
- `-Run` starts the app once it is built.

The first build compiles wxWidgets and takes a while. Keep
`nvdaControllerClient64.dll` and `SAAPI64.dll` beside the program for
screen reader speech. The build puts them there.

To run `cargo` yourself, set up a PowerShell session the same way first:

```powershell
. scripts\windows-env.ps1
```

The terminal clients run on Linux only.

### Making the Windows downloads

With NSIS 3 installed (`winget install NSIS.NSIS`):

```powershell
scripts\package-windows.ps1
```

It builds the release app, then writes the installer and the portable zip
to `dist\`. `-SkipBuild` packs the release build that is already there
instead of building it again.

### On Linux

`scripts/install-deps.sh` installs what the build needs with pacman, apt,
dnf or zypper: GTK 3, ALSA, OpenAL Soft, Speech Dispatcher, OpenSSL,
OpenGL, libjpeg, libtiff, Ayatana AppIndicator, clang, cmake, ninja and
pkg-config, and Rust if there is none. Only the Arch package names are
tested. Then:

```sh
cargo build --release -p heimdall-gui
```

The program is `target/release/heimdall`. For the terminal clients:

```sh
cargo build --release -p heimdall-cli -p heimdall-tui
```

This makes `target/release/heimdall-cli` and `target/release/heimdall-tui`.
Of the dependencies above, the terminal clients need only ALSA and
OpenSSL, and OpenAL Soft if you want it. They need no desktop.

## Running the tests

On Linux:

```sh
scripts/test.sh
```

On Windows:

```powershell
scripts\test.ps1
```

The engine tests run the client engine against a real server program from
the heimdall-server repository, with a fake microphone and speaker. The
scripts build that program from a clone of heimdall-server beside this
repository. To use a server program you already have, set
`HEIMDALL_SERVER` to it.
