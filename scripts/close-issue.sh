#!/usr/bin/env bash
set -euo pipefail

# Screenshot-enforcing GitHub Issue closure gate.
# Usage:
#   bash ./scripts/close-issue.sh <issue-number> [--comment "<markdown-body>"]

if [ $# -lt 1 ]; then
  echo "Usage: $0 <issue-number> [--comment \"<markdown-body>\"]" >&2
  exit 2
fi

ISSUE_NUMBER="$1"
shift

if ! [[ "$ISSUE_NUMBER" =~ ^[1-9][0-9]*$ ]]; then
  echo "ERROR: Invalid issue number: $ISSUE_NUMBER" >&2
  exit 2
fi

COMMENT=""
while [ $# -gt 0 ]; do
  case "$1" in
    --comment|-c)
      [ $# -ge 2 ] || { echo "ERROR: --comment requires a value." >&2; exit 2; }
      COMMENT="$2"
      shift 2
      ;;
    *)
      echo "ERROR: Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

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

command -v gh >/dev/null 2>&1 || { echo "ERROR: GitHub CLI ('gh') is required." >&2; exit 1; }
PY_CMD="$(find_python3 || true)"
if ! command -v node >/dev/null 2>&1 && [ -z "$PY_CMD" ]; then
  echo "ERROR: Either 'node' or 'python3' is required to parse GitHub issue JSON." >&2
  exit 1
fi

# Single shared evaluator for both precheck (full issue JSON) and persisted (comments JSON).
# Outputs two lines:
#   Line 1: STATUS (ALREADY_CLOSED | OPEN_SUBISSUES:<n> | EXEMPT_MISSING_COMMENT | EXEMPT_OK | PROOF_OK | BROKEN_LOCAL_IMAGE | MISSING_PROOF)
#   Line 2: Single-line issue title
evaluate_issue_json() {
  local eval_mode="$1"
  local sub_total="$2"
  local sub_completed="$3"
  local extra_comment="$4"

  if command -v node >/dev/null 2>&1; then
    EVAL_MODE="$eval_mode" SUB_TOTAL="$sub_total" SUB_COMPLETED="$sub_completed" COMMENT_ENV="$extra_comment" node -e '
      const fs = require("fs");
      const issue = JSON.parse(fs.readFileSync(0, "utf8"));
      const mode = process.env.EVAL_MODE || "precheck";
      const subTotal = Number(process.env.SUB_TOTAL || "0");
      const subCompleted = Number(process.env.SUB_COMPLETED || "0");
      const extra = process.env.COMMENT_ENV || "";
      const title = String(issue.title || "").replace(/[\r\n]+/g, " ");

      const httpsImg = /(!\[[^\]]*\]\(\s*https:\/\/[^)\s]+(?:\s+[^)]*)?\)|<img\s+[^>]*src=["\x27]https:\/\/[^"\x27\s>]+["\x27])/;
      const localImg = /(!\[[^\]]*\]\(\s*(?:file:\/\/|\.?\.?\/)[^)\s]+(?:\s+[^)]*)?\)|<img\s+[^>]*src=["\x27](?:file:\/\/|\.?\.?\/)[^"\x27\s>]+["\x27])/;
      const e2eKw = /(e2e|browser|playwright|devtools|\u9a8c\u6536)/i;

      const bodies = (issue.comments || []).map(c => String(c.body || "")).filter(b => b.trim().length > 0);
      if (mode === "precheck" && extra.trim().length > 0) {
        bodies.push(extra);
      }

      function classifyProof(list) {
        const hasValid = list.some(b => httpsImg.test(b) && e2eKw.test(b));
        if (hasValid) return "PROOF_OK";
        const hasLocal = list.some(b => localImg.test(b));
        return hasLocal ? "BROKEN_LOCAL_IMAGE" : "MISSING_PROOF";
      }

      if (mode === "persisted") {
        console.log(classifyProof(bodies));
        console.log(title);
        process.exit(0);
      }

      if (issue.state === "CLOSED") {
        console.log("ALREADY_CLOSED");
        console.log(title);
        process.exit(0);
      }

      if (subTotal > 0 && subCompleted < subTotal) {
        console.log(`OPEN_SUBISSUES:${subTotal - subCompleted}`);
        console.log(title);
        process.exit(0);
      }

      const labels = (issue.labels || []).map(l => String(l.name || ""));
      const hasExemptLabel = labels.some(l => l.startsWith("wayfinder:") || l === "wontfix" || l === "e2e:exempt");
      const isParentSpecComplete = subTotal > 0 && subCompleted === subTotal;

      if (isParentSpecComplete || hasExemptLabel) {
        console.log(bodies.length > 0 ? "EXEMPT_OK" : "EXEMPT_MISSING_COMMENT");
        console.log(title);
        process.exit(0);
      }

      console.log(classifyProof(bodies));
      console.log(title);
    '
  else
    EVAL_MODE="$eval_mode" SUB_TOTAL="$sub_total" SUB_COMPLETED="$sub_completed" COMMENT_ENV="$extra_comment" "$PY_CMD" -c '
import json, os, re, sys

issue = json.loads(sys.stdin.read())
mode = os.environ.get("EVAL_MODE", "precheck")
sub_total = int(os.environ.get("SUB_TOTAL", "0") or 0)
sub_completed = int(os.environ.get("SUB_COMPLETED", "0") or 0)
extra = os.environ.get("COMMENT_ENV", "")
title = re.sub(r"[\r\n]+", " ", str(issue.get("title") or ""))

https_img = re.compile(r"(!\[[^\]]*\]\(\s*https://[^)\s]+(?:\s+[^)]*)?\)|<img\s+[^>]*src=[\"\x27]https://[^\"\x27\s>]+[\"\x27])")
local_img = re.compile(r"(!\[[^\]]*\]\(\s*(?:file://|\.?\.?/)[^)\s]+(?:\s+[^)]*)?\)|<img\s+[^>]*src=[\"\x27](?:file://|\.?\.?/)[^\"\x27\s>]+[\"\x27])")
e2e_kw = re.compile(r"(?i)(e2e|browser|playwright|devtools|\u9a8c\u6536)")

bodies = [str(c.get("body") or "") for c in (issue.get("comments") or []) if str(c.get("body") or "").strip()]
if mode == "precheck" and extra.strip():
    bodies.append(extra)

def classify_proof(items):
    if any(https_img.search(b) and e2e_kw.search(b) for b in items):
        return "PROOF_OK"
    if any(local_img.search(b) for b in items):
        return "BROKEN_LOCAL_IMAGE"
    return "MISSING_PROOF"

if mode == "persisted":
    print(classify_proof(bodies))
    print(title)
    sys.exit(0)

if issue.get("state") == "CLOSED":
    print("ALREADY_CLOSED")
    print(title)
    sys.exit(0)

if sub_total > 0 and sub_completed < sub_total:
    print(f"OPEN_SUBISSUES:{sub_total - sub_completed}")
    print(title)
    sys.exit(0)

labels = [str(lbl.get("name") or "") for lbl in (issue.get("labels") or [])]
has_exempt_label = any(l.startswith("wayfinder:") or l in ("wontfix", "e2e:exempt") for l in labels)
is_parent_spec_complete = sub_total > 0 and sub_completed == sub_total

if is_parent_spec_complete or has_exempt_label:
    print("EXEMPT_OK" if bodies else "EXEMPT_MISSING_COMMENT")
    print(title)
    sys.exit(0)

print(classify_proof(bodies))
print(title)
    '
  fi
}

RAW_JSON="$(gh issue view "$ISSUE_NUMBER" --json number,title,state,labels,comments)"

SUB_SUMMARY="$(gh api "repos/{owner}/{repo}/issues/${ISSUE_NUMBER}" --jq '.sub_issues_summary | "\(.total // 0) \(.completed // 0)"' 2>/dev/null || echo "0 0")"
SUB_TOTAL=0
SUB_COMPLETED=0
if [[ "$SUB_SUMMARY" =~ ^[[:space:]]*([0-9]+)[[:space:]]+([0-9]+)[[:space:]]*$ ]]; then
  SUB_TOTAL="${BASH_REMATCH[1]}"
  SUB_COMPLETED="${BASH_REMATCH[2]}"
fi

EVAL_STATUS=0
EVAL_OUT="$(evaluate_issue_json "precheck" "$SUB_TOTAL" "$SUB_COMPLETED" "$COMMENT" <<<"$RAW_JSON")" || EVAL_STATUS=$?
if [ "$EVAL_STATUS" -ne 0 ]; then
  echo "ERROR: Failed to evaluate issue #$ISSUE_NUMBER JSON." >&2
  exit 1
fi

CHECK_MODE="$(printf '%s\n' "$EVAL_OUT" | sed -n '1p')"
ISSUE_TITLE="$(printf '%s\n' "$EVAL_OUT" | sed -n '2p')"

if [ "$CHECK_MODE" = "ALREADY_CLOSED" ]; then
  if [ -n "${COMMENT//[[:space:]]/}" ]; then
    echo "WARN: Issue #$ISSUE_NUMBER is already CLOSED; posting trailing comment..." >&2
    gh issue comment "$ISSUE_NUMBER" --body "$COMMENT"
  else
    echo "Issue #$ISSUE_NUMBER is already CLOSED."
  fi
  exit 0
fi

case "$CHECK_MODE" in
  OPEN_SUBISSUES:*)
    REMAINING="${CHECK_MODE#OPEN_SUBISSUES:}"
    echo "ERROR: Refusing to close parent Spec issue #$ISSUE_NUMBER while $REMAINING sub-issue(s) remain open." >&2
    exit 1
    ;;
  EXEMPT_MISSING_COMMENT)
    echo "ERROR: Refusing to close parent Spec / exempt issue #$ISSUE_NUMBER without a resolution or summary comment." >&2
    exit 1
    ;;
  EXEMPT_OK)
    if [ -n "${COMMENT//[[:space:]]/}" ]; then
      gh issue comment "$ISSUE_NUMBER" --body "$COMMENT"
    fi
    gh issue close "$ISSUE_NUMBER"
    echo "Closed exempt/umbrella issue #$ISSUE_NUMBER ($ISSUE_TITLE)."
    exit 0
    ;;
  PROOF_OK)
    ;;
  *)
    echo "ERROR: Refusing to close feature/implementation issue #$ISSUE_NUMBER ('$ISSUE_TITLE')." >&2
    if [ "$CHECK_MODE" = "BROKEN_LOCAL_IMAGE" ]; then
      echo "WARN: Detected a local file:// or relative image path, which renders broken on GitHub Issues." >&2
    fi
    cat >&2 <<EOF
Mandatory Browser E2E Screenshot Gate failed:
1. Run real-browser E2E acceptance testing for the feature (browser subagent, Chrome DevTools MCP, or Playwright).
2. Publish a GitHub-renderable https:// screenshot via either:
   - Commit & push 'docs/assets/e2e/issue-${ISSUE_NUMBER}-<slug>.png' and embed 'https://raw.githubusercontent.com/<owner>/<repo>/<commit-sha>/docs/assets/e2e/issue-${ISSUE_NUMBER}-<slug>.png'
   - Or upload directly in the GitHub Issue browser UI ('https://github.com/user-attachments/assets/...')
3. Post the E2E acceptance summary + embedded https:// screenshot with 'gh issue comment ${ISSUE_NUMBER} --body ...', then re-run 'bash ./scripts/close-issue.sh ${ISSUE_NUMBER}'.
EOF
    exit 1
    ;;
esac

if [ -n "${COMMENT//[[:space:]]/}" ]; then
  gh issue comment "$ISSUE_NUMBER" --body "$COMMENT"
fi

PERSISTED_JSON="$(gh issue view "$ISSUE_NUMBER" --json comments)"
PERSISTED_OUT="$(evaluate_issue_json "persisted" 0 0 "" <<<"$PERSISTED_JSON")"
PERSISTED_MODE="$(printf '%s\n' "$PERSISTED_OUT" | sed -n '1p')"

if [ "$PERSISTED_MODE" != "PROOF_OK" ]; then
  echo "ERROR: Persisted comments on issue #$ISSUE_NUMBER still lack a valid https:// E2E acceptance screenshot." >&2
  exit 1
fi

gh issue close "$ISSUE_NUMBER"
echo "Verified Browser E2E screenshot proof and closed issue #$ISSUE_NUMBER ('$ISSUE_TITLE')."
