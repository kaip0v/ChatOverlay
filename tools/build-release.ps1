[CmdletBinding()]
param(
    [string]$Version = "",
    [string]$DownloadUrl = "",
    [string]$MirrorUrl = "",
    [string]$Notes = "",
    [switch]$Mandatory,
    [switch]$SkipTests
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
$OutputEncoding = [System.Text.Encoding]::UTF8

$rootDir = Split-Path -Parent $PSScriptRoot
Set-Location $rootDir

if ([string]::IsNullOrWhiteSpace($Version)) {
    $cargoToml = Get-Content (Join-Path $rootDir "Cargo.toml") -Raw
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1].Trim()
    } else {
        throw "Could not detect workspace version from Cargo.toml"
    }
}

$apiBase = $env:CHATOVERLAY_API_BASE
if ([string]::IsNullOrWhiteSpace($apiBase) -and (Test-Path ".endpoints.env")) {
    foreach ($line in Get-Content ".endpoints.env") {
        if ($line -match '^\s*CHATOVERLAY_API_BASE\s*=\s*(.+?)\s*$') {
            $apiBase = $Matches[1].Trim()
            break
        }
    }
}
if ([string]::IsNullOrWhiteSpace($apiBase)) {
    $apiBase = "http://127.0.0.1:8080"
}
$apiBase = $apiBase.TrimEnd('/')

if ([string]::IsNullOrWhiteSpace($DownloadUrl)) {
    $DownloadUrl = "$apiBase/releases/ChatOverlay.exe"
}

if (-not (Test-Path ".release_signing.key") -and [string]::IsNullOrWhiteSpace($env:CHATOVERLAY_RELEASE_SIGNING_KEY)) {
    throw "Missing .release_signing.key (run release-signer --keygen first)"
}

if (-not $SkipTests) {
    Write-Host "=== [1/4] Running workspace tests ===" -ForegroundColor Cyan
    cargo test --workspace
    if ($LASTEXITCODE -ne 0) { throw "Workspace tests failed" }
}

Write-Host "=== [2/4] Building release ChatOverlay.exe (v$Version) ===" -ForegroundColor Cyan
cargo build --release -p chatoverlay-client --bin ChatOverlay
if ($LASTEXITCODE -ne 0) { throw "Release build failed" }

$distDir = Join-Path $rootDir "dist"
New-Item -ItemType Directory -Force -Path $distDir | Out-Null

$builtExe = Join-Path $rootDir "target\release\ChatOverlay.exe"
$distExe = Join-Path $distDir "ChatOverlay.exe"
Copy-Item -Path $builtExe -Destination $distExe -Force

Write-Host "=== [3/4] Signing release and generating latest.json ===" -ForegroundColor Cyan
$signArgs = @(
    "run", "--release", "-p", "chatoverlay-client", "--bin", "release-signer", "--",
    "--sign", $distExe,
    "--version", $Version,
    "--url", $DownloadUrl,
    "--out", (Join-Path $distDir "latest.json")
)
if (-not [string]::IsNullOrWhiteSpace($MirrorUrl)) {
    $signArgs += @("--mirror", $MirrorUrl)
}
if (-not [string]::IsNullOrWhiteSpace($Notes)) {
    $signArgs += @("--notes", $Notes)
}
if ($Mandatory) {
    $signArgs += "--mandatory"
}

& cargo @signArgs
if ($LASTEXITCODE -ne 0) { throw "release-signer failed" }

$hash = (Get-FileHash -Path $distExe -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -Path (Join-Path $distDir "ChatOverlay.exe.sha256") -Value "$hash  ChatOverlay.exe" -Encoding ASCII

Write-Host "=== [4/4] Done! Staged artifacts in dist/ ===" -ForegroundColor Green
Write-Host "  - dist\ChatOverlay.exe"
Write-Host "  - dist\latest.json"
Write-Host "  - dist\ChatOverlay.exe.sha256 ($hash)"
