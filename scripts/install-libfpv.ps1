# Downloads the latest libfpv release (https://github.com/hammerill/libfpv) into libfpv\:
# the split build's libfpv.dll and the portable runtime's server, OSD fonts and presets.
# Re-run to update. -Force reinstalls the same version.
param([switch]$Force)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$root = Split-Path $PSScriptRoot
$dest = Join-Path $root 'libfpv'

$release = Invoke-RestMethod 'https://api.github.com/repos/hammerill/libfpv/releases/latest' -Headers @{ 'User-Agent' = 'thpg-drone' }
$version = $release.tag_name.TrimStart('v')
$versionFile = Join-Path $dest 'VERSION'
if (-not $Force -and (Test-Path $versionFile) -and ((Get-Content $versionFile -Raw).Trim() -eq $version)) {
    Write-Host "libfpv $version is already installed."
    exit 0
}

function Get-Asset($name) {
    $asset = $release.assets | Where-Object name -eq $name
    if (-not $asset) { throw "libfpv $version has no asset $name" }
    $zip = Join-Path $tmp $name
    Write-Host "Downloading $name"
    Invoke-WebRequest $asset.browser_download_url -OutFile $zip -UseBasicParsing
    $out = Join-Path $tmp ([IO.Path]::GetFileNameWithoutExtension($name))
    Expand-Archive $zip $out -Force
    $out
}

$tmp = Join-Path ([IO.Path]::GetTempPath()) "thpg-libfpv-$version"
if (Test-Path $tmp) { Remove-Item $tmp -Recurse -Force }
New-Item -ItemType Directory $tmp | Out-Null
try {
    $lib = Get-Asset "libfpv-$version-win64-split.zip"
    $runtime = Get-Asset "libfpv-runtime-$version-portable.zip"

    $dll = Get-ChildItem $lib -Recurse -Filter libfpv.dll | Select-Object -First 1
    $server = Get-ChildItem $runtime -Recurse -Filter libfpv-server.exe | Where-Object { $_.Directory.Name -eq $version } | Select-Object -First 1
    if (-not $dll -or -not $server) { throw 'Unexpected release layout' }

    if (Test-Path $dest) { Remove-Item $dest -Recurse -Force }
    New-Item -ItemType Directory $dest | Out-Null
    Copy-Item "$($dll.DirectoryName)\*" $dest -Recurse
    Copy-Item "$($server.DirectoryName)\*" $dest -Recurse -Force
    Set-Content $versionFile $version -NoNewline
    Write-Host "Installed libfpv $version in $dest"
} finally {
    Remove-Item $tmp -Recurse -Force -ErrorAction SilentlyContinue
}
