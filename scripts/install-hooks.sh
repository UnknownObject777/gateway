#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

chmod +x .githooks/pre-push scripts/check.sh scripts/install-hooks.sh
git config core.hooksPath .githooks
echo "Configured git core.hooksPath -> .githooks (pre-push CI parity active)."
