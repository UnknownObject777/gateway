#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

chmod +x .githooks/* scripts/*.sh
while IFS= read -r line; do
  [ -n "$line" ] || continue
  mode="${line%% *}"
  file_path="${line#*	}"
  if [ "$mode" = "100644" ]; then
    git update-index --chmod=+x -- "$file_path"
    echo "Updated git index executable bit (100755): $file_path"
  fi
done < <(git ls-files -s -- ".githooks/*" "scripts/*.sh" 2>/dev/null || true)
git config core.hooksPath .githooks
echo "Configured git core.hooksPath -> .githooks (pre-commit +x guard & pre-push CI parity active)."
