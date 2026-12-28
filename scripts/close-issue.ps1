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
    Write-Error "ERROR: GitHub CLI ('gh') is required to verify and close issues."
    exit 1
}

$rawJson = gh issue view $IssueNumber --json number,title,state,labels,comments
if ($LASTEXITCODE -ne 0 -or [string]::IsNullOrWhiteSpace($rawJson)) {
    Write-Error "ERROR: Failed to fetch issue #$IssueNumber from GitHub."
    exit 1
}

$issue = $rawJson | ConvertFrom-Json
if ($issue.state -eq "CLOSED") {
    if (-not [string]::IsNullOrWhiteSpace($Comment)) {
        Write-Warning "Issue #$IssueNumber is already CLOSED; posting trailing comment via 'gh issue comment'..."
        gh issue comment $IssueNumber --body $Comment
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    } else {
        Write-Host "Issue #$IssueNumber is already CLOSED." -ForegroundColor Yellow
    }
    exit 0
}

$labelNames = @()
if ($null -ne $issue.labels) {
    foreach ($lbl in $issue.labels) {
        $labelNames += [string]$lbl.name
    }
}

$isExemptNonFeature = $false
foreach ($ln in $labelNames) {
    if (($ln -like "wayfinder:*") -or ($ln -eq "wontfix")) {
        $isExemptNonFeature = $true
        break
    }
}

$existingBodies = New-Object System.Collections.Generic.List[string]
if ($null -ne $issue.comments) {
    foreach ($c in $issue.comments) {
        if (-not [string]::IsNullOrWhiteSpace([string]$c.body)) {
            $existingBodies.Add([string]$c.body)
        }
    }
}

$candidateBodies = New-Object System.Collections.Generic.List[string]
foreach ($b in $existingBodies) { $candidateBodies.Add($b) }
if (-not [string]::IsNullOrWhiteSpace($Comment)) {
    $candidateBodies.Add($Comment)
}

if ($isExemptNonFeature) {
    if ($candidateBodies.Count -eq 0) {
        Write-Error "ERROR: Refusing to close planning/triage issue #$IssueNumber without a resolution comment."
        exit 1
    }
    if (-not [string]::IsNullOrWhiteSpace($Comment)) {
        gh issue comment $IssueNumber --body $Comment
        if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    }
    gh issue close $IssueNumber
    if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
    Write-Host "Closed non-feature issue #$IssueNumber ($($issue.title))." -ForegroundColor Green
    exit 0
}

$httpsImageRegex = [regex]'(!\[[^\]]*\]\(https://[^)\s]+\)|<img\s+[^>]*src=["'']https://[^"''\s>]+["''])'
$localImageRegex = [regex]'(!\[[^\]]*\]\((file://|\.?\.?/)[^)\s]+\))'
$e2eKeywordRegex = [regex]'(?i)(e2e|browser|playwright|devtools|验收)'

$hasValidProof = $false
$hasBrokenLocalImage = $false

foreach ($body in $candidateBodies) {
    if ($localImageRegex.IsMatch($body)) {
        $hasBrokenLocalImage = $true
    }
    if ($httpsImageRegex.IsMatch($body) -and $e2eKeywordRegex.IsMatch($body)) {
        $hasValidProof = $true
        break
    }
}

if (-not $hasValidProof) {
    Write-Host "ERROR: Refusing to close feature/implementation issue #$IssueNumber ('$($issue.title)')." -ForegroundColor Red
    if ($hasBrokenLocalImage) {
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
    gh issue comment $IssueNumber --body $Comment
    if ($LASTEXITCODE -ne 0) {
        Write-Error "ERROR: Failed to post E2E acceptance comment to issue #$IssueNumber."
        exit 1
    }
}

# Re-verify persisted comments on GitHub before closing
$persistedJson = gh issue view $IssueNumber --json comments
if ($LASTEXITCODE -ne 0) { exit 1 }
$persisted = $persistedJson | ConvertFrom-Json
$persistedOk = $false
if ($null -ne $persisted.comments) {
    foreach ($c in $persisted.comments) {
        $cb = [string]$c.body
        if ($httpsImageRegex.IsMatch($cb) -and $e2eKeywordRegex.IsMatch($cb)) {
            $persistedOk = $true
            break
        }
    }
}
if (-not $persistedOk) {
    Write-Error "ERROR: Persisted comments on issue #$IssueNumber still lack a valid https:// E2E acceptance screenshot."
    exit 1
}

gh issue close $IssueNumber
if ($LASTEXITCODE -ne 0) { exit $LASTEXITCODE }
Write-Host "Verified Browser E2E screenshot proof and closed issue #$IssueNumber ('$($issue.title)')." -ForegroundColor Green
