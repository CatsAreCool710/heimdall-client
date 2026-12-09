# Sets up this PowerShell session for building the Heimdall desktop app:
# finds Rust, the Visual Studio C++ tools, CMake, Ninja and libclang, and
# fetches the protocol submodule. Dot-source it: . scripts\windows-env.ps1
# build-windows.ps1 and test.ps1 do this themselves.
$root = Split-Path -Parent $PSScriptRoot

function Stop-Missing($what, $install) {
    throw "Missing: $what. Install it with: $install"
}

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    $cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
    if (Test-Path (Join-Path $cargoBin 'cargo.exe')) { $env:PATH = "$cargoBin;$env:PATH" }
    else { Stop-Missing 'Rust' 'winget install Rustlang.Rustup' }
}

if (-not (Test-Path (Join-Path $root 'protocol\Cargo.toml'))) {
    Write-Host 'Fetching the protocol submodule...'
    git -C $root submodule update --init
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
}

# Visual Studio, for the C++ compiler and its bundled CMake and Ninja.
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio\Installer\vswhere.exe'
$vs = $null
if (Test-Path $vswhere) {
    $vs = & $vswhere -latest -products * -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
}
if (-not $vs) {
    Stop-Missing 'Visual Studio C++ tools' 'winget install Microsoft.VisualStudio.2022.BuildTools --override "--add Microsoft.VisualStudio.Workload.VCTools --includeRecommended --passive"'
}
$vsCMake = Join-Path $vs 'Common7\IDE\CommonExtensions\Microsoft\CMake'

if (-not (Get-Command ninja -ErrorAction SilentlyContinue)) {
    $ninja = Join-Path $vsCMake 'Ninja'
    if (Test-Path (Join-Path $ninja 'ninja.exe')) { $env:PATH = "$ninja;$env:PATH" }
    else { Stop-Missing 'Ninja' 'winget install Ninja-build.Ninja' }
}

if (-not (Get-Command cmake -ErrorAction SilentlyContinue)) {
    $found = @((Join-Path $env:ProgramFiles 'CMake\bin'), (Join-Path $vsCMake 'CMake\bin')) |
        Where-Object { Test-Path (Join-Path $_ 'cmake.exe') } | Select-Object -First 1
    if ($found) { $env:PATH = "$found;$env:PATH" }
    else { Stop-Missing 'CMake' 'winget install Kitware.CMake' }
}

# libclang, for the generated wxWidgets bindings.
if (-not $env:LIBCLANG_PATH -or -not (Test-Path (Join-Path $env:LIBCLANG_PATH 'libclang.dll'))) {
    $found = @((Join-Path $env:ProgramFiles 'LLVM\bin'), (Join-Path $vs 'VC\Tools\Llvm\x64\bin')) |
        Where-Object { Test-Path (Join-Path $_ 'libclang.dll') } | Select-Object -First 1
    if ($found) { $env:LIBCLANG_PATH = $found }
    else { Stop-Missing 'LLVM (libclang)' 'winget install LLVM.LLVM' }
}
