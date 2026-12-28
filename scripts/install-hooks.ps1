[CmdletBinding()]
param()

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot
try {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        git config core.hooksPath .githooks
        $cfgCode = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
    if ($cfgCode -ne 0) {
        throw "Failed to configure git core.hooksPath."
    }
    Write-Host "Configured git core.hooksPath -> .githooks (pre-commit +x guard & pre-push CI parity active)." -ForegroundColor Green

    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $trackedScripts = @(git ls-files -s -- ".githooks/*" "scripts/*.sh" 2>$null)
    } finally {
        $ErrorActionPreference = $prevEap
    }

    foreach ($entry in $trackedScripts) {
        if ("$entry" -match '^(\d+)\s+[0-9a-fA-F]+\s+\d+\t(.+)$') {
            $mode = $Matches[1]
            $scriptPath = $Matches[2]
            if ($mode -ne "100755") {
                $prevEap = $ErrorActionPreference
                $ErrorActionPreference = "Continue"
                try {
                    git update-index --chmod=+x -- $scriptPath
                    $chmodCode = $LASTEXITCODE
                } finally {
                    $ErrorActionPreference = $prevEap
                }
                if ($chmodCode -ne 0) {
                    throw "Failed to mark '$scriptPath' executable (100755) in git index."
                }
                Write-Host "Auto-applied git index mode 100755 to '$scriptPath'." -ForegroundColor Cyan
            }
        }
    }

    Write-Host "INFO: .githooks/pre-commit will auto-mark newly staged .githooks/* and scripts/*.sh files 100755 on commit." -ForegroundColor DarkCyan
} finally {
    Pop-Location
}
