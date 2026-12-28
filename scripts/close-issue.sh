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

command -v gh >/dev/null 2>&1 || { echo "ERROR: GitHub CLI ('gh') is required." >&2; exit 1; }
command -v node >/dev/null 2>&1 || { echo "ERROR: 'node' is required to parse GitHub issue JSON." >&2; exit 1; }

RAW_JSON="$(gh issue view "$ISSUE_NUMBER" --json number,title,state,labels,comments)"

EVAL_STATUS=0
ISSUE_STATE="$(printf '%s' "$RAW_JSON" | node -e 'const d=JSON.parse(require("fs").readFileSync(0,"utf8")); console.log(d.state || "");')"
ISSUE_TITLE="$(printf '%s' "$RAW_JSON" | node -e 'const d=JSON.parse(require("fs").readFileSync(0,"utf8")); console.log(d.title || "");')"

if [ "$ISSUE_STATE" = "CLOSED" ]; then
  if [ -n "$COMMENT" ]; then
    echo "WARN: Issue #$ISSUE_NUMBER is already CLOSED; posting trailing comment..." >&2
    gh issue comment "$ISSUE_NUMBER" --body "$COMMENT"
  else
    echo "Issue #$ISSUE_NUMBER is already CLOSED."
  fi
  exit 0
fi

CHECK_MODE="$(COMMENT_ENV="$COMMENT" node -e '
  const fs = require("fs");
  const issue = JSON.parse(fs.readFileSync(0, "utf8"));
  const extra = process.env.COMMENT_ENV || "";
  const labels = (issue.labels || []).map(l => l.name || "");
  const isExempt = labels.some(l => l.startsWith("wayfinder:") || l === "wontfix");
  const bodies = (issue.comments || []).map(c => c.body || "").filter(Boolean);
  if (extra.trim()) bodies.push(extra);

  if (isExempt) {
    console.log(bodies.length > 0 ? "EXEMPT_OK" : "EXEMPT_MISSING_COMMENT");
    process.exit(0);
  }

  const httpsImg = /(!\[[^\]]*\]\(https:\/\/[^)\s]+\)|<img\s+[^>]*src=["\x27]https:\/\/[^"\x27\s>]+["\x27])/;
  const localImg = /(!\[[^\]]*\]\((file:\/\/|\.?\.?\/)[^)\s]+\))/;
  const e2eKw = /(e2e|browser|playwright|devtools|验收)/i;

  const hasValid = bodies.some(b => httpsImg.test(b) && e2eKw.test(b));
  const hasLocal = bodies.some(b => localImg.test(b));
  if (hasValid) console.log("PROOF_OK");
  else if (hasLocal) console.log("BROKEN_LOCAL_IMAGE");
  else console.log("MISSING_PROOF");
' <<<"$RAW_JSON")" || EVAL_STATUS=$?

if [ "$EVAL_STATUS" -ne 0 ]; then
  echo "ERROR: Failed to evaluate issue #$ISSUE_NUMBER comments." >&2
  exit 1
fi

if [ "$CHECK_MODE" = "EXEMPT_MISSING_COMMENT" ]; then
  echo "ERROR: Refusing to close planning/triage issue #$ISSUE_NUMBER without a resolution comment." >&2
  exit 1
elif [ "$CHECK_MODE" = "EXEMPT_OK" ]; then
  if [ -n "$COMMENT" ]; then
    gh issue comment "$ISSUE_NUMBER" --body "$COMMENT"
  fi
  gh issue close "$ISSUE_NUMBER"
  echo "Closed non-feature issue #$ISSUE_NUMBER ($ISSUE_TITLE)."
  exit 0
elif [ "$CHECK_MODE" != "PROOF_OK" ]; then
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
fi

if [ -n "$COMMENT" ]; then
  gh issue comment "$ISSUE_NUMBER" --body "$COMMENT"
fi

PERSISTED_JSON="$(gh issue view "$ISSUE_NUMBER" --json comments)"
PERSISTED_OK="$(node -e '
  const fs = require("fs");
  const d = JSON.parse(fs.readFileSync(0, "utf8"));
  const httpsImg = /(!\[[^\]]*\]\(https:\/\/[^)\s]+\)|<img\s+[^>]*src=["\x27]https:\/\/[^"\x27\s>]+["\x27])/;
  const e2eKw = /(e2e|browser|playwright|devtools|验收)/i;
  const ok = (d.comments || []).some(c => httpsImg.test(c.body || "") && e2eKw.test(c.body || ""));
  console.log(ok ? "YES" : "NO");
' <<<"$PERSISTED_JSON")"

if [ "$PERSISTED_OK" != "YES" ]; then
  echo "ERROR: Persisted comments on issue #$ISSUE_NUMBER still lack a valid https:// E2E acceptance screenshot." >&2
  exit 1
fi

gh issue close "$ISSUE_NUMBER"
echo "Verified Browser E2E screenshot proof and closed issue #$ISSUE_NUMBER ('$ISSUE_TITLE')."
