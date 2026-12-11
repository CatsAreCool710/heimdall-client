#!/bin/sh
# Everything CI checks, run here: formatting, lints and tests. The pre-push
# hook runs this, so nothing that fails it gets pushed. On Windows it hands
# over to check.ps1, which finds the build tools first.
set -eu
cd "$(dirname "$0")/.."
# Secrets, shell scripts and CI workflows (tools not installed are skipped).
scripts/lint-repo.sh
case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*)
        exec powershell.exe -NoProfile -ExecutionPolicy Bypass -File scripts/check.ps1
        ;;
esac
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
exec scripts/test.sh
