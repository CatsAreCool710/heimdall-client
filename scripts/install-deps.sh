#!/bin/sh
# Installs what building the Heimdall desktop app needs on Linux, with the
# distribution's package manager: GTK 3, ALSA, Speech Dispatcher, OpenSSL,
# OpenGL, libjpeg and libtiff (wxWidgets links them), Ayatana AppIndicator
# (the notification area icon), clang, cmake, ninja and pkg-config. Rust itself comes from the
# distribution or from https://rustup.rs.
#
# The Arch package names are tested; the others follow each distribution's
# naming and may need adjusting.
set -eu

# Rust only if there is none yet (rustup users already have it).
have_rust() { command -v cargo >/dev/null; }
# The package that brings Rust, left out when there is one already.
rust_package() { have_rust || echo "$1"; }

if command -v pacman >/dev/null; then
    rust=$(rust_package rust)
    sudo pacman -S --needed ${rust:+"$rust"} git gtk3 alsa-lib openal speech-dispatcher openssl \
        mesa glu libsm libice libjpeg-turbo libtiff libayatana-appindicator clang cmake ninja pkgconf
elif command -v apt-get >/dev/null; then
    rust=$(rust_package cargo)
    sudo apt-get install -y ${rust:+"$rust"} git libgtk-3-dev libasound2-dev libopenal1 libspeechd-dev \
        libssl-dev libgl1-mesa-dev libglu1-mesa-dev libsm-dev libice-dev \
        libjpeg-dev libtiff-dev libayatana-appindicator3-dev clang libclang-dev cmake ninja-build pkg-config
elif command -v dnf >/dev/null; then
    rust=$(rust_package cargo)
    sudo dnf install -y ${rust:+"$rust"} git gtk3-devel alsa-lib-devel openal-soft speech-dispatcher-devel \
        openssl-devel mesa-libGL-devel mesa-libGLU-devel libSM-devel libICE-devel \
        libjpeg-turbo-devel libtiff-devel libayatana-appindicator-gtk3-devel clang clang-devel cmake ninja-build pkgconf-pkg-config
elif command -v zypper >/dev/null; then
    rust=$(rust_package cargo)
    sudo zypper install -y ${rust:+"$rust"} git gtk3-devel alsa-devel libopenal1 speech-dispatcher-devel \
        libopenssl-devel Mesa-libGL-devel glu-devel libSM-devel libICE-devel \
        libjpeg8-devel libtiff-devel libayatana-appindicator3-devel clang clang-devel cmake ninja pkg-config
else
    echo "Unknown package manager. Install the development packages for:" >&2
    echo "  GTK 3, ALSA, Speech Dispatcher, OpenSSL, OpenGL/GLU, libSM, libICE," >&2
    echo "  libjpeg, libtiff, Ayatana AppIndicator (GTK 3)," >&2
    echo "  plus clang (with libclang), cmake, ninja and pkg-config." >&2
    exit 1
fi
