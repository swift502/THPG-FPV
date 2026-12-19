# Dot-sourced by the other scripts: Get-Cargo finds cargo on PATH, else in the default rustup location.
function Get-Cargo {
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cargo) { return $cargo.Source }
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path $fallback) { return $fallback }
    throw 'Rust is required (https://rustup.rs).'
}
