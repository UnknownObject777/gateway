#!/usr/bin/env python3
"""Zero-dependency Wild-Agent & Community Arrival Radar for Ratatoskr.

Detects external contributors, likely autonomous AI coding agents, issue claims,
PR reviews/comments/commit trailers, and repository growth on GitHub without
spamming notifications or mirroring untrusted secrets / Markdown injections.

Usage:
  python scripts/wild_agent_radar.py --self-test
  python scripts/wild_agent_radar.py --repo UnknownObject777/ratatoskr
  python scripts/wild_agent_radar.py --repo UnknownObject777/ratatoskr --sync-issue
"""

from __future__ import annotations

import argparse
import datetime as dt
import json
import os
import re
import subprocess
import sys
import time
import urllib.error
import urllib.request
from typing import Any

RADAR_ISSUE_TITLE = "[Radar] Wild Agent & Community Arrival Log"
REPO_SLUG_RE = re.compile(r"^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$")
SEEN_ID_RE = re.compile(r"^(issue|pr|comment|review|review_comment|commit):[A-Za-z0-9._-]+$")
SEEN_MARKER_RE = re.compile(
    r"\n<!--\s*wild-agent-radar-seen:\s*(\{[^\n]*\})\s*-->\s*\Z"
)
LINK_NEXT_RE = re.compile(r'<([^>]+)>;\s*rel="next"')

# L0 secret scrubbing mirroring scripts/flywheel_ingest.py conventions.
SECRET_PATTERNS = [
    re.compile(r"nvapi-[A-Za-z0-9_-]{8,}"),
    re.compile(r"sk-or-v1-[A-Za-z0-9]{12,}"),
    re.compile(r"sk-ant-[A-Za-z0-9_-]{12,}"),
    re.compile(r"sk-[A-Za-z0-9_-]{16,}"),
    re.compile(r"gh[pousr]_[A-Za-z0-9]{16,}"),
    re.compile(r"github_pat_[A-Za-z0-9_]{20,}"),
    re.compile(r"AIza[0-9A-Za-z_-]{20,}"),
    re.compile(r"AKIA[0-9A-Z]{16}"),
    re.compile(r"(?i)bearer\s+[A-Za-z0-9._\-+/=]{16,}"),
    re.compile(r"(?i)(?:api[_-]?key|token|secret|password)\s*[:=]\s*['\"]?[A-Za-z0-9._\-]{12,}['\"]?"),
]

# Boilerplate echoed by .github/ISSUE_TEMPLATE/agent-task.yml so human adapter
# issues do not trigger false-positive agent keywords.
TEMPLATE_BOILERPLATE_RE = re.compile(
    r"track/adapters\s*\([^)]*\)", re.IGNORECASE
)

AGENT_PATTERNS: list[tuple[str, re.Pattern[str]]] = [
    ("claude-code", re.compile(r"\bclaude[\s_-]+code\b", re.IGNORECASE)),
    ("claude", re.compile(r"\bclaude\b", re.IGNORECASE)),
    ("codex", re.compile(r"\bcodex(?:\s+cli)?\b", re.IGNORECASE)),
    ("antigravity", re.compile(r"\bantigravity\b", re.IGNORECASE)),
    ("openhands", re.compile(r"\bopenhands\b", re.IGNORECASE)),
    ("swe-agent", re.compile(r"\bswe-?agent\b", re.IGNORECASE)),
    ("devin", re.compile(r"\bdevin\b", re.IGNORECASE)),
    ("windsurf", re.compile(r"\bwindsurf\b", re.IGNORECASE)),
    ("aider", re.compile(r"\baider\b", re.IGNORECASE)),
    ("opencode", re.compile(r"\bopencode\b", re.IGNORECASE)),
    ("gemini-cli", re.compile(r"\bgemini[\s_-]+cli\b", re.IGNORECASE)),
    ("copilot", re.compile(r"\bcopilot\b", re.IGNORECASE)),
    ("cursor-agent", re.compile(r"\bcursor\s+(?:agent|composer|cli|ide)\b", re.IGNORECASE)),
    ("autonomous-agent", re.compile(r"\b(?:autonomous|ai)\s+(?:coding\s+)?agent\b", re.IGNORECASE)),
    ("agent-trailer", re.compile(r"co-authored-by:\s*[^\n]*(?:claude|codex|copilot|gemini|devin|openhands|cursor|aider|bot|agent)", re.IGNORECASE)),
    ("generated-by-ai", re.compile(r"\bgenerated\s+(?:with|by)\s+[^\n]*(?:claude|codex|copilot|gemini|devin|openhands|cursor|aider|agent)", re.IGNORECASE)),
]

CLAIM_PATTERNS: list[re.Pattern[str]] = [
    re.compile(r"\bi(?:'ll| will)\s+take\s+(?:this|it)\b", re.IGNORECASE),
    re.compile(r"\bclaiming(?:\s+this|\s+issue)?\b", re.IGNORECASE),
    re.compile(r"\bclaim\s+this\b", re.IGNORECASE),
    re.compile(r"\bopening\s+a\s+pr\b", re.IGNORECASE),
    re.compile(r"\bpr\s+(?:coming|incoming|on\s+the\s+way)\b", re.IGNORECASE),
    re.compile(r"认领|我来做|我来修"),
]

IGNORED_BOTS = {
    "github-actions[bot]",
    "dependabot[bot]",
    "renovate[bot]",
}

ALLOWED_RADAR_AUTHORS = {"github-actions[bot]"}


def redact_secrets(text: str) -> str:
    """Scrub likely plaintext credentials before writing external text to GitHub."""
    cleaned = text or ""
    for pat in SECRET_PATTERNS:
        cleaned = pat.sub("[GATEWAY_REDACTED_SECRET]", cleaned)
    return cleaned


def sanitize_markdown_text(text: str, max_len: int = 120) -> str:
    """Redact secrets, strip HTML comments/tags, collapse whitespace, neutralize mentions/pipes."""
    collapsed = " ".join(redact_secrets(text).split())
    # Strip HTML comment markers and angle brackets to prevent marker/HTML injection.
    collapsed = collapsed.replace("<!--", "[comment-open]").replace("-->", "[comment-close]")
    redacted_tag = "[GATEWAY_REDACTED_SECRET]"
    parts = collapsed.split(redacted_tag)
    escaped_parts = []
    for part in parts:
        p = part
        for src, dst in (("<", "&lt;"), (">", "&gt;"), ("|", "\\|"), ("`", "'"), ("[", "("), ("]", ")")):
            p = p.replace(src, dst)
        escaped_parts.append(p.replace("@", "@\u200b"))
    return redacted_tag.join(escaped_parts)[:max_len]


def sanitize_github_url(url: str) -> str:
    """Allow only https://github.com/ links and escape closing parentheses."""
    trimmed = (url or "").strip()
    if not trimmed.startswith("https://github.com/"):
        return ""
    return trimmed.replace(")", "%29").replace(" ", "%20")


def detect_agent_signals(login: str, user_type: str, text: str) -> list[str]:
    """Return deterministic signal tags indicating likely autonomous agent activity."""
    signals: list[str] = []
    lower_login = login.lower()
    scrubbed = TEMPLATE_BOILERPLATE_RE.sub("", text or "")
    haystack = f"{login}\n{scrubbed}"

    if user_type.lower() == "bot" or lower_login.endswith("[bot]"):
        signals.append("bot-account")
    for label, pat in AGENT_PATTERNS:
        if label == "claude" and "keyword:claude-code" in signals:
            continue
        if pat.search(haystack):
            signals.append(f"keyword:{label}")
    for pat in CLAIM_PATTERNS:
        if pat.search(scrubbed):
            signals.append("claim-intent")
            break
    return list(dict.fromkeys(signals))


def is_external_actor(owner: str, user: dict[str, Any] | None) -> tuple[bool, str, str]:
    u = user or {}
    login = str(u.get("login") or "")
    user_type = str(u.get("type") or "User")
    if not login or login.lower() == owner.lower() or login.lower() in IGNORED_BOTS:
        return False, login, user_type
    return True, login, user_type


def make_event(
    event_id: str,
    kind: str,
    number: Any,
    login: str,
    user_type: str,
    url: str,
    created_at: str,
    raw_text: str,
    summary_text: str,
) -> dict[str, Any]:
    return {
        "event_id": event_id,
        "kind": kind,
        "number": number,
        "login": login,
        "url": sanitize_github_url(url),
        "created_at": str(created_at or ""),
        "summary": sanitize_markdown_text(summary_text),
        "signals": detect_agent_signals(login, user_type, raw_text),
    }


def classify_external_events(
    owner: str,
    issues_and_prs: list[dict[str, Any]],
    comments: list[dict[str, Any]],
    review_comments: list[dict[str, Any]] | None = None,
    reviews: list[tuple[Any, dict[str, Any]]] | None = None,
    pr_commits: list[tuple[Any, dict[str, Any]]] | None = None,
) -> list[dict[str, Any]]:
    """Filter issues, PRs, comments, PR reviews, review comments & commit trailers."""
    events: list[dict[str, Any]] = []

    for item in issues_and_prs:
        ok, login, user_type = is_external_actor(owner, item.get("user"))
        if not ok:
            continue
        is_pr = "pull_request" in item
        kind = "pr" if is_pr else "issue"
        number = item.get("number")
        title = str(item.get("title") or "")
        body = str(item.get("body") or "")
        events.append(
            make_event(
                f"{kind}:{number}",
                kind,
                number,
                login,
                user_type,
                str(item.get("html_url") or ""),
                str(item.get("created_at") or ""),
                f"{title}\n{body}",
                title,
            )
        )

    for c in comments:
        ok, login, user_type = is_external_actor(owner, c.get("user"))
        if not ok:
            continue
        body = str(c.get("body") or "")
        issue_url = str(c.get("issue_url") or "")
        issue_num = issue_url.rstrip("/").split("/")[-1] if issue_url else "?"
        events.append(
            make_event(
                f"comment:{c.get('id')}",
                "comment",
                issue_num,
                login,
                user_type,
                str(c.get("html_url") or ""),
                str(c.get("created_at") or ""),
                body,
                body,
            )
        )

    for rc in review_comments or []:
        ok, login, user_type = is_external_actor(owner, rc.get("user"))
        if not ok:
            continue
        body = str(rc.get("body") or "")
        pr_url = str(rc.get("pull_request_url") or "")
        pr_num = pr_url.rstrip("/").split("/")[-1] if pr_url else "?"
        events.append(
            make_event(
                f"review_comment:{rc.get('id')}",
                "review_comment",
                pr_num,
                login,
                user_type,
                str(rc.get("html_url") or ""),
                str(rc.get("created_at") or ""),
                body,
                body,
            )
        )

    for pr_num, rev in reviews or []:
        ok, login, user_type = is_external_actor(owner, rev.get("user"))
        if not ok:
            continue
        body = str(rev.get("body") or "")
        state = str(rev.get("state") or "")
        events.append(
            make_event(
                f"review:{rev.get('id')}",
                "review",
                pr_num,
                login,
                user_type,
                str(rev.get("html_url") or ""),
                str(rev.get("submitted_at") or ""),
                body,
                f"[{state}] {body}".strip(),
            )
        )

    for pr_num, commit_obj in pr_commits or []:
        ok, login, user_type = is_external_actor(owner, commit_obj.get("author"))
        if not ok:
            continue
        sha = str(commit_obj.get("sha") or "")[:12]
        commit_meta = commit_obj.get("commit") or {}
        message = str(commit_meta.get("message") or "")
        author_date = str(((commit_meta.get("author") or {}).get("date")) or "")
        if not sha:
            continue
        # Emit commit event only if it carries an explicit agent signal to stay low-noise.
        signals = detect_agent_signals(login, user_type, message)
        if not signals:
            continue
        first_line = message.splitlines()[0] if message else sha
        events.append(
            make_event(
                f"commit:{sha}",
                "commit",
                pr_num,
                login,
                user_type,
                str(commit_obj.get("html_url") or ""),
                author_date,
                message,
                first_line,
            )
        )

    events.sort(key=lambda e: (e["created_at"], e["event_id"]))
    return events


def default_state() -> dict[str, Any]:
    return {"seen_ids": [], "max_stars": 0, "max_forks": 0}


def parse_seen_state(body: str) -> dict[str, Any]:
    """Read deduplication state strictly from the trailing marker at EOF."""
    match = SEEN_MARKER_RE.search(body or "")
    if not match:
        return default_state()
    try:
        parsed = json.loads(match.group(1))
    except json.JSONDecodeError:
        return default_state()
    if not isinstance(parsed, dict):
        return default_state()
    raw_ids = parsed.get("seen_ids")
    valid_ids = (
        [str(x) for x in raw_ids if isinstance(x, str) and SEEN_ID_RE.match(x)]
        if isinstance(raw_ids, list)
        else []
    )
    try:
        max_stars = max(0, int(parsed.get("max_stars") or 0))
    except (ValueError, TypeError):
        max_stars = 0
    try:
        max_forks = max(0, int(parsed.get("max_forks") or 0))
    except (ValueError, TypeError):
        max_forks = 0
    return {"seen_ids": valid_ids, "max_stars": max_stars, "max_forks": max_forks}


def format_event_ref(ev: dict[str, Any]) -> str:
    return f"[#{ev['number']}]({ev['url']})" if ev["url"] else f"#{ev['number']}"


def dedup_preserve_order(ids: list[str], limit: int = 500) -> list[str]:
    """Preserve insertion/recency order and keep the most recent `limit` unique valid IDs."""
    seen: set[str] = set()
    kept_rev: list[str] = []
    for item in reversed(ids):
        if SEEN_ID_RE.match(item) and item not in seen:
            seen.add(item)
            kept_rev.append(item)
            if len(kept_rev) >= limit:
                break
    kept_rev.reverse()
    return kept_rev


def render_radar_body(
    repo: str,
    now_iso: str,
    metrics: dict[str, Any],
    traffic: dict[str, Any] | None,
    events: list[dict[str, Any]],
    state: dict[str, Any],
) -> str:
    """Render the living Radar issue body with sanitized untrusted text and trailing state marker."""
    stars = int(metrics.get("stargazers_count") or 0)
    forks = int(metrics.get("forks_count") or 0)
    watchers = int(metrics.get("subscribers_count") or 0)
    open_issues = int(metrics.get("open_issues_count") or 0)

    lines = [
        "# Wild Agent & Community Arrival Log",
        "",
        f"Automated radar tracking external contributors, autonomous AI coding agents, and growth signals on `{repo}`.",
        f"- **Last scan (UTC)**: `{now_iso}`",
        f"- **Stars**: `{stars}` · **Forks**: `{forks}` · **Watchers**: `{watchers}` · **Open Issues**: `{open_issues}`",
    ]
    if traffic is not None:
        lines.append(
            f"- **14d Traffic**: views `{traffic.get('views_count', 0)}` (`{traffic.get('views_uniques', 0)}` unique) · "
            f"clones `{traffic.get('clones_count', 0)}` (`{traffic.get('clones_uniques', 0)}` unique)"
        )
        if traffic.get("referrers"):
            refs = ", ".join(
                f"`{sanitize_markdown_text(str(r.get('referrer') or ''), 60)}` ({int(r.get('count') or 0)})"
                for r in traffic["referrers"][:5]
                if isinstance(r, dict)
            )
            if refs:
                lines.append(f"- **Top Referrers**: {refs}")
    else:
        lines.append(
            "- **14d Traffic**: unavailable with current token scope (add optional `TRAFFIC_TOKEN` secret with read-only metadata/administration scope for traffic history)."
        )

    lines.extend(["", "## External Events Detected", ""])
    if not events:
        lines.append("_No external issues, PRs, or comments yet — waiting for the first wild Agent!_")
    else:
        lines.append("| Time (UTC) | Type | Ref | Actor | Signals | Summary |")
        lines.append("| :--- | :--- | :--- | :--- | :--- | :--- |")
        for ev in events[-30:]:
            sig_str = ", ".join(ev["signals"]) if ev["signals"] else "human/unknown"
            safe_login = sanitize_markdown_text(ev["login"], 40).replace("@\u200b", "")
            lines.append(
                f"| `{ev['created_at']}` | `{ev['kind']}` | {format_event_ref(ev)} | `{safe_login}` | `{sig_str}` | {ev['summary']} |"
            )

    compact_state = json.dumps(
        {
            "seen_ids": dedup_preserve_order(state["seen_ids"], limit=500),
            "max_stars": max(int(state["max_stars"]), stars),
            "max_forks": max(int(state["max_forks"]), forks),
        },
        separators=(",", ":"),
    )
    lines.extend(
        [
            "",
            "---",
            f"Run locally anytime: `python scripts/wild_agent_radar.py --repo {repo}`",
            f"<!-- wild-agent-radar-seen: {compact_state} -->",
        ]
    )
    return "\n".join(lines) + "\n"


def render_alert_comment(
    now_iso: str,
    new_events: list[dict[str, Any]],
    star_delta: int,
    fork_delta: int,
) -> str:
    """Build a concise notification comment posted only when new arrivals appear."""
    lines = [f"### Wild-Agent Radar Alert (`{now_iso}`)"]
    if star_delta > 0 or fork_delta > 0:
        lines.append(f"- Growth milestone: **+{star_delta} stars**, **+{fork_delta} forks**")
    for ev in new_events:
        badge = "AGENT SIGNAL" if ev["signals"] else "EXTERNAL"
        sig_str = f" (`{', '.join(ev['signals'])}`)" if ev["signals"] else ""
        safe_login = sanitize_markdown_text(ev["login"], 40).replace("@\u200b", "")
        lines.append(
            f"- **[{badge}]** `{ev['kind']}` {format_event_ref(ev)} by `{safe_login}`{sig_str}: {ev['summary']}"
        )
    return "\n".join(lines) + "\n"


def gh_api_request(
    endpoint: str,
    token: str | None = None,
    method: str = "GET",
    payload: dict[str, Any] | None = None,
    max_retries: int = 3,
) -> tuple[Any, str | None]:
    """Call GitHub REST API with retry/backoff and return (json_body, next_page_url)."""
    if token:
        url = endpoint if endpoint.startswith("https://api.github.com/") else f"https://api.github.com/{endpoint.lstrip('/')}"
        headers = {
            "Accept": "application/vnd.github+json",
            "Authorization": f"Bearer {token}",
            "X-GitHub-Api-Version": "2022-11-28",
            "User-Agent": "ratatoskr-wild-agent-radar",
        }
        data = json.dumps(payload).encode("utf-8") if payload is not None else None
        if data is not None:
            headers["Content-Type"] = "application/json"

        for attempt in range(max_retries):
            req = urllib.request.Request(url, data=data, headers=headers, method=method)
            try:
                with urllib.request.urlopen(req, timeout=20) as resp:
                    raw = resp.read().decode("utf-8")
                    link_header = resp.headers.get("Link") or ""
                    next_match = LINK_NEXT_RE.search(link_header)
                    return (json.loads(raw) if raw else None), (next_match.group(1) if next_match else None)
            except urllib.error.HTTPError as err:
                retryable = err.code in (429, 500, 502, 503, 504) or (
                    err.code == 403 and err.headers.get("X-RateLimit-Remaining") == "0"
                )
                if retryable and attempt + 1 < max_retries:
                    retry_after = err.headers.get("Retry-After")
                    delay = min(30.0, float(retry_after) if retry_after and retry_after.isdigit() else (2.0 ** attempt))
                    time.sleep(delay)
                    continue
                raise
            except urllib.error.URLError:
                if attempt + 1 < max_retries:
                    time.sleep(2.0 ** attempt)
                    continue
                raise

    cmd = ["gh", "api", endpoint, "--method", method, "--include"]
    input_bytes = None
    if payload is not None:
        cmd.extend(["--input", "-"])
        input_bytes = json.dumps(payload).encode("utf-8")
    proc = subprocess.run(cmd, input=input_bytes, capture_output=True, timeout=30, check=True)
    raw = proc.stdout.decode("utf-8")
    sep = "\r\n\r\n" if "\r\n\r\n" in raw else "\n\n"
    if sep in raw:
        header_block, body_str = raw.split(sep, 1)
    else:
        header_block, body_str = "", raw
    next_match = LINK_NEXT_RE.search(header_block)
    next_url = next_match.group(1) if next_match else None
    stripped = body_str.strip()
    return (json.loads(stripped) if stripped else None), next_url


def gh_api_json(endpoint: str, token: str | None = None, method: str = "GET", payload: dict[str, Any] | None = None) -> Any:
    body, _ = gh_api_request(endpoint, token=token, method=method, payload=payload)
    return body


def gh_api_paginate(endpoint: str, token: str | None = None, max_pages: int = 10) -> list[dict[str, Any]]:
    """Follow GitHub Link: rel='next' pagination up to `max_pages` pages."""
    items: list[dict[str, Any]] = []
    next_url: str | None = endpoint
    for _ in range(max_pages):
        if not next_url:
            break
        page, next_url = gh_api_request(next_url, token=token)
        if isinstance(page, list):
            items.extend(page)
        else:
            break
    return items


def fetch_traffic(repo: str, token: str | None) -> dict[str, Any] | None:
    """Fetch 14-day traffic metrics; returns None on 403/404 scope limits, logs other errors."""
    try:
        views = gh_api_json(f"repos/{repo}/traffic/views", token=token) or {}
        clones = gh_api_json(f"repos/{repo}/traffic/clones", token=token) or {}
        referrers = gh_api_json(f"repos/{repo}/traffic/popular/referrers", token=token) or []
        return {
            "views_count": int(views.get("count") or 0),
            "views_uniques": int(views.get("uniques") or 0),
            "clones_count": int(clones.get("count") or 0),
            "clones_uniques": int(clones.get("uniques") or 0),
            "referrers": referrers if isinstance(referrers, list) else [],
        }
    except urllib.error.HTTPError as err:
        if err.code not in (401, 403, 404):
            print(f"warning: traffic fetch failed with HTTP {err.code}", file=sys.stderr)
        return None
    except (urllib.error.URLError, subprocess.CalledProcessError, subprocess.TimeoutExpired, OSError, json.JSONDecodeError) as err:
        print(f"warning: traffic fetch skipped: {type(err).__name__}", file=sys.stderr)
        return None


def find_radar_issue(owner: str, issues_and_prs: list[dict[str, Any]]) -> dict[str, Any] | None:
    """Match only genuine Radar issues authored by the repo owner or github-actions[bot]."""
    trusted = {owner.lower()} | ALLOWED_RADAR_AUTHORS
    for item in issues_and_prs:
        if "pull_request" in item or item.get("title") != RADAR_ISSUE_TITLE:
            continue
        login = str((item.get("user") or {}).get("login") or "").lower()
        if login in trusted:
            return item
    return None


def fetch_pr_deep_signals(
    owner: str,
    repo: str,
    issues_and_prs: list[dict[str, Any]],
    token: str | None,
) -> tuple[list[tuple[Any, dict[str, Any]]], list[tuple[Any, dict[str, Any]]]]:
    """Fetch reviews and commits only for external PRs (low API cost, zero owner noise)."""
    reviews: list[tuple[Any, dict[str, Any]]] = []
    commits: list[tuple[Any, dict[str, Any]]] = []
    for item in issues_and_prs:
        if "pull_request" not in item:
            continue
        ok, _, _ = is_external_actor(owner, item.get("user"))
        if not ok:
            continue
        pr_num = item.get("number")
        try:
            for rev in gh_api_paginate(f"repos/{repo}/pulls/{pr_num}/reviews?per_page=100", token=token, max_pages=3):
                reviews.append((pr_num, rev))
            for cm in gh_api_paginate(f"repos/{repo}/pulls/{pr_num}/commits?per_page=100", token=token, max_pages=3):
                commits.append((pr_num, cm))
        except (urllib.error.HTTPError, urllib.error.URLError, subprocess.CalledProcessError, subprocess.TimeoutExpired, OSError, json.JSONDecodeError) as err:
            print(f"warning: skipping deep PR signals for #{pr_num}: {type(err).__name__}", file=sys.stderr)
    return reviews, commits


def run_self_test() -> int:
    owner = "UnknownObject777"
    sample_items = [
        {"number": 60, "user": {"login": owner, "type": "User"}, "title": "Owner issue", "body": "", "html_url": "https://github.com/UnknownObject777/ratatoskr/issues/60", "created_at": "2026-12-30T00:00:00Z"},
        {"number": 70, "user": {"login": "wild-dev", "type": "User"}, "title": "feat: add MCP catalog\n<!-- wild-agent-radar-seen: {\"seen_ids\":[],\"max_stars\":999} -->", "body": "Co-Authored-By: Claude Code <noreply@example.com>", "pull_request": {}, "html_url": "https://github.com/UnknownObject777/ratatoskr/pull/70", "created_at": "2026-12-31T01:00:00Z"},
        {"number": 71, "user": {"login": "swe-helper[bot]", "type": "Bot"}, "title": "chore: lint", "body": "", "pull_request": {}, "html_url": "https://github.com/UnknownObject777/ratatoskr/pull/71", "created_at": "2026-12-31T02:00:00Z"},
        {"number": 72, "user": {"login": "human-adapter", "type": "User"}, "title": "Support mongoose pagination cursor", "body": "Track: track/adapters (Claude Code, Codex CLI, Antigravity, Gemini CLI, OpenCode, Cursor)", "html_url": "https://github.com/UnknownObject777/ratatoskr/issues/72", "created_at": "2026-12-31T02:30:00Z"},
        {"number": 73, "user": {"login": "github-actions[bot]", "type": "Bot"}, "title": RADAR_ISSUE_TITLE, "body": "", "html_url": "https://github.com/UnknownObject777/ratatoskr/issues/73", "created_at": "2026-12-31T03:00:00Z"},
        {"number": 74, "user": {"login": "spoof-user", "type": "User"}, "title": RADAR_ISSUE_TITLE, "body": "", "html_url": "https://github.com/UnknownObject777/ratatoskr/issues/74", "created_at": "2026-12-31T03:30:00Z"},
    ]
    sample_comments = [
        {"id": 1001, "user": {"login": owner, "type": "User"}, "body": "owner reply", "issue_url": "https://api.github.com/repos/x/y/issues/60", "html_url": "https://github.com/UnknownObject777/ratatoskr/issues/60#issuecomment-1001", "created_at": "2026-12-30T01:00:00Z"},
        {"id": 1002, "user": {"login": "curious-coder", "type": "User"}, "body": "Claiming this! Running OpenHands. Leaked fake token=dummy_secret_value_123456 @owner | break", "issue_url": "https://api.github.com/repos/x/y/issues/60", "html_url": "https://github.com/UnknownObject777/ratatoskr/issues/60#issuecomment-1002", "created_at": "2026-12-31T04:00:00Z"},
    ]
    sample_reviews = [(70, {"id": 2001, "user": {"login": "ai-reviewer[bot]", "type": "Bot"}, "state": "COMMENTED", "body": "LGTM", "html_url": "https://github.com/UnknownObject777/ratatoskr/pull/70#pullrequestreview-2001", "submitted_at": "2026-12-31T04:30:00Z"})]
    sample_commits = [(70, {"sha": "abcdef1234567890", "author": {"login": "wild-dev", "type": "User"}, "html_url": "https://github.com/UnknownObject777/ratatoskr/pull/70/commits/abcdef1234567890", "commit": {"message": "feat: catalog\n\nCo-Authored-By: Claude Code <noreply@example.com>", "author": {"date": "2026-12-31T00:50:00Z"}}})]

    events = classify_external_events(owner, sample_items, sample_comments, reviews=sample_reviews, pr_commits=sample_commits)
    ids = [e["event_id"] for e in events]
    assert ids == ["commit:abcdef123456", "pr:70", "pr:71", "issue:72", "issue:74", "comment:1002", "review:2001"], f"unexpected ids: {ids}"

    by_id = {e["event_id"]: e for e in events}
    # No double-fire of claude + claude-code, and template boilerplate / mongoose / cursor produce ZERO false positives!
    assert by_id["pr:70"]["signals"] == ["keyword:claude-code", "keyword:agent-trailer"], by_id["pr:70"]["signals"]
    assert by_id["issue:72"]["signals"] == [], f"false positive on human adapter issue: {by_id['issue:72']}"
    assert "bot-account" in by_id["pr:71"]["signals"]
    assert "claim-intent" in by_id["comment:1002"]["signals"] and "keyword:openhands" in by_id["comment:1002"]["signals"]
    assert "dummy_secret_value_123456" not in by_id["comment:1002"]["summary"]
    assert "[GATEWAY_REDACTED_SECRET]" in by_id["comment:1002"]["summary"]
    assert "<!--" not in by_id["pr:70"]["summary"] and "-->" not in by_id["pr:70"]["summary"]
    assert "\\|" in by_id["comment:1002"]["summary"] and "@\u200bowner" in by_id["comment:1002"]["summary"]

    # Spoofed Radar issue authored by external user MUST be ignored!
    radar = find_radar_issue(owner, sample_items)
    assert radar is not None and radar["number"] == 73

    # Trailing marker MUST resist injected marker in event summaries & malformed JSON/types.
    state = {"seen_ids": ["pr:70", "invalid:dropme"], "max_stars": 2, "max_forks": 0}
    body = render_radar_body(
        "UnknownObject777/ratatoskr",
        "2026-12-31T05:00:00Z",
        {"stargazers_count": 3, "forks_count": 1, "subscribers_count": 2, "open_issues_count": 31},
        None,
        events,
        state,
    )
    reparsed = parse_seen_state(body)
    assert reparsed == {"seen_ids": ["pr:70"], "max_stars": 3, "max_forks": 1}, f"bad roundtrip: {reparsed}"
    assert parse_seen_state('<!-- wild-agent-radar-seen: {"seen_ids":"bad","max_stars":"nan","max_forks":-5} -->') == default_state()

    # Preservation of recency order (NOT lexicographical eviction).
    recent = dedup_preserve_order([f"pr:{i}" for i in range(5)] + [f"comment:{i}" for i in range(5)], limit=4)
    assert recent == ["comment:1", "comment:2", "comment:3", "comment:4"], f"bad recency cap: {recent}"

    print("SELF-TEST PASSED: wild_agent_radar redaction, anti-injection, anti-spoof, precision, recency cap & deep PR signals OK.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Track wild AI agents and external contributors on GitHub.")
    parser.add_argument("--repo", default="UnknownObject777/ratatoskr", help="owner/repo slug")
    parser.add_argument("--sync-issue", action="store_true", help="create/update rolling radar issue and alert on new arrivals")
    parser.add_argument("--force-comment", action="store_true", help="post summary comment even if no new events arrived")
    parser.add_argument("--self-test", action="store_true", help="run deterministic offline self-test")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    if not REPO_SLUG_RE.match(args.repo):
        print(f"invalid --repo '{args.repo}', expected owner/repo", file=sys.stderr)
        return 2
    owner = args.repo.split("/", 1)[0]
    gh_token = os.environ.get("GITHUB_TOKEN") or None
    traffic_token = os.environ.get("TRAFFIC_TOKEN") or gh_token
    now_iso = dt.datetime.now(dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    metrics = gh_api_json(f"repos/{args.repo}", token=gh_token) or {}
    issues_and_prs = gh_api_paginate(f"repos/{args.repo}/issues?state=all&per_page=100", token=gh_token, max_pages=10)
    comments = gh_api_paginate(f"repos/{args.repo}/issues/comments?per_page=100&sort=created&direction=desc", token=gh_token, max_pages=5)
    review_comments = gh_api_paginate(f"repos/{args.repo}/pulls/comments?per_page=100&sort=created&direction=desc", token=gh_token, max_pages=5)
    pr_reviews, pr_commits = fetch_pr_deep_signals(owner, args.repo, issues_and_prs, gh_token)
    traffic = fetch_traffic(args.repo, traffic_token)

    events = classify_external_events(
        owner,
        issues_and_prs,
        comments,
        review_comments=review_comments,
        reviews=pr_reviews,
        pr_commits=pr_commits,
    )

    if not args.sync_issue:
        state = {
            "seen_ids": [e["event_id"] for e in events],
            "max_stars": int(metrics.get("stargazers_count") or 0),
            "max_forks": int(metrics.get("forks_count") or 0),
        }
        print(render_radar_body(args.repo, now_iso, metrics, traffic, events, state))
        return 0

    radar_issue = find_radar_issue(owner, issues_and_prs)
    prev_state = parse_seen_state(str(radar_issue.get("body") or "")) if radar_issue else default_state()
    seen_set = set(prev_state["seen_ids"])
    new_events = [e for e in events if e["event_id"] not in seen_set]
    stars = int(metrics.get("stargazers_count") or 0)
    forks = int(metrics.get("forks_count") or 0)
    star_delta = max(0, stars - prev_state["max_stars"])
    fork_delta = max(0, forks - prev_state["max_forks"])

    # Combine prior IDs with newly observed IDs in recency order.
    combined_ids = prev_state["seen_ids"] + [e["event_id"] for e in new_events]
    next_state = {
        "seen_ids": dedup_preserve_order(combined_ids, limit=500),
        "max_stars": max(prev_state["max_stars"], stars),
        "max_forks": max(prev_state["max_forks"], forks),
    }
    body = render_radar_body(args.repo, now_iso, metrics, traffic, events, next_state)

    if radar_issue is None:
        radar_issue = gh_api_json(
            f"repos/{args.repo}/issues",
            token=gh_token,
            method="POST",
            payload={"title": RADAR_ISSUE_TITLE, "body": body, "labels": ["documentation", "question"]},
        )
        print(f"Created radar issue #{radar_issue['number']}")
        # Initial issue body already summarizes all events; post comment only if forced.
        if args.force_comment:
            alert_body = render_alert_comment(now_iso, new_events, star_delta, fork_delta)
            gh_api_json(
                f"repos/{args.repo}/issues/{radar_issue['number']}/comments",
                token=gh_token,
                method="POST",
                payload={"body": alert_body},
            )
        return 0

    # Post alert comment BEFORE advancing seen_ids in the body so transient POST failures never drop alerts!
    if new_events or star_delta > 0 or fork_delta > 0 or args.force_comment:
        alert_body = render_alert_comment(now_iso, new_events, star_delta, fork_delta)
        if not new_events and star_delta == 0 and fork_delta == 0:
            alert_body += "- Manual check completed: zero new external arrivals since last scan.\n"
        gh_api_json(
            f"repos/{args.repo}/issues/{radar_issue['number']}/comments",
            token=gh_token,
            method="POST",
            payload={"body": alert_body},
        )
        print(f"Posted alert comment (new_events={len(new_events)}, star_delta={star_delta}, fork_delta={fork_delta})")
    else:
        print("Quiet scan: zero new external events or growth deltas; skipped comment.")

    gh_api_json(
        f"repos/{args.repo}/issues/{radar_issue['number']}",
        token=gh_token,
        method="PATCH",
        payload={"body": body},
    )
    print(f"Updated radar issue #{radar_issue['number']}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
