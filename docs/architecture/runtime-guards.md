# 运行期护栏契约（`runtime-guards`）

本契约定义 `gw-guards`（领域概念：**Tool Output Folding** 与 **Spot Escalation**）的公开接口接缝、SQLite `archived_logs` 持久化模式、超长工具输出折叠摘要格式、有界分页检视边界，以及基于有界 LRU 的鬼打墙检测与三阶段跃迁状态机。

- **决策依据**：[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **前序调研**：[`docs/research/m2-compiler-kanban-and-ui-seams.md`](../research/m2-compiler-kanban-and-ui-seams.md)
- **当前代码锚点**：[`crates/gw-guards/src/lib.rs`](../../crates/gw-guards/src/lib.rs)

---

## 1. 模块边界与公开接缝（Public Seams）

`crates/gw-guards` 采用深模块设计，将 SQLite 事务、行截断与错误指纹归一化隐藏在私有子模块中，根入口仅导出以下契约表面：

| 公开符号 | 职责与不变式 |
| :--- | :--- |
| `LogArchiveStore` | 同步 `rusqlite` 归档存储（异步 Axum / MCP Handler 必须通过 `tokio::task::spawn_blocking` 调用，严禁跨 `.await` 持有锁）。 |
| `FoldingPolicy` | 折叠与保留配额策略（默认：`fold_max_lines = 200`、`fold_max_bytes = 16_384`、`max_archived_blobs = 500`、`max_archived_bytes = 67_108_864`）。 |
| `FoldedMessageStats` | 单次 `fold_oversized_tool_messages` 处理的计数与归档 `blob_ids` 汇总。 |
| `ArchivedLogPage` | `LogArchiveStore::inspect_log` 返回的分页窗口与全量元数据（`total_lines`、`total_bytes`、`lines`）。 |
| `fold_oversized_tool_messages` | 原地扫描并折叠入站 `role == "tool"` 超长消息的纯函数入口。 |
| `ThrashingTracker` | 默认容量 `512` 的有界 LRU 轨迹鬼打墙检测器。 |
| `ThrashingVerdict` | 单次检测输出（当前 `EscalationStage`、连续同类失败次数、`<system-reminder>` 提示、`spot_escalate_single_turn`、`suspend_thrashing`、`halt_message`、`auto_block_reason`、`deduplicated_retry`）。 |
| `EscalationStage` | `None` \| `Stage1Reflection` \| `Stage2SpotEscalation` \| `Stage3SuspendThrashing`。 |
| `GuardError` | 统一护栏错误枚举（`Io`、`Storage`、`NotFound`、`InvalidRange`、`InvalidPolicy`）。 |

---

## 2. `Tool Output Folding` 与 `archived_logs` 存储契约

### 2.1 SQLite 初始化顺序与 DDL

`LogArchiveStore` 与 `TelemetrySink` / `KanbanStore` 共享同一 WAL SQLite 数据库（默认 `./data/gateway.db`）。连接初始化必须严格**先设置忙等待超时，再开启 WAL**：

```sql
PRAGMA busy_timeout = 5000;
PRAGMA journal_mode = WAL;

CREATE TABLE IF NOT EXISTS archived_logs (
    blob_id         TEXT PRIMARY KEY,
    workflow_run_id TEXT,
    created_at_ms   INTEGER NOT NULL,
    total_lines     INTEGER NOT NULL,
    total_bytes     INTEGER NOT NULL,
    content         TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_archived_logs_created_at
    ON archived_logs (created_at_ms ASC);
```

### 2.2 脱敏、有界保留与安全截断不变式

1. **先脱敏后落盘**：任何超长工具输出在写入 `archived_logs` 之前必须先经过 `SecretRedactor::redact` 擦除敏感凭证；`inspect_log` 读取行切片时再次执行 `SecretRedactor::redact` 作为纵深防御。
2. **双形态兼容与幂等跳过**：`fold_oversized_tool_messages` 仅检查 `role == "tool"` 的消息，支持 JSON 字符串 `content` 与 OpenAI 文本分片数组 `[{"type": "text", "text": "..."}]`（保留非文本分片），并跳过已以 `[GATEWAY_FOLDED_LOG blob_id=` 开头的消息。
3. **触发阈值与有界保留**：当 `lines > fold_max_lines` 或 `bytes > fold_max_bytes` 时生成 `blob_<uuid_v4_simple>` 并在 `TransactionBehavior::Immediate` 事务内写入；随后按 `created_at_ms ASC, rowid ASC` 淘汰最旧记录，直至满足 `COUNT(*) <= max_archived_blobs` 且 `SUM(total_bytes) <= max_archived_bytes`（不淘汰本次新写入记录）。
4. **单行截断安全**：摘要中每条摘录行按 UTF-8 字符边界安全截断至 `<= 512` 字符，确保单行 `20 KiB` 巨型输出仍被折叠为紧凑摘要。
5. **标准折叠摘要格式**：
   ```text
   [GATEWAY_FOLDED_LOG blob_id=<id> total_lines=<L> total_bytes=<B>]
   --- HEAD (lines 1..=15) ---
   ...
   --- EXTRACTED ERRORS/WARNINGS ---
   L<n>: ... (最多 40 行)
   --- TAIL (lines <tail_start>..=<L>) ---
   ...
   Use inspect_archived_log(blob_id="<id>", start_line=1, end_line=200) or GET /api/blobs/<id>?start_line=1&end_line=200.
   ```
6. **有界分页检视（`inspect_log`）**：严格校验 `1 <= start_line <= end_line` 且 `end_line - start_line < 400`（单页最多 400 行），越界返回 `GuardError::InvalidRange`，缺失返回 `GuardError::NotFound`。

---

## 3. 轨迹鬼打墙检测与 3 阶段 `Spot Escalation` 状态机

1. **显式键隔离与有界 LRU**：`ThrashingTracker` 仅接受显式非空 `workflow_run_id`（来自 `X-Workflow-Run-Id` 或已校验的 `CardLeaseContext.card_id`）作为 LRU（默认容量 `512`）状态键；缺失时直接跳过有状态计数并返回 `EscalationStage::None`，严禁共享全局 `"default"` 桶。
2. **HTTP 重试去重**：基于消息总长度、尾部连续 `role == "tool"` 数量、各 `tool_call_id` 与载荷双哈希构建调用签名；完全相同的重试请求直接复用上次判决并标记 `deduplicated_retry = true`，不重复递增失败计数。
3. **错误识别与指纹归一化**：
   - 识别结构化 `isError` / `is_error`、`error`、`failed`（排除 `0 failed` / `0 error` / `no error` 等成功输出）、`panicked`、`traceback`、`exception`、`fatal`、`GATEWAY_LOCK_DENIED` 及非零 `exit code` / `exit status`；
   - 归一化时剥离 ISO 时间戳、十六进制地址（`0x...`）、随机 `blob_*` ID、行号列号等易变数字，并折叠空白；
   - 正常无错结果立即重置 `consecutive_similar_failures = 0` 与 `last_fingerprint = None`。
4. **3 阶段状态跃迁**：

| 连续同类失败次数 | `EscalationStage` | 网关行为 |
| :--- | :--- | :--- |
| `0` 或 `1` | `None` | 正常透传路由。 |
| `2` | `Stage1Reflection` | 注入 `[Spot Escalation Stage 1]` `<system-reminder>` 结构化反思提示。 |
| `3` | `Stage2SpotEscalation` | 设置 `spot_escalate_single_turn = true` 并注入 `[Spot Escalation Stage 2]` 诊断提示；调用 `consume_spot_escalation` 后确保仅当前单轮升档至 `FlagshipMinimal`。 |
| `>= 4` | `Stage3SuspendThrashing` | 设置 `suspend_thrashing = true` 与确定性 `halt_message` / `auto_block_reason`，驱动 Compute Plane 下发 `X-Harness-Policy: suspend_thrashing` 短路停机并在持租约时自动阻塞看板卡片。 |

<!-- code-anchor: crates/gw-guards/src/lib.rs -->
