Heimdall for Linux
==================

heimdall      the desktop app (GTK; works with the Orca screen reader)
heimdall-cli  the terminal client

Run either from this folder, or copy them somewhere on your PATH, such as
~/.local/bin. Opening the desktop app once registers it for heimdall://
login links.

For a menu entry, copy heimdall.desktop to ~/.local/share/applications
and put heimdall on your PATH (the entry runs "heimdall").

They need GTK 3, ALSA (or PipeWire's ALSA support), Speech Dispatcher and
OpenSSL, which most desktop systems have. On Arch:

    sudo pacman -S --needed gtk3 alsa-lib speech-dispatcher openssl

On Debian and Ubuntu:

    sudo apt install libgtk-3-0 libasound2 libspeechd2 libssl3

To stay logged in, a Secret Service keyring (GNOME Keyring, KWallet) must
be running.
