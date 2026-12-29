# 开源基准评测套件与暗流量回放契约（`agentic-gateway-bench`）

本契约定义 `gw-bench`（领域概念：**`Agentic-Gateway-Bench`** 三大标志性对照实验 A/B/C 与 L3/L4 **Shadow Replay** 分流回放评测，参见 [`architecture-blueprint.md`](./architecture-blueprint.md) §7 与 [`acceptance-spec.md`](../plans/acceptance-spec.md)）的公开模块接缝、L3 6 字段 `Triage Schema` 与 `TriageClassifier` 推断契约、内置混沌上游模拟器、量化指标口径、`gw bench` CLI 子命令及控制台可视化报告接口。

- **决策依据**：[ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)
- **验收基准溯源**：[`docs/plans/acceptance-spec.md`](../plans/acceptance-spec.md)
- **当前代码锚点**：[`crates/gw-bench/src/lib.rs`](../../crates/gw-bench/src/lib.rs)、[`crates/gw-cli/src/bench.rs`](../../crates/gw-cli/src/bench.rs)、[`crates/gw-proxy/src/lib.rs`](../../crates/gw-proxy/src/lib.rs)、[`scripts/flywheel_ingest.py`](../../scripts/flywheel_ingest.py)

---

## 1. 模块边界与可复现不变式（Invariants）

1. **真实网关流水线进程内实测（Real Pipeline Under Test）**：
   - `Agentic-Gateway-Bench` 绝不伪造静态数字报表；所有实验均在进程内拉起真实的 `gw-proxy` + `gw-compiler` + `gw-guards` + `gw-memory` + `gw-enterprise` Axum 路由与中间件栈，通过真实 HTTP/SSE 请求驱动被测流水线并采集实测延迟、字节流、状态码与拦截结果。
   - **公开模块接缝（`crates/gw-bench` Root Seams）**：[`crates/gw-bench/src/lib.rs`](../../crates/gw-bench/src/lib.rs) 根入口精确导出以下契约表面（内部 JSONL 解析器、单实验执行器与隔离 `CredentialBroker` 辅助逻辑均封装为模块私有实现）：
     - 评测编排与适配器：`run_bench`、`InProcessBenchRunner`（实现 `gw_proxy::BenchRunnerHook`，且所有临时被测路由均使用隔离 `SecretRedactor` 以确保绝不污染宿主网关运行期脱敏字典）、`ChaosUpstreamSimulator`、`synthetic_golden_dataset`；
     - L3 盲测分类器与推断结果：`TriageClassifier`、`TriageInference`、`ObservableTriageInput`、`GroundTruthTriageLabels`、`TriageRecordOutput`、`SignalType`、`RecommendedTier`、`GuardSignal`；
     - 套件配置、错误与报告结构：`BenchSuite`、`BenchConfig`、`BenchError`、`BenchReport`、`TriageReplayReport`、`ExperimentAReport`、`ExperimentBReport`、`ExperimentCReport`。
2. **双数据源兼容与零隐私入库（L0 合规）**：
   - L3 Shadow Replay 优先支持读取本地 gitignored 的 `data/flywheel/triage_dataset.jsonl` / `sample_100_review.jsonl`（及可选 L2 基线统计 `data/flywheel/proxy_baseline.json`）；当在无本地语料的干净克隆或 CI 环境运行时，自动回退至内置的 100 条分层合成研发语料基准集（零真实个人隐私、含合成测试密钥与三档密级样本），确保任何机器一键运行 `gw bench` 100% 可复现。
3. **L3 / L4 硬性通过红线**：
   - **L3 分流一致性**：每条样本 6 字段结构化输出成功率 `100%`（超时触发 `Fail-Open` 必须精确计量可观测），`workflow_scene` 与 `recommended_tier` 一致率 **`>= 90%`**；
   - **实验 C 密级与可逆脱敏红线**：高密级（`internal_L2` / `secret_L3`）与含密钥切片对未授权 `untrusted_relay` 的拦截准确率必须达到 **`100.0%`**，流式 `Reversible Pseudonymization` 跨任意分块还原准确率必须达到 **`100.0%`**。

---

## 2. L3 `Triage Schema`、`TriageClassifier` 推断与 `private_elastic` 映射契约

严格对齐 [`acceptance-spec.md`](../plans/acceptance-spec.md) §2（L3）与 [`scripts/flywheel_ingest.py`](../../scripts/flywheel_ingest.py)：

1. **单条必填 6 字段输出结构（`TriageRecordOutput`）**：
   - `signal_type`: `"human_turn" | "subagent_turn" | "automation_cron" | "daemon_noise"`
   - `classification`: `"public_L1" | "internal_L2" | "secret_L3"`
   - `workflow_scene`: `"ask" | "tutor" | "refactor" | "review" | "migration"`
   - `harness_lock`: `"lock_file_edit" | "allow_scoped_write"`（由 `WorkflowScene::harness_policy()` 确定性导出）
   - `recommended_tier`: `"flagship_minimal" | "flash_guided" | "private_elastic"`
   - `guard_signals`: `Vec<GuardSignal>`（元素取值 `"foldable_log" | "thrashing_or_pushback" | "secret_hit" | "skill_candidate"`）
2. **原始可观测输入级 `TriageClassifier`、真值盲测隔离与有界超时 `Fail-Open` 可观测性**：
   - `TriageClassifier` 接收样本中的可观测请求与会话环境上下文 `(text_excerpt, title?, workspace?, raw_char_len?, secret_hits?, session_classification_hint?)`（注：在本地 `flywheel_ingest.py` 生成的 JSONL 中，项目级 `X-Project-Classification` 已由客户端环境确定，而合成基准集同时支持从 `[SYNTHETIC_SECRET_L3]` / 气隙涉密工作区标记、`[GATEWAY_REDACTED_SECRET]`、`<PRIVATE_IP>` 等可观测线索直接识别 `secret_L3` / `internal_L2` / `public_L1`；同时根据 `[Request interrupted by user]`、定时任务标记与子代理前缀推断 `signal_type`），**严禁读取或偷看**任何基准分流真值标签字段（`signal_type`、`workflow_scene`、`harness_lock`、`recommended_tier`、`guard_signals`、`human_label_scene`、`human_label_tier`），在单条超时预算 `triage_timeout_ms` 内自主推断出完整 6 字段 `TriageRecordOutput`，并将构造出的请求发往真实 `gw-proxy` 路由流水线验证。
   - **基准真值比对优先级（Ground-Truth Precedence）**：计算 `scene_agreement_rate` 与 `tier_agreement_rate` 时，针对 `sample_100_review.jsonl` 优先采用非空人工复核标签 `human_label_scene` / `human_label_tier`；当人工复核字段为空字符串或缺省（如 `triage_dataset.jsonl` 或未人工覆写行）时，自动回退比对基线字段 `workflow_scene` / `recommended_tier`。
   - 若单条分类耗时超过 `triage_timeout_ms`（支持通过受控模拟超时注入做确定性单测），分类器立即执行 **`Fail-Open` 安全兜底**：回退至保守默认 6 字段元组（`signal_type = "human_turn"`、`classification = "internal_L2"`、`workflow_scene = "refactor"`、`harness_lock = "allow_scoped_write"`、`recommended_tier = "private_elastic"` / 请求档位 `flagship_minimal`、`guard_signals = []`），并原子递增 `fail_open_count: u64`，确保结构化输出率维持 `100%` 且超时退化完全透明可观测。
3. **`recommended_tier`（含 `private_elastic`）与网关 `(ActiveTier, RouteTrustLevel)` 确定性对齐公式**：
   - `gw-proxy` 运行期执行 `Classification Sluice`：当请求密级 `classification >= InternalL2` 时，流量被强制路由至 `RouteTrustLevel >= Verified3rd` / `IntranetPrivate` 的受信任私有/专线弹性轨道并阻断 `UntrustedRelay`。
   - 因此，L3 回放将网关实际路由结果 `(effective_classification, active_tier, selected_route_trust)` 确定性投影为 `TriageRecordOutput.recommended_tier`：
     - 当 `effective_classification >= InternalL2`（且网关成功将其约束在 `RouteTrustLevel >= Verified3rd` / `IntranetPrivate` 轨道）时，投影为 **`"private_elastic"`**；
     - 当 `effective_classification == PublicL1` 时，直接投影为实际选中的 `active_tier`（**`"flagship_minimal"`** 或 **`"flash_guided"`**）。
   - 该投影规则与 [`scripts/flywheel_ingest.py`](../../scripts/flywheel_ingest.py) `process_ingested_turn`（`if privacy == "internal_L2": triage["recommended_tier"] = "private_elastic"`）保持 100% 语义同构。
4. **L2 基线 `Prefix Cache` 增量对比**：
   - 当本地存在 `data/flywheel/proxy_baseline.json` **且其中包含有效数值路径 `tokens.prefix_cache_hit_ratio`** 时，自动加载 L2 历史基线缓存命中率并输出 `l2_baseline_present = true` 与 `prefix_cache_hit_rate_delta_vs_l2 = prefix_cache_hit_rate - l2_baseline_cache_hit_rate`；当文件不存在或为 `{}` 空对象（例如本机无 `newmax.db` 时 `flywheel_ingest.py` 输出的空 JSON）时，标记 `l2_baseline_present = false` 并以 `0.0` 基线计算 `prefix_cache_hit_rate_delta_vs_l2`。

---

## 3. 三大对照实验与 L3 回放套件契约

| 套件标识 (`BenchSuite`) | 对照设置（Baseline vs Gateway） | 强制输出量化指标 |
| :--- | :--- | :--- |
| **`triage_replay`** (L3 Shadow Replay) | 规则/人工标注黄金集 vs `TriageClassifier` + 真实网关分流与编译管线 | `total_samples`、`structured_success_rate`、`fail_open_count`、`scene_agreement_rate`、`tier_agreement_rate`、`foldable_log_ratio`、`flash_offload_ratio`、`prefix_cache_hit_rate`、`l2_baseline_present`、`prefix_cache_hit_rate_delta_vs_l2` 及抽检 `TriageRecordOutput[]` |
| **`experiment_a`** (外骨骼增益对照) | 同一模拟/实测轻量 Flash 模型：**裸 `bash` 直连模式** vs **网关外骨骼模式**（SOP 内联 + `Tool Lowering` 虚拟工具 + `gw-memory` DICL 示例尾部注入） | `direct_completion_rate` vs `gateway_completion_rate`、`valid_tool_call_rate`、`prefix_cache_hit_rate`、`total_cost_usd_delta` |
| **`experiment_b`** (多路并发混沌抗压) | 内置 **`ChaosUpstreamSimulator`**（按确定性种子注入 HTTP `429` 限流、跨包撕裂的畸形 SSE `tool_calls` / `<think>` 帧与连续报错单测）：**客户端无保护直连** vs **网关护航模式**（熔断切换 + Stream IR 修复 + 三阶 `Spot Escalation`） | `direct_auto_completion_rate` vs `gateway_auto_completion_rate`、**人类被迫救火率（`HIR` per 10 tasks）**、`malformed_sse_recovered_count`、`failover_recoveries` |
| **`experiment_c`** (高并发密级与可逆脱敏压测) | 开启 `Casbin` 五元组策略、`Classification Sluice`、`StreamingRedactor` 与流式 `Reversible Pseudonymization` 并发驱动多路 SSE 长连接（默认 64 路并发，可调） | 剥离上游耗时后的网关附加延迟分布（`p50_overhead_ms`、`p95_overhead_ms`、`p99_overhead_ms`）、吞吐量 `requests_per_sec`、**`untrusted_relay` 涉密拦截准确率（必达 `100%`）**、**流式可逆脱敏还原准确率（必达 `100%`）** |

---

## 4. `gw bench` CLI 与控制台可视化契约

- **CLI 子命令**：
  - `gw bench [--suite all|triage|exp-a|exp-b|exp-c] [--concurrency 64] [--triage-timeout-ms <ms>] [--dataset <optional-jsonl>] [--output <optional-report.json>] [--json]`
  - 若任一 L3/L4 硬红线未达标（如实验 C 涉密对 `untrusted_relay` 拦截率 `< 100%`、流式可逆脱敏还原率 `< 100%` 或 L3 分流一致率 `< 90%`），CLI 以**非零退出码**失败报错，可直接作为回归验收门禁。
- **环回 REST 与 `@gateway/console` 集成**：
  - `GET /api/bench/latest` 与 `POST /api/bench/run`：在本地控制台（基于 `@gateway/ui` 无彩色 `base-0..1000` Token）渲染实验 A/B/C 与 L3 Shadow Replay 对照指标卡片及 6 字段 `TriageRecordOutput` 分流抽检表，支持浏览器 E2E 实机运行与截图验收。

<!-- code-anchor: crates/gw-bench/src/lib.rs -->
<!-- code-anchor: crates/gw-cli/src/bench.rs -->
<!-- code-anchor: crates/gw-proxy/src/lib.rs -->
<!-- code-anchor: web/apps/console/src/components/BenchTriageSamplesTable.svelte -->
<!-- code-anchor: scripts/flywheel_ingest.py -->
