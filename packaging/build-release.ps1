# Wisland Release Packager (Windows PowerShell 5.1+)
# Produces:
#   1. dist/Wisland-portable-<version>-x64.zip  (zero-install portable package)
#   2. dist/Wisland-Setup-<version>-x64.exe     (standard installer, if Inno Setup 6 ISCC.exe is installed)

$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $PSScriptRoot
Set-Location $Root

$Version = (Select-String -Path "Cargo.toml" -Pattern '^version\s*=\s*"([^"]+)"' | Select-Object -First 1).Matches.Groups[1].Value
if (-not $Version) { $Version = "0.1.0" }
Write-Host "==> Building Wisland v$Version (release)..." -ForegroundColor Cyan

Stop-Process -Name wisland-app -Force -ErrorAction SilentlyContinue
cargo build --release -p wisland-app
if ($LASTEXITCODE -ne 0) { throw "Release build failed" }

$Dist = Join-Path $Root "dist"
$Stage = Join-Path $Dist "Wisland-portable-$Version-x64"
if (Test-Path $Stage) { Remove-Item $Stage -Recurse -Force }
New-Item -ItemType Directory -Path (Join-Path $Stage "assets") -Force | Out-Null

Copy-Item "target\release\wisland-app.exe" (Join-Path $Stage "wisland-app.exe")
Copy-Item "config.example.json" (Join-Path $Stage "config.example.json")
Copy-Item "assets\wisland.ico" (Join-Path $Stage "assets\wisland.ico")

$ZipPath = Join-Path $Dist "Wisland-portable-$Version-x64.zip"
if (Test-Path $ZipPath) { Remove-Item $ZipPath -Force }
Compress-Archive -Path "$Stage\*" -DestinationPath $ZipPath -CompressionLevel Optimal
Write-Host "==> Portable ZIP created: $ZipPath" -ForegroundColor Green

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
