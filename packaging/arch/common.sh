# Shared by cli/PKGBUILD and desktop/PKGBUILD: both build from this
# checkout, with the protocol submodule.

# The repository root, two folders above the PKGBUILD's own.
_root=$(realpath "$startdir/../../..")

pkgver() {
    local version count commit
    version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$_root/Cargo.toml" | head -1)
    # The checkout may belong to another user than the one building.
    count=$(git -c safe.directory="$_root" -C "$_root" rev-list --count HEAD 2>/dev/null)
    commit=$(git -c safe.directory="$_root" -C "$_root" rev-parse --short HEAD 2>/dev/null)
    if [[ -n $count && -n $commit ]]; then
        printf '%s.r%s.g%s' "$version" "$count" "$commit"
    else
        printf '%s' "$version"
    fi
}

prepare() {
    if [[ ! -f "$_root/protocol/Cargo.toml" ]]; then
        error "The protocol submodule is missing: run git submodule update --init"
        return 1
    fi
    cd "$_root"
    cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

check() {
    # The engine tests need a running server program (scripts/test.sh);
    # here, only the tests that stand alone.
    cd "$_root"
    export CARGO_TARGET_DIR="$srcdir/target"
    cargo test --frozen --release -p heimdall-core --lib
}

_cli_pkgdesc="Heimdall push-to-talk for Linux terminals and consoles: a line client, a terminal UI and a background service"
_cli_depends=('openssl' 'alsa-lib' 'zlib' 'brotli' 'zstd' 'gcc-libs' 'glibc')
_cli_optdepends=('openal: sound through PipeWire or PulseAudio, also in a text console'
                 'gnome-keyring: keep the login in a keyring rather than a private file')

# The terminal clients, their systemd user units and the documentation.
_package_cli() {
    install -Dm755 "$srcdir/target/release/heimdall-cli" "$pkgdir/usr/bin/heimdall-cli"
    install -Dm755 "$srcdir/target/release/heimdall-tui" "$pkgdir/usr/bin/heimdall-tui"
    local units="$pkgdir/usr/lib/systemd/user"
    install -Dm644 "$_root/crates/heimdall-cli/systemd/heimdall.socket" "$units/heimdall.socket"
    # The packaged program's full path; the unit's comment about it is for
    # copies made by hand.
    sed 's|^ExecStart=heimdall-cli |ExecStart=/usr/bin/heimdall-cli |' \
        "$_root/crates/heimdall-cli/systemd/heimdall.service" >"$srcdir/heimdall.service"
    install -Dm644 "$srcdir/heimdall.service" "$units/heimdall.service"
    _package_docs heimdall-cli
}

_package_docs() {
    local doc="$pkgdir/usr/share/doc/$1"
    install -Dm644 "$_root/README.md" "$doc/README.md"
    install -Dm644 "$_root/protocol/docs/privacy.md" "$doc/privacy.md"
    install -Dm644 "$_root/protocol/docs/encryption.md" "$doc/encryption.md"
}
