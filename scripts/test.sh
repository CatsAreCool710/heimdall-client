#!/bin/sh
# Runs the client tests. The engine tests need the server program, so this
# builds it in the heimdall-server repository next to this one first.
# Or set HEIMDALL_SERVER to a server program you already have.
set -eu
cd "$(dirname "$0")/.."
if [ -z "${HEIMDALL_SERVER:-}" ]; then
    server=../heimdall-server
    if [ ! -f "$server/Cargo.toml" ]; then
        echo "Clone heimdall-server next to this repository, or set HEIMDALL_SERVER." >&2
        exit 1
    fi
    (cd "$server" && cargo build --locked -p heimdall-server-bin)
    target=${CARGO_TARGET_DIR:-$server/target}
    HEIMDALL_SERVER="$(cd "$target/debug" && pwd)/heimdall-server"
    export HEIMDALL_SERVER
fi
cargo test --locked --workspace "$@"
