# Converts the THPG map into assets/. Pass -Game once; the path is remembered in .game-path.
#   .\scripts\convert.ps1 -Game "D:\Games\Tony Hawk's Proving Ground"
param(
    [string]$Game,
    [string[]]$Zones
)
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot

$python = Get-Command python -ErrorAction SilentlyContinue
if (-not $python) { throw 'Python 3 is required (https://www.python.org/downloads/).' }

$pyArgs = @("$root\converter\convert.py")
if ($Game) { $pyArgs += @('--game', $Game) }
if ($Zones) { $pyArgs += @('--zones') + $Zones }
& $python.Source @pyArgs
exit $LASTEXITCODE
