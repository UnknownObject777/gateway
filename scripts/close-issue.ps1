[CmdletBinding()]
param(
    [Parameter(Mandatory = $true, Position = 0)]
    [ValidateRange(1, [int]::MaxValue)]
    [int]$IssueNumber,

    [Parameter(Mandatory = $false)]
    [string]$Comment = ""
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

if ($null -eq (Get-Command gh -ErrorAction SilentlyContinue)) {
    [Console]::Error.WriteLine("ERROR: GitHub CLI ('gh') is required to verify and close issues.")
    exit 1
}

$httpsImageRegex = [regex]'(!\[[^\]]*\]\(\s*https://[^)\s]+(?:\s+[^)]*)?\)|<img\s+[^>]*src=["'']https://[^"''\s>]+["''])'
$localImageRegex = [regex]'(!\[[^\]]*\]\(\s*(?:file://|\.?\.?/)[^)\s]+(?:\s+[^)]*)?\)|<img\s+[^>]*src=["''](?:file://|\.?\.?/)[^"''\s>]+["''])'
$e2eKeywordRegex = [regex]'(?i)(e2e|browser|playwright|devtools|\u9a8c\u6536)'

function Invoke-GhCapture([string[]]$Arguments) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        $stdoutLines = @(& gh @Arguments 2>$null)
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
    return [PSCustomObject]@{
        ExitCode = $code
        Text     = ($stdoutLines -join "`n")
    }
}

function Invoke-GhChecked([string]$ActionLabel, [string[]]$Arguments) {
    $prevEap = $ErrorActionPreference
    $ErrorActionPreference = "Continue"
    try {
        & gh @Arguments
        $code = $LASTEXITCODE
    } finally {
        $ErrorActionPreference = $prevEap
    }
    if ($code -ne 0) {
        [Console]::Error.WriteLine("ERROR: $ActionLabel failed with exit code $code.")
        exit $code
    }
}

function Test-E2EProofBodies([string[]]$Bodies) {
    $hasValid = $false
    $hasLocal = $false
    foreach ($body in $Bodies) {
        if ([string]::IsNullOrWhiteSpace($body)) { continue }
        if ($localImageRegex.IsMatch($body)) {
            $hasLocal = $true
        }
        if ($httpsImageRegex.IsMatch($body) -and $e2eKeywordRegex.IsMatch($body)) {
            $hasValid = $true
            break
        }
    }
    return [PSCustomObject]@{
        HasValidProof       = $hasValid
        HasBrokenLocalImage = $hasLocal
    }
}

$prevConsoleOutEncoding = [Console]::OutputEncoding
$prevPipelineOutEncoding = $OutputEncoding

try {
    [Console]::OutputEncoding = [System.Text.Encoding]::UTF8
    $OutputEncoding = [System.Text.Encoding]::UTF8

    $viewRes = Invoke-GhCapture @("issue", "view", "$IssueNumber", "--json", "number,title,state,labels,comments")
    if (($viewRes.ExitCode -ne 0) -or [string]::IsNullOrWhiteSpace($viewRes.Text)) {
        [Console]::Error.WriteLine("ERROR: Failed to fetch issue #$IssueNumber from GitHub.")
        exit 1
    }

    $issue = $viewRes.Text | ConvertFrom-Json
    if ($issue.state -eq "CLOSED") {
        if (-not [string]::IsNullOrWhiteSpace($Comment)) {
            Write-Warning "Issue #$IssueNumber is already CLOSED; posting trailing comment via 'gh issue comment'..."
            Invoke-GhChecked "gh issue comment #$IssueNumber" @("issue", "comment", "$IssueNumber", "--body", $Comment)
        } else {
            Write-Host "Issue #$IssueNumber is already CLOSED." -ForegroundColor Yellow
        }
        exit 0
    }

    $subTotal = 0
    $subCompleted = 0
    $subRes = Invoke-GhCapture @("api", "repos/{owner}/{repo}/issues/$IssueNumber", "--jq", '.sub_issues_summary | "\(.total // 0) \(.completed // 0)"')
    if (($subRes.ExitCode -eq 0) -and ($subRes.Text -match '^\s*(\d+)\s+(\d+)\s*$')) {
        $subTotal = [int]$Matches[1]
        $subCompleted = [int]$Matches[2]
    }

    if (($subTotal -gt 0) -and ($subCompleted -lt $subTotal)) {
        $remaining = $subTotal - $subCompleted
        [Console]::Error.WriteLine("ERROR: Refusing to close parent Spec issue #$IssueNumber while $remaining sub-issue(s) remain open.")
        exit 1
    }

    $labelNames = @()
    if ($null -ne $issue.labels) {
        foreach ($lbl in $issue.labels) {
            $labelNames += [string]$lbl.name
        }
    }

    $hasExemptLabel = $false
    foreach ($ln in $labelNames) {
        if (($ln -like "wayfinder:*") -or ($ln -eq "wontfix") -or ($ln -eq "e2e:exempt")) {
            $hasExemptLabel = $true
            break
        }
    }

    $isParentSpecComplete = ($subTotal -gt 0) -and ($subCompleted -eq $subTotal)
    $isExemptFromScreenshot = $isParentSpecComplete -or $hasExemptLabel

    $candidateBodies = New-Object System.Collections.Generic.List[string]
    if ($null -ne $issue.comments) {
        foreach ($c in $issue.comments) {
            if (-not [string]::IsNullOrWhiteSpace([string]$c.body)) {
                $candidateBodies.Add([string]$c.body)
            }
        }
    }
    if (-not [string]::IsNullOrWhiteSpace($Comment)) {
        $candidateBodies.Add($Comment)
    }

    if ($isExemptFromScreenshot) {
        if ($candidateBodies.Count -eq 0) {
            [Console]::Error.WriteLine("ERROR: Refusing to close parent Spec / exempt issue #$IssueNumber without a resolution or summary comment.")
            exit 1
        }
        if (-not [string]::IsNullOrWhiteSpace($Comment)) {
            Invoke-GhChecked "gh issue comment #$IssueNumber" @("issue", "comment", "$IssueNumber", "--body", $Comment)
        }
        Invoke-GhChecked "gh issue close #$IssueNumber" @("issue", "close", "$IssueNumber")
        Write-Host "Closed exempt/umbrella issue #$IssueNumber ($($issue.title))." -ForegroundColor Green
        exit 0
    }

    $precheck = Test-E2EProofBodies $candidateBodies.ToArray()
    if (-not $precheck.HasValidProof) {
        Write-Host "ERROR: Refusing to close feature/implementation issue #$IssueNumber ('$($issue.title)')." -ForegroundColor Red
        if ($precheck.HasBrokenLocalImage) {
            Write-Host "Detected a local file:// or relative image link, which renders broken on GitHub Issues." -ForegroundColor Yellow
        }
        Write-Host @"
Mandatory Browser E2E Screenshot Gate failed:
1. Run real-browser E2E acceptance testing for the feature (browser subagent, Chrome DevTools MCP, or Playwright).
2. Publish a GitHub-renderable https:// screenshot via either:
   - Commit & push 'docs/assets/e2e/issue-$IssueNumber-<slug>.png' and embed 'https://raw.githubusercontent.com/<owner>/<repo>/<commit-sha>/docs/assets/e2e/issue-$IssueNumber-<slug>.png'
   - Or upload directly in the GitHub Issue browser UI ('https://github.com/user-attachments/assets/...')
3. Post the E2E acceptance summary + embedded https:// screenshot with 'gh issue comment $IssueNumber --body ...', then re-run './scripts/close-issue.ps1 $IssueNumber'.
"@ -ForegroundColor Red
        exit 1
    }

    if (-not [string]::IsNullOrWhiteSpace($Comment)) {
        Invoke-GhChecked "gh issue comment #$IssueNumber" @("issue", "comment", "$IssueNumber", "--body", $Comment)
    }

    $persistedRes = Invoke-GhCapture @("issue", "view", "$IssueNumber", "--json", "comments")
    if (($persistedRes.ExitCode -ne 0) -or [string]::IsNullOrWhiteSpace($persistedRes.Text)) {
        [Console]::Error.WriteLine("ERROR: Failed to re-fetch persisted comments for issue #$IssueNumber.")
        exit 1
    }
    $persisted = $persistedRes.Text | ConvertFrom-Json
    $persistedBodies = New-Object System.Collections.Generic.List[string]
    if ($null -ne $persisted.comments) {
        foreach ($c in $persisted.comments) {
            if (-not [string]::IsNullOrWhiteSpace([string]$c.body)) {
                $persistedBodies.Add([string]$c.body)
            }
        }
    }
    $persistedCheck = Test-E2EProofBodies $persistedBodies.ToArray()
    if (-not $persistedCheck.HasValidProof) {
        [Console]::Error.WriteLine("ERROR: Persisted comments on issue #$IssueNumber still lack a valid https:// E2E acceptance screenshot.")
        exit 1
    }

    Invoke-GhChecked "gh issue close #$IssueNumber" @("issue", "close", "$IssueNumber")
    Write-Host "Verified Browser E2E screenshot proof and closed issue #$IssueNumber ('$($issue.title)')." -ForegroundColor Green
} finally {
    [Console]::OutputEncoding = $prevConsoleOutEncoding
    $OutputEncoding = $prevPipelineOutEncoding
}
