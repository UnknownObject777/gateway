[CmdletBinding()]
param(
    [switch]$OnlyGovernance,
    [switch]$OnlyRust,
    [switch]$OnlyNode
)

$ErrorActionPreference = "Stop"
Set-StrictMode -Version Latest

$activeFlags = @(@($OnlyGovernance, $OnlyRust, $OnlyNode) | Where-Object { $_ })
if ($activeFlags.Count -gt 1) {
    [Console]::Error.WriteLine("ERROR: Specify at most one -Only* switch.")
    exit 2
}

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Push-Location $RepoRoot

try {
    $CargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
    if ((Test-Path $CargoBin) -and ($env:PATH -notlike "*$CargoBin*")) {
        $env:PATH = "$CargoBin;$env:PATH"
    }

    function Write-Step([string]$Message) {
        Write-Host "`n==> $Message" -ForegroundColor Cyan
    }

    function Fail-Check([string]$Message) {
        [Console]::Error.WriteLine("ERROR: $Message")
        exit 1
    }

    function Invoke-NativeChecked([string]$Label, [scriptblock]$Command) {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            & $Command | Out-Host
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $prevEap
        }
        if ($code -ne 0) {
            Fail-Check "$Label failed with exit code $code."
        }
    }

    function Invoke-NativeAllowFailure([scriptblock]$Command) {
        $prevEap = $ErrorActionPreference
        $ErrorActionPreference = "Continue"
        try {
            $stdout = @(& $Command 2>$null)
            $code = $LASTEXITCODE
            $cleanLines = New-Object System.Collections.Generic.List[string]
            foreach ($item in $stdout) {
                if ($null -ne $item) {
                    $cleanLines.Add("$item")
                }
            }
            return [PSCustomObject]@{
                ExitCode = $code
                Lines    = $cleanLines.ToArray()
            }
        } finally {
            $ErrorActionPreference = $prevEap
        }
    }

    function Find-Python3Command {
        foreach ($candidate in @("python3", "python")) {
            $cmd = Get-Command $candidate -ErrorAction SilentlyContinue
            if ($null -ne $cmd) {
                $probe = Invoke-NativeAllowFailure { & $candidate -c "import sys; sys.exit(0 if sys.version_info[0] >= 3 else 1)" }
                if ($probe.ExitCode -eq 0) {
                    return $candidate
                }
            }
        }
        return $null
    }

    function Resolve-PnpmCommand {
        if ($null -ne (Get-Command pnpm -ErrorAction SilentlyContinue)) {
            return "pnpm"
        }
        if ($null -ne (Get-Command corepack -ErrorAction SilentlyContinue)) {
            return "corepack-pnpm"
        }
        Fail-Check "pnpm lockfile/workspace present, but neither pnpm nor corepack is installed."
    }

    function Invoke-PackageManager([string]$PackageManager, [string[]]$PmArgs) {
        if ($PackageManager -eq "corepack-pnpm") {
            & corepack pnpm @PmArgs
        } else {
            & $PackageManager @PmArgs
        }
    }

    function Install-NodeDependencies([string]$PackageDir) {
        Push-Location $PackageDir
        try {
            $pm = "npm"
            if (Test-Path "pnpm-lock.yaml" -PathType Leaf) {
                $pm = Resolve-PnpmCommand
                Invoke-NativeChecked "pnpm install" { Invoke-PackageManager $pm @("install", "--frozen-lockfile") }
            } elseif (Test-Path "pnpm-workspace.yaml" -PathType Leaf) {
                $pm = Resolve-PnpmCommand
                Invoke-NativeChecked "pnpm install" { Invoke-PackageManager $pm @("install") }
            } elseif (Test-Path "package-lock.json" -PathType Leaf) {
                Invoke-NativeChecked "npm ci" { npm ci }
            } else {
                Invoke-NativeChecked "npm install" { npm install --no-audit --no-fund }
            }
            return $pm
        } finally {
            Pop-Location
        }
    }

    function Invoke-NodePackageScripts([string]$PackageDir, [string]$PackageManager, [bool]$IncludeBuild = $false) {
        Push-Location $PackageDir
        try {
            $pkgJson = Get-Content -Path "package.json" -Raw -Encoding UTF8 | ConvertFrom-Json
            if ($null -ne $pkgJson.PSObject.Properties["scripts"]) {
                $scriptNames = @("lint:boundaries", "typecheck", "lint", "test")
                if ($IncludeBuild) {
                    $scriptNames += "build"
                }
                foreach ($scriptName in $scriptNames) {
                    if ($null -ne $pkgJson.scripts.PSObject.Properties[$scriptName]) {
                        Write-Host "Running $PackageManager run $scriptName in $PackageDir..."
                        Invoke-NativeChecked "$PackageManager run $scriptName ($PackageDir)" { Invoke-PackageManager $PackageManager @("run", $scriptName) }
                    }
                }
            }
        } finally {
            Pop-Location
        }
    }

    function Invoke-NodePackageChecks([string]$PackageDir) {
        Write-Step "Checking Node/TypeScript package: $PackageDir"
        $pm = Install-NodeDependencies $PackageDir
        Invoke-NodePackageScripts $PackageDir $pm
    }

    function Invoke-WebDesignTokenPurityCheck {
        if (-not (Test-Path "web" -PathType Container)) {
            return
        }
        Write-Step "Checking @gateway/ui Design Token Purity across web/"
        $allowedExts = @(".ts", ".tsx", ".js", ".jsx", ".svelte", ".vue", ".css", ".html")
        $bannedGrayRegex = [regex]'\b(slate|zinc|neutral)-(50|[1-9]00|950)\b'
        $excludedDirRegex = [regex]'(^|[\\/])(node_modules|dist|build)([\\/]|$)'
        $violations = New-Object System.Collections.Generic.List[string]

        $webFiles = @(
            Get-ChildItem -Path "web" -Recurse -File -ErrorAction SilentlyContinue |
                Where-Object {
                    ($allowedExts -contains $_.Extension.ToLowerInvariant()) -and
                    ($_.Name -ne "tokens.css") -and
                    (-not $excludedDirRegex.IsMatch($_.FullName))
                } |
                Sort-Object FullName
        )

        foreach ($wf in $webFiles) {
            $lines = @(Get-Content -Path $wf.FullName -Encoding UTF8)
            for ($idx = 0; $idx -lt $lines.Count; $idx++) {
                $m = $bannedGrayRegex.Match($lines[$idx])
                if ($m.Success) {
                    $violations.Add("$($wf.FullName):$($idx + 1): banned non-achromatic gray class '$($m.Value)' (use base-0..1000 semantic tokens).")
                }
            }
        }

        if ($violations.Count -gt 0) {
            foreach ($v in $violations) { Write-Host $v -ForegroundColor Red }
            Fail-Check "Design Token Purity Gate failed with $($violations.Count) violation(s) in web/."
        }
        Write-Host "@gateway/ui Design Token Purity OK."
    }

    function Invoke-AllNodeChecks {
        if (Test-Path "package.json" -PathType Leaf) {
            Invoke-NodePackageChecks "."
        }
        if (Test-Path "companion" -PathType Container) {
            $companionPkgs = @(Get-ChildItem -Path "companion/*/package.json" -File -ErrorAction SilentlyContinue | Sort-Object FullName)
            foreach ($pkg in $companionPkgs) {
                Invoke-NodePackageChecks $pkg.DirectoryName
            }
        }
        if (Test-Path "web" -PathType Container) {
            Invoke-WebDesignTokenPurityCheck
            $webChildPkgs = @(
                Get-ChildItem -Path @("web/packages/*/package.json", "web/apps/*/package.json") -File -ErrorAction SilentlyContinue |
                    Sort-Object FullName
            )
            if (Test-Path "web/package.json" -PathType Leaf) {
                Write-Step "Checking Web UI workspace: web"
                $webPm = Install-NodeDependencies "web"
                Invoke-NodePackageScripts "web" $webPm $true
                foreach ($childPkg in $webChildPkgs) {
                    Write-Step "Checking Web UI workspace package scripts: $($childPkg.DirectoryName)"
                    Invoke-NodePackageScripts $childPkg.DirectoryName $webPm
                }
            } else {
                foreach ($childPkg in $webChildPkgs) {
                    Invoke-NodePackageChecks $childPkg.DirectoryName
                }
            }
        }
    }

    function Invoke-RustChecks {
        if (Test-Path "Cargo.toml" -PathType Leaf) {
            Write-Step "Running Rust workspace checks (fmt, clippy -D warnings, test)"
            if ($null -eq (Get-Command cargo -ErrorAction SilentlyContinue)) {
                Fail-Check "Cargo.toml exists but cargo is not installed."
            }
            Invoke-NativeChecked "cargo fmt" { cargo fmt --all -- --check }
            Invoke-NativeChecked "cargo clippy" { cargo clippy --workspace --all-targets --all-features -- -D warnings }
            Invoke-NativeChecked "cargo test" { cargo test --workspace --all-features }
        }
    }

    function Remove-MarkdownCodeSpans([string]$Text) {
        if ([string]::IsNullOrEmpty($Text)) { return "" }
        $fenceRegex = [regex]'(?s)```.*?```'
        $doubleInlineRegex = [regex]'``[^\r\n]+?``'
        $singleInlineRegex = [regex]'`[^`\r\n]+`'
        $noFences = $fenceRegex.Replace($Text, "")
        $noDouble = $doubleInlineRegex.Replace($noFences, "")
        return $singleInlineRegex.Replace($noDouble, "")
    }

    function Invoke-GovernanceChecks {
        Write-Step "1/7 Verifying required governance & docs taxonomy files"
        $requiredFiles = @(
            "AGENTS.md",
            "CLAUDE.md",
            "GLOSSARY.md",
            "CODING_STANDARDS.md",
            "docs/README.md",
            "docs/assets/README.md",
            "docs/research/README.md",
            "docs/adr/README.md",
            "docs/plans/README.md",
            "docs/plans/roadmap-milestones.md",
            "docs/plans/architecture-debt-ledger.md",
            "docs/architecture/README.md",
            "docs/architecture/architecture-blueprint.md",
            "docs/architecture/engineering-spec.md",
            "docs/agents/workflow.md",
            "docs/agents/issue-tracker.md",
            "docs/agents/triage-labels.md",
            "docs/agents/domain.md",
            ".github/workflows/ci.yml",
            ".github/workflows/cd.yml"
        )
        foreach ($rel in $requiredFiles) {
            if (-not (Test-Path $rel -PathType Leaf)) {
                Fail-Check "Missing required repository governance file: $rel"
            }
        }

        $claudeContent = Get-Content -Path "CLAUDE.md" -Raw -Encoding UTF8
        if ($claudeContent -notmatch "@AGENTS\.md") {
            Fail-Check "CLAUDE.md must import @AGENTS.md as single source of truth."
        }

        Write-Step "2/7 Validating Markdown context pointers and relative links"
        $mdFiles = New-Object System.Collections.Generic.List[System.IO.FileInfo]
        foreach ($rootDoc in @("AGENTS.md", "CODING_STANDARDS.md", "GLOSSARY.md", "README.md")) {
            if (Test-Path $rootDoc -PathType Leaf) {
                $mdFiles.Add((Get-Item $rootDoc))
            }
        }
        foreach ($docFile in @(Get-ChildItem -Path "docs" -Recurse -Filter "*.md" -File)) {
            $mdFiles.Add($docFile)
        }

        $brokenLinks = New-Object System.Collections.Generic.List[string]
        $linkRegex = [regex]'!?\[[^\]]*\]\(([^)]+)\)'

        foreach ($file in $mdFiles) {
            $raw = Get-Content -Path $file.FullName -Raw -Encoding UTF8
            if ([string]::IsNullOrEmpty($raw)) { continue }
            $stripped = Remove-MarkdownCodeSpans $raw
            foreach ($m in $linkRegex.Matches($stripped)) {
                $rawTarget = ($m.Groups[1].Value.Trim() -split '\s+')[0]
                if ([string]::IsNullOrWhiteSpace($rawTarget)) { continue }
                if ($rawTarget -match '^(?i)(https?:|mailto:|#|conversation:|file:)') { continue }
                $cleanTarget = ($rawTarget -split '#')[0]
                if ([string]::IsNullOrWhiteSpace($cleanTarget)) { continue }
                if ($cleanTarget.Contains("<") -or $cleanTarget.Contains(">")) { continue }
                if ($cleanTarget.StartsWith("/") -or $cleanTarget.StartsWith("\")) {
                    $brokenLinks.Add("Root-relative link prohibited in $($file.FullName): ($rawTarget) - use ./ or ../ relative path.")
                    continue
                }

                $candidate = Join-Path $file.DirectoryName $cleanTarget
                if (-not (Test-Path $candidate)) {
                    $brokenLinks.Add("Broken link in $($file.FullName): ($rawTarget) -> $candidate")
                }
            }
        }
        if ($brokenLinks.Count -gt 0) {
            foreach ($err in $brokenLinks) { Write-Host $err -ForegroundColor Red }
            Fail-Check "Found $($brokenLinks.Count) invalid Markdown context pointer(s)."
        }

        Write-Step "3/7 Validating ADR strictly ascending numbering & bidirectional index sync"
        $adrFiles = @(Get-ChildItem -Path "docs/adr" -File | Where-Object { $_.Name -match '^\d{4}-.+\.md$' } | Sort-Object Name)
        if ($adrFiles.Count -eq 0) {
            Fail-Check "No ADR files found in docs/adr/."
        }

        $onDiskAdrs = New-Object System.Collections.Generic.HashSet[string]
        $prevNum = 0
        foreach ($adr in $adrFiles) {
            [void]$onDiskAdrs.Add($adr.Name)
            $prefix = ($adr.Name -split '-')[0]
            $currNum = [int]$prefix
            if ($currNum -le $prevNum) {
                $prevFormatted = "{0:D4}" -f $prevNum
                Fail-Check "ADR numbering must be strictly ascending and unique: found $($adr.Name) after $prevFormatted."
            }
            $prevNum = $currNum
        }

        $adrIndexRaw = Get-Content -Path "docs/adr/README.md" -Raw -Encoding UTF8
        $adrIndexClean = Remove-MarkdownCodeSpans $adrIndexRaw

        $linkedAdrs = New-Object System.Collections.Generic.HashSet[string]
        foreach ($m in $linkRegex.Matches($adrIndexClean)) {
            $tok = (($m.Groups[1].Value.Trim() -split '\s+')[0] -split '#')[0] -replace '\\', '/'
            $baseName = [System.IO.Path]::GetFileName($tok)
            if ($baseName -match '^\d{4}-.+\.md$') {
                [void]$linkedAdrs.Add($baseName)
            }
        }

        $mentionedAdrs = New-Object System.Collections.Generic.HashSet[string]($linkedAdrs)
        $adrNameRegex = [regex]'\b(\d{4}-[A-Za-z0-9._-]+\.md)\b'
        foreach ($nm in $adrNameRegex.Matches($adrIndexClean)) {
            [void]$mentionedAdrs.Add($nm.Groups[1].Value)
        }

        foreach ($diskAdr in ($onDiskAdrs | Sort-Object)) {
            if (-not $linkedAdrs.Contains($diskAdr)) {
                Fail-Check "ADR on disk is not linked in docs/adr/README.md: $diskAdr"
            }
        }
        foreach ($refAdr in ($mentionedAdrs | Sort-Object)) {
            if (-not $onDiskAdrs.Contains($refAdr)) {
                Fail-Check "ADR referenced in docs/adr/README.md does not exist on disk: docs/adr/$refAdr"
            }
        }

        Write-Step "4/7 Scanning tracked & untracked files for accidental secrets or .env commits"
        $lsFilesRes = Invoke-NativeAllowFailure { git ls-files }
        if ($lsFilesRes.ExitCode -ne 0) {
            Fail-Check "git ls-files failed with exit code $($lsFilesRes.ExitCode)."
        }
        foreach ($tf in $lsFilesRes.Lines) {
            if (($tf -match '(^|/)\.env(\..+)?$') -and ($tf -notmatch '(^|/)\.env\.example$')) {
                Fail-Check "Tracked .env file detected in git index: $tf"
            }
        }

        $secretPattern = '(sk-proj-[A-Za-z0-9_-]{20,}|sk-ant-[A-Za-z0-9_-]{20,}|sk-or-v1-[A-Za-z0-9_-]{20,}|nvapi-[A-Za-z0-9_-]{20,}|ghp_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35})'
        $wtGrep = Invoke-NativeAllowFailure { git grep -nE --untracked $secretPattern -- . ":(exclude)scripts/check.sh" ":(exclude)scripts/check.ps1" }
        if ($wtGrep.ExitCode -gt 1) {
            Fail-Check "git grep --untracked failed with exit code $($wtGrep.ExitCode)."
        }
        $cachedGrep = Invoke-NativeAllowFailure { git grep -nE --cached $secretPattern -- . ":(exclude)scripts/check.sh" ":(exclude)scripts/check.ps1" }
        if ($cachedGrep.ExitCode -gt 1) {
            Fail-Check "git grep --cached failed with exit code $($cachedGrep.ExitCode)."
        }

        $secretHits = @($wtGrep.Lines + $cachedGrep.Lines | Where-Object { -not [string]::IsNullOrWhiteSpace($_) } | Select-Object -Unique)
        if ($secretHits.Count -gt 0) {
            foreach ($hit in $secretHits) { Write-Host $hit -ForegroundColor Red }
            Fail-Check "Potential plaintext credential pattern detected in repository files."
        }

        Write-Step "5/7 Checking Architecture Debt Ratchet (5-10 commits & >= 2,000 LOC)"
        $ledgerRaw = Get-Content -Path "docs/plans/architecture-debt-ledger.md" -Raw -Encoding UTF8
        $baselineMatch = [regex]::Match($ledgerRaw, 'BASELINE_COMMIT:\s*([0-9a-fA-F]{7,40})')
        if (-not $baselineMatch.Success) {
            Fail-Check "Missing BASELINE_COMMIT marker in docs/plans/architecture-debt-ledger.md"
        }
        $baseline = $baselineMatch.Groups[1].Value
        $catCommit = Invoke-NativeAllowFailure { git cat-file -e "$baseline^{commit}" }
        if ($catCommit.ExitCode -eq 0) {
            $ancestorCheck = Invoke-NativeAllowFailure { git merge-base --is-ancestor $baseline HEAD }
            if ($ancestorCheck.ExitCode -ne 0) {
                Fail-Check "BASELINE_COMMIT $baseline is not an ancestor of HEAD; update docs/plans/architecture-debt-ledger.md."
            }

            $revListRes = Invoke-NativeAllowFailure { git rev-list --no-merges --count "$baseline..HEAD" }
            if ($revListRes.ExitCode -ne 0) {
                Fail-Check "git rev-list failed with exit code $($revListRes.ExitCode)."
            }
            $commitCount = [int](($revListRes.Lines -join "").Trim())

            $numstatRes = Invoke-NativeAllowFailure {
                git log --no-merges "$baseline..HEAD" --numstat --pretty=format: -- . `
                    ":(exclude)docs/**" `
                    ":(exclude)*.md" `
                    ":(exclude)Cargo.lock" `
                    ":(exclude)**/Cargo.lock" `
                    ":(exclude)package-lock.json" `
                    ":(exclude)**/package-lock.json" `
                    ":(exclude)pnpm-lock.yaml" `
                    ":(exclude)**/pnpm-lock.yaml" `
                    ":(exclude)yarn.lock" `
                    ":(exclude)**/yarn.lock" `
                    ":(exclude)bun.lock" `
                    ":(exclude)bun.lockb" `
                    ":(exclude)**/bun.lock" `
                    ":(exclude)**/bun.lockb"
            }
            if ($numstatRes.ExitCode -ne 0) {
                Fail-Check "git log --numstat failed with exit code $($numstatRes.ExitCode)."
            }

            $churnLines = 0
            foreach ($line in $numstatRes.Lines) {
                if ($line -match '^(\d+)\s+(\d+)\s+') {
                    $churnLines += ([int]$Matches[1] + [int]$Matches[2])
                }
            }
            $shortSha = $baseline.Substring(0, [Math]::Min(7, $baseline.Length))
            Write-Host "Since baseline ${shortSha}: non_merge_commits=$commitCount, code_churn_lines=$churnLines"
            if (($commitCount -ge 10) -and ($churnLines -ge 2000)) {
                Fail-Check "Architecture Debt Ratchet breached ($commitCount commits, $churnLines LOC >= 2000). Run 'improve-codebase-architecture' and update BASELINE_COMMIT in docs/plans/architecture-debt-ledger.md."
            } elseif (($commitCount -ge 5) -and ($churnLines -ge 2000)) {
                Write-Warning "Architecture Debt Ratchet window reached ($commitCount commits in [5..9], $churnLines LOC >= 2000). Schedule 'improve-codebase-architecture' before commit 10."
            }
        } else {
            $shallowRes = Invoke-NativeAllowFailure { git rev-parse --is-shallow-repository }
            $isShallow = (($shallowRes.Lines -join "").Trim() -eq "true")
            if ($isShallow) {
                Write-Warning "Baseline commit $baseline not reachable in shallow clone; use fetch-depth: 0 in CI."
            } else {
                Fail-Check "BASELINE_COMMIT $baseline does not exist in full repository history (likely lost via squash/rebase). Update docs/plans/architecture-debt-ledger.md."
            }
        }

        Write-Step "6/7 Validating workflows, compose, PS 5.1 7-bit ASCII & flywheel self-test"
        $workflowFiles = @(
            Get-ChildItem -Path ".github/workflows" -File -ErrorAction SilentlyContinue |
                Where-Object { $_.Extension -in @(".yml", ".yaml") } |
                Sort-Object FullName
        )
        if ($workflowFiles.Count -eq 0) {
            Fail-Check "No GitHub Actions workflow files found in .github/workflows/."
        }

        $strictUtf8 = New-Object System.Text.UTF8Encoding($false, $true)
        foreach ($wf in $workflowFiles) {
            $bytes = [System.IO.File]::ReadAllBytes($wf.FullName)
            if ($bytes.Length -eq 0) {
                Fail-Check "Workflow file is empty: $($wf.FullName)"
            }
            try {
                $wfText = $strictUtf8.GetString($bytes)
            } catch {
                Fail-Check "Invalid UTF-8 encoding in workflow file: $($wf.FullName)"
            }
            if ([string]::IsNullOrWhiteSpace($wfText)) {
                Fail-Check "Workflow file contains only whitespace: $($wf.FullName)"
            }
            $wfLines = @($wfText -split "\r?\n")
            for ($i = 0; $i -lt $wfLines.Count; $i++) {
                $ln = $wfLines[$i]
                if ($ln -match '^\s*#') { continue }
                if ($ln -match '^ *\t') {
                    Fail-Check "Tab indentation prohibited in $($wf.FullName):$($i + 1)"
                }
            }
            if ($wfText -notmatch '(?m)^name\s*:') {
                Fail-Check "Missing top-level 'name:' key in $($wf.FullName)"
            }
            if ($wfText -notmatch '(?m)^(on|"on"|''on'')\s*:') {
                Fail-Check "Missing top-level 'on:' key in $($wf.FullName)"
            }
            if ($wfText -notmatch '(?m)^jobs\s*:') {
                Fail-Check "Missing top-level 'jobs:' key in $($wf.FullName)"
            }
        }

        $pyCmd = Find-Python3Command
        $wfPaths = @($workflowFiles | ForEach-Object { $_.FullName })
        $yamlAstChecked = $false
        if ($null -ne $pyCmd) {
            $hasPyYaml = Invoke-NativeAllowFailure { & $pyCmd -c "import yaml" }
            if ($hasPyYaml.ExitCode -eq 0) {
                $pyScript = @'
import sys, yaml
for path in sys.argv[1:]:
    with open(path, 'r', encoding='utf-8') as fh:
        doc = yaml.safe_load(fh)
    if not isinstance(doc, dict):
        sys.stderr.write(f'Workflow {path} root YAML node must be a mapping.\n')
        sys.exit(1)
    if 'name' not in doc or ('on' not in doc and True not in doc) or 'jobs' not in doc:
        sys.stderr.write(f'Workflow {path} missing required top-level keys in parsed YAML AST.\n')
        sys.exit(1)
    if not isinstance(doc['jobs'], dict) or len(doc['jobs']) == 0:
        sys.stderr.write(f'Workflow {path} must define at least one job under jobs.\n')
        sys.exit(1)
'@
                Invoke-NativeChecked "PyYAML workflow AST check" { $pyScript | & $pyCmd - @wfPaths }
                Write-Host "GitHub Actions workflow YAML AST OK (PyYAML)."
                $yamlAstChecked = $true
            }
        }
        if ((-not $yamlAstChecked) -and ($null -ne (Get-Command ruby -ErrorAction SilentlyContinue))) {
            $hasRubyYaml = Invoke-NativeAllowFailure { ruby -ryaml -e "exit 0" }
            if ($hasRubyYaml.ExitCode -eq 0) {
                $rbScript = @'
ARGV.each do |p|
  d = YAML.safe_load(File.read(p, encoding: 'UTF-8'), permitted_classes: [Date, Time])
  unless d.is_a?(Hash) && d.key?('name') && (d.key?('on') || d.key?(true)) && d['jobs'].is_a?(Hash) && !d['jobs'].empty?
    warn "Invalid workflow YAML AST: #{p}"
    exit 1
  end
end
'@
                Invoke-NativeChecked "Ruby YAML workflow AST check" { $rbScript | ruby -ryaml -rdate - @wfPaths }
                Write-Host "GitHub Actions workflow YAML AST OK (Ruby Psych)."
                $yamlAstChecked = $true
            }
        }
        if (-not $yamlAstChecked) {
            Write-Host "GitHub Actions workflow UTF-8, indentation & top-level key validation OK."
        }

        $ps1Files = @(Get-ChildItem -Path "scripts" -Filter "*.ps1" -File -ErrorAction SilentlyContinue | Sort-Object FullName)
        foreach ($psFile in $ps1Files) {
            $psBytes = [System.IO.File]::ReadAllBytes($psFile.FullName)
            $hasUtf8Bom = ($psBytes.Length -ge 3) -and ($psBytes[0] -eq 0xEF) -and ($psBytes[1] -eq 0xBB) -and ($psBytes[2] -eq 0xBF)
            if (-not $hasUtf8Bom) {
                for ($bi = 0; $bi -lt $psBytes.Length; $bi++) {
                    if ($psBytes[$bi] -gt 0x7F) {
                        $hexByte = "0x{0:X2}" -f $psBytes[$bi]
                        Fail-Check "BOM-less PowerShell script '$($psFile.FullName)' contains non-ASCII byte $hexByte at offset $bi (corrupts Windows PowerShell 5.1). Keep scripts/*.ps1 pure 7-bit ASCII."
                    }
                }
            }
        }
        Write-Host "PowerShell 5.1 BOM-less 7-bit ASCII encoding check OK."

        if (Test-Path "scripts/flywheel_ingest.py" -PathType Leaf) {
            if ($null -eq $pyCmd) {
                Fail-Check "Python 3 is required to execute scripts/flywheel_ingest.py --self-test."
            }
            Invoke-NativeChecked "flywheel_ingest.py --self-test" { & $pyCmd "scripts/flywheel_ingest.py" --self-test }
        }

        if (Test-Path "deploy/docker-compose.dev.yml" -PathType Leaf) {
            $dockerCmd = Get-Command docker -ErrorAction SilentlyContinue
            $composeOk = $false
            if ($null -ne $dockerCmd) {
                $composeVer = Invoke-NativeAllowFailure { docker compose version }
                if ($composeVer.ExitCode -eq 0) {
                    $composeOk = $true
                }
            }
            if ($composeOk) {
                Invoke-NativeChecked "docker compose config" { docker compose -f deploy/docker-compose.dev.yml config --quiet }
                Write-Host "docker-compose.dev.yml syntax OK."
            } else {
                Write-Warning "docker compose CLI unavailable; skipping compose syntax validation."
            }
        }

        Write-Step "7/7 Validating architecture code anchors, contract drift & script +x modes"
        $archFiles = @(Get-ChildItem -Path "docs/architecture" -Recurse -Filter "*.md" -File)
        $anchorRegex = [regex]'<!--\s*code-anchor:\s*([^\s>]+)\s*-->'
        $brokenAnchors = New-Object System.Collections.Generic.List[string]

        foreach ($af in $archFiles) {
            $rawArch = Get-Content -Path $af.FullName -Raw -Encoding UTF8
            if ([string]::IsNullOrEmpty($rawArch)) { continue }
            $cleanArch = Remove-MarkdownCodeSpans $rawArch
            foreach ($am in $anchorRegex.Matches($cleanArch)) {
                $anchorRel = $am.Groups[1].Value.Trim()
                if ([string]::IsNullOrWhiteSpace($anchorRel)) { continue }
                if ($anchorRel.Contains("<") -or $anchorRel.Contains(">")) { continue }
                $anchorFull = Join-Path $RepoRoot $anchorRel
                if (-not (Test-Path $anchorFull)) {
                    $brokenAnchors.Add("Broken code-anchor in $($af.FullName): '$anchorRel' does not exist.")
                }
            }
        }
        if ($brokenAnchors.Count -gt 0) {
            foreach ($err in $brokenAnchors) { Write-Host $err -ForegroundColor Red }
            Fail-Check "Found $($brokenAnchors.Count) broken architecture code-anchor(s). Update docs/architecture/ to match moved/deleted code."
        }

        $modeCheckRes = Invoke-NativeAllowFailure { git ls-files -s -- ".githooks/*" "scripts/*.sh" }
        if ($modeCheckRes.ExitCode -eq 0 -and $modeCheckRes.Lines.Count -gt 0) {
            $badModes = New-Object System.Collections.Generic.List[string]
            foreach ($entry in $modeCheckRes.Lines) {
                if ($entry -match '^(\d+)\s+[0-9a-fA-F]+\s+\d+\t(.+)$') {
                    $mode = $Matches[1]
                    $scriptPath = $Matches[2]
                    if ($mode -ne "100755") {
                        $badModes.Add("Tracked script '$scriptPath' has git index mode $mode (expected 100755). Fix with: git update-index --chmod=+x `"$scriptPath`"")
                    }
                }
            }
            if ($badModes.Count -gt 0) {
                foreach ($bm in $badModes) { Write-Host $bm -ForegroundColor Red }
                Fail-Check "Found $($badModes.Count) tracked hook/shell script(s) without executable git index mode (100755)."
            }
        }

        $changedPaths = New-Object System.Collections.Generic.HashSet[string]
        $wtDiff = Invoke-NativeAllowFailure { git diff --name-only HEAD }
        $wtUntracked = Invoke-NativeAllowFailure { git ls-files --others --exclude-standard }
        foreach ($p in ($wtDiff.Lines + $wtUntracked.Lines)) {
            if (-not [string]::IsNullOrWhiteSpace($p)) { [void]$changedPaths.Add(($p.Trim() -replace '\\', '/')) }
        }
        if ($changedPaths.Count -eq 0) {
            $rangeLines = @()
            if (-not [string]::IsNullOrWhiteSpace($env:GITHUB_BASE_REF)) {
                $rangeRes = Invoke-NativeAllowFailure { git diff --name-only "origin/$($env:GITHUB_BASE_REF)...HEAD" }
                $rangeLines = $rangeRes.Lines
            } else {
                $upProbe = Invoke-NativeAllowFailure { git rev-parse --verify "@{upstream}" }
                if ($upProbe.ExitCode -eq 0) {
                    $rangeRes = Invoke-NativeAllowFailure { git diff --name-only "@{upstream}..HEAD" }
                    $rangeLines = $rangeRes.Lines
                } else {
                    $head1Probe = Invoke-NativeAllowFailure { git rev-parse --verify "HEAD~1" }
                    if ($head1Probe.ExitCode -eq 0) {
                        $rangeRes = Invoke-NativeAllowFailure { git diff --name-only "HEAD~1..HEAD" }
                        $rangeLines = $rangeRes.Lines
                    }
                }
            }
            foreach ($p in $rangeLines) {
                if (-not [string]::IsNullOrWhiteSpace($p)) { [void]$changedPaths.Add(($p.Trim() -replace '\\', '/')) }
            }
        }

        $contractRegex = [regex]'^(configs/|migrations/|proto/|schemas/|crates/[^/]+/src/lib\.rs$|src/lib\.rs$|internal/[^/]+/(contract|protocol|schema)[^/]*\.rs$|companion/[^/]+/(package\.json|src/index\.ts)$|web/packages/ui/(package\.json|src/tokens\.css|src/index\.ts|src/(primitives|layout|agentic)/))|schema.*\.sql$'
        $archDocTouched = $false
        $touchedContracts = New-Object System.Collections.Generic.List[string]
        foreach ($cp in $changedPaths) {
            if ($cp -match '^docs/(architecture|adr)/') {
                $archDocTouched = $true
            }
            if ($contractRegex.IsMatch($cp)) {
                $touchedContracts.Add($cp)
            }
        }
        if (($touchedContracts.Count -gt 0) -and (-not $archDocTouched)) {
            Write-Warning ("Contract-surface path(s) modified without docs/architecture/ or docs/adr/ updates: " + ($touchedContracts -join ", ") + ". Verify against CODING_STANDARDS.md section 5.")
        }
    }

    function Invoke-StackChecks {
        Invoke-AllNodeChecks
        Invoke-RustChecks
    }

    if ($OnlyGovernance) {
        Invoke-GovernanceChecks
    } elseif ($OnlyRust) {
        Invoke-RustChecks
    } elseif ($OnlyNode) {
        Invoke-AllNodeChecks
    } else {
        Invoke-GovernanceChecks
        Invoke-StackChecks
    }

    Write-Host "`nAll requested checks passed." -ForegroundColor Green
} finally {
    Pop-Location
}
