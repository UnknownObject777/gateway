#!/usr/bin/env python3
"""Read-only local corpus ingest, L0 redaction/isolation, and L2/L3 baseline flywheel builder.

Strictly read-only against user agent stores:
- Codex CLI/App (~/.codex)
- Antigravity (~/.gemini/antigravity/conversation_summaries.db)
- Newmax (~/.newmax/newmax.db)
- Claude Code (~/.claude)

All outputs are written exclusively under gitignored `data/flywheel/`.
Personal/sensitive conversations (`secret_L3`) are counted locally and never exported.
Optional user-specific exclusion/automation regexes can be configured in untracked
`configs/flywheel.local.json`.
"""

from __future__ import annotations

import argparse
import collections
import datetime as dt
import glob
import hashlib
import json
import os
import random
import re
import shutil
import sqlite3
import sys
import tempfile
from pathlib import Path
from typing import Any

# ---------------------------------------------------------------------------
# L0: Privacy, Secret Redaction, and Personal-Topic Exclusion Rules
# ---------------------------------------------------------------------------

SECRET_PATTERNS = [
    re.compile(r"sk-proj-[A-Za-z0-9_-]{16,}"),
    re.compile(r"sk-ant-[A-Za-z0-9_-]{16,}"),
    re.compile(r"sk-or-v1-[A-Za-z0-9_-]{16,}"),
    re.compile(r"sk-[A-Za-z0-9_-]{20,}"),
    re.compile(r"nvapi-[A-Za-z0-9_-]{16,}"),
    re.compile(r"ghp_[A-Za-z0-9]{20,}"),
    re.compile(r"github_pat_[A-Za-z0-9_]{20,}"),
    re.compile(r"AKIA[0-9A-Z]{16}"),
    re.compile(r"AIza[0-9A-Za-z_-]{30,}"),
    re.compile(r"(?i)bearer\s+[A-Za-z0-9._\-]{20,}"),
    re.compile(r"(?i)(api[_-]?key|access[_-]?token|secret[_-]?key|password)\s*[:=]\s*['\"]?[A-Za-z0-9._\-/+]{16,}['\"]?"),
]

_USER_SEGMENT = r"(?!<USER_HOME>)[^\\/:\s\"'`)\],;<>]+"
USER_PATH_RE = re.compile(
    rf"(?:(?<![A-Za-z0-9])(?i:[A-Za-z]:(?:\\\\|\\|/)Users(?:\\\\|\\|/)){_USER_SEGMENT}"
    rf"|(?:(?<=file://)|(?<![A-Za-z0-9._/\-]))(?i:/[A-Za-z]/Users/){_USER_SEGMENT}"
    rf"|(?:(?<=file://)|(?<![A-Za-z0-9._/\-]))/(?:Users|home)/{_USER_SEGMENT})"
)
PRIVATE_IP_RE = re.compile(r"\b(?:10\.\d{1,3}\.\d{1,3}\.\d{1,3}|172\.(?:1[6-9]|2\d|3[0-1])\.\d{1,3}\.\d{1,3}|192\.168\.\d{1,3}\.\d{1,3})\b")
EMAIL_RE = re.compile(r"\b[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}\b")
PHONE_CN_RE = re.compile(r"(?<!\d)1[3-9]\d{9}(?!\d)")

DEFAULT_PERSONAL_EXCLUSION_PATTERNS: tuple[str, ...] = (
    r"心理咨询",
    r"自我探索",
    r"姻缘",
    r"正缘",
    r"八字",
    r"\$?bazi",
    r"bazi-skill",
    r"情感咨询",
    r"恋爱咨询",
    r"成绩汇总",
    r"学号",
    r"学生名单",
    r"批改.*\.docx",
    r"homework-docx-grader",
    r"comment-algorithm-report",
)

DEFAULT_AUTOMATION_PATTERNS: tuple[str, ...] = (
    r'<codex_internal_context\s+source="goal"',
    r"openai-codex-daily-brief",
    r"\[每日回顾\]",
    r"论文追踪",
    r"每日计划",
    r"scheduled[_-]?task",
    r"cron[_-]?job",
)

DEFAULT_LOCAL_CONFIG_PATH = Path(__file__).resolve().parent.parent / "configs" / "flywheel.local.json"


def load_flywheel_regexes(config_path: Path | None = None) -> tuple[re.Pattern[str], re.Pattern[str]]:
    """Compile L0 personal-exclusion and L2 automation regexes, merging optional local rules."""
    personal_patterns = list(DEFAULT_PERSONAL_EXCLUSION_PATTERNS)
    automation_patterns = list(DEFAULT_AUTOMATION_PATTERNS)

    eff_path = config_path if config_path is not None else DEFAULT_LOCAL_CONFIG_PATH
    if eff_path.is_file():
        with open(eff_path, "r", encoding="utf-8") as fh:
            cfg = json.load(fh)
        if not isinstance(cfg, dict):
            raise ValueError(f"Expected JSON object in {eff_path}")
        for key, target_list in (
            ("personal_exclusion_patterns", personal_patterns),
            ("automation_patterns", automation_patterns),
        ):
            extra = cfg.get(key)
            if extra is None:
                continue
            if not isinstance(extra, list):
                raise ValueError(f"Expected list for '{key}' in {eff_path}")
            for raw_pat in extra:
                if isinstance(raw_pat, str) and raw_pat.strip():
                    re.compile(raw_pat)
                    target_list.append(raw_pat)

    personal_re = re.compile("(?i)(?:" + "|".join(personal_patterns) + ")")
    automation_re = re.compile("(?i)(?:" + "|".join(automation_patterns) + ")")
    return personal_re, automation_re


PERSONAL_EXCLUSION_RE, AUTOMATION_RE = load_flywheel_regexes()

INTERNAL_CLASSIFICATION_RE = re.compile(
    r"(?i)(172\.31\.|ssh-remote|internal|内网|私活|token|vault|password|secret|apikey)"
)

# ---------------------------------------------------------------------------
# L2: Signal Separation (Human vs Automation vs Daemon Noise)
# ---------------------------------------------------------------------------

DAEMON_NOISE_RE = re.compile(r"^\[Request interrupted by user\]\s*$")

# ---------------------------------------------------------------------------
# L3: Rule-Based Baseline Triage (Workflow Scene + Tier + Guard Signals)
# ---------------------------------------------------------------------------

SCENE_RULES: list[tuple[str, re.Pattern[str]]] = [
    ("migration", re.compile(r"(?i)(迁移|migrat|port|重构为.*小程序|升级.*版本|兼容.*协议|adapter|adapt|换框架|转成)")),
    ("review", re.compile(r"(?i)(review|审查|审校|审计|检查有没有|检查一下|audit|preregistration|去\s*ai\s*味|润色|polishing|符号.*定义|verify|核查|打回|bug\s*find)")),
    ("tutor", re.compile(r"(?i)(/teach|/eli5|eli5|教学|讲解一下|讲讲原理|面试官|grill|八股|怎么理解|没看懂|一步步教|苏格拉底|教程|walkthrough|roadmap|学习路线)")),
    ("refactor", re.compile(r"(?i)(重构|refactor|修复|fix|实现|build|搭建|写一个|编写|新增|优化|清理|删除|重画|redraw|脚本|skill|plugin|组件|测试|tdd|调参|跑实验|train|eval|deploy)")),
    ("ask", re.compile(r"(?i)(是什么|怎么|为什么|能不能|有没有|哪里|帮我看|查一下|解释|分析|对比|总结|整理|搜|query|status|进度|\?|？)")),
]

PUSHBACK_RE = re.compile(
    r"(?i)(没完全搞定|改没了|不可见了|怎么搞的|速速重构|得用中文|调参不是这样|"
    r"我不满意|不是很满意|人类看不懂|黑话|不要堆砌|连线不能这么复杂|还是报错|"
    r"死循环|又失败|崩了|卡住了|不对啊|为什么还不行|错了|rollback|revert)"
)

FLAGSHIP_HINT_RE = re.compile(
    r"(?i)(架构|architecture|设计|design|重构|refactor|方案|spec|权衡|trade-off|"
    r"审查|review|audit|迁移|migration|多文件|debug|死循环|疑难|论文|thesis|方法|proof|推导|实验方案)"
)

SKILL_CANDIDATE_RE = re.compile(r"(?i)(skill|SKILL\.md|工作流|workflow|模板|template|规范|AGENTS\.md|CLAUDE\.md)")


def redact_text(text: str) -> tuple[str, int]:
    """Scrub secrets, user paths across Windows/URI/MSYS/macOS/Linux, private IPs, emails, and CN phone numbers."""
    if not text:
        return "", 0
    hits = 0
    out = text
    for pat in SECRET_PATTERNS:
        out, n = pat.subn("[GATEWAY_REDACTED_SECRET]", out)
        hits += n
    out = USER_PATH_RE.sub("<USER_HOME>", out)
    out = PRIVATE_IP_RE.sub("<PRIVATE_IP>", out)
    out = EMAIL_RE.sub("<EMAIL>", out)
    out = PHONE_CN_RE.sub("<PHONE>", out)
    return out, hits


def classify_privacy(
    text: str,
    title: str = "",
    workspace: str = "",
    is_private: bool = False,
    secret_hits: int = 0,
    personal_re: re.Pattern[str] | None = None,
) -> str:
    eff_personal_re = personal_re or PERSONAL_EXCLUSION_RE
    combined = f"{title}\n{workspace}\n{text}"
    if is_private or eff_personal_re.search(combined):
        return "secret_L3"
    if (
        secret_hits > 0
        or INTERNAL_CLASSIFICATION_RE.search(combined)
        or any(pat.search(combined) for pat in SECRET_PATTERNS)
    ):
        return "internal_L2"
    return "public_L1"


def classify_signal(
    text: str,
    source_tag: str = "",
    is_subagent: bool = False,
    is_auto: bool = False,
    automation_re: re.Pattern[str] | None = None,
) -> str:
    eff_auto_re = automation_re or AUTOMATION_RE
    stripped = (text or "").strip()
    if DAEMON_NOISE_RE.match(stripped):
        return "daemon_noise"
    if is_subagent:
        return "subagent_turn"
    if is_auto or source_tag in ("scheduled_task", "daily_review", "deep_review") or eff_auto_re.search(stripped[:600]):
        return "automation_cron"
    return "human_turn"


def triage_turn(text: str, title: str = "", raw_len: int = 0) -> dict[str, Any]:
    combined = f"{title}\n{text}"
    scene = "ask"
    for name, pat in SCENE_RULES:
        if pat.search(combined):
            scene = name
            break

    harness_lock = "lock_file_edit" if scene in ("ask", "tutor", "review") else "allow_scoped_write"
    is_flagship = bool(FLAGSHIP_HINT_RE.search(combined)) or (scene in ("refactor", "review", "migration") and len(text) >= 120)
    recommended_tier = "flagship_minimal" if is_flagship else "flash_guided"

    guards: list[str] = []
    if raw_len >= 4000:
        guards.append("foldable_log")
    if PUSHBACK_RE.search(text):
        guards.append("thrashing_or_pushback")
    if SKILL_CANDIDATE_RE.search(combined):
        guards.append("skill_candidate")

    return {
        "workflow_scene": scene,
        "harness_lock": harness_lock,
        "recommended_tier": recommended_tier,
        "guard_signals": guards,
    }


def process_ingested_turn(
    *,
    source: str,
    record_id: str,
    raw_text: str,
    timestamp: str | None,
    src_counts: collections.Counter[str],
    records: list[dict[str, Any]],
    title: str = "",
    workspace: str = "",
    source_tag: str = "",
    is_subagent: bool = False,
    is_auto: bool = False,
    is_private: bool = False,
) -> None:
    """Shared L0 -> L2 -> L3 turn processing pipeline across all local agent extractors."""
    signal = classify_signal(raw_text, source_tag=source_tag, is_subagent=is_subagent, is_auto=is_auto)
    redacted, secret_hits = redact_text(raw_text)
    redacted_title, title_secret_hits = redact_text(title)
    _, ws_secret_hits = redact_text(workspace)
    total_secret_hits = secret_hits + title_secret_hits + ws_secret_hits

    privacy = classify_privacy(
        raw_text,
        title=title,
        workspace=workspace,
        is_private=is_private,
        secret_hits=total_secret_hits,
    )
    src_counts[f"signal:{signal}"] += 1
    src_counts[f"privacy:{privacy}"] += 1
    if privacy == "secret_L3":
        return

    triage = triage_turn(redacted, title=redacted_title, raw_len=len(raw_text))
    if total_secret_hits > 0 and "secret_hit" not in triage["guard_signals"]:
        triage["guard_signals"].append("secret_hit")
    if privacy == "internal_L2":
        triage["recommended_tier"] = "private_elastic"
    src_counts["secret_hits"] += total_secret_hits

    if signal == "human_turn":
        records.append({
            "id": record_id,
            "source": source,
            "timestamp": timestamp,
            "signal_type": signal,
            "classification": privacy,
            "raw_char_len": len(raw_text),
            "text_excerpt": redacted[:600],
            "secret_hits": total_secret_hits,
            **triage,
        })


def stable_id(source: str, raw_key: str) -> str:
    digest = hashlib.sha256(f"{source}:{raw_key}".encode("utf-8", errors="ignore")).hexdigest()[:12]
    return f"{source}_{digest}"


def safe_sqlite_copy(src: Path, td: str) -> Path:
    dst = Path(td) / src.name
    shutil.copy2(src, dst)
    for ext in ("-wal", "-shm"):
        sidecar = Path(str(src) + ext)
        if sidecar.exists():
            shutil.copy2(sidecar, Path(str(dst) + ext))
    return dst


def ts_to_iso(val: Any) -> str | None:
    if val is None or val == "" or val == 0:
        return None
    if isinstance(val, (int, float)):
        if val > 1e15:
            val = val / 1e9
        elif val > 1e12:
            val = val / 1e3
        try:
            return dt.datetime.fromtimestamp(val, tz=dt.timezone(dt.timedelta(hours=8))).isoformat()
        except Exception:
            return None
    s = str(val)
    if s.startswith("2026"):
        return s
    return s


def is_2026(iso_str: str | None) -> bool:
    if not iso_str:
        return False
    return iso_str.startswith("2026")


# ---------------------------------------------------------------------------
# Extractors (Strictly Read-Only)
# ---------------------------------------------------------------------------

def ingest_codex(stats: dict[str, Any], records: list[dict[str, Any]]) -> None:
    home = Path.home()
    root = home / ".codex"
    if not root.exists():
        return

    src_counts: collections.Counter[str] = collections.Counter()
    files = sorted(glob.glob(str(root / "sessions" / "**" / "*.jsonl"), recursive=True))
    arch_jsonl = sorted(glob.glob(str(root / "archived_sessions" / "*.jsonl")))

    # Optional zst support if installed; otherwise record skipped count honestly
    arch_zst = sorted(glob.glob(str(root / "archived_sessions" / "*.jsonl.zst")))
    zstd_mod = None
    if arch_zst:
        try:
            import zstandard as zstd_mod  # type: ignore
        except ImportError:
            zstd_mod = None
    stats["codex_zst_total"] = len(arch_zst)
    stats["codex_zst_parsed"] = 0

    def iter_lines(path: str, is_zst: bool = False):
        if not is_zst:
            with open(path, "r", encoding="utf-8", errors="replace") as fh:
                for line in fh:
                    yield line
        elif zstd_mod is not None:
            import io
            with open(path, "rb") as fh:
                dctx = zstd_mod.ZstdDecompressor()
                with dctx.stream_reader(fh) as reader:
                    text_stream = io.TextIOWrapper(reader, encoding="utf-8", errors="replace")
                    for line in text_stream:
                        yield line

    all_targets = [(p, False) for p in files] + [(p, False) for p in arch_jsonl]
    if zstd_mod is not None:
        all_targets += [(p, True) for p in arch_zst]

    for path, is_zst in all_targets:
        if is_zst:
            stats["codex_zst_parsed"] += 1
        session_id = Path(path).stem
        session_ts = None
        is_subagent = False
        cwd = ""
        turn_idx = 0
        try:
            for line in iter_lines(path, is_zst):
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                except Exception:
                    continue
                etype = obj.get("type")
                payload = obj.get("payload") or {}
                if etype == "session_meta":
                    session_id = str(payload.get("id") or session_id)
                    session_ts = ts_to_iso(obj.get("timestamp") or payload.get("timestamp"))
                    cwd = str(payload.get("cwd") or "")
                    source_field = payload.get("source")
                    if isinstance(source_field, dict) and "subagent" in source_field:
                        is_subagent = True
                    elif isinstance(source_field, str) and "subagent" in source_field.lower():
                        is_subagent = True
                elif etype == "response_item" and payload.get("role") == "user":
                    content_parts = payload.get("content") or []
                    texts = []
                    if isinstance(content_parts, list):
                        for part in content_parts:
                            if isinstance(part, dict) and part.get("type") in ("input_text", "text"):
                                texts.append(str(part.get("text") or ""))
                            elif isinstance(part, str):
                                texts.append(part)
                    elif isinstance(content_parts, str):
                        texts.append(content_parts)
                    raw_text = "\n".join(texts).strip()
                    if not raw_text:
                        continue
                    # Skip Codex harness injected boilerplate wrappers
                    if raw_text.startswith("# AGENTS.md instructions") or raw_text.startswith("<environment_context>"):
                        continue
                    turn_ts = ts_to_iso(obj.get("timestamp")) or session_ts
                    if turn_ts and not is_2026(turn_ts):
                        continue
                    turn_idx += 1
                    process_ingested_turn(
                        source="codex",
                        record_id=stable_id("codex", f"{session_id}:{turn_idx}"),
                        raw_text=raw_text,
                        timestamp=turn_ts,
                        src_counts=src_counts,
                        records=records,
                        workspace=cwd,
                        is_subagent=is_subagent,
                    )
        except Exception:
            src_counts["parse_errors"] += 1

    stats["sources"]["codex"] = dict(src_counts)


def ingest_antigravity(stats: dict[str, Any], records: list[dict[str, Any]]) -> None:
    db_path = Path.home() / ".gemini" / "antigravity" / "conversation_summaries.db"
    if not db_path.exists():
        return
    src_counts: collections.Counter[str] = collections.Counter()
    with tempfile.TemporaryDirectory() as td:
        copied = safe_sqlite_copy(db_path, td)
        conn = sqlite3.connect(str(copied))
        cur = conn.cursor()
        rows = cur.execute(
            "SELECT conversation_id, chunk_index, last_modified_time, title, workspace, user_body "
            "FROM conversations_fts"
        ).fetchall()
        conn.close()

    # Metadata (nanosecond last_modified_time, title, workspace) lives on chunk_index=0;
    # user_body text lives on subsequent chunks where last_modified_time is 0.
    conv_meta: dict[str, tuple[str | None, str, str]] = {}
    for conv_id, _chunk_idx, mod_time, title, workspace, _user_body in rows:
        ts = ts_to_iso(mod_time)
        prev_ts, prev_title, prev_ws = conv_meta.get(conv_id, (None, "", ""))
        conv_meta[conv_id] = (
            ts or prev_ts,
            (title or "").strip() or prev_title,
            (workspace or "").strip() or prev_ws,
        )

    for conv_id, chunk_idx, mod_time, title, workspace, user_body in rows:
        meta_ts, meta_title, meta_ws = conv_meta.get(conv_id, (None, "", ""))
        ts = ts_to_iso(mod_time) or meta_ts
        if ts and not is_2026(ts):
            continue
        raw_text = (user_body or "").strip()
        if not raw_text:
            continue
        eff_title = (title or "").strip() or meta_title
        eff_ws = (workspace or "").strip() or meta_ws
        process_ingested_turn(
            source="antigravity",
            record_id=stable_id("antigravity", f"{conv_id}:{chunk_idx}"),
            raw_text=raw_text,
            timestamp=ts,
            src_counts=src_counts,
            records=records,
            title=eff_title,
            workspace=eff_ws,
        )

    stats["sources"]["antigravity"] = dict(src_counts)


def ingest_newmax(stats: dict[str, Any], records: list[dict[str, Any]]) -> dict[str, Any]:
    db_path = Path.home() / ".newmax" / "newmax.db"
    proxy_baseline: dict[str, Any] = {}
    if not db_path.exists():
        return proxy_baseline

    src_counts: collections.Counter[str] = collections.Counter()
    with tempfile.TemporaryDirectory() as td:
        copied = safe_sqlite_copy(db_path, td)
        conn = sqlite3.connect(str(copied))
        cur = conn.cursor()

        # Conversations + user messages
        rows = cur.execute(
            """
            SELECT m.id, m.conversation_id, m.content, m.timestamp,
                   c.title, c.source, c.is_private
            FROM messages m
            JOIN conversations c ON c.id = m.conversation_id
            WHERE m.role = 'user'
            """
        ).fetchall()

        # Proxy request logs baseline (strictly numeric/aggregate - no headers/bodies!)
        proxy_rows = cur.execute(
            """
            SELECT provider_name, model, input_tokens, output_tokens,
                   cache_read_tokens, cache_creation_tokens, total_cost_usd,
                   latency_ms, status_code, is_streaming
            FROM proxy_request_logs
            """
        ).fetchall()

        # Tool call logs baseline
        tool_rows = cur.execute(
            "SELECT tool_name, status, is_error FROM tool_call_logs"
        ).fetchall()
        conn.close()

    for msg_id, conv_id, content, ts_raw, title, conv_source, is_private in rows:
        ts = ts_to_iso(ts_raw)
        if ts and not is_2026(ts):
            continue
        raw_text = (content or "").strip()
        if not raw_text:
            continue
        process_ingested_turn(
            source="newmax",
            record_id=stable_id("newmax", f"{conv_id}:{msg_id}"),
            raw_text=raw_text,
            timestamp=ts,
            src_counts=src_counts,
            records=records,
            title=title or "",
            source_tag=str(conv_source or ""),
            is_private=bool(is_private),
        )

    stats["sources"]["newmax"] = dict(src_counts)

    # Aggregate proxy baseline
    total_reqs = len(proxy_rows)
    total_in = 0
    total_out = 0
    total_cache_read = 0
    total_cache_create = 0
    total_cost = 0.0
    error_reqs = 0
    latencies: list[int] = []
    by_model: collections.Counter[str] = collections.Counter()
    by_provider: collections.Counter[str] = collections.Counter()
    by_status: collections.Counter[str] = collections.Counter()

    for prov, model, inp, outp, cread, ccreate, cost, lat, status, _stream in proxy_rows:
        total_in += int(inp or 0)
        total_out += int(outp or 0)
        total_cache_read += int(cread or 0)
        total_cache_create += int(ccreate or 0)
        try:
            total_cost += float(cost or 0.0)
        except Exception:
            pass
        if lat is not None and int(lat) > 0:
            latencies.append(int(lat))
        code = int(status or 0)
        by_status[str(code)] += 1
        if code >= 400 or code == 0:
            error_reqs += 1
        by_model[str(model or "unknown")] += 1
        by_provider[str(prov or "unknown")] += 1

    latencies.sort()

    def pct(p: float) -> int:
        if not latencies:
            return 0
        idx = min(len(latencies) - 1, int(len(latencies) * p))
        return latencies[idx]

    denom_input = total_in + total_cache_read + total_cache_create
    cache_hit_ratio = round(total_cache_read / denom_input, 4) if denom_input > 0 else 0.0

    # Aggregate tool call baseline
    tool_total = len(tool_rows)
    tool_errors = 0
    failing_tools: collections.Counter[str] = collections.Counter()
    top_tools: collections.Counter[str] = collections.Counter()
    for tname, _tstatus, is_err in tool_rows:
        name = str(tname or "unknown")
        top_tools[name] += 1
        if int(is_err or 0):
            tool_errors += 1
            failing_tools[name] += 1

    proxy_baseline = {
        "source": "newmax.db (proxy_request_logs + tool_call_logs)",
        "generated_at": dt.datetime.now(dt.timezone(dt.timedelta(hours=8))).isoformat(),
        "total_requests": total_reqs,
        "error_requests": error_reqs,
        "error_rate": round(error_reqs / total_reqs, 4) if total_reqs else 0.0,
        "tokens": {
            "input_uncached": total_in,
            "cache_read": total_cache_read,
            "cache_creation": total_cache_create,
            "output": total_out,
            "prefix_cache_hit_ratio": cache_hit_ratio,
        },
        "total_cost_usd": round(total_cost, 4),
        "latency_ms": {
            "p50": pct(0.50),
            "p95": pct(0.95),
            "p99": pct(0.99),
        },
        "top_models": by_model.most_common(12),
        "top_providers": by_provider.most_common(8),
        "status_codes": dict(by_status.most_common(10)),
        "tool_calls": {
            "total": tool_total,
            "errors": tool_errors,
            "error_rate": round(tool_errors / tool_total, 4) if tool_total else 0.0,
            "top_tools": top_tools.most_common(12),
            "top_failing_tools": failing_tools.most_common(10),
        },
    }
    return proxy_baseline


def ingest_claude(stats: dict[str, Any], records: list[dict[str, Any]]) -> None:
    root = Path.home() / ".claude"
    if not root.exists():
        return
    src_counts: collections.Counter[str] = collections.Counter()

    # 1. history.jsonl (human CLI prompts)
    hist_path = root / "history.jsonl"
    if hist_path.exists():
        with open(hist_path, "r", encoding="utf-8", errors="replace") as fh:
            for idx, line in enumerate(fh):
                line = line.strip()
                if not line:
                    continue
                try:
                    obj = json.loads(line)
                except Exception:
                    continue
                raw_text = str(obj.get("display") or "").strip()
                if not raw_text:
                    continue
                ts = ts_to_iso(obj.get("timestamp"))
                if ts and not is_2026(ts):
                    continue
                project = str(obj.get("project") or "")
                process_ingested_turn(
                    source="claude_code",
                    record_id=stable_id("claude", f"hist:{obj.get('sessionId')}:{idx}"),
                    raw_text=raw_text,
                    timestamp=ts,
                    src_counts=src_counts,
                    records=records,
                    workspace=project,
                )

    # 2. Count daemon noise in projects/**/*.jsonl
    proj_files = glob.glob(str(root / "projects" / "**" / "*.jsonl"), recursive=True)
    daemon_files = 0
    for pf in proj_files:
        try:
            with open(pf, "r", encoding="utf-8", errors="replace") as fh:
                lines = [ln for ln in fh if ln.strip()]
            if not lines:
                continue
            sample = " ".join(lines[:4])
            if "[Request interrupted by user]" in sample and len(lines) <= 6:
                daemon_files += 1
                src_counts["signal:daemon_noise"] += 1
        except Exception:
            continue
    src_counts["proj_jsonl_total"] = len(proj_files)
    src_counts["daemon_interrupted_files"] = daemon_files
    stats["sources"]["claude_code"] = dict(src_counts)


def build_stratified_sample(records: list[dict[str, Any]], target: int = 100) -> list[dict[str, Any]]:
    rng = random.Random(20261228)
    buckets: dict[tuple[str, str], list[dict[str, Any]]] = collections.defaultdict(list)
    for rec in records:
        buckets[(rec["source"], rec["workflow_scene"])].append(rec)

    for items in buckets.values():
        rng.shuffle(items)

    sample: list[dict[str, Any]] = []
    # Round-robin across (source, scene) buckets for balanced coverage
    bucket_keys = sorted(buckets.keys())
    idx = 0
    while len(sample) < target:
        progressed = False
        for key in bucket_keys:
            if len(sample) >= target:
                break
            items = buckets[key]
            if idx < len(items):
                sample.append(items[idx])
                progressed = True
        if not progressed:
            break
        idx += 1
    return sample


def write_outputs(
    out_dir: Path,
    stats: dict[str, Any],
    records: list[dict[str, Any]],
    sample: list[dict[str, Any]],
    proxy_baseline: dict[str, Any],
) -> None:
    out_dir.mkdir(parents=True, exist_ok=True)

    with open(out_dir / "triage_dataset.jsonl", "w", encoding="utf-8") as fh:
        for r in records:
            fh.write(json.dumps(r, ensure_ascii=False) + "\n")

    with open(out_dir / "sample_100_review.jsonl", "w", encoding="utf-8") as fh:
        for r in sample:
            fh.write(json.dumps({**r, "human_label_scene": "", "human_label_tier": ""}, ensure_ascii=False) + "\n")

    with open(out_dir / "proxy_baseline.json", "w", encoding="utf-8") as fh:
        json.dump(proxy_baseline, fh, ensure_ascii=False, indent=2)

    scene_dist = collections.Counter(r["workflow_scene"] for r in records)
    tier_dist = collections.Counter(r["recommended_tier"] for r in records)
    class_dist = collections.Counter(r["classification"] for r in records)
    guard_dist = collections.Counter(g for r in records for g in r["guard_signals"])
    source_dist = collections.Counter(r["source"] for r in records)

    total = len(records)
    flash_ratio = round(tier_dist.get("flash_guided", 0) / total * 100, 1) if total else 0.0

    lines = [
        "# 2026 真实语料数据飞轮与验收基线报告（本地脱敏生成）",
        "",
        f"- 生成时间：`{dt.datetime.now(dt.timezone(dt.timedelta(hours=8))).isoformat()}`",
        f"- 可用研发 `human_turn` 样本总数：**{total}**（已物理排除全部 `secret_L3` 个人/高密级会话正文）",
        f"- 抽检集规模：`sample_100_review.jsonl`（**{len(sample)}** 条，按数据源 × 场景分层轮询）",
        "",
        "## 1. 数据源分布（已导出研发 `human_turn`）",
        "",
        "| 数据源 | 导出样本数 |",
        "| :--- | ---: |",
    ]
    for src, cnt in source_dist.most_common():
        lines.append(f"| `{src}` | {cnt} |")

    lines += [
        "",
        "## 2. L0/L2 原始信号与隔离汇总（含被拦截统计）",
        "",
        "| 数据源 | 关键统计 |",
        "| :--- | :--- |",
    ]
    for src, d in stats["sources"].items():
        summary = ", ".join(f"`{k}`={v}" for k, v in sorted(d.items()))
        lines.append(f"| `{src}` | {summary} |")

    lines += [
        "",
        "## 3. L3 规则基线分流分布",
        "",
        "### Workflow Scene",
        "| 场景 | 数量 | 占比 |",
        "| :--- | ---: | ---: |",
    ]
    for sc, cnt in scene_dist.most_common():
        pct = round(cnt / total * 100, 1) if total else 0.0
        lines.append(f"| `{sc}` | {cnt} | {pct}% |")

    lines += [
        "",
        "### Recommended Tier & Classification",
        "| 维度 | 分类 | 数量 |",
        "| :--- | :--- | ---: |",
    ]
    for k, v in tier_dist.most_common():
        lines.append(f"| `recommended_tier` | `{k}` | {v} |")
    for k, v in class_dist.most_common():
        lines.append(f"| `classification` | `{k}` | {v} |")

    lines += [
        "",
        f"- 初步估计可卸载至 `flash_guided` 比例：**{flash_ratio}%**",
        "",
        "### Runtime Guard 候选命中",
        "| 信号 | 命中条数 |",
        "| :--- | ---: |",
    ]
    for g, cnt in guard_dist.most_common():
        lines.append(f"| `{g}` | {cnt} |")

    if proxy_baseline:
        tk = proxy_baseline["tokens"]
        lat = proxy_baseline["latency_ms"]
        tc = proxy_baseline["tool_calls"]
        lines += [
            "",
            "## 4. `newmax.db` 2026 代理与工具调用基线（供 M1/M2 对照）",
            "",
            f"- 总请求数：**{proxy_baseline['total_requests']}**（错误率：`{proxy_baseline['error_rate']*100:.2f}%`）",
            f"- `Prefix Cache` 命中率：**`{tk['prefix_cache_hit_ratio']*100:.2f}%`**"
            f"（`input_uncached={tk['input_uncached']:,}`, `cache_read={tk['cache_read']:,}`, `cache_creation={tk['cache_creation']:,}`, `output={tk['output']:,}`）",
            f"- 延迟分位：P50 `{lat['p50']} ms` / P95 `{lat['p95']} ms` / P99 `{lat['p99']} ms`",
            f"- 工具调用总数：**{tc['total']}**（报错率：`{tc['error_rate']*100:.2f}%`，Top 报错：{tc['top_failing_tools'][:5]}）",
            f"- 累计记录成本：`${proxy_baseline['total_cost_usd']:.4f}`",
        ]

    zst_total = stats.get("codex_zst_total", 0)
    zst_parsed = stats.get("codex_zst_parsed", 0)
    zst_note = (
        f"> 注：Codex 归档 `.jsonl.zst` 共 {zst_total} 个，已全量解析 {zst_parsed} 个。"
        if zst_parsed >= zst_total
        else f"> 注：Codex 归档 `.jsonl.zst` 共 {zst_total} 个，本次实际解析 {zst_parsed} 个（安装 `zstandard` 后可自动补齐）。"
    )
    lines += ["", zst_note]

    with open(out_dir / "report.md", "w", encoding="utf-8") as fh:
        fh.write("\n".join(lines) + "\n")


def run_self_test() -> int:
    # 1. 100% synthetic secret scrubbing across all supported key formats
    #    (constructed dynamically so repository secret scanners stay clean)
    synthetic_secrets = {
        "openai_proj": "sk-" + "proj-" + ("A1b2C3d4" * 4),
        "anthropic": "sk-" + "ant-" + ("E5f6G7h8" * 4),
        "openrouter": "sk-" + "or-v1-" + ("J9k0L1m2" * 4),
        "generic_sk": "sk-" + ("N3p4Q5r6" * 3),
        "nvidia": "nv" + "api-" + ("S7t8U9v0" * 4),
        "gh_classic": "gh" + "p_" + ("x9Y8z7W6" * 5),
        "gh_fine": "github_" + "pat_" + ("K1l2M3n4" * 5),
        "aws_akia": "AK" + "IA" + ("1234ABCD" * 2),
        "gcp_aiza": "AI" + "za" + ("B1c2D3e4F5" * 3) + "G6h7I",
        "bearer": "Bearer " + ("eyJhbGciOiJIUzI1NiJ9.payload"),
        "kv_assign": "api_key='SuperSecretValue1234567890'",
    }
    for label, secret_val in synthetic_secrets.items():
        redacted_s, hit_count = redact_text(f"prefix {secret_val} suffix")
        assert secret_val not in redacted_s and "[GATEWAY_REDACTED_SECRET]" in redacted_s, f"Secret format {label} leaked!"
        assert hit_count >= 1, f"Expected secret hit for {label}, got {hit_count}"

    fake_ip = "172.31.226.24"
    ip_redacted, _ = redact_text(f"ssh root@{fake_ip}")
    assert fake_ip not in ip_redacted and "<PRIVATE_IP>" in ip_redacted, "Private IP leaked!"

    # 2. User path scrubbing across all 7 Windows / URI / MSYS / macOS / Linux formats
    path_cases = [
        r"C:\Users\alice\repo",
        r"C:\\Users\\alice\\repo",
        "C:/Users/alice/repo",
        "file:///C:/Users/alice/repo",
        "/c/Users/alice/repo",
        "/Users/alice/repo",
        "/home/alice/repo",
    ]
    for raw_path in path_cases:
        scrubbed, _ = redact_text(f"cwd={raw_path}/src/main.rs")
        assert "alice" not in scrubbed, f"Username leaked in path format {raw_path!r} -> {scrubbed!r}"
        assert "<USER_HOME>" in scrubbed, f"Missing <USER_HOME> placeholder for {raw_path!r} -> {scrubbed!r}"
    uri_scrubbed, _ = redact_text("open file:///C:/Users/alice/repo/README.md")
    assert "file:///<USER_HOME>/repo/README.md" in uri_scrubbed, f"Unexpected URI scrub output: {uri_scrubbed!r}"

    # 3. Full-text L0 privacy scan (no 1,500-char truncation bypass!)
    long_prefix = "这是一段普通的 Rust 异步流式网关调试上下文。" * 130  # > 2,500 chars
    assert len(long_prefix) > 2000
    assert classify_privacy(long_prefix + "\n请帮我做一次心理咨询与自我探索") == "secret_L3", (
        "secret_L3 marker past 2,000 chars bypassed classify_privacy!"
    )
    assert classify_privacy("帮我重构 Rust Axum 流式代理中间件") == "public_L1"

    # 4. Bare credential without 'token'/'secret' keyword elevates public_L1 -> internal_L2
    bare_key_prompt = f"请帮我测试这段请求为什么返回 401：{synthetic_secrets['openai_proj']}"
    assert classify_privacy(bare_key_prompt) == "internal_L2", (
        "Bare sk-proj-... without keyword failed to elevate public_L1 -> internal_L2!"
    )
    assert classify_privacy("普通代码问题", secret_hits=1) == "internal_L2"

    test_counts: collections.Counter[str] = collections.Counter()
    test_records: list[dict[str, Any]] = []
    process_ingested_turn(
        source="codex",
        record_id="codex_selftest",
        raw_text=bare_key_prompt,
        timestamp="2026-06-01T12:00:00+08:00",
        src_counts=test_counts,
        records=test_records,
    )
    assert len(test_records) == 1
    assert test_records[0]["classification"] == "internal_L2"
    assert test_records[0]["recommended_tier"] == "private_elastic"
    assert "secret_hit" in test_records[0]["guard_signals"]
    assert synthetic_secrets["openai_proj"] not in test_records[0]["text_excerpt"]

    # 5. Optional configs/flywheel.local.json custom regex extension
    with tempfile.TemporaryDirectory() as td:
        cfg_file = Path(td) / "flywheel.local.json"
        cfg_file.write_text(
            json.dumps(
                {
                    "personal_exclusion_patterns": [r"custom-private-diary-\d+"],
                    "automation_patterns": [r"custom-nightly-bot"],
                },
                ensure_ascii=False,
            ),
            encoding="utf-8",
        )
        custom_personal_re, custom_auto_re = load_flywheel_regexes(cfg_file)
        assert classify_privacy("note custom-private-diary-42", personal_re=custom_personal_re) == "secret_L3"
        assert classify_signal("run custom-nightly-bot report", automation_re=custom_auto_re) == "automation_cron"

    # 6. Noise separation & L3 triage checks
    assert classify_signal("[Request interrupted by user]") == "daemon_noise"
    assert classify_signal('<codex_internal_context source="goal">continue</codex_internal_context>') == "automation_cron"
    assert classify_signal("帮我审查这个 diff 有没有越权问题") == "human_turn"

    t_rev = triage_turn("帮我审查这个 PR 的符号定义有没有先出符号后给定义")
    assert t_rev["workflow_scene"] == "review" and t_rev["harness_lock"] == "lock_file_edit"
    t_tut = triage_turn("/eli5 解释一下 Prefix Cache 为什么需要静态前缀桶")
    assert t_tut["workflow_scene"] == "tutor" and t_tut["harness_lock"] == "lock_file_edit"
    t_ref = triage_turn("帮我重构网关的 tool_output_folder 模块并补齐 TDD 单测")
    assert t_ref["workflow_scene"] == "refactor" and t_ref["harness_lock"] == "allow_scoped_write"

    print("SELF-TEST PASSED: L0 redaction (keys + 7 path formats), full-text L0 privacy, L2 noise, and L3 triage OK.")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Build local read-only Gateway flywheel dataset and baseline report.")
    parser.add_argument("--self-test", action="store_true", help="Run synthetic unit self-tests without reading user data.")
    parser.add_argument("--out-dir", default="data/flywheel", help="Output directory (default: data/flywheel, gitignored).")
    parser.add_argument("--sample-size", type=int, default=100, help="Stratified calibration sample size.")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    out_dir = Path(args.out_dir)
    stats: dict[str, Any] = {"sources": {}}
    records: list[dict[str, Any]] = []

    ingest_codex(stats, records)
    ingest_antigravity(stats, records)
    proxy_baseline = ingest_newmax(stats, records)
    ingest_claude(stats, records)

    # Deduplicate by id
    seen: set[str] = set()
    deduped: list[dict[str, Any]] = []
    for r in records:
        if r["id"] not in seen:
            seen.add(r["id"])
            deduped.append(r)

    sample = build_stratified_sample(deduped, target=args.sample_size)
    write_outputs(out_dir, stats, deduped, sample, proxy_baseline)
    print(f"DONE: exported {len(deduped)} redacted human_turn records and {len(sample)} stratified samples to {out_dir}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
