# Downloads the pinned libfpv release (setup::LIBFPV_VERSION, https://github.com/hammerill/libfpv) into
# thpg_fpv\libfpv\ (thpg_fpv --install-libfpv, built first if needed). -Force reinstalls the same version.
# -Latest installs the latest release instead, to test it before pinning.
param([switch]$Force, [switch]$Latest)
$ErrorActionPreference = 'Stop'
. "$PSScriptRoot\cargo.ps1"
$root = Split-Path $PSScriptRoot
$installArgs = @('--install-libfpv')
if ($Force) { $installArgs += '--force' }
if ($Latest) { $installArgs += '--latest' }
& (Get-Cargo) run --release --manifest-path "$root\Cargo.toml" -- @installArgs
exit $LASTEXITCODE
