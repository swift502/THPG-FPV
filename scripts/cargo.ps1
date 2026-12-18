# Shared by build.ps1 / run.ps1: cargo from PATH, else the default rustup location.
function Get-Cargo {
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cargo) { return $cargo.Source }
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path $fallback) { return $fallback }
    throw 'Rust is required (https://rustup.rs).'
}
