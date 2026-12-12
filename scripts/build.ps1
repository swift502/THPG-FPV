# Builds the app (release).
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot

& (Get-Cargo) build --release --manifest-path "$root\Cargo.toml"
exit $LASTEXITCODE
