# Package only explicit release files. Never include config.json, service.env or queues.
$ErrorActionPreference = 'Stop'
$root = (Resolve-Path (Join-Path $PSScriptRoot '../..')).Path
$dist = Join-Path $root 'target/knowledge-dist'
$staging = Join-Path $dist ([guid]::NewGuid().ToString())
New-Item -ItemType Directory -Path $staging -Force | Out-Null
foreach ($platform in 'windows-x64','linux-x64') {
    $folder = Join-Path $staging $platform
    New-Item -ItemType Directory -Path $folder | Out-Null
    foreach ($name in 'README.md','service.env.example') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $folder
    }
    if ($platform -eq 'windows-x64') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'start-local.ps1') -Destination $folder
        Copy-Item -LiteralPath (Join-Path $root 'target/verify-media/release/wisland-knowledge-server.exe') -Destination $folder
        $archive = Join-Path $dist 'wisland-knowledge-windows-x64.zip'
        Compress-Archive -Path "$folder/*" -DestinationPath $archive -Force
    } else {
        foreach ($name in 'Dockerfile','compose.yaml','.dockerignore') {
            Copy-Item -LiteralPath (Join-Path $PSScriptRoot $name) -Destination $folder
        }
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'wisland-knowledge-rs.service') -Destination $folder
        Copy-Item -LiteralPath (Join-Path $root 'target/kg-linux/build/x86_64-unknown-linux-musl/release/wisland-knowledge-server') -Destination $folder
        $archive = Join-Path $dist 'wisland-knowledge-linux-x64.tar.gz'
        tar.exe -czf $archive -C $folder .
        if ($LASTEXITCODE -ne 0) { throw "Cannot create $archive" }
    }
    Get-FileHash -LiteralPath $archive
}
