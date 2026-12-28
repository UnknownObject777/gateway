[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot
try {
    git config core.hooksPath .githooks
    if ($LASTEXITCODE -ne 0) {
        throw "Failed to configure git core.hooksPath."
    }
    Write-Host "Configured git core.hooksPath -> .githooks (pre-push CI parity active)." -ForegroundColor Green

    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $trackedScripts = @(git ls-files -s -- .githooks/pre-push "scripts/*.sh" 2>$null)
    } finally {
        $ErrorActionPreference = $prevEap
    }
    foreach ($entry in $trackedScripts) {
        if ("$entry" -match '^(\d+)\s+[0-9a-fA-F]+\s+\d+\t(.+)$') {
            $mode = $Matches[1]
            $scriptPath = $Matches[2]
            if ($mode -ne "100755") {
                Write-Warning "Tracked script '$scriptPath' has git index mode $mode (expected 100755 for Linux/CI runners). Fix with: git update-index --chmod=+x `"$scriptPath`""
            }
        }
    }
} finally {
    Pop-Location
}
