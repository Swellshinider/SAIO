#Requires -Version 7.0
[CmdletBinding()]
param(
    [string]$Version,
    [string]$BinaryPath,
    [string]$OutDir,
    [switch]$RequireInstaller
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$Root = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (-not $Version) {
    $cargoToml = Get-Content -Raw (Join-Path $Root 'Cargo.toml')
    if ($cargoToml -match '(?m)^version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine version from Cargo.toml"
    }
}
if (-not $BinaryPath) {
    $BinaryPath = Join-Path $Root 'target\release\saio.exe'
}
$BinaryPath = (Resolve-Path $BinaryPath).Path
if (-not $OutDir) {
    $OutDir = Join-Path $Root 'dist'
}
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null
$OutDir = (Resolve-Path $OutDir).Path

# Smoke-test binary CLI flags before packaging.
$verOutput = (& $BinaryPath --version | Out-String).Trim()
if ($LASTEXITCODE -ne 0 -or $verOutput -notmatch '^SAIO ') {
    throw "saio.exe --version failed (exit=$LASTEXITCODE, output='$verOutput')"
}
Write-Host "Verified binary: $verOutput"

# 1. Portable ZIP archive
$stageName = "saio-$Version-x86_64-pc-windows-msvc"
$stageDir = Join-Path $OutDir $stageName
if (Test-Path $stageDir) {
    Remove-Item -Recurse -Force $stageDir
}
New-Item -ItemType Directory -Force -Path $stageDir | Out-Null
Copy-Item $BinaryPath (Join-Path $stageDir 'saio.exe')
Copy-Item (Join-Path $Root 'LICENSE') (Join-Path $stageDir 'LICENSE')
Copy-Item (Join-Path $Root 'README.md') (Join-Path $stageDir 'README.md')

$zipPath = Join-Path $OutDir "$stageName.zip"
if (Test-Path $zipPath) {
    Remove-Item -Force $zipPath
}
Compress-Archive -Path $stageDir -DestinationPath $zipPath -CompressionLevel Optimal
Remove-Item -Recurse -Force $stageDir
Write-Host "Created portable archive: $zipPath"

# 2. Inno Setup installer (supports both per-user and global installation)
$iscc = Get-Command iscc -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
if (-not $iscc) {
    $candidates = @(
        "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
        "${env:ProgramFiles}\Inno Setup 6\ISCC.exe"
    )
    $iscc = $candidates | Where-Object { Test-Path $_ } | Select-Object -First 1
}

if ($iscc) {
    $issPath = Join-Path $Root 'packaging\windows\saio.iss'
    & $iscc "/DAppVersion=$Version" "/DBinaryPath=$BinaryPath" "/DOutputDir=$OutDir" $issPath
    if ($LASTEXITCODE -ne 0) {
        throw "ISCC.exe failed with exit code $LASTEXITCODE"
    }
    $exePath = Join-Path $OutDir "saio-$Version-x86_64-setup.exe"
    if (-not (Test-Path $exePath)) {
        throw "Expected installer was not produced at $exePath"
    }
    Write-Host "Created installer: $exePath"
} elseif ($RequireInstaller) {
    throw "Inno Setup (ISCC.exe) not found, but -RequireInstaller was specified."
} else {
    Write-Warning "Inno Setup (ISCC.exe) not found; skipped .exe installer generation."
}
