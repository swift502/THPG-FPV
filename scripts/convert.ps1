# Converts the THPG map into assets/ (thpg_drone --convert, built first if needed). Pass -Game once; the path is
# remembered in .game-path.
#   .\scripts\convert.ps1 -Game "D:\Games\Tony Hawk's Proving Ground"
param(
    [string]$Game,
    [string[]]$Zones
)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot

$convertArgs = @('--convert')
if ($Game) { $convertArgs += @('--game', $Game) }
if ($Zones) { $convertArgs += @('--zones') + $Zones }
& (Get-Cargo) run --release --manifest-path "$root\Cargo.toml" -- @convertArgs
exit $LASTEXITCODE
