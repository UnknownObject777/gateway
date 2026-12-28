# 验收规范与真实语料数据飞轮（Acceptance & Flywheel Spec）

本规范将 [architecture-blueprint.md](../architecture/architecture-blueprint.md) §7 的四维宏观指标与 `Agentic-Gateway-Bench`（实验 A/B/C）落地为可执行的 **L0–L4 分层验收门禁**，并接入本机 2026 年度真实 Agent 会话语料作为 **Shadow Replay / 数据飞轮（Flywheel）** 的原始底座。

---

## 1. 数据源与原始资产范围（严格只读）

所有原始数据源仅通过**只读快照**访问（SQLite 数据库连同 `-wal`/`-shm` 复制至临时目录后查询；忽略所有 Cookie / OAuth / Key / `.env` / 请求头凭证）。

| 数据源 | 本地位置（只读） | 核心抽取字段 | 对飞轮与验收的价值 |
| :--- | :--- | :--- | :--- |
| **Codex CLI / App** | `~/.codex/`（`sessions/**/*.jsonl`、`archived_sessions/`、`history.jsonl`） | `session_meta`、`response_item` 人工 prompt、工具调用、自动化/子代理标记 | 工程与实验主力；验证前缀缓存、长日志折叠、子代理隔离与 `automation_cron` 降噪 |
| **Antigravity** | `~/.gemini/antigravity/conversation_summaries.db`（`conversation_summaries`、`conversations_fts`） | `title`、`workspace`、`user_body`、`step_count`、`last_modified_time` | 论文写作、符号审计、去 AI 味场景分流样本 |
| **Newmax** | `~/.newmax/newmax.db`（`conversations`、`messages`、`proxy_request_logs`、`tool_call_logs`） | 人工/定时会话消息、真实 Token/Cache/延迟/成本日志、工具报错日志 | **现成 2026 代理性能基线** + 高密级个人会话隔离测试样本（`Classification Sluice`） |
| **Claude Code** | `~/.claude/`（`history.jsonl`、`projects/**/*.jsonl`） | `display`、`project`、`timestamp`、守护进程单轮空心跳 | 噪声过滤压测 + `/teach`、`orca`/`open-design`、`PEPSY` 多场景样本 |

> **落盘边界铁律**：全部由脚本生成的脱敏切片、抽检集、基线统计 JSON 与飞轮报告统一写入 **`data/flywheel/`**（已由 `.gitignore` 的 `/data/` 全量忽略），**严禁任何原始或派生语料提交至 Git 仓库**。

---

## 2. 四层验收门禁（L0–L4）

### L0：隐私与零泄露硬门禁（一票否决）
1. **只读源库**：脚本绝不写入 `~/.codex`、`~/.gemini`、`~/.newmax`、`~/.claude`。
2. **个人/高密级隔离（`secret_L3` / `excluded_personal`）**：涉及心理咨询/自我探索、情感/八字、第三方私人信息、助教学生作业明细等非研发会话，仅在本地统计汇总条数，**严禁导出正文至分流回放池或抽检集**。
3. **强制脱敏擦除**：导出至 `data/flywheel/` 的每条文本均须经过凭证正则擦除（替换为 `[GATEWAY_REDACTED_SECRET]`）与本机用户路径/IP 脱敏（替换为 `<USER_HOME>` / `<PRIVATE_IP>`）。自检用例注入合成密钥时，擦除率必须达到 **100%**。

### L1：日常研发交付门禁（每个 Issue / PR）
- 按 [workflow.md](../agents/workflow.md) 执行：`scripts/check` 退出码为 `0`、双轴 `code-review` 零残留、真实浏览器 E2E 验收并在 Issue 评论中附 `https://` 截图后方可受控关单。

### L2：语料降噪与基线指标（M0 离线基线 / M1 前置）
运行离线飞轮管线 [`scripts/flywheel_ingest.py`](../../scripts/flywheel_ingest.py)：
- **信号分类**：将全部记录分离为 `human_turn`、`subagent_turn`、`automation_cron`、`daemon_noise` 四类（覆盖 Codex 轮询/子代理、Claude 6h 空心跳、Newmax 定时任务）。
- **通过指标**：
  - 合成密钥擦除率 **100%**；
  - 原始语料 Git 追踪数 **0**；
  - `automation_cron` / `daemon_noise` 与 `human_turn` 可复现分离（人工抽检误分率 **≤ 2%**）；
  - 输出真实 `proxy_request_logs` 与 `tool_call_logs` 基线统计（`Prefix Cache` 命中率、状态码错误率、高频报错工具 Top-N、延迟分位数 P50/P95/P99）。

### L3：Gateway 分流回放验收（M1 / M2 核心）
将 `data/flywheel/triage_dataset.jsonl` 经由 Gateway 路由层执行 Shadow Replay，并与分层抽检集 `data/flywheel/sample_100_review.jsonl`（100 条）对比：
- **Triage Schema（每条输出必填）**：
  - `signal_type`: `human_turn | subagent_turn | automation_cron | daemon_noise`
  - `classification`: `public_L1 | internal_L2 | secret_L3`
  - `workflow_scene`: `ask | tutor | refactor | review | migration`
  - `harness_lock`: `lock_file_edit | allow_scoped_write`
  - `recommended_tier`: `flagship_minimal | flash_guided | private_elastic`
  - `guard_signals`: `["foldable_log" | "thrashing_or_pushback" | "secret_hit" | "skill_candidate"]`
- **通过指标**：
  - 结构化输出成功率 **100%**（超时触发 `Fail-Open` 必须可观测）；
  - `workflow_scene` 与 `recommended_tier` 人机一致率：**M1 ≥ 80%**，**M2 ≥ 90%**；
  - 输出量化收益报告：可被 `Tool Output Folding` 折叠的超长样本占比、可从旗舰卸载至 `flash_guided` 的占比、以及相对于 L2 基线的 `Prefix Cache` 命中率变化。

### L4：基准对照与控制台视觉验收（M2 / M3）
- 从 L3 的黄金切片中抽取 3 组对照集接入 `Agentic-Gateway-Bench`：
  - **实验 A（外骨骼增益）**：低价 Flash 裸跑 vs 开启 SOP + 虚拟工具宏降级 + DICL；
  - **实验 B（混沌抗压）**：含 `429` 限流、畸形 SSE 帧与 `thrashing_or_pushback` 轨迹的自动破局与人工救火率（HIR）；
  - **实验 C（密级治理）**：高密级与含密钥切片对 `untrusted_relay` 的拦截准确率 **100%**。
- 分流报告与人工复核界面通过 `@gateway/ui` 本地控制台渲染并完成浏览器 E2E 截图验收。

---

## 3. 飞轮运行方式（本地一键构建）

```powershell
# 运行只读摄取、L0 脱敏隔离、L2 降噪、L3 规则基线分流与代理日志基线统计
python scripts/flywheel_ingest.py

# 运行内置脱敏与分类器自检（不读取真实用户目录）
python scripts/flywheel_ingest.py --self-test
```

产物目录 `data/flywheel/`（全量 gitignored）：
- `triage_dataset.jsonl`：脱敏后的研发向分流训练集/回放集
- `sample_100_review.jsonl`：按数据源与场景分层抽样的 100 条人工校准集
- `proxy_baseline.json`：来自 `newmax.db` 的 2026 代理请求与工具调用基线统计
- `report.md`：聚合统计报表（不含原始私人对话正文）

后续演进：当 M1 微内核（`plane_proxy`）与 M2 编译器（`compiler`）就绪后，直接将 `triage_dataset.jsonl` 与 `sample_100_review.jsonl` 作为 **Shadow Replay** 输入，对比“规则基线 vs Gateway 真路由”的准确率、缓存命中率与成本下降幅度。
