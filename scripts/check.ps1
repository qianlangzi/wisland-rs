# Run from any working directory. The checks do not change source files or restart Wisland.
[CmdletBinding()]
param(
    [string]$Base = 'HEAD'
)

$ErrorActionPreference = 'Stop'
function Assert-CheckPassed([string]$Step) {
    if ($LASTEXITCODE -ne 0) {
        throw "$Step failed (exit $LASTEXITCODE)"
    }
}

Push-Location -LiteralPath (Split-Path -Parent $PSScriptRoot)
try {
    $commit = git rev-parse --verify --end-of-options "$Base^{commit}"
    Assert-CheckPassed 'Resolve base revision'
    git diff --check $commit --
    Assert-CheckPassed 'Whitespace check'

    cargo fmt --all -- --check
    Assert-CheckPassed 'Workspace formatting'

    cargo clippy --workspace --locked --all-targets --message-format short -- -D warnings
    Assert-CheckPassed 'Clippy'

    # Native window tests share the interactive Windows desktop.
    cargo test --workspace --locked -- --test-threads=1
    Assert-CheckPassed 'Workspace tests'
} finally {
    Pop-Location
}
