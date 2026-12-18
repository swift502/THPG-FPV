# Runs the launcher, what the released exe shows: game folder, Set up, Launch.
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot
& (Get-Cargo) run --release --manifest-path "$root\Cargo.toml"
exit $LASTEXITCODE
