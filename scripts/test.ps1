# Runs the client tests on Windows. The engine tests need the server
# program, so this builds it in the heimdall-server repository next to this
# one first. Or set HEIMDALL_SERVER to a server program you already have.
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'windows-env.ps1')
Set-Location $root
if (-not $env:HEIMDALL_SERVER) {
    $server = Join-Path (Split-Path -Parent $root) 'heimdall-server'
    if (-not (Test-Path (Join-Path $server 'Cargo.toml'))) {
        throw 'Clone heimdall-server next to this repository, or set HEIMDALL_SERVER.'
    }
    Push-Location $server
    cargo build --locked -p heimdall-server-bin
    $code = $LASTEXITCODE
    Pop-Location
    if ($code -ne 0) { exit $code }
    $env:HEIMDALL_SERVER = Join-Path $server 'target\debug\heimdall-server.exe'
}
# The tolk-sys crate (screen reader speech) copies files into a folder its
# build script does not create.
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
New-Item -ItemType Directory -Force (Join-Path $target 'debug\build\examples') | Out-Null
cargo test --locked --workspace @args
exit $LASTEXITCODE
