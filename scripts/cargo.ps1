# Shared by build.ps1 / run.ps1: cargo from PATH, else the default rustup location.

# SDK paths for the DLSS build (see AGENTS.md). Read from the registry when this
# shell started before they were set.
foreach ($name in 'VULKAN_SDK', 'DLSS_SDK', 'LIBCLANG_PATH') {
    if (-not [Environment]::GetEnvironmentVariable($name)) {
        $value = [Environment]::GetEnvironmentVariable($name, 'User')
        if (-not $value) { $value = [Environment]::GetEnvironmentVariable($name, 'Machine') }
        if ($value) { [Environment]::SetEnvironmentVariable($name, $value) }
    }
}
function Get-Cargo {
    $cargo = Get-Command cargo -ErrorAction SilentlyContinue
    if ($cargo) { return $cargo.Source }
    $fallback = Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe'
    if (Test-Path $fallback) { return $fallback }
    throw 'Rust is required (https://rustup.rs).'
}
