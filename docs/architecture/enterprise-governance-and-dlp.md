# 企业级合规治理、Casbin 五元组出境矩阵与流式可逆脱敏契约（`enterprise-governance-and-dlp`）

本契约定义 `gw-enterprise`（领域概念：内嵌 **`Casbin`** 五元组出境与三维配额矩阵、流式 **`Reversible Pseudonymization`** 双向脱敏沙箱、**`OIDC/SSO`** Bearer 鉴权、**`OpenTelemetry`** OTLP/HTTP 链路审计与 `/api/governance/*` 环回观测接口）的公开接缝、安全执行时序不变式与策略配置契约。

- **决策依据**：[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)、[ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)
- **前置调研溯源**：[`docs/research/m3-memory-bots-enterprise-and-bench-seams.md`](../research/m3-memory-bots-enterprise-and-bench-seams.md)
- **当前代码锚点**：[`crates/gw-core/src/lib.rs`](../../crates/gw-core/src/lib.rs)、[`crates/gw-vault/src/lib.rs`](../../crates/gw-vault/src/lib.rs)、[`deploy/docker-compose.dev.yml`](../../deploy/docker-compose.dev.yml)

---

## 1. 模块边界与核心安全不变式（Invariants）

1. **Open-Core 零摩擦总开关与子模块正交 Fail-Closed 边界**：
   - `enterprise.enabled = false`（个人极客版默认值，仅绑 `127.0.0.1` 开箱即用）为**总断路开关（Master Kill-Switch）**：置为 `false` 时一次性旁路全部企业治理子模块（`oidc`、`casbin`、`pseudonymization`、`otel`）。
   - **Bearer JWT `401` 精确路由作用域与密钥源启动校验**：
     - `Authorization: Bearer <jwt>` 验签与缺失/伪造/过期 `401 Unauthorized` 拦截**当且仅当 `enterprise.enabled && enterprise.oidc.enabled` 时执行**；启用时启动期强制校验 `hmac_secret_ref`、`public_key_pem_path`、`jwks_json_path` 至少配置一项，否则 **Fail-Closed** 拒绝启动。
     - **受保护与豁免路由边界**：OIDC Bearer 鉴权强制保护 **Compute Plane** 推理与模型目录路由（`/v1/*`）；进程存活探针（`GET /healthz`）、控制台静态页面与资源（`GET /`、`GET /console`、`GET /console/`、`GET /assets/{*path}`）、本地 `Control Plane`（`/mcp`）以及**当网关绑定于本机环回地址（`127.0.0.1` / `::1`）时的控制台环回管理端点（`/api/*`）**免除 Bearer 头以便本地浏览器控制台与 Playwright E2E 直接加载（若 `server.bind_addr` 绑定至非环回网卡地址，则 `/api/*` 与 `/mcp` 同样强制要求有效 Bearer JWT）。
   - **`sub_role` 唯一可信来源与 `casbin.default_role`**：当 `enterprise.enabled && enterprise.casbin.enabled` 时，若 `enterprise.oidc.enabled == true`，`sub_role` **唯一**取自已验签的 `Principal.role`；若 `enterprise.oidc.enabled == false`（如单机/内网无 IdP 但开启 Casbin 出境与配额治理），`sub_role` **唯一**取自服务端静态配置的 `EnterpriseCasbinConfig.default_role`（默认 `"developer"`，启动期校验非空）；在任何生产请求中，客户端自行传入的角色请求头一律无条件忽略。`Casbin` 未命中允许规则返回 `403 Forbidden`；三维配额耗尽返回 `429 Too Many Requests`。
2. **`Reversible Pseudonymization` 出入站时序、Prefix Cache 锁定与工具 JSON 安全不变式**：
   - **出站（Gateway → Upstream）严格三步序**：
     1. **先抹除真实托管凭证**：对动态 `user` / `assistant` / `tool` 消息先执行 `SecretRedactor::redact`（替换为 `[GATEWAY_REDACTED_SECRET]`），**随后**再调用 `ReversiblePseudonymizer::pseudonymize`，确保 `PseudonymSession` **绝不**把任何真实 API Key / Token 捕获为可还原映射值；
     2. **静态前缀隔离与确定性编号**：**排除**网关注入的前导静态 `system` 提示词与 `tools` JSON Schema 声明不参与占位符替换，并按敏感标识符在 `messages` 中的**首次出现顺序**确定性分配占位符序号（如 `gw_dom_0001.example`、`gw_ident_0001`），确保多轮对话的 Prefix Cache 100% 字节级恒定；
     3. **单行非控制字符词表约束**：仅允许单行、不含 ASCII 控制字符（`0x00..=0x1F`、`\r`、`\n`）的业务标识符/内部域名/DSN 片段进入 `ReversiblePseudonymizer` 自动机。
   - **入站（Upstream → Thin Harness）流式 SSE 与 `stream: false` 非流式完全同构四步序**：
     1. **`SecretRedactor` / `StreamingRedactor`** 率先擦除上游意外回显的任何托管密钥；
     2. **`StreamingPseudonymRestorer` / `PseudonymSession::restore`** 在 `content`、`reasoning_content` 与 `tool_calls[*].function.arguments` 上还原占位符：
        - 当还原发生在 JSON 编码的 `tool_calls[*].function.arguments` 字符串内部时，对还原出的业务标识符自动执行 JSON 字符串元字符转义（`"` → `\"`、`\` → `\\` 及控制字符 `\u00XX`），保证拼接后的 `function.arguments` 恒为合法 JSON；
        - 流式多工具调用按 `tool_index` 维护独立的 `StreamingPseudonymRestorer` 回留窗口，并在**工具槽位轮换（slot rotation）或流结束（`finish_reason` / `[DONE]`）时显式调用 `finish()`** 将残余回留字节全部冲刷入 `VirtualToolAccumulator`，**随后**才触发 `Tool Lowering`；
     3. **`Tool Lowering`** 在完整还原后的参数 JSON 上执行 Fail-Closed 参数白名单校验及 `bash`/`pwsh` 单引号安全转义；
     4. **纵深防御后置 `SecretRedactor` 复检**，确保下发至 `Thin Harness` 的帧零明文凭证泄漏。
3. **可逆脱敏 `egress_mode`（含 0 命中/0 词条边界）、`Casbin` 匹配语义与 `gw-proxy` 选轨接缝**：
   - **`egress_mode` 确定性定义**：当且仅当 `enterprise.enabled && enterprise.pseudonymization.enabled && pseudonymizer.pattern_count() > 0` 且出站 `ReversiblePseudonymizer` 扫描已在该请求上执行完毕时，`egress_mode = "pseudonymized"`（**与该条具体 Prompt 实际命中替换了 `0` 个还是 `>0` 个敏感词无关**，避免不含敏感词的正常请求因 `0` 命中回退 `"direct"` 而被低信任脱敏通道误拒；反之，若词典与已获批动态规则总数 `pattern_count() == 0`，空脱敏器不得虚报已脱敏，此时 `egress_mode` 保持 `"direct"`）。
   - **`p.egress == "direct"` 向上兼容匹配语义**：`configs/casbin_model.conf` 的 matcher 强制规定 `p.egress == "direct"` 同时授权 `"direct"` 与 `"pseudonymized"` 两种出站请求（`(p.egress == r.egress || p.egress == "direct")`），确保开启全局 `ReversiblePseudonymizer` 后高信任合规轨道无需重复书写两套策略即可放行；而 `p.egress == "pseudonymized"` **仅**授权 `r.egress == "pseudonymized"`。
   - **`gw-proxy` 候选轨道筛选与 `CasbinGovernor` 接缝**：
     - 当 `enterprise.enabled && enterprise.casbin.enabled && enterprise.pseudonymization.enabled && pseudonymizer.pattern_count() > 0` 时，`gw-proxy` 选轨阶段**不预先丢弃** `track.trust_level < project_classification` 的候选轨道，而是将每条候选轨道逐一交由 `CasbinGovernor(sub_role, project_classification, effective_scene, track.trust_level, "pseudonymized")` 裁决（未显式配置 `"pseudonymized"` 允许规则的低信任 `untrusted_relay` 仍由 Casbin Default-Deny 拦截返回 `403`）；
     - 当 Casbin 未开启或有效可逆脱敏未激活（`pattern_count() == 0` 或 `pseudonymization.enabled == false`）时，标准 `Classification Sluice`（`project_classification <= track.trust_level`）无条件先行阻断所有低信任轨道并返回 `403`（若同时开启了 `casbin.enabled`，合规轨道继续接受 `egress_mode = "direct"` 的 Casbin 五元组与 `QuotaLedger` 校验）。
   - **记忆水闸绝对隔离不变式**：即便 `Casbin` 放行了 `"pseudonymized"` 脱敏主请求流向低信任轨道，`gw-memory` 的 `SluiceWatermark` 仍**严格按目标轨道原始 `track.trust_level` 过滤**，高于 `track.trust_level` 的历史记忆、DICL 样本与 `Blackboard` 广播 **100% 扣留不注入**（遵循 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §4）。
4. **OTLP 审计零明文泄露**：
   - 导出的所有 OpenTelemetry Span 属性在入队前必须经过 `SecretRedactor::redact` 擦除，且默认仅记录元数据（`gw.scene`、`gw.classification`、`gw.role`、`gw.track_id`、`gw.tier`、`gw.egress_mode`、`gw.casbin_verdict`、`gw.pseudonym_replacements`、Token 用量与状态码），不采集原始用户 Prompt 正文。

---

## 2. 公开接口接缝（Public Seams）

| 公开符号 | 职责与契约 |
| :--- | :--- |
| `OidcAuthenticator` / `Principal` | 基于纯 Rust `jsonwebtoken`（`rust_crypto`）校验 `Authorization: Bearer <token>`（支持 `HS256`/`RS256`/`ES256`、`vault://` HMAC 引用或 PEM/JWK 集合、`iss`、`aud`、`exp`），提取规范 `Principal { subject, role, tenant_id }`。 |
| `CasbinGovernor` / `AccessRequest` / `EgressMode` / `AccessDecision` | 内嵌 `casbin 3.0` 引擎，暴露**纯无状态策略裁决** `authorize(&AccessRequest)`（按五元组 `(sub_role, proj_class, workflow_scene, target_trust, egress_mode)` 执行 Default-Deny 出境校验，可在多候选轨道筛选循环中逐轨调用而不产生重复扣费副作用）。 |
| `QuotaLedger` | 与逐轨 `CasbinGovernor::authorize` 解耦的**单请求单次记账**三维配额账本（支持内存/SQLite 与企业版 `Redis` 原子计数）：每条入站 HTTP 请求在派发上游前**仅调用一次** `check_budget(sub_role, proj_class, workflow_scene, estimated_prompt_tokens)`（超限返回 `429 Too Many Requests`，不做易泄漏的多轨预扣留），并在响应/SSE 正常完结时**仅调用一次** `commit_usage(sub_role, proj_class, workflow_scene, actual_tokens, actual_cost_usd)` 落账及提供 `snapshot`。 |
| `ReversiblePseudonymizer` / `PseudonymSession` / `StreamingPseudonymRestorer` | 基于 `AhoCorasick`（`LeftmostLongest`）与敏感词典/已获批动态 `pseudonym_rule` 构建每请求双向映射；`StreamingPseudonymRestorer` 采用 `max_placeholder_len.saturating_sub(1)` 有界 UTF-8 边界回留窗口，支持纯文本模式与 JSON 字符串安全转义模式及显式 `finish()` 冲刷。 |
| `OtelTracer` / `GatewaySpan` | 解析/生成 W3C `traceparent`（`00-<32hex>-<16hex>-01`），通过有界 `mpsc::Sender::try_send` 非阻塞批量向 OTLP/HTTP JSON 端点（默认 `http://127.0.0.1:4318/v1/traces`，对接 Jaeger）导出 Span，并保留最近 N 条内存环形快照与 `exported_spans` / `dropped_spans` 计数供控制台实时观测。 |

---

## 3. `Casbin` 五元组模型与策略配置契约

默认模型与示例策略文件存放于 `configs/casbin_model.conf` 与 `configs/casbin_policy.csv`（均禁止包含任何密钥明文）：

- **请求五元组 `r = sub_role, proj_class, workflow_scene, target_trust, egress_mode`**：
  - `sub_role`：`oidc.enabled == true` 时取验签 `Principal.role`，`oidc.enabled == false` 时取 `casbin.default_role`（默认 `"developer"`）；典型角色含 `architect`、`developer`、`reviewer_bot`、`contractor`
  - `proj_class`：`public_L1` \| `internal_L2` \| `secret_L3`
  - `workflow_scene`：**严格归一化为五大规范 `WorkflowScene`**（`ask` \| `tutor` \| `refactor` \| `review` \| `migration`；当请求携带有效 `X-Card-Lease` 时取 `CardLeaseContext.effective_scene`），彻底消除看板列名与 `WorkflowScene` 混用导致的 Default-Deny 误伤
  - `target_trust`：`untrusted_relay` \| `verified_3rd` \| `intranet_private`
  - `egress_mode`：`"pseudonymized"`（当且仅当 `enterprise.enabled && enterprise.pseudonymization.enabled && pseudonymizer.pattern_count() > 0` 且已完成该请求出站 `ReversiblePseudonymizer` 扫描时，无论该次扫描命中 `0` 或 `>0` 处词条）\| `"direct"`（其余全部场景，含 `pattern_count() == 0` 的空规则集）
- **`configs/casbin_model.conf` 标准 Matcher 契约**：
  ```ini
  [request_definition]
  r = sub_role, proj_class, workflow_scene, target_trust, egress_mode

  [policy_definition]
  p = sub_role, proj_class, workflow_scene, target_trust, egress

  [policy_effect]
  e = some(where (p.eft == allow))

  [matchers]
  m = r.sub_role == p.sub_role && r.proj_class == p.proj_class && (p.workflow_scene == "*" || r.workflow_scene == p.workflow_scene) && r.target_trust == p.target_trust && (p.egress == r.egress || p.egress == "direct")
  ```
- **硬拦截与分级授权规则**：
  - `p.egress == "direct"` 规则仅授予 `proj_class <= target_trust` 的合法组合，并借助 `(p.egress == r.egress || p.egress == "direct")` 自动兼容已开启 `ReversiblePseudonymizer` 的高信任请求（如 `secret_L3` 仅对授权角色在 `target_trust == intranet_private` 下放行）；
  - 低信任降级出境（如 `developer` 在 `internal_L2` 下经 `untrusted_relay` 发起请求）在 `"direct"` 模式下恒被 Default-Deny 拦截（`403`），仅在有效 `ReversiblePseudonymizer` 激活（`r.egress_mode == "pseudonymized"`）且策略表显式授予对应 `p.egress == "pseudonymized"` 规则时放行；
  - `contractor` 角色禁止访问 `secret_L3`，且在 `internal_L2` 下仅允许只读场景（`ask` / `review`）走 `verified_3rd` / `intranet_private`；
  - 任何未显式匹配的五元组一律默认拒绝（**Default-Deny**）。

---

## 4. `/api/governance/*` 本地环回可观测 REST 契约

在 `gw-proxy` 本地环回控制面暴露零敏感明文的治理观测端点（供 `@gateway/console` `Governance & Bench` 视图消费）：

1. **`GET /api/governance/status`**：
   - 返回脱敏 JSON 快照：`enterprise_enabled: bool`、四子模块激活标志（`oidc_enabled`、`casbin_enabled`、`pseudonymization_enabled`、`otel_enabled`）、`QuotaLedger` 当前各 `(role, classification, workflow_scene)` 额度与已用计数快照 `quotas`，以及 `ReversiblePseudonymizer` 当前生效的规则条数统计（`pseudonym_pattern_count` 与 `approved_dynamic_rules_count`，**绝不回显敏感词条明文或 JWT 密钥**）。
2. **`GET /api/governance/traces`**：
   - 返回 `OtelTracer` 内存中最近 N 条经 `SecretRedactor` 擦除后的 `GatewaySpan` 环形快照（`spans`）以及累计 `exported_spans: u64`、`dropped_spans: u64` 计数器。

<!-- code-anchor: crates/gw-core/src/lib.rs -->
<!-- code-anchor: crates/gw-vault/src/lib.rs -->
<!-- code-anchor: deploy/docker-compose.dev.yml -->
