Heimdall for Linux
==================

heimdall      the desktop app (GTK; works with the Orca screen reader)
heimdall-cli  the terminal client

Run either from this folder, or copy them somewhere on your PATH, such as
~/.local/bin. Opening the desktop app once registers it for heimdall://
login links.

For a menu entry, copy heimdall.desktop to ~/.local/share/applications
and put heimdall on your PATH (the entry runs "heimdall").

To start it when you log in, put it where it will stay, then turn on
File, Settings, Window, "Start Heimdall when I log in". That writes
~/.config/autostart/Heimdall.desktop, which GNOME, KDE, Xfce and most
desktops run; with a bare window manager such as i3 or sway, add
"exec heimdall" to its configuration instead.

They need GTK 3, ALSA (or PipeWire's ALSA support), Speech Dispatcher,
OpenSSL, libjpeg, libtiff and Ayatana AppIndicator (for the icon in the
notification area), which most desktop systems have. On Arch:

    sudo pacman -S --needed gtk3 alsa-lib speech-dispatcher openssl \
        libjpeg-turbo libtiff libayatana-appindicator

On Debian and Ubuntu:

    sudo apt install libgtk-3-0 libasound2 libspeechd2 libssl3 \
        libjpeg-turbo8 libtiff6 libayatana-appindicator3-1

(On Debian, libjpeg62-turbo in place of libjpeg-turbo8.)

To stay logged in, a Secret Service keyring (GNOME Keyring, KWallet) must
be running.
