# Downloads the latest libfpv release (https://github.com/hammerill/libfpv) into thpg_fpv\libfpv\
# (thpg_fpv --install-libfpv, built first if needed). Re-run to update. -Force reinstalls the same version.
param([switch]$Force)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot
$installArgs = @('--install-libfpv')
if ($Force) { $installArgs += '--force' }
& (Get-Cargo) run --release --manifest-path "$root\Cargo.toml" -- @installArgs
exit $LASTEXITCODE
