# Shared by build.ps1 / run.ps1: cargo from PATH, else the default rustup location.
function Get-Cargo {
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cargo) { return $cargo.Source }
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path $fallback) { return $fallback }
    throw 'Rust is required (https://rustup.rs).'
}

# Dev runs keep their home folder (map, libfpv, reports) in the repo's thpg_fpv\ and save edited data
# (no_collision.json, tunnel.json) back into data\.
$env:THPG_HOME = Join-Path (Split-Path $PSScriptRoot) 'thpg_fpv'
$env:THPG_DATA = Join-Path (Split-Path $PSScriptRoot) 'data'
