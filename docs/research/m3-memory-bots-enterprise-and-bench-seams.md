# Milestone 3 前置接缝调研：混合向量记忆水闸、常驻拾荒 Bot、企业 Casbin/可逆脱敏与基准评测套件

- **调研日期**：2026-12-30
- **关联规范与决策**：[`CODING_STANDARDS.md`](../../CODING_STANDARDS.md)、[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)、[ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)
- **前序调研**：[`nvidia-nim-and-stream-ir.md`](./nvidia-nim-and-stream-ir.md)、[`m2-compiler-kanban-and-ui-seams.md`](./m2-compiler-kanban-and-ui-seams.md)

---

## 1. 纯 Rust 跨平台工具链与 `unsafe_code = "forbid"` 约束审计

核查根工作区 `Cargo.toml`（`L58-60`）与 `.github/workflows/ci.yml`（`L58-60`）：
1. **全局禁止 `unsafe`**：工作区级 `[workspace.lints.rust]` 声明 `unsafe_code = "forbid"`。任何需要调用 `rusqlite::Connection::load_extension` 加载外部动态库（`.dll` / `.so`）或内联 C FFI 指针桥接的方案均直接违反安全契约。
2. **Linux CI 无 OpenSSL 系统头文件**：`ci.yml` 与 `cd.yml` 在 `ubuntu-latest` 仅安装 `pkg-config` 与 `libdbus-1-dev`（供 `keyring` Secret Service 使用），未耦合 `libssl-dev` 或 `protobuf-compiler`（`protoc`）。现有网络栈全部基于纯 Rust `rustls-tls`。
3. **`libsqlite3-sys` 内置 `FTS5` 实证**：核查 `Cargo.lock` 锁定的 `rusqlite 0.32.1`（底层 `libsqlite3-sys 0.30.1`），其 `build.rs:L129` 默认编译标志已包含 `-DSQLITE_ENABLE_FTS5`，无需额外 C 扩展即可在 Windows MSVC 与 Linux 下原生使用 `CREATE VIRTUAL TABLE ... USING fts5(...)` 与 `bm25()` 排序。
4. **候选企业依赖纯 Rust 核验**：
   - **`casbin = "3.0.0"`**：纯 Rust Apache Casbin 实现（默认 `runtime-tokio`），原生支持 RBAC/ABAC 模型与策略适配器，零 OpenSSL 依赖。
   - **`tokio-postgres = "0.7.19"`**：纯 Rust 原生异步 PostgreSQL 驱动；配合 `deploy/docker-compose.dev.yml` 中的 `pgvector/pgvector:pg16`（`deploy/init-pgvector.sql` 已自动执行 `CREATE EXTENSION IF NOT EXISTS vector;`），可通过标准参数化文本转型 `$1::text::vector` 与 `<=>` 余弦距离算子执行向量检索，无需引入额外 C 绑定。
   - **`redis = { version = "1.8.6", default-features = false, features = ["tokio-comp"] }`**：纯 Rust 异步 Tokio 连接驱动，支撑企业级跨实例 `Blackboard` 缓存失效与分布式配额原子累加。
   - **`jsonwebtoken = { version = "12.0.0", default-features = false, features = ["rust_crypto", "use_pem"] }`**：选用 `rust_crypto` 纯 Rust 密码学后端替代 `aws-lc-rs`/OpenSSL，避免跨平台 CMake/NASM 构建摩擦。
   - **OTLP/HTTP JSON 追踪导出**：`deploy/docker-compose.dev.yml`（`L38-47`）已部署 `jaegertracing/all-in-one:1.62.0` 并开启 `COLLECTOR_OTLP_ENABLED: "true"` 及 `127.0.0.1:4318:4318`（OTLP HTTP 接收端）。直接复用工作区 `reqwest`（`rustls-tls`）+ 有界异步通道向 `/v1/traces` 批量投递标准 OTLP/HTTP JSON `ExportTraceServiceRequest`，避免引入重型 `tonic`/`prost`/`protoc` gRPC 编译链。

---

## 2. 双层记忆、并行 `Blackboard` 与 `Classification Sluice` 接缝

核查 `crates/gw-compiler/src/compiler.rs`（`L20-188`）与 `crates/gw-proxy/src/completions/pipeline.rs`（`L115-178`）：

1. **Prefix Cache 零破坏尾部注入接缝**：
   - `AdaptiveCompiler::compile` 将所有动态上下文统一聚合至最新一条 `role == "user"` 消息尾部的单一 `<system-reminder>...</system-reminder>` 块中，保持前导静态 `system` 提示词与虚拟工具 JSON Schema 字节级恒定。
   - M3 只需在 `CompileInput` 中扩展可选动态注入切片（如 `memory_reminders: &'a [String]` 或合并入尾部提醒节），即可在不改变任何 `(ActiveTier, WorkflowScene, TargetShell, exposed_virtual_tools)` 静态前缀字节的前提下：
     - 在 **`FlashGuided`** 档位下自动检索 Top-K（默认 `3` 条）避坑记忆 `Pitfall`、DICL 正负对照范例 `DiclExemplar`（`Tutor` 场景下额外纳入 `TutorProfile`）以及同批次非自身 `X-Worktree-Id` 的活跃 `Blackboard` 契约广播并追加至 `<system-reminder>`；
     - 在 **`FlagshipMinimal`** 档位下保持最小干预：仅在 `Tutor` 场景下自动注入 `TutorProfile` 并注入同批次非自身活跃 `Blackboard` 广播，`Pitfall` 与 `DiclExemplar` 留给旗舰模型按需调用 `ControlPlane` 挂载的 `memory_search` MCP 工具拉取。
2. **`Classification Sluice` 双重水位硬约束**：
   - 根据 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §4，任何记忆或 DICL 样本的检索与注入必须**同时**满足：
     $$\text{artifact\_classification} \le \text{project\_classification} \quad \land \quad \text{artifact\_classification} \le \text{track\_trust\_level}$$
   - 注意多轨道故障切换（Failover）边界：`crates/gw-proxy/src/completions/pipeline.rs:L134` 在 `for target in targets` 循环内按候选轨道逐次调用 `compile_attempt_body`。因此记忆与 DICL 检索过滤必须在**当前候选 `target.track.trust_level` 确定之后**按该轨道的信任等级执行！若主轨道（如 `intranet_private`）故障切换至次级轨道（如 `verified_3rd`），次级尝试重新编译请求体时会自动滤除 `secret_L3` 记忆，杜绝故障切换瞬间的跨级记忆泄漏。
3. **存储后端抽象（`MemoryBackend` Seam）**：
   - 定义统一特质 `MemoryBackend`，同时提供本地 `SqliteMemoryStore`（`FTS5` BM25 + L2 归一化 `f32` 小端 BLOB 余弦重排 RRF 融合，遵循 `PRAGMA busy_timeout = 5000;` 先于 `WAL` 及 `TransactionBehavior::Immediate`）与企业级 `PostgresRedisMemoryStore`（`pgvector` `<=>` + `tsvector` + `Redis` 缓存/广播键），满足“至少存在两个具体适配器时提取 Seam”的设计准则。

---

## 3. 常驻 `Scavenger Bot` 事件旁路、退避调度与人工确认门禁接缝

核查 `crates/gw-proxy/src/completions/{pipeline,upstream}.rs`、`crates/gw-proxy/src/sse/normalizer.rs` 与 `web/packages/ui/src/agentic/ProposalApprovalCard.svelte`：

1. **零热路径阻塞事件抽头（Non-Blocking Ring/Channel Tap）**：
   - 代理转发热路径（入站请求镜像、Stage 2 `Spot Escalation` 破局成功、`ToolLoweringError` 校验拒绝、看板进入 `Done` 或 `AI Review` 打回、SSE 完结遥测）通过 `BotEventBus::publish_non_blocking`（底层有界 `mpsc::Sender::try_send` + 原子丢包计数 `dropped_events`）旁路投递事件，耗时恒为亚微秒级内存拷贝。
2. **前台活跃度感知与 `Scavenger Policy` 退避**：
   - 在 `handle_chat_completions` 与 `StreamRunner` 生命周期上挂载无锁 `ForegroundActivityTracker`（RAII 守卫维护 `inflight_requests: AtomicUsize` 与 `last_active_ms: AtomicU64`）。
   - 后台 5 类 `Scavenger Bot`（`FlywheelEvalBot`、`SreFinOpsBot`、`SkillSmithBot`、`SecOpsAuditorBot`、`MemoryGardenerBot`）调度前必须通过 `can_scavenge(now_ms)` 检查：只要 `inflight_requests > 0` 或距最近一次前台请求不足静默窗口（默认 `2,000 ms`），立即退避让出本地 CPU、SQLite 写锁与上游配额。
3. **提案审批闭环（`gw bot` CLI + `@gateway/ui` `ProposalApprovalCard`）**：
   - `@gateway/ui` 已在 `web/packages/ui/src/agentic/ProposalApprovalCard.svelte` 与 `src/types.ts`（`ProposalItem`：`id`、`title`、`summary`、`category`、`classification`、`diff`、`status`）预留好净室展示原语！
   - 后端持久化 `bot_proposals` / `bot_runs` 表并按 [`scavenger-bots-and-flywheel.md`](../architecture/scavenger-bots-and-flywheel.md) §3 暴露统一环回 REST（含 `POST /api/bots/run` 与四分类审批落地）及 CLI 子命令 `gw bot list|inspect|approve|reject|run`，即可实现终端与 Web 控制台同构的人工确认生效闭环。

---

## 4. `Casbin` 五元组矩阵、流式 `Reversible Pseudonymization` 与执行序不变式

核查 `crates/gw-proxy/src/sse/normalizer.rs` 与 `crates/gw-vault/src/redactor.rs`：

1. **流式可逆脱敏与 `Tool Lowering` / `SecretRedactor` 的严格先后顺序**：
   - **出站（Gateway → Upstream）**：
     1. 先完成 `Tool Output Folding`、`AdaptiveCompiler` 编译与密级过滤后的记忆尾部注入；
     2. **先对动态消息执行 `SecretRedactor::redact`**，抹除托管真实凭证，确保 `PseudonymSession` 绝不捕获真实密钥作为可还原条目；
     3. 若目标请求开启 `Reversible Pseudonymization`，**排除**前导静态 `system` 提示词与 `tools` JSON Schema 声明，仅对动态 `messages` 中的单行非控制字符敏感业务标识符（内部域名、库表名、私有符号）按首次出现顺序确定性映射为等语法占位符（如 `gw_dom_0001.example`、`gw_ident_0001`）写入会话映射表 `PseudonymSession`，从而保持多轮对话 Prefix Cache 字节级恒定。
   - **入站（Upstream → Thin Harness，流式 SSE 与 `stream: false` 非流式完全同构）**：
     1. 先执行 `SecretRedactor` / `StreamingRedactor` 抹除意外回显的托管真实密钥（`[GATEWAY_REDACTED_SECRET]`）；
     2. **紧接着在 `VirtualToolAccumulator` / `Tool Lowering` 之前执行 `StreamingPseudonymRestorer` / `PseudonymSession::restore`**：利用与 `StreamingRedactor` 同构的 `max_placeholder_len - 1` 有界 UTF-8 字符边界回留窗口，将 `content`、`reasoning_content` 及 `tool_calls[*].function.arguments` 分片中的占位符实时无损还原为真实业务标识符；在 JSON 编码的 `function.arguments` 内还原时对 `"`、`\` 与控制字符做 JSON 字符串安全转义，并在工具槽位轮换或流结束（`finish_reason` / `[DONE]`）时显式 `finish()` 冲刷回留窗口至 `VirtualToolAccumulator`；
     3. 随后执行 `Tool Lowering` Fail-Closed 参数白名单校验与 `bash`/`pwsh` 单引号安全转义；
     4. 最后执行纵深防御后置 `SecretRedactor` 复检。**若顺序颠倒（先转义降维再还原）**，一则还原后的真实标识符若含特殊字符可能破坏 JSON 或绕过 `Tool Lowering` 预转义拒止检查（安全漏洞！），二则虚拟工具累加器按槽位截留时可能遗留回留窗口尾部字节。
2. **`Casbin` 五元组 `egress_mode` 与可逆脱敏的边界协同（[`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §4）**：
   - 默认 **Classification Sluice** 严格禁止 `internal_L2` / `secret_L3` 以 `"direct"` 模式路由至 `untrusted_relay`。
   - `Casbin` 采用五元组 `(sub_role, proj_class, workflow_scene, target_trust, egress_mode)`（其中 `workflow_scene` 严格归一化为五大规范 `WorkflowScene`）：仅当 `ReversiblePseudonymizer` 处于激活并实际作用于出站请求（`egress_mode == "pseudonymized"`）且 `Casbin` 策略表显式存在对应 `"pseudonymized"` 允许规则时，才放行脱敏后的主请求发往较低信任轨道；**即便在此模式下，记忆检索水闸 `SluiceWatermark` 仍严格按目标轨道的原始 `track.trust_level` 过滤，绝不将高密级长期记忆资产注入低信任轨道**。
