# Runs the app (building first if needed). Extra arguments go to the app, e.g. --screenshot shot.png
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot

if (-not (Test-Path "$root\assets\world.json")) {
    throw 'No converted map in assets\. Run scripts\convert.ps1 -Game <THPG game folder> first.'
}
if (-not (Test-Path "$root\libfpv\libfpv.dll")) {
    & "$PSScriptRoot\install-libfpv.ps1"
}
& (Get-Cargo) run --release --manifest-path "$root\Cargo.toml" -- @args
exit $LASTEXITCODE
