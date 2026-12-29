# Agentic Gateway + Thin Harness 协同系统架构与开发规范

## 1. 项目愿景与核心路线

本项目旨在构建下一代 **状态感知型智能网关（Harness-Aware Agentic Gateway）**，打通 **ADE（多任务空间编排） → Harness（本地物理沙箱执行） → Gateway（全局模型、工具、记忆与安全治理）** 的三层解耦架构。

### 1.1 Open-Core 单内核双形态策略
底层共用同一套高并发异步流式数据面（统一采用 **Rust** 编写，避免纯 Python 在高并发 SSE 长连接下的运行时开销，参见 [`ADR-0004`](../adr/0004-rust-axum-microkernel.md)），通过配置开关与存储驱动分化出两种交付形态：
* **个人极客版（开源获客与高频打磨）**：单二进制零配置启动，内嵌 `SQLite`（含 `FTS5` + 纯 Rust L2 归一化余弦混合重排，见 [`ADR-0006`](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)）与操作系统原生钥匙串（Keychain / DPAPI / Secret Service），主打省额度、防断流、跨 CLI 记忆共享与多模态弹性接入。
* **小团队 / 企业治理版（合规与商业扩展）**：无状态水平扩展集群，对接 `PostgreSQL (pgvector)` + `Redis` + `Vault/KMS` + `OIDC/SSO` + `OpenTelemetry`，内嵌 `Casbin`（RBAC/ABAC）实现 **“项目密级 × 人员分工 × 工作流场景”** 的三维路由与 Token 配额矩阵。

---

## 2. 全局三层拓扑与“网关双平面”解耦

为了同时兼容“原生登录消费个人订阅的官方 CLI（不反代推理流量，规避账号封禁风险）”与“走网关调度的本地轻量 Harness”，系统采用如下解耦拓扑：

1. **顶层：ADE 空间编排层（如接入开源 Orca / Emdash 或自定义调度器）**
   * 负责需求拆解、`git worktree` 物理隔离、端口分配以及按任务特性拉起本地 Harness 进程。
   * 通过启动环境变量动态注入网关端点与编码了任务上下文（`worktree_id`、场景、优先级）的临时会话令牌，充当人类注意力防火墙（未通过本地单测与网关异构审查前不弹窗打扰）。
2. **中层：本地 Harness 执行层（复用 `DeepSeek Harness (dsh)` + 官方原版 CLI）**
   * **官方原版 CLI（Codex CLI / Gemini CLI / Claude Code）**：保留官方原生订阅登录态直连厂商推理接口，处理前台核心架构攻坚；仅挂载本地 Gateway 暴露的 `MCP Server` 以共享记忆、Skills 与 OCR。
   * **`dsh`（基于 Cordis 微内核裁剪）**：作为高并发自动化主力，卸载客户端侧冗余认知插件（如本地历史压缩、多模态桥接、散落远程 MCP），保留 **受控防卡死 PTY/Bash、原子文件编辑、LSP 实时语法诊断、本地安全沙箱与 Git 快照**，并安装极薄伴侣插件 `dsh-plugin-gateway-bridge`。
3. **底层：Gateway 双平面核心**
   * **资产与控制平面（暴露为本地/内网标准 `MCP Server`）**：统一托管长期记忆、ADE 并行黑板、`SKILL.md` 动态下发（兼容 MCP `Skills` 扩展）、长耗时异步任务（兼容 MCP `Tasks` 扩展）、工作流状态门禁与多模态解析工具。
   * **无状态算力路由平面（暴露为标准 `LLM Proxy API`）**：接管 `dsh` 及后台子 Agent 的推理流量，将上游服务商彻底抽象为可热插拔的无状态计算节点。

---

## 3. 核心子系统工程规格

### 3.1 双层协同工作流引擎（围绕“询问”展开的五大场景）
Gateway 维护宏观状态机（`workflow_run_id`、阶段跃迁门禁、配额池划拨），Harness 维护本地自愈微循环（改代码 → 本地编译/LSP/单测 → 修语法错误）：

| 场景标识 (`scene`) | 本地 Harness 物理权限 | Gateway 路由与上下文策略 | 配额与执行特征 |
| :--- | :--- | :--- | :--- |
| **`ask`（询问定位）** | 强制只读（物理拦截 `edit` 与写操作 `bash`） | 调度低延迟、大额度高吞吐通道；挂载只读检索类 MCP | 消耗普惠日常池，保护昂贵推理配额 |
| **`tutor`（分步教学）** | 强制只读（允许生成独立小示例，不覆盖业务文件） | 注入苏格拉底教学 `Skill` 与用户历史知识盲区记忆；自适应限制单次 Thinking 预算 | 按需控制深度推理开销 |
| **`review`（对抗式审查）** | 独立干净上下文，锁死 `edit: deny` 与 `shell: deny` | 强制 **跨模型家族交叉路由**（或并发扇出共识投票），仅输入干净 `git diff` 与历史踩坑库 | 避免同模型盲区，节省冗长历史输入 Token |
| **`refactor`（多文件重构）** | 开放 `edit` 与受控测试 `bash`，绑定本地快照 | 确认方案后划拨核心编码旗舰池；本地测试全绿后方可向网关申请进入 `review` 阶段 | 好钢用在刀刃上，网关实时监控死循环 |
| **`migration`（代码迁移）** | 自动隔离 Worktree，开放批处理与编译自愈循环 | 冷热分离：规划期调长上下文旗舰出映射表；批量改写期切高性价比第三方 API 或 PTC 批处理模式 | 防止机械改写打穿单一账号限额 |

### 3.2 能力自适应上下文编译器（Capability-Adaptive Context Compiler）
解决“脚手架错配”问题，同时采用 **“静态前缀桶 + 尾部 `<system-reminder>` 动态追加”** 保护上游 **Prefix Cache** 命中率：
* **旗舰模型档（Thin Harness 模式）**：下发极简目标导向 System Prompt，直接透传本地原生 `bash` 与 `edit` 原语，记忆与 Skills 采用懒加载目录索引，释放模型原生规划上限。
* **Flash / 轻量兜底档（Thick Harness 模式）**：下发严格 SOP 步进提示词，主动在请求尾部内联高相关 `SKILL.md` 片段；屏蔽高风险裸 `bash`，改由网关暴露 **强 Schema 约束的虚拟细粒度工具**（如 `safe_code_search`、`run_scoped_test`）。
* **工具虚拟化与宏降级（Tool Lowering）**：当 Flash 模型在 SSE 流中输出虚拟工具调用时，网关流式拦截器将其参数做防注入转义后，自动宏展开为本地 `dsh` 认识的标准 `bash` 命令下发执行。若会话中途因限流发生跨档位降级，网关需对历史工具调用做摘要归一化重写以避免 Schema 校验报错。
* **前置毫秒级决策（可选增强）**：支持挂载开源 System-1 轻量决策模型（如 `Strands Decider 2B`、`Laya` 或基于 vLLM/SGLang `prefill-only` 的 `AnyJev`），在几十毫秒内完成意图难度分级、MCP 工具集裁剪与敏感分流预判，超时则执行 `Fail-Open` 默认放行。

### 3.3 三轨算力池与“不可信中转站”防护罩
所有业务配置仅引用语义池名称（如 `tier/fast-code-loop`、`tier/cross-review-flagship`），底层对接三类通道：
1. **正规第三方 API 平台（主力底座）**：国内（硅基流动、火山方舟、百炼等，便于直连与合规报销）、海外（OpenRouter 开启 ZDR 零数据留存、DeepInfra 等）。
2. **付费商业中转站（弹性补充池，标记为 `untrusted_relay`）**：
   * **密级硬隔离**：`internal_L2 / secret_L3` 项目请求严禁路由至此通道；常规请求发往此通道前须经过网关出站脱敏检查。
   * **协议脏数据清洗**：网关统一把 Claude `thinking`（网关本地缓存补齐跨轮 `signature`）、Gemini 思考块与 OpenAI 格式归一化为 `dsh` 标准流式 `reasoning_content` + `tool_calls`，修复残缺帧。
   * **防掺水被动巡检**：实时统计各节点 TTFT、流中断率与工具 Schema 遵循成功率，疑似后台降智掺水或连续报错时由熔断器自动降权切换。
3. **企业内网私有算力池（企业版专属）**：对接内网 vLLM / SGLang 集群，承接涉密与高密级项目流量。

### 3.4 多模态与 OCR 三路分流服务
网关内部抽象为 `vision/understand`（视觉空间理解）与 `ocr/document-parse`（文档结构化）两个标准接口：
* **纯文字快筛路（本地零显存常驻）**：调用 macOS `VisionKit` 或基于 ONNX Runtime 的跨平台 CPU 引擎 `RapidOCR`（内存占用通常低于 200MB），毫秒级提取报错截图文字并在本地脱敏后送入文本模型。
* **实时读图路（正规托管 VLM 主力）**：UI 错位调试、架构图逻辑分析直接路由至低延迟正规托管多模态 API（企业涉密模式自动切至内网共享单卡 VLM 容器），不抢占本地开发机内存。
* **重度文档啃书路（Colab 异步 `Task` + 托管兜底）**：不放进实时聊天阻塞心流，封装为网关异步 MCP `Task`。批量刷双栏论文/带公式 PDF 时按需连接 Google Colab T4（跑 `MinerU` / `PaddleOCR-VL` + `cloudflared` 隧道），Colab 离线时自动回退至低价托管文档解析 API。

### 3.5 双层记忆、并行黑板与密级单向水闸
* **本地端（Harness）**：仅维护当前 Worktree 的瞬时工具轨迹、文件快照与随 Git 分支版本化的 `AGENTS.md`。
* **网关端（Gateway）**：
  * **ADE 并行共享黑板**：同一批次并行 Worktree 之间仅广播高层接口契约变更摘要，避免跨分支盲改冲突。
  * **旁路睡眠蒸馏（Sleep Cycle Worker）**：不在主请求同步链路提炼记忆；利用工作流阶段跃迁事件触发后台异步队列，调用空闲廉价/免费 Flash 额度提炼结构化经验（`触发条件 + 错误模式 + 推荐写法`）。
  * **密级单向水闸（企业防泄密核心）**：提炼出的记忆自动继承源会话的最高密级标签；检索注入时严格执行 **`记忆密级 <= 当前项目密级` 且 `记忆密级 <= 目标出口模型信任等级`**，阻断高密级项目经验通过公有云请求外流。

### 3.6 零明文凭证保险箱（Credential Broker）
* **配置零明文**：网关 `config.yaml` 仅保存引用路径（如 `vault://gh_pat_readonly`），主密钥存入系统原生钥匙串或企业 Vault/KMS。
* **按场景最小权限代填**：模型与本地沙箱全程不接触真实第三方 Key；例如调用 GitHub MCP 时，网关在 `ask/tutor/review` 场景自动注入只读 Token，在受控写入阶段才注入读写 Token。
* **入站已知密钥反向擦除**：网关内存维护托管凭证特征自动机（如 Aho-Corasick），上游或 MCP 报错回显中若意外夹带真实密钥，流式替换为 `[GATEWAY_REDACTED_SECRET]` 后再写入上下文。

### 3.7 洋葱圈高阶运行时中间件（按需热插拔）
1. **轨迹级“鬼打墙”熔断与单轮破局（Thrashing Breaker）**：监控连续 `tool_result` 的报错指纹与修改相似度；发现原地振荡时，先注入复盘提醒 → 仍无效则自动 **单轮借调顶配旗舰模型（Spot Escalation）** 给出破局方案后切回 Flash → 三阶未破局则挂起通知 ADE 呼叫人类。
2. **入站超长日志外科手术折叠（Tool Output Folder）**：拦截数千行编译/单测输出，归档至网关本地临时存储并折叠冗余堆栈，仅发送首尾核心报错与虚拟分页查看工具 `inspect_archived_log(blob_id, range)`。
3. **流式可逆脱敏沙箱（Reversible Pseudonymization，企业/私活可选）**：出站前将内部域名、核心表名等敏感标识符映射为等语法占位符存于会话内存，入站 SSE 滑动窗口内实时还原回真实代码落盘编译。
4. **飞行记录仪与暗流量回放（Flight Recorder & Shadow Replay）**：异步归档失败工具调用轨迹以辅助自动迭代 `SKILL.md`，支持抽取真实历史请求离线评测新接入的模型或中转站质量。

---

## 4. 本地 `dsh` 伴侣插件通信契约

客户端侧仅需在 `dsh` 中编写极薄插件 `dsh-plugin-gateway-bridge`（关闭客户端盲目重试，交由网关毫秒级熔断切换）：

### 4.1 Harness → Gateway 请求扩展头
```http
X-Workflow-Run-Id: wf_20261228_001
X-Workflow-Scene: ask | tutor | refactor | review | migration
X-Project-Classification: public_L1 | internal_L2 | secret_L3
X-Worktree-Id: wt_feature_auth_02
X-Card-Lease: <one-time-lease-token>
X-Origin-Model: <origin-model-or-family>
X-Target-Shell: bash | pwsh
X-Local-Diagnostics: lsp_errors=0;git_dirty=true
```

### 4.2 Gateway → Harness 响应控制头
```http
X-Harness-Policy: lock_file_edit | allow_scoped_write | suspend_thrashing
X-Workflow-Scene: ask | tutor | refactor | review | migration
X-Active-Tier: flagship_minimal | flash_guided
X-Route-Trust-Level: verified_3rd | untrusted_relay | intranet_private
```
当 `dsh` 插件解析到 `lock_file_edit`（或本地处于 `ask/tutor/review` 场景）时，在 `'tools/pre-execute'` 钩子中物理阻断一切写文件及变更型 Shell 命令。

---

## 5. 技术栈、已落地集成契约面与项目目录蓝图

统一采用 **Rust**（`Axum` + `Tokio` + `Tower` + `rmcp` + `Rusqlite` + `keyring` + `aho-corasick` + `casbin-rs`，参见 [`ADR-0004`](../adr/0004-rust-axum-microkernel.md)）构建单二进制双平面微内核网关，伴侣桥接插件采用 TypeScript 编写：

```text
gateway/
├── Cargo.toml                            # Rust workspace 根清单（unsafe_code = "forbid"）
├── crates/
│   ├── gw-core/src/lib.rs                # 领域枚举（含 PseudonymRuleKind）、IR、Config、定价目录、健康注册表与遥测管道
│   ├── gw-vault/src/lib.rs               # VaultUri、SecretProvider seam、CredentialBroker 与 StreamingRedactor
│   ├── gw-workflow/src/lib.rs            # M2 Thin Kanban 状态机、Card Lease 校验与跨模型家族异构审查选择
│   ├── gw-compiler/src/lib.rs            # M2 Capability-Adaptive Compiler、Prefix Cache 与 Tool Lowering
│   ├── gw-guards/src/lib.rs              # M2 Tool Output Folding、LogArchiveStore 与 ThrashingTracker
│   ├── gw-memory/src/lib.rs              # M3 双层分级记忆（SQLite FTS5 / pgvector+Redis）、Blackboard、SleepCycleWorker 与 SluiceWatermark
│   ├── gw-bots/src/lib.rs                # M3 Scavenger Bot 5 角色运行时、非阻塞 BotEventBus、空闲退避与四分类 ProposalStore
│   ├── gw-enterprise/src/lib.rs          # M3 企业治理接缝（OIDC/JWKS、Casbin 五元组、QuotaLedger、ReversiblePseudonymizer、OtelTracer）
│   ├── gw-bench/src/lib.rs               # M3 Agentic-Gateway-Bench 三大对照实验 A/B/C、ChaosUpstreamSimulator 与 L3 Shadow Replay
│   ├── gw-proxy/src/lib.rs               # Compute Plane（/v1/{chat/completions,models}、/healthz、/api/{kanban,blobs,memory,blackboard,bots,governance,bench}/*、SPA）
│   ├── gw-mcp/src/lib.rs                 # Control Plane（Streamable HTTP /mcp 含 M1+M2+M3 memory_*/blackboard_* 工具集与 stdio 桥接核心）
│   └── gw-cli/src/main.rs                # 单二进制 gw CLI（serve / attach / secret / report / mcp-stdio / bot / bench）
├── configs/                              # gateway.example.yaml、model_prices_trimmed.json、casbin_model.conf 与 casbin_policy.csv
├── deploy/
│   └── docker-compose.dev.yml            # 本地可复现一键开发栈（gateway + mock/sandbox/pgvector/redis/jaeger profile）
├── companion/
│   └── dsh-plugin-gateway-bridge/        # TypeScript Cordis 伴侣插件（Header 注入、Fetch 策略捕获与跨平台物理锁）
└── web/                                  # M2–M3 @gateway/ui 组件库与 6 标签页 @gateway/console SPA（编译嵌入 gw-proxy）
```

### 5.1 M1–M3 已落地集成契约面（HEAD）

Milestone 1 双平面最小闭环、Milestone 2 能力自适应编译/极薄看板闭环及 Milestone 3 双层密级记忆/常驻拾荒 Bot/企业合规治理/开源基准评测套件已全量落地并同步至以下子系统专题契约：

* **`gw-core`（[`core-ir-and-pipeline.md`](./core-ir-and-pipeline.md)）**：定义 `WorkflowScene`、`HarnessPolicy`、Fail-Closed `ProjectClassification`、`RouteTrustLevel`、`ActiveTier`、规范统一 `PseudonymRuleKind`（`Literal | Domain`）、`GatewayConfig` / `TrackConfig` / `ModelAliasConfig`（含 `tier`/`model_family`）/ `GuardConfig`、`ChatRequestIr` / `StreamChunkIr`、4 级回退 `ModelPricingCatalog`、`TrackHealthRegistry`、`TelemetrySink`（`PRAGMA busy_timeout = 5000;` 先于 WAL）与预留 Tower 洋葱圈钩子。
* **`gw-vault`（[`credential-broker.md`](./credential-broker.md)）**：定义 `VaultUri::parse`、`SecretProvider`、`CredentialBroker` 以及无锁读 `SecretRedactor` / 原始待扫描 `pending` 缓冲 `StreamingRedactor`。
* **`gw-workflow`（[`thin-kanban-workflow.md`](./thin-kanban-workflow.md)）**：定义 SQLite `cards` 极薄看板状态机、单次 SHA-256 哈希租约校验、场景/密级绑定及 `review` 跨模型家族异构候选选择。
* **`gw-compiler`（[`capability-compiler.md`](./capability-compiler.md)）**：定义 `AdaptiveCompiler`（`FlagshipMinimal` vs `FlashGuided`）、Prefix Cache 静态前缀锁定、`VirtualToolAccumulator` 与流式/非流式 `bash`/`pwsh` 宏降级转义。
* **`gw-guards`（[`runtime-guards.md`](./runtime-guards.md)）**：定义 `LogArchiveStore`（`blob://` 行区间查询）与 `Tool Output Folding`、`ThrashingTracker` 三阶评估（Stage 2 `Spot Escalation` / Stage 3 `suspend_thrashing`）。
* **`gw-memory`（[`memory-and-classification-sluice.md`](./memory-and-classification-sluice.md)）**：定义 `MemoryBackend`、`SluiceWatermark` 双水位防泄密上下文、个人版 `SqliteMemoryStore`（`FTS5` + 纯 Rust L2 归一化余弦混合重排）与企业版 `PostgresRedisMemoryStore`（`pgvector` + Redis `Blackboard` 缓存）、确定性/HTTP `EmbeddingProvider` 及异步 `SleepCycleWorker`。
* **`gw-bots`（[`scavenger-bots-and-flywheel.md`](./scavenger-bots-and-flywheel.md)）**：定义非阻塞 `BotEventBus`、`ForegroundActivityTracker` / `ScavengerPolicy` 空闲退避、四分类确定性审批 `ProposalStore`、`ScavengerBotRuntime` 五大岗位编排以及 `ShadowReplayHook` / `CanaryTransport` 接缝。
* **`gw-enterprise`（[`enterprise-governance-and-dlp.md`](./enterprise-governance-and-dlp.md)）**：定义纯 Rust `OidcAuthenticator`、五元组 `CasbinGovernor`（配 `configs/casbin_model.conf` 与 `configs/casbin_policy.csv`）、双后端三维滑动窗口 `QuotaLedger`、词法级 JSON 安全 `ReversiblePseudonymizer` / `StreamingPseudonymRestorer` 以及零明文 `OtelTracer`。
* **`gw-bench`（[`agentic-gateway-bench.md`](./agentic-gateway-bench.md)）**：定义 `run_bench`、`InProcessBenchRunner`（实现 `gw_proxy::BenchRunnerHook`）、内置 `ChaosUpstreamSimulator`、盲测 `TriageClassifier`（含超时 `Fail-Open` 计数与 `private_elastic` 确定性投影）、100 条零隐私 `synthetic_golden_dataset` 以及实验 A/B/C 与 L3 Shadow Replay 评测契约。
* **`gw-proxy`（[`compute-plane-proxy.md`](./compute-plane-proxy.md)）**：暴露 `ProxyRuntime`、`ProxyState`、`router(ProxyState)`、`serve` / `serve_with_state` 及 `BenchRunnerHook`；实现完整 M1–M3 `POST /v1/chat/completions` 流水线（含 OIDC 鉴权、Casbin 五元组策略、三维 `QuotaLedger`、按轨道 `SluiceWatermark` 认知记忆与 **Blackboard** 尾部注入、流式 `Reversible Pseudonymization` 先还原后 `ToolLoweringStream` 宏降级、异步 `SleepCycleWorker` / `BotEventBus` / `OtelTracer` 旁路采集）、`/api/{kanban,blobs,memory,blackboard,bots,governance,bench}/*` 环回 REST、`/v1/models`、`/healthz` 以及 `build.rs` `HAS_EMBEDDED_SPA` 静态嵌入（`CONSOLE_HTML` 回退）。
* **`gw-mcp` & `gw-cli`（[`control-plane-mcp.md`](./control-plane-mcp.md)）**：通过 `ControlPlane` 与 `mcp_router` 暴露 Streamable HTTP `ANY /mcp`（默认 M1 3 工具 + 按需挂载 M2 `board_*` 5 工具与 `inspect_archived_log` + M3 `memory_search` / `memory_record` / `blackboard_post` / `blackboard_list` 4 工具）与 `gw mcp-stdio`；`gw` 单二进制完整提供 `serve` / `attach` / `secret` / `report` / `mcp-stdio` / `bot` / `bench` 子命令，其中 `gw serve` 统一装配并共享 M1–M3 全套运行时状态与后台任务。
* **`dsh-plugin-gateway-bridge` & `web/`（[`gateway-bridge-protocol.md`](./gateway-bridge-protocol.md)、[`ui-design-system.md`](./ui-design-system.md)）**：伴侣插件支持 `X-Card-Lease` / `X-Origin-Model` / `X-Target-Shell` 扩展头与 `suspend_thrashing` 物理锁定恢复；`@gateway/ui` 四层净室组件库与 6 标签页 `@gateway/console` SPA 编译后随 `gw` 单二进制静态嵌入交付。

---

## 6. 分步实施路线与里程碑规划索引

完整分阶段实施里程碑（`Milestone 0`–`Milestone 3`，即 `M0–M3`）、各阶段验收测试门禁与 `Agentic-Gateway-Bench` 对照实验规划统一归档至待实现规划目录：

- 参见 [`docs/plans/roadmap-milestones.md`](../plans/roadmap-milestones.md)。

<!-- code-anchor: Cargo.toml -->
<!-- code-anchor: crates/gw-core/src/lib.rs -->
<!-- code-anchor: crates/gw-vault/src/lib.rs -->
<!-- code-anchor: crates/gw-workflow/src/lib.rs -->
<!-- code-anchor: crates/gw-compiler/src/lib.rs -->
<!-- code-anchor: crates/gw-guards/src/lib.rs -->
<!-- code-anchor: crates/gw-memory/src/lib.rs -->
<!-- code-anchor: crates/gw-bots/src/lib.rs -->
<!-- code-anchor: crates/gw-enterprise/src/lib.rs -->
<!-- code-anchor: crates/gw-bench/src/lib.rs -->
<!-- code-anchor: crates/gw-proxy/src/lib.rs -->
<!-- code-anchor: crates/gw-mcp/src/lib.rs -->
<!-- code-anchor: crates/gw-cli/src/main.rs -->
<!-- code-anchor: crates/gw-cli/src/serve.rs -->
<!-- code-anchor: crates/gw-cli/src/bot.rs -->
<!-- code-anchor: crates/gw-cli/src/bench.rs -->
<!-- code-anchor: configs/gateway.example.yaml -->
<!-- code-anchor: configs/model_prices_trimmed.json -->
<!-- code-anchor: configs/casbin_model.conf -->
<!-- code-anchor: configs/casbin_policy.csv -->
<!-- code-anchor: deploy/docker-compose.dev.yml -->
<!-- code-anchor: companion/dsh-plugin-gateway-bridge/package.json -->
<!-- code-anchor: companion/dsh-plugin-gateway-bridge/src/index.ts -->
<!-- code-anchor: web/package.json -->
