#!/usr/bin/env bash
set -euo pipefail

# Local & CI parity verification gate for Agentic AI Gateway.
# Flags:
#   --only-governance : run 7/7 governance, pointer, ADR, secret, debt-ratchet, workflow/flywheel & anchor checks
#   --only-rust       : run Rust workspace checks only
#   --only-node       : run Node/TypeScript (companion & web UI) checks only
#   (no flags)        : run all governance + active language stack checks

if [ "$#" -gt 1 ]; then
  printf 'ERROR: Expected at most 1 flag, got %d.\n' "$#" >&2
  exit 2
fi

MODE="all"
case "${1:-}" in
  "")
    MODE="all"
    ;;
  "--only-governance")
    MODE="governance"
    ;;
  "--only-rust")
    MODE="rust"
    ;;
  "--only-node")
    MODE="node"
    ;;
  *)
    printf 'ERROR: Unknown flag: %s\n' "$1" >&2
    exit 2
    ;;
esac

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

if [ -d "$HOME/.cargo/bin" ]; then
  export PATH="$HOME/.cargo/bin:$PATH"
fi

log_step() {
  printf '\n==> %s\n' "$1"
}

fail() {
  printf 'ERROR: %s\n' "$1" >&2
  exit 1
}

warn() {
  if [ "${GITHUB_ACTIONS:-}" = "true" ]; then
    printf '::warning::%s\n' "$1"
  else
    printf 'WARN: %s\n' "$1" >&2
  fi
}

find_python3() {
  if command -v python3 >/dev/null 2>&1 && python3 -c 'import sys; sys.exit(0 if sys.version_info[0] >= 3 else 1)' >/dev/null 2>&1; then
    echo "python3"
    return 0
  fi
  if command -v python >/dev/null 2>&1 && python -c 'import sys; sys.exit(0 if sys.version_info[0] >= 3 else 1)' >/dev/null 2>&1; then
    echo "python"
    return 0
  fi
  return 1
}

resolve_pnpm_pm() {
  if command -v pnpm >/dev/null 2>&1; then
    echo "pnpm"
  elif command -v corepack >/dev/null 2>&1; then
    echo "corepack-pnpm"
  else
    fail "pnpm lockfile/workspace present, but neither pnpm nor corepack is installed."
  fi
}

run_pm_cmd() {
  local pm="$1"
  shift
  if [ "$pm" = "corepack-pnpm" ]; then
    corepack pnpm "$@"
  else
    "$pm" "$@"
  fi
}

install_node_dependencies() {
  local dir="$1"
  (
    cd "$dir" >/dev/null
    if [ -f "pnpm-lock.yaml" ]; then
      local pm
      pm="$(resolve_pnpm_pm)"
      run_pm_cmd "$pm" install --frozen-lockfile >&2
      echo "$pm"
    elif [ -f "pnpm-workspace.yaml" ]; then
      local pm
      pm="$(resolve_pnpm_pm)"
      run_pm_cmd "$pm" install >&2
      echo "$pm"
    elif [ -f "package-lock.json" ]; then
      npm ci >&2
      echo "npm"
    else
      npm install --no-audit --no-fund >&2
      echo "npm"
    fi
  )
}

run_node_package_scripts() {
  local dir="$1"
  local pm="$2"
  local include_build="${3:-false}"
  (
    cd "$dir"
    local scripts=("lint:boundaries" "typecheck" "lint" "test")
    if [ "$include_build" = "true" ]; then
      scripts+=("build")
    fi
    for script_name in "${scripts[@]}"; do
      if node -e "const p=require('./package.json'); process.exit(p.scripts && p.scripts['$script_name'] ? 0 : 1)"; then
        echo "Running $pm run $script_name in $dir..."
        run_pm_cmd "$pm" run "$script_name"
      fi
    done
  )
}

run_node_package_checks() {
  local dir="$1"
  log_step "Checking Node/TypeScript package: $dir"
  local pm
  pm="$(install_node_dependencies "$dir")"
  run_node_package_scripts "$dir" "$pm"
}

run_web_design_token_purity_check() {
  if [ ! -d "web" ]; then
    return 0
  fi
  log_step "Checking @gateway/ui Design Token Purity across web/"
  local py_cmd=""
  py_cmd="$(find_python3 || true)"
  if command -v node >/dev/null 2>&1; then
    node -e '
      const fs = require("fs");
      const path = require("path");
      const allowedExts = new Set([".ts", ".tsx", ".js", ".jsx", ".svelte", ".vue", ".css", ".html"]);
      const excludedDirs = new Set(["node_modules", "dist", "build"]);
      const bannedRe = /\b(slate|zinc|neutral)-(50|[1-9]00|950)\b/;
      let violations = 0;
      function walk(dir) {
        for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
          const full = path.join(dir, entry.name);
          if (entry.isDirectory()) {
            if (!excludedDirs.has(entry.name)) walk(full);
          } else if (entry.isFile()) {
            if (entry.name === "tokens.css") continue;
            const ext = path.extname(entry.name).toLowerCase();
            if (!allowedExts.has(ext)) continue;
            const lines = fs.readFileSync(full, "utf8").split(/\r?\n/);
            for (let i = 0; i < lines.length; i++) {
              const m = bannedRe.exec(lines[i]);
              if (m) {
                console.error(`${full}:${i + 1}: banned non-achromatic gray class "${m[0]}" (use base-0..1000 semantic tokens).`);
                violations++;
              }
            }
          }
        }
      }
      walk("web");
      if (violations > 0) process.exit(1);
    ' || fail "Design Token Purity Gate failed in web/."
  elif [ -n "$py_cmd" ]; then
    "$py_cmd" -c '
import os, re, sys
allowed_exts = {".ts", ".tsx", ".js", ".jsx", ".svelte", ".vue", ".css", ".html"}
excluded_dirs = {"node_modules", "dist", "build"}
banned_re = re.compile(r"\b(slate|zinc|neutral)-(50|[1-9]00|950)\b")
violations = 0
for root, dirs, files in os.walk("web"):
    dirs[:] = sorted(d for d in dirs if d not in excluded_dirs)
    for name in sorted(files):
        if name == "tokens.css":
            continue
        if os.path.splitext(name)[1].lower() not in allowed_exts:
            continue
        full = os.path.join(root, name)
        with open(full, "r", encoding="utf-8", errors="replace") as fh:
            for idx, line in enumerate(fh, 1):
                m = banned_re.search(line)
                if m:
                    sys.stderr.write(f"{full}:{idx}: banned non-achromatic gray class \"{m.group(0)}\" (use base-0..1000 semantic tokens).\n")
                    violations += 1
sys.exit(1 if violations else 0)
    ' || fail "Design Token Purity Gate failed in web/."
  else
    fail "Neither node nor python3 is available to run Design Token Purity Gate."
  fi
  echo "@gateway/ui Design Token Purity OK."
}

run_all_node_checks() {
  if [ -f "package.json" ]; then
    run_node_package_checks "."
  fi
  shopt -s nullglob
  for pkg in companion/*/package.json; do
    if [ -f "$pkg" ]; then
      run_node_package_checks "$(dirname "$pkg")"
    fi
  done

  if [ -d "web" ]; then
    run_web_design_token_purity_check
    local web_children=(web/packages/*/package.json web/apps/*/package.json)
    if [ -f "web/package.json" ]; then
      log_step "Checking Web UI workspace: web"
      local web_pm
      web_pm="$(install_node_dependencies "web")"
      run_node_package_scripts "web" "$web_pm" "true"
      for child_pkg in "${web_children[@]}"; do
        if [ -f "$child_pkg" ]; then
          local child_dir
          child_dir="$(dirname "$child_pkg")"
          log_step "Checking Web UI workspace package scripts: $child_dir"
          run_node_package_scripts "$child_dir" "$web_pm"
        fi
      done
    else
      for child_pkg in "${web_children[@]}"; do
        if [ -f "$child_pkg" ]; then
          run_node_package_checks "$(dirname "$child_pkg")"
        fi
      done
    fi
  fi
  shopt -u nullglob
}

run_rust_checks() {
  if [ -f "Cargo.toml" ]; then
    log_step "Running Rust workspace checks (fmt, clippy -D warnings, test)"
    command -v cargo >/dev/null 2>&1 || fail "Cargo.toml exists but cargo is not installed."
    cargo fmt --all -- --check
    cargo clippy --workspace --all-targets --all-features -- -D warnings
    cargo test --workspace --all-features
  fi
}

run_governance_checks() {
  log_step "1/7 Verifying required governance & docs taxonomy files"
  local required_files=(
    "AGENTS.md"
    "CLAUDE.md"
    "GLOSSARY.md"
    "CODING_STANDARDS.md"
    "docs/README.md"
    "docs/assets/README.md"
    "docs/research/README.md"
    "docs/adr/README.md"
    "docs/plans/README.md"
    "docs/plans/roadmap-milestones.md"
    "docs/plans/architecture-debt-ledger.md"
    "docs/architecture/README.md"
    "docs/architecture/architecture-blueprint.md"
    "docs/architecture/engineering-spec.md"
    "docs/agents/workflow.md"
    "docs/agents/issue-tracker.md"
    "docs/agents/triage-labels.md"
    "docs/agents/domain.md"
    ".github/workflows/ci.yml"
    ".github/workflows/cd.yml"
  )
  for f in "${required_files[@]}"; do
    [ -f "$f" ] || fail "Missing required repository governance file: $f"
  done

  grep -q "@AGENTS.md" CLAUDE.md || fail "CLAUDE.md must import @AGENTS.md as single source of truth."

  log_step "2/7 Validating Markdown context pointers and relative links"
  local py_cmd=""
  py_cmd="$(find_python3 || true)"
  if command -v node >/dev/null 2>&1; then
    node -e '
      const fs = require("fs");
      const path = require("path");
      const files = ["AGENTS.md", "CODING_STANDARDS.md", "GLOSSARY.md"];
      if (fs.existsSync("README.md") && fs.statSync("README.md").isFile()) {
        files.push("README.md");
      }
      function walk(dir) {
        for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
          const full = path.join(dir, entry.name);
          if (entry.isDirectory()) walk(full);
          else if (entry.isFile() && entry.name.endsWith(".md")) files.push(full);
        }
      }
      walk("docs");
      let errors = 0;
      const linkRe = /!?\[[^\]]*\]\(([^)]+)\)/g;
      for (const file of files) {
        const raw = fs.readFileSync(file, "utf8");
        const stripped = raw
          .replace(/```[\s\S]*?```/g, "")
          .replace(/``[^\r\n]+?``/g, "")
          .replace(/`[^`\r\n]+`/g, "");
        let m;
        while ((m = linkRe.exec(stripped)) !== null) {
          const rawTarget = m[1].trim().split(/\s+/)[0];
          if (!rawTarget || /^(https?:|mailto:|#|conversation:|file:)/i.test(rawTarget)) continue;
          const target = rawTarget.split("#")[0];
          if (!target || target.includes("<") || target.includes(">")) continue;
          if (target.startsWith("/") || target.startsWith("\\")) {
            console.error(`Root-relative link prohibited in ${file}: (${rawTarget}) - use ./ or ../ relative path.`);
            errors++;
            continue;
          }
          const resolved = path.resolve(path.dirname(file), target);
          if (!fs.existsSync(resolved)) {
            console.error(`Broken link in ${file}: (${rawTarget}) -> ${resolved}`);
            errors++;
          }
        }
      }
      if (errors > 0) process.exit(1);
    ' || fail "Markdown context pointer validation failed."
  elif [ -n "$py_cmd" ]; then
    "$py_cmd" -c '
import os, re, sys

files = ["AGENTS.md", "CODING_STANDARDS.md", "GLOSSARY.md"]
if os.path.isfile("README.md"):
    files.append("README.md")
for root, _, names in os.walk("docs"):
    for name in sorted(names):
        if name.endswith(".md"):
            files.append(os.path.join(root, name))

fence_re = re.compile(r"```[\s\S]*?```")
dbl_inline_re = re.compile(r"``[^\r\n]+?``")
inline_re = re.compile(r"`[^`\r\n]+`")
link_re = re.compile(r"!?\[[^\]]*\]\(([^)]+)\)")
scheme_re = re.compile(r"^(https?:|mailto:|#|conversation:|file:)", re.I)

errors = 0
for fpath in files:
    with open(fpath, "r", encoding="utf-8") as fh:
        raw = fh.read()
    stripped = inline_re.sub("", dbl_inline_re.sub("", fence_re.sub("", raw)))
    for m in link_re.finditer(stripped):
        raw_target = m.group(1).strip().split()[0] if m.group(1).strip() else ""
        if not raw_target or scheme_re.match(raw_target):
            continue
        target = raw_target.split("#", 1)[0]
        if not target or "<" in target or ">" in target:
            continue
        if target.startswith("/") or target.startswith("\\"):
            sys.stderr.write(f"Root-relative link prohibited in {fpath}: ({raw_target}) - use ./ or ../ relative path.\n")
            errors += 1
            continue
        resolved = os.path.abspath(os.path.join(os.path.dirname(fpath), target))
        if not os.path.exists(resolved):
            sys.stderr.write(f"Broken link in {fpath}: ({raw_target}) -> {resolved}\n")
            errors += 1

sys.exit(1 if errors else 0)
    ' || fail "Markdown context pointer validation failed."
  else
    fail "Neither node nor python3 is available to validate Markdown links."
  fi

  log_step "3/7 Validating ADR strictly ascending numbering & bidirectional index sync"
  shopt -s nullglob
  local adr_files=(docs/adr/[0-9][0-9][0-9][0-9]-*.md)
  shopt -u nullglob
  [ "${#adr_files[@]}" -gt 0 ] || fail "No ADR files found in docs/adr/."

  local prev_num=0
  local on_disk_adrs=()
  for adr in "${adr_files[@]}"; do
    local base
    base="$(basename "$adr")"
    on_disk_adrs+=("$base")
    local prefix="${base%%-*}"
    local curr_num=$((10#$prefix))
    if [ "$curr_num" -le "$prev_num" ]; then
      fail "ADR numbering must be strictly ascending and unique: found $base after $(printf '%04d' "$prev_num")."
    fi
    prev_num="$curr_num"
  done

  if command -v node >/dev/null 2>&1; then
    node -e '
      const fs = require("fs");
      const path = require("path");
      const onDisk = new Set(
        fs.readdirSync("docs/adr")
          .filter((n) => /^\d{4}-.+\.md$/.test(n))
      );
      const raw = fs.readFileSync("docs/adr/README.md", "utf8");
      const clean = raw
        .replace(/```[\s\S]*?```/g, "")
        .replace(/``[^\r\n]+?``/g, "")
        .replace(/`[^`\r\n]+`/g, "");
      const linked = new Set();
      const linkRe = /!?\[[^\]]*\]\(([^)]+)\)/g;
      let m;
      while ((m = linkRe.exec(clean)) !== null) {
        const target = m[1].trim().split(/\s+/)[0].split("#")[0];
        const base = path.posix.basename(target.replace(/\\/g, "/"));
        if (/^\d{4}-.+\.md$/.test(base)) linked.add(base);
      }
      const mentioned = new Set(linked);
      const nameRe = /\b(\d{4}-[A-Za-z0-9._-]+\.md)\b/g;
      while ((m = nameRe.exec(clean)) !== null) {
        mentioned.add(m[1]);
      }
      let errors = 0;
      for (const f of onDisk) {
        if (!linked.has(f)) {
          console.error(`ADR on disk is not linked in docs/adr/README.md: ${f}`);
          errors++;
        }
      }
      for (const ref of mentioned) {
        if (!onDisk.has(ref)) {
          console.error(`ADR referenced in docs/adr/README.md does not exist on disk: docs/adr/${ref}`);
          errors++;
        }
      }
      if (errors > 0) process.exit(1);
    ' || fail "ADR bidirectional index synchronization check failed."
  elif [ -n "$py_cmd" ]; then
    "$py_cmd" -c '
import os, re, sys

on_disk = {n for n in os.listdir("docs/adr") if re.match(r"^\d{4}-.+\.md$", n)}
with open("docs/adr/README.md", "r", encoding="utf-8") as fh:
    raw = fh.read()
clean = re.sub(r"`[^`\r\n]+`", "", re.sub(r"``[^\r\n]+?``", "", re.sub(r"```[\s\S]*?```", "", raw)))

linked = set()
for m in re.finditer(r"!?\[[^\]]*\]\(([^)]+)\)", clean):
    tok = m.group(1).strip().split()[0].split("#", 1)[0].replace("\\", "/")
    base = os.path.basename(tok)
    if re.match(r"^\d{4}-.+\.md$", base):
        linked.add(base)

mentioned = set(linked) | set(re.findall(r"\b(\d{4}-[A-Za-z0-9._-]+\.md)\b", clean))
errors = 0
for f in sorted(on_disk):
    if f not in linked:
        sys.stderr.write(f"ADR on disk is not linked in docs/adr/README.md: {f}\n")
        errors += 1
for ref in sorted(mentioned):
    if ref not in on_disk:
        sys.stderr.write(f"ADR referenced in docs/adr/README.md does not exist on disk: docs/adr/{ref}\n")
        errors += 1
sys.exit(1 if errors else 0)
    ' || fail "ADR bidirectional index synchronization check failed."
  else
    fail "Neither node nor python3 is available to validate ADR index synchronization."
  fi

  log_step "4/7 Scanning tracked & untracked files for accidental secrets or .env commits"
  local git_tracked_list
  git_tracked_list="$(git ls-files)"
  local tracked_env
  tracked_env="$(printf '%s\n' "$git_tracked_list" | grep -E '(^|/)\.env(\..+)?$' | grep -Ev '(^|/)\.env\.example$' || true)"
  if [ -n "$tracked_env" ]; then
    printf '%s\n' "$tracked_env" >&2
    fail "Tracked .env file detected in git index!"
  fi

  local secret_regex='(sk-proj-[A-Za-z0-9_-]{20,}|sk-ant-[A-Za-z0-9_-]{20,}|sk-or-v1-[A-Za-z0-9_-]{20,}|nvapi-[A-Za-z0-9_-]{20,}|ghp_[A-Za-z0-9]{30,}|github_pat_[A-Za-z0-9_]{30,}|AKIA[0-9A-Z]{16}|AIza[0-9A-Za-z_-]{35})'
  local wt_hits=""
  local cached_hits=""
  local grep_rc=0

  wt_hits="$(git grep -nE --untracked "$secret_regex" -- . ':(exclude)scripts/check.sh' ':(exclude)scripts/check.ps1')" || grep_rc=$?
  if [ "$grep_rc" -gt 1 ]; then
    fail "git grep --untracked failed with exit code $grep_rc."
  fi
  grep_rc=0
  cached_hits="$(git grep -nE --cached "$secret_regex" -- . ':(exclude)scripts/check.sh' ':(exclude)scripts/check.ps1')" || grep_rc=$?
  if [ "$grep_rc" -gt 1 ]; then
    fail "git grep --cached failed with exit code $grep_rc."
  fi

  local secret_hits
  secret_hits="$(printf '%s\n%s\n' "$wt_hits" "$cached_hits" | sed '/^$/d' | sort -u)"
  if [ -n "$secret_hits" ]; then
    printf '%s\n' "$secret_hits" >&2
    fail "Potential plaintext credential pattern detected in repository files."
  fi

  log_step "5/7 Checking Architecture Debt Ratchet (5-10 commits & >= 2,000 LOC)"
  local baseline
  baseline="$(sed -n 's/.*BASELINE_COMMIT:[[:space:]]*\([0-9a-fA-F]\{7,40\}\).*/\1/p' docs/plans/architecture-debt-ledger.md | head -n 1)"
  [ -n "$baseline" ] || fail "Missing BASELINE_COMMIT marker in docs/plans/architecture-debt-ledger.md"

  if git cat-file -e "${baseline}^{commit}" 2>/dev/null; then
    if ! git merge-base --is-ancestor "$baseline" HEAD; then
      fail "BASELINE_COMMIT $baseline is not an ancestor of HEAD; update docs/plans/architecture-debt-ledger.md."
    fi

    local commit_count
    commit_count="$(git rev-list --no-merges --count "${baseline}..HEAD")"
    local churn_lines
    churn_lines="$(
      git log --no-merges "${baseline}..HEAD" --numstat --pretty=format: -- . \
        ':(exclude)docs/**' \
        ':(exclude)*.md' \
        ':(exclude)Cargo.lock' \
        ':(exclude)**/Cargo.lock' \
        ':(exclude)package-lock.json' \
        ':(exclude)**/package-lock.json' \
        ':(exclude)pnpm-lock.yaml' \
        ':(exclude)**/pnpm-lock.yaml' \
        ':(exclude)yarn.lock' \
        ':(exclude)**/yarn.lock' \
        ':(exclude)bun.lock' \
        ':(exclude)bun.lockb' \
        ':(exclude)**/bun.lock' \
        ':(exclude)**/bun.lockb' \
      | awk 'NF==3 && $1 ~ /^[0-9]+$/ { sum += $1 + $2 } END { print sum + 0 }'
    )"
    echo "Since baseline ${baseline:0:7}: non_merge_commits=${commit_count}, code_churn_lines=${churn_lines}"

    if [ "$commit_count" -ge 10 ] && [ "$churn_lines" -ge 2000 ]; then
      fail "Architecture Debt Ratchet breached (${commit_count} commits, ${churn_lines} LOC >= 2000). Run 'improve-codebase-architecture' and update BASELINE_COMMIT in docs/plans/architecture-debt-ledger.md."
    elif [ "$commit_count" -ge 5 ] && [ "$churn_lines" -ge 2000 ]; then
      warn "Architecture Debt Ratchet window reached (${commit_count} commits in [5..9], ${churn_lines} LOC >= 2000). Schedule 'improve-codebase-architecture' before commit 10."
    fi
  else
    local is_shallow
    is_shallow="$(git rev-parse --is-shallow-repository 2>/dev/null || echo "false")"
    if [ "$is_shallow" = "true" ]; then
      warn "Baseline commit $baseline not reachable in shallow clone; use fetch-depth: 0 in CI."
    else
      fail "BASELINE_COMMIT $baseline does not exist in full repository history (likely lost via squash/rebase). Update docs/plans/architecture-debt-ledger.md."
    fi
  fi

  log_step "6/7 Validating workflows, compose, PS 5.1 7-bit ASCII & flywheel self-test"
  shopt -s nullglob
  local wf_files=(.github/workflows/*.yml .github/workflows/*.yaml)
  shopt -u nullglob
  [ "${#wf_files[@]}" -gt 0 ] || fail "No GitHub Actions workflow files found in .github/workflows/."

  for wf in "${wf_files[@]}"; do
    [ -s "$wf" ] || fail "Workflow file is empty: $wf"
    if command -v node >/dev/null 2>&1; then
      node -e '
        const fs = require("fs");
        const { TextDecoder } = require("util");
        const file = process.argv[1];
        const buf = fs.readFileSync(file);
        let text;
        try {
          text = new TextDecoder("utf-8", { fatal: true }).decode(buf);
        } catch (e) {
          console.error(`Invalid UTF-8 in ${file}: ${e.message}`);
          process.exit(1);
        }
        if (!text.trim()) {
          console.error(`Empty workflow content in ${file}`);
          process.exit(1);
        }
        const lines = text.split(/\r?\n/);
        for (let i = 0; i < lines.length; i++) {
          const line = lines[i];
          if (/^\s*#/.test(line)) continue;
          if (/^ *\t/.test(line)) {
            console.error(`Tab indentation prohibited in ${file}:${i + 1}`);
            process.exit(1);
          }
        }
        if (!/^name\s*:/m.test(text)) {
          console.error(`Missing top-level "name:" key in ${file}`);
          process.exit(1);
        }
        if (!/^(on|"on"|'\''on'\'')\s*:/m.test(text)) {
          console.error(`Missing top-level "on:" key in ${file}`);
          process.exit(1);
        }
        if (!/^jobs\s*:/m.test(text)) {
          console.error(`Missing top-level "jobs:" key in ${file}`);
          process.exit(1);
        }
      ' "$wf" || fail "Workflow structural check failed for $wf"
    elif [ -n "$py_cmd" ]; then
      "$py_cmd" -c '
import re, sys
path = sys.argv[1]
raw = open(path, "rb").read()
try:
    text = raw.decode("utf-8")
except UnicodeDecodeError as exc:
    sys.stderr.write(f"Invalid UTF-8 in {path}: {exc}\n")
    sys.exit(1)
if not text.strip():
    sys.stderr.write(f"Empty workflow content in {path}\n")
    sys.exit(1)
for idx, line in enumerate(text.splitlines(), 1):
    if re.match(r"^\s*#", line):
        continue
    if re.match(r"^ *\t", line):
        sys.stderr.write(f"Tab indentation prohibited in {path}:{idx}\n")
        sys.exit(1)
for label, pat in [("name:", r"^name\s*:"), ("on:", r"^(on|\"on\"|\x27on\x27)\s*:"), ("jobs:", r"^jobs\s*:")]:
    if not re.search(pat, text, re.M):
        sys.stderr.write(f"Missing top-level {label} key in {path}\n")
        sys.exit(1)
      ' "$wf" || fail "Workflow structural check failed for $wf"
    else
      fail "Neither node nor python3 is available to validate workflow YAML files."
    fi
  done

  if [ -n "$py_cmd" ] && "$py_cmd" -c 'import yaml' >/dev/null 2>&1; then
    "$py_cmd" -c '
import sys, yaml
for path in sys.argv[1:]:
    with open(path, "r", encoding="utf-8") as fh:
        doc = yaml.safe_load(fh)
    if not isinstance(doc, dict):
        sys.stderr.write(f"Workflow {path} root YAML node must be a mapping.\n")
        sys.exit(1)
    if "name" not in doc or ("on" not in doc and True not in doc) or "jobs" not in doc:
        sys.stderr.write(f"Workflow {path} missing required top-level keys in parsed YAML AST.\n")
        sys.exit(1)
    if not isinstance(doc["jobs"], dict) or len(doc["jobs"]) == 0:
        sys.stderr.write(f"Workflow {path} must define at least one job under jobs.\n")
        sys.exit(1)
    ' "${wf_files[@]}" || fail "YAML AST validation failed for .github/workflows/."
    echo "GitHub Actions workflow YAML AST OK (PyYAML)."
  elif command -v ruby >/dev/null 2>&1 && ruby -ryaml -e 'exit 0' >/dev/null 2>&1; then
    ruby -ryaml -rdate -e '
      ARGV.each do |path|
        doc = YAML.safe_load(File.read(path, encoding: "UTF-8"), permitted_classes: [Date, Time])
        unless doc.is_a?(Hash) && doc.key?("name") && (doc.key?("on") || doc.key?(true)) && doc["jobs"].is_a?(Hash) && !doc["jobs"].empty?
          warn "Workflow #{path} failed Ruby YAML AST validation."
          exit 1
        end
      end
    ' "${wf_files[@]}" || fail "YAML AST validation failed for .github/workflows/."
    echo "GitHub Actions workflow YAML AST OK (Ruby Psych)."
  else
    echo "GitHub Actions workflow UTF-8, indentation & top-level key validation OK."
  fi

  shopt -s nullglob
  local ps1_files=(scripts/*.ps1)
  shopt -u nullglob
  if [ "${#ps1_files[@]}" -gt 0 ]; then
    if command -v node >/dev/null 2>&1; then
      node -e '
        const fs = require("fs");
        for (const file of process.argv.slice(1)) {
          const buf = fs.readFileSync(file);
          const hasBom = buf.length >= 3 && buf[0] === 0xEF && buf[1] === 0xBB && buf[2] === 0xBF;
          if (!hasBom) {
            for (let i = 0; i < buf.length; i++) {
              if (buf[i] > 0x7F) {
                const hex = "0x" + buf[i].toString(16).toUpperCase().padStart(2, "0");
                console.error(`BOM-less PowerShell script "${file}" contains non-ASCII byte ${hex} at offset ${i} (corrupts Windows PowerShell 5.1). Keep scripts/*.ps1 pure 7-bit ASCII.`);
                process.exit(1);
              }
            }
          }
        }
      ' "${ps1_files[@]}" || fail "PowerShell 5.1 BOM-less 7-bit ASCII check failed."
    elif [ -n "$py_cmd" ]; then
      "$py_cmd" -c '
import sys
for path in sys.argv[1:]:
    buf = open(path, "rb").read()
    has_bom = len(buf) >= 3 and buf[0] == 0xEF and buf[1] == 0xBB and buf[2] == 0xBF
    if not has_bom:
        for idx, b in enumerate(buf):
            if b > 0x7F:
                sys.stderr.write(f"BOM-less PowerShell script \"{path}\" contains non-ASCII byte 0x{b:02X} at offset {idx} (corrupts Windows PowerShell 5.1). Keep scripts/*.ps1 pure 7-bit ASCII.\n")
                sys.exit(1)
      ' "${ps1_files[@]}" || fail "PowerShell 5.1 BOM-less 7-bit ASCII check failed."
    else
      fail "Neither node nor python3 is available to verify scripts/*.ps1 7-bit ASCII encoding."
    fi
    echo "PowerShell 5.1 BOM-less 7-bit ASCII encoding check OK."
  fi

  if [ -f "scripts/flywheel_ingest.py" ]; then
    [ -n "$py_cmd" ] || fail "Python 3 is required to execute scripts/flywheel_ingest.py --self-test."
    "$py_cmd" scripts/flywheel_ingest.py --self-test || fail "scripts/flywheel_ingest.py --self-test failed."
  fi

  if [ -f "deploy/docker-compose.dev.yml" ]; then
    if command -v docker >/dev/null 2>&1 && docker compose version >/dev/null 2>&1; then
      docker compose -f deploy/docker-compose.dev.yml config --quiet
      echo "docker-compose.dev.yml syntax OK."
    else
      warn "docker compose CLI unavailable; skipping compose syntax validation."
    fi
  fi

  log_step "7/7 Validating architecture code anchors, contract drift & script +x modes"
  if command -v node >/dev/null 2>&1; then
    node -e '
      const fs = require("fs");
      const path = require("path");
      const archFiles = [];
      function walk(dir) {
        for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
          const full = path.join(dir, entry.name);
          if (entry.isDirectory()) walk(full);
          else if (entry.isFile() && entry.name.endsWith(".md")) archFiles.push(full);
        }
      }
      walk("docs/architecture");
      let errors = 0;
      const anchorRe = /<!--\s*code-anchor:\s*([^\s>]+)\s*-->/g;
      for (const file of archFiles) {
        const raw = fs.readFileSync(file, "utf8");
        const clean = raw
          .replace(/```[\s\S]*?```/g, "")
          .replace(/``[^\r\n]+?``/g, "")
          .replace(/`[^`\r\n]+`/g, "");
        let m;
        while ((m = anchorRe.exec(clean)) !== null) {
          const rel = m[1].trim();
          if (!rel || rel.includes("<") || rel.includes(">")) continue;
          if (!fs.existsSync(path.resolve(rel))) {
            console.error(`Broken code-anchor in ${file}: "${rel}" does not exist.`);
            errors++;
          }
        }
      }
      if (errors > 0) process.exit(1);
    ' || fail "Broken architecture code-anchor(s) found. Update docs/architecture/ to match moved/deleted code."
  elif [ -n "$py_cmd" ]; then
    "$py_cmd" -c '
import os, re, sys
anchor_re = re.compile(r"<!--\s*code-anchor:\s*([^\s>]+)\s*-->")
errors = 0
for root, _, names in os.walk("docs/architecture"):
    for name in sorted(names):
        if not name.endswith(".md"):
            continue
        fpath = os.path.join(root, name)
        raw = open(fpath, "r", encoding="utf-8").read()
        clean = re.sub(r"`[^`\r\n]+`", "", re.sub(r"``[^\r\n]+?``", "", re.sub(r"```[\s\S]*?```", "", raw)))
        for m in anchor_re.finditer(clean):
            rel = m.group(1).strip()
            if not rel or "<" in rel or ">" in rel:
                continue
            if not os.path.exists(os.path.abspath(rel)):
                sys.stderr.write(f"Broken code-anchor in {fpath}: \"{rel}\" does not exist.\n")
                errors += 1
sys.exit(1 if errors else 0)
    ' || fail "Broken architecture code-anchor(s) found. Update docs/architecture/ to match moved/deleted code."
  else
    fail "Neither node nor python3 is available to validate architecture code-anchors."
  fi

  local tracked_scripts
  tracked_scripts="$(git ls-files -s -- '.githooks/*' 'scripts/*.sh' || true)"
  if [ -n "$tracked_scripts" ]; then
    local bad_modes=0
    while IFS= read -r entry; do
      [ -z "$entry" ] && continue
      local mode="${entry%% *}"
      local script_path="${entry#*	}"
      if [ "$mode" != "100755" ]; then
        printf 'ERROR: Tracked script %s has git index mode %s (expected 100755). Fix with: git update-index --chmod=+x "%s"\n' "$script_path" "$mode" "$script_path" >&2
        bad_modes=$((bad_modes + 1))
      fi
    done <<< "$tracked_scripts"
    if [ "$bad_modes" -gt 0 ]; then
      fail "Found $bad_modes tracked hook/shell script(s) without executable git index mode (100755)."
    fi
  fi

  local changed_paths=""
  changed_paths="$({ git diff --name-only HEAD 2>/dev/null || true; git ls-files --others --exclude-standard 2>/dev/null || true; } | sed '/^$/d' | sort -u)"
  if [ -z "$changed_paths" ]; then
    if [ -n "${GITHUB_BASE_REF:-}" ]; then
      changed_paths="$(git diff --name-only "origin/${GITHUB_BASE_REF}...HEAD" 2>/dev/null || true)"
    elif git rev-parse --verify "@{upstream}" >/dev/null 2>&1; then
      changed_paths="$(git diff --name-only "@{upstream}..HEAD" 2>/dev/null || true)"
    elif git rev-parse --verify "HEAD~1" >/dev/null 2>&1; then
      changed_paths="$(git diff --name-only "HEAD~1..HEAD" 2>/dev/null || true)"
    fi
  fi

  if [ -n "$changed_paths" ]; then
    local contract_hits
    contract_hits="$(printf '%s\n' "$changed_paths" | grep -E '^(configs/|migrations/|proto/|schemas/|crates/[^/]+/src/lib\.rs$|src/lib\.rs$|internal/[^/]+/(contract|protocol|schema)[^/]*\.rs$|companion/[^/]+/(package\.json|src/index\.ts)$|web/packages/ui/(package\.json|src/tokens\.css|src/index\.ts|src/(primitives|layout|agentic)/))|schema.*\.sql$' || true)"
    local arch_hits
    arch_hits="$(printf '%s\n' "$changed_paths" | grep -E '^docs/(architecture|adr)/' || true)"
    if [ -n "$contract_hits" ] && [ -z "$arch_hits" ]; then
      local joined_hits
      joined_hits="$(printf '%s' "$contract_hits" | tr '\n' ',' | sed 's/,$//')"
      warn "Contract-surface path(s) modified without docs/architecture/ or docs/adr/ updates: ${joined_hits}. Verify against CODING_STANDARDS.md section 5."
    fi
  fi
}

run_stack_checks() {
  run_all_node_checks
  run_rust_checks
}

case "$MODE" in
  "governance")
    run_governance_checks
    ;;
  "rust")
    run_rust_checks
    ;;
  "node")
    run_all_node_checks
    ;;
  "all")
    run_governance_checks
    run_stack_checks
    ;;
esac

printf '\nAll requested checks passed.\n'
