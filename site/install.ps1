# ORVIX one-line installer for Windows x86_64
# Usage: irm https://orvixweb.pages.dev/install.ps1 | iex
$ErrorActionPreference = "Stop"

$ManifestUrl = if ($env:ORVIX_UPDATE_URL) { $env:ORVIX_UPDATE_URL } else { "https://orvixweb.pages.dev/releases/latest.json" }
$InstallDir = if ($env:ORVIX_INSTALL_DIR) { $env:ORVIX_INSTALL_DIR } else { Join-Path $env:LOCALAPPDATA "orvix\bin" }
New-Item -ItemType Directory -Force -Path $InstallDir | Out-Null

Write-Host "Fetching manifest: $ManifestUrl"
$Manifest = Invoke-RestMethod -Uri $ManifestUrl -UseBasicParsing
$Asset = $Manifest.assets."windows-x86_64"
if (-not $Asset) { throw "Manifest missing windows-x86_64 asset" }

$Target = Join-Path $InstallDir "orvix.exe"
$Tmp = Join-Path $InstallDir "orvix.download.tmp"

Write-Host "Downloading windows-x86_64 from $($Asset.url)"
Invoke-WebRequest -Uri $Asset.url -OutFile $Tmp -UseBasicParsing

$ActualSha = (Get-FileHash -Path $Tmp -Algorithm SHA256).Hash.ToLower()
$ExpectedSha = $Asset.sha256.ToLower()
if ($ActualSha -ne $ExpectedSha) {
    Remove-Item -Force $Tmp -ErrorAction SilentlyContinue
    throw "SHA-256 mismatch (expected $ExpectedSha, got $ActualSha)"
}

if (Test-Path $Target) {
    $Old = "$Target.old"
    Remove-Item -Force $Old -ErrorAction SilentlyContinue
    Move-Item -Force $Target $Old
}
Move-Item -Force $Tmp $Target

$UserPath = [Environment]::GetEnvironmentVariable("Path", "User")
if (-not ($UserPath -split ";" | Where-Object { $_ -eq $InstallDir })) {
    $NewPath = if ($UserPath) { "$UserPath;$InstallDir" } else { $InstallDir }
    [Environment]::SetEnvironmentVariable("Path", $NewPath, "User")
    Write-Host "Added $InstallDir to user PATH (restart terminal to use 'orvix')."
}

Write-Host "Installed orvix to $Target"
& $Target --version
