# Runs the game (building first if needed), or the launcher while the map or libfpv is missing. Extra arguments
# go to the app, e.g. --screenshot shot.png
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot
& (Get-Cargo) run --release --manifest-path "$root\Cargo.toml" -- --play @args
exit $LASTEXITCODE
