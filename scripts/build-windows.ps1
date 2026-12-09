<#
.SYNOPSIS
Builds the Heimdall desktop app on Windows, finding the build tools itself.

.DESCRIPTION
Needs Rust (rustup), Visual Studio 2022 or newer (or its Build Tools) with
"Desktop development with C++", and LLVM. CMake and Ninja come with Visual
Studio's C++ workload; a separate CMake install works too. Missing tools
are named with the winget command that installs them.

.EXAMPLE
scripts\build-windows.ps1
scripts\build-windows.ps1 -Debug
scripts\build-windows.ps1 -Run
#>
param(
    # Build without optimisations (faster to build, slower to run).
    [switch]$Debug,
    # Start the app once it is built.
    [switch]$Run
)
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'windows-env.ps1')
Set-Location $root

$profileName = if ($Debug) { 'debug' } else { 'release' }
$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
# The tolk-sys crate (screen reader speech) copies files into a folder its
# build script does not create.
New-Item -ItemType Directory -Force (Join-Path $target "$profileName\build\examples") | Out-Null

$cargoArgs = @('build', '--locked', '-p', 'heimdall-gui')
if (-not $Debug) { $cargoArgs += '--release' }
Write-Host "Building ($profileName). The first build compiles wxWidgets and takes a while."
& cargo @cargoArgs
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }

$exe = Join-Path $target "$profileName\heimdall.exe"
Write-Host "Built $exe" -ForegroundColor Green
Write-Host 'Keep nvdaControllerClient64.dll and SAAPI64.dll next to it for screen reader speech.'
if ($Run) { & $exe }
