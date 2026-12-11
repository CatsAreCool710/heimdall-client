<#
.SYNOPSIS
Builds the Windows downloads: an installer and a portable zip.

.DESCRIPTION
Builds the release app (unless -SkipBuild), then writes to dist\:
  heimdall-<version>-windows-setup.exe     installs for the current user,
                                           no administrator rights needed
  heimdall-<version>-windows-portable.zip  a Heimdall folder that keeps all
                                           its data in a "data" folder inside

Needs NSIS 3 (winget install NSIS.NSIS); it is found on the PATH or
through its registry entry.

.EXAMPLE
scripts\package-windows.ps1
scripts\package-windows.ps1 -SkipBuild
#>
param(
    # Package the release build already in the target folder.
    [switch]$SkipBuild
)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot

if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot 'build-windows.ps1')
    if ($LASTEXITCODE) { exit $LASTEXITCODE }
}

$target = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root 'target' }
$source = Join-Path $target 'release'
$files = 'heimdall.exe', 'nvdaControllerClient64.dll', 'SAAPI64.dll'
foreach ($f in $files) {
    if (-not (Test-Path (Join-Path $source $f))) {
        throw "Missing $f in $source. Build first: scripts\build-windows.ps1"
    }
}

# The version the build was named (heimdall-build), such as 0.1.0 or
# 0.1.1-dev.57, from the program itself. Piped, so PowerShell waits for it.
$version = ((& (Join-Path $source 'heimdall.exe') -V | Out-String).Trim() -split ' ')[-1]
if ($version -notmatch '^(\d+\.\d+\.\d+)(-dev\.(\d+))?$') {
    throw "heimdall.exe -V gave no version: '$version'"
}
# Windows and the installer compare four numbers: the version, then the
# build number, which rises with every commit, so a dev build sorts below
# the release made from it and above the release before it.
$build = if ($Matches[3]) { $Matches[3] }
    elseif ($env:HEIMDALL_BUILD_NUMBER) { $env:HEIMDALL_BUILD_NUMBER }
    else { (git -C $root rev-list --count HEAD).Trim() }
$number = "$($Matches[1]).$build"
# The licences of the screen reader DLLs, shipped with them.
$licenses = Join-Path $root 'crates\heimdall-gui\windows'
$licenseFiles = 'LICENSE-NVDA.txt', 'LICENSE-Tolk.txt'
foreach ($f in $licenseFiles) {
    if (-not (Test-Path (Join-Path $licenses $f))) { throw "Missing $f in $licenses." }
}

function Find-Makensis {
    $cmd = Get-Command makensis -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    foreach ($key in 'HKLM:\SOFTWARE\WOW6432Node\NSIS', 'HKLM:\SOFTWARE\NSIS', 'HKCU:\SOFTWARE\NSIS') {
        $dir = (Get-ItemProperty $key -ErrorAction SilentlyContinue).'(default)'
        if ($dir -and (Test-Path (Join-Path $dir 'makensis.exe'))) { return (Join-Path $dir 'makensis.exe') }
    }
    foreach ($dir in "${env:ProgramFiles(x86)}\NSIS", "$env:ProgramFiles\NSIS") {
        if (Test-Path (Join-Path $dir 'makensis.exe')) { return (Join-Path $dir 'makensis.exe') }
    }
    throw 'NSIS not found. Install it with: winget install NSIS.NSIS'
}
$makensis = Find-Makensis

$dist = Join-Path $root 'dist'
New-Item -ItemType Directory -Force $dist | Out-Null

# The installer.
$setup = Join-Path $dist "heimdall-$version-windows-setup.exe"
& $makensis /V2 /INPUTCHARSET UTF8 "/DVERSION=$version" "/DNUMBER=$number" "/DSOURCE=$source" "/DLICENSE=$(Join-Path $root 'LICENSE')" "/DLICENSES=$licenses" "/DOUTFILE=$setup" `
    (Join-Path $root 'packaging\windows\heimdall.nsi')
if ($LASTEXITCODE) { throw "makensis failed ($LASTEXITCODE)" }

# The portable zip: a Heimdall folder whose empty data folder makes it
# portable and keeps everything beside the program.
$stage = Join-Path $dist 'portable'
if (Test-Path $stage) { Remove-Item -Recurse -Force $stage }
$folder = Join-Path $stage 'Heimdall'
New-Item -ItemType Directory -Force $folder | Out-Null
foreach ($f in $files) { Copy-Item (Join-Path $source $f) $folder }
$licenseFolder = Join-Path $folder 'licenses'
New-Item -ItemType Directory -Force $licenseFolder | Out-Null
foreach ($f in $licenseFiles) { Copy-Item (Join-Path $licenses $f) $licenseFolder }
Copy-Item (Join-Path $root 'LICENSE') (Join-Path $licenseFolder 'LICENSE-Heimdall.txt')
New-Item -ItemType Directory -Force (Join-Path $folder 'data') | Out-Null
$zip = Join-Path $dist "heimdall-$version-windows-portable.zip"
if (Test-Path $zip) { Remove-Item -Force $zip }
# ZipFile keeps the empty data folder, which Compress-Archive would drop.
Add-Type -AssemblyName System.IO.Compression.FileSystem
[IO.Compression.ZipFile]::CreateFromDirectory($folder, $zip, [IO.Compression.CompressionLevel]::Optimal, $true)
Remove-Item -Recurse -Force $stage

Write-Host "Made $setup" -ForegroundColor Green
Write-Host "Made $zip" -ForegroundColor Green
