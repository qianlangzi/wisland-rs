# PowerShell 5.1+. Create an upload archive without stopping the running app.
param([string]$ExePath)
$ErrorActionPreference = 'Stop'
$root = Split-Path -Parent $PSScriptRoot
Push-Location -LiteralPath $root
try {
    $version = (Select-String -Path Cargo.toml -Pattern '^version\s*=\s*"(\d+\.\d+\.\d+)"' | Select-Object -First 1).Matches.Groups[1].Value
    if (!$version) { throw 'No release version found in Cargo.toml.' }
    if (!$ExePath) {
        cargo build --release --locked -p wisland-app --target-dir target/1panel
        if ($LASTEXITCODE -ne 0) { throw 'Release build failed.' }
        $ExePath = 'target/1panel/release/wisland-app.exe'
    }
    $exe = (Resolve-Path -LiteralPath $ExePath).Path
    $marker = "Wisland/$version (Windows x64)"
    if (![Text.Encoding]::ASCII.GetString([IO.File]::ReadAllBytes($exe)).Contains($marker)) {
        throw 'The executable does not have the expected version or updater.'
    }
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $dir = [IO.Directory]::CreateDirectory((Join-Path $root 'dist/1panel')).FullName
    $zip = Join-Path $dir "wisland-rs-v$version-windows-x86_64.zip"
    $temp = Join-Path $dir ("package-" + [Guid]::NewGuid().ToString('N') + '.tmp')
    $archive = [IO.Compression.ZipFile]::Open($temp, 'Create')
    try {
        foreach ($item in @('wisland-app.exe','config.example.json','assets/wisland.ico')) {
            $file = if ($item -eq 'wisland-app.exe') { $exe } else { Join-Path $root $item }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file, $item, 'Optimal')
        }
    } finally {
        $archive.Dispose()
    }
    Move-Item -LiteralPath $temp -Destination $zip -Force
    Write-Host "Upload to 1Panel /opt/1panel/docker/compose/wisland/inbox/" -ForegroundColor Cyan
    Write-Host $zip
    Get-FileHash -LiteralPath $zip,$exe -Algorithm SHA256 | Format-List Path,Hash
} finally {
    Pop-Location
}
