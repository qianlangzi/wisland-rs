# Wisland Release Packager (Windows PowerShell 5.1+)
# Produces:
#   1. dist/Wisland-portable-<version>-x64.zip  (zero-install portable package)
#   2. dist/Wisland-Setup-<version>-x64.exe     (standard installer, if Inno Setup 6 ISCC.exe is installed)
# -PortableExe packages an existing build without stopping Wisland or running Inno Setup.
param([string]$PortableExe)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
if ($PortableExe) { $PortableExe = (Resolve-Path -LiteralPath $PortableExe).Path }
Set-Location $Root

$Version = (Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if (-not $Version) { $Version = "0.1.0" }
if (!$PortableExe) {
    Write-Host "==> Building Wisland v$Version (release)..." -ForegroundColor Cyan
    Stop-Process -Name wisland-app -Force -ErrorAction SilentlyContinue
    cargo build --release -p wisland-app
    if ($LASTEXITCODE -ne 0) { throw "Release build failed" }
}

$Dist = Join-Path $Root "dist"
$PackageName = "Wisland-portable-$Version-x64"
if ($PortableExe) { $PackageName += "-preview" }
$Stage = Join-Path $Dist $PackageName
if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
New-Item -ItemType Directory -Path $Stage -Force | Out-Null
$Exe = if ($PortableExe) { $PortableExe } else { "target\release\wisland-app.exe" }
Copy-Item -LiteralPath $Exe -Destination (Join-Path $Stage "wisland-app.exe")
foreach ($file in @(
    "config.example.json",
    "assets\wisland.ico",
    "docs\PLUGIN_DEV.md",
    "examples\plugin-counter\manifest.json",
    "examples\plugin-counter\main.rhai"
)) {
    $destination = Join-Path $Stage $file
    New-Item -ItemType Directory -Path (Split-Path -Parent $destination) -Force | Out-Null
    Copy-Item -LiteralPath $file -Destination $destination
}

$ZipPath = Join-Path $Dist "$PackageName.zip"
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Compress-Archive -Path "$Stage\*" -DestinationPath $ZipPath -CompressionLevel Optimal
Write-Host "==> Portable ZIP created: $ZipPath" -ForegroundColor Green
if ($PortableExe) { return }

$Iscc = @(
    "${env:ProgramFiles(x86)}\Inno Setup 6\ISCC.exe",
    "${env:ProgramFiles}\Inno Setup 6\ISCC.exe"
) | Where-Object { Test-Path $_ } | Select-Object -First 1

if ($Iscc) {
    Write-Host "==> Building Inno Setup installer via $Iscc..." -ForegroundColor Cyan
    & $Iscc "/DMyAppVersion=$Version" "packaging\wisland.iss"
    if ($LASTEXITCODE -ne 0) { throw "Inno Setup build failed" }
    Write-Host "==> Installer created in $Dist" -ForegroundColor Green
} else {
    Write-Host "==> Inno Setup 6 (ISCC.exe) not found; skipped .exe installer (portable ZIP is ready)." -ForegroundColor Yellow
}
