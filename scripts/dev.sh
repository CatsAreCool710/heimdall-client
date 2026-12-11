#!/bin/sh
# Runs the apps as separate test people, each a portable copy in dev/NAME/
# with its own keys and history (dev/ is ignored by git).
#
#   scripts/dev.sh gui NAME        the desktop app as NAME
#   scripts/dev.sh tui NAME        the terminal UI as NAME (Linux)
#   scripts/dev.sh cli NAME [ARGS] the line client as NAME (Linux)
#   scripts/dev.sh list            the test people made so far
#   scripts/dev.sh reset NAME --yes  forget NAME's keys and history
#   scripts/dev.sh reset --all --yes forget everyone's
#
# Each run builds the program and copies it into dev/NAME/, keeping its
# data folder. Log in as NAME@heimdall.test against the local test server
# from heimdall-server's scripts/dev.sh; its accounts and passwords:
#   ../heimdall-server/scripts/dev.sh accounts
# HEIMDALL_DEV_DIR picks another folder than dev/. Works in Git Bash.
set -eu
cd "$(dirname "$0")/.."

DEV=${HEIMDALL_DEV_DIR:-dev}
TARGET=${CARGO_TARGET_DIR:-target}

usage() {
    sed -n '2,17p' "$0" | sed 's/^# \{0,1\}//'
    exit "${1:-0}"
}

windows() {
    case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) return 0 ;;
    *) return 1 ;;
    esac
}

# A test person's name: letters, digits, dots, dashes and underscores, as
# account names are.
check_name() {
    case "$1" in
    "" | *[!A-Za-z0-9._-]*)
        echo "A test person's name is letters, digits, dots, dashes and underscores." >&2
        exit 1
        ;;
    esac
}

# Builds `crate`, copies its program (and on Windows the screen reader
# DLLs beside it) into dev/NAME/, and makes the data folder that keeps the
# copy portable.
prepare() {
    crate=$1
    program=$2
    name=$3
    check_name "$name"
    cargo build --locked -p "$crate"
    dir=$DEV/$name
    mkdir -p "$dir/data"
    if windows; then
        cp "$TARGET/debug/$program.exe" "$dir/"
        for dll in "$TARGET"/debug/*.dll; do
            [ -f "$dll" ] && cp "$dll" "$dir/"
        done
    else
        cp "$TARGET/debug/$program" "$dir/"
    fi
}

linux_only() {
    if windows || [ "$(uname -s)" != Linux ]; then
        echo "The terminal apps are for Linux. On Windows, use: scripts/dev.sh gui NAME" >&2
        exit 1
    fi
}

case "${1:-}" in
gui)
    [ -n "${2:-}" ] || usage 1
    name=$2
    shift 2
    prepare heimdall-gui heimdall "$name"
    exec "$DEV/$name/heimdall" "$@"
    ;;
tui | cli)
    [ -n "${2:-}" ] || usage 1
    linux_only
    app=$1
    name=$2
    shift 2
    prepare "heimdall-$app" "heimdall-$app" "$name"
    # Its own control socket, so test people do not attach to each other.
    HEIMDALL_SOCKET=$(cd "$DEV/$name" && pwd)/control.sock
    export HEIMDALL_SOCKET
    exec "$DEV/$name/heimdall-$app" "$@"
    ;;
list)
    if [ -d "$DEV" ]; then
        ls "$DEV"
    else
        echo "No test people yet. Start one with: scripts/dev.sh gui NAME"
    fi
    ;;
reset)
    who=${2:-}
    [ -n "$who" ] || usage 1
    if [ "${3:-}" != "--yes" ]; then
        echo "This deletes the keys and history of $who in $DEV/. Add --yes." >&2
        exit 1
    fi
    if [ "$who" = --all ]; then
        rm -rf "$DEV"
        echo "Deleted $DEV/."
    else
        check_name "$who"
        rm -rf "${DEV:?}/$who"
        echo "Deleted $DEV/$who/."
    fi
    ;;
-h | --help | help | "")
    usage
    ;;
*)
    usage 1
    ;;
esac
