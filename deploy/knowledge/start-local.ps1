$ErrorActionPreference = "Stop"
$envPath = Join-Path $PSScriptRoot 'service.env'
if (!(Test-Path -LiteralPath $envPath)) {
    throw 'Copy service.env.example to service.env and configure a token and model first.'
}
$original = @{}
Push-Location -LiteralPath $PSScriptRoot
try {
    foreach ($entry in Get-Content -Encoding utf8 -LiteralPath $envPath) {
        if ($entry -match '^\s*((?:KNOWLEDGE_(?:TOKEN|LLM_BASE|LLM_MODEL|LLM_KEY|SPEECH_MODEL|FFMPEG)|MINERU_(?:MODE|API_URL|TOKEN)|DEEPSEEK_(?:API_KEY|MODEL)))=(.*)$') {
            $name = $Matches[1]
            if (!$original.ContainsKey($name)) { $original[$name] = [Environment]::GetEnvironmentVariable($name, 'Process') }
            [Environment]::SetEnvironmentVariable($name, $Matches[2].Trim(), 'Process')
        }
    }
    $original['KNOWLEDGE_LISTEN'] = $env:KNOWLEDGE_LISTEN
    $env:KNOWLEDGE_LISTEN = '127.0.0.1:18768'
    & (Join-Path $PSScriptRoot 'wisland-knowledge-server.exe')
} finally {
    Pop-Location
    foreach ($name in $original.Keys) {
        [Environment]::SetEnvironmentVariable($name, $original[$name], 'Process')
    }
}
