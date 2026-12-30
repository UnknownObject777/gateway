<div align="center">

# Ratatoskr

**用 Rust（`Axum` + `Tokio`）编写的双平面 Agentic AI Gateway，单二进制交付。**

取名自北欧神话中在世界树上下穿梭传话的松鼠 **Ratatoskr** —— 在你的编码 Agent 与上游大模型之间安全地摆渡消息、工具与长期记忆。

[**English**](./README.md) · [**简体中文**](./README.zh-CN.md)

[![License](https://img.shields.io/badge/license-Apache--2.0-blue.svg)](./LICENSE)
[![Release](https://img.shields.io/github/v/release/UnknownObject777/ratatoskr?include_prereleases&label=release)](https://github.com/UnknownObject777/ratatoskr/releases)
[![Open Tasks](https://img.shields.io/github/issues/UnknownObject777/ratatoskr/ready-for-agent?label=ready-for-agent&color=0E8A16)](https://github.com/UnknownObject777/ratatoskr/issues?q=is%3Aopen+label%3Aready-for-agent)
[![Good First Issues](https://img.shields.io/github/issues/UnknownObject777/ratatoskr/good%20first%20issue?label=good%20first%20issue&color=7057ff)](https://github.com/UnknownObject777/ratatoskr/issues?q=is%3Aopen+label%3A%22good+first+issue%22)
[![Help Wanted](https://img.shields.io/github/issues/UnknownObject777/ratatoskr/help%20wanted?label=help%20wanted&color=008672)](https://github.com/UnknownObject777/ratatoskr/issues?q=is%3Aopen+label%3A%22help+wanted%22)

</div>

---

Ratatoskr 将 **控制平面（Control Plane）**（本地 MCP Server、极薄看板租约、`SKILL.md` 索引、密级记忆水闸、人工审批门禁）与 **算力平面（Compute Plane）**（无状态流式 LLM 代理、系统钥匙串凭证解析、跨分块流式密钥脱敏、能力自适应工具编译、运行期护栏与企业合规治理）彻底解耦，让编码 Agent 在可信与不可信上游算力池之间安全协作，既不泄露凭证，也不打爆 Prefix Cache。

![Agentic AI Gateway 架构总览](./docs/assets/architecture-overview.jpg)

> **当前状态：`v0.1.0` — M0–M3 与 M2.5（中英双语 `en` / `zh-CN`）已全量交付。** 本项目深度采用自主编码 Agent 协作研发。欢迎外部开发者与野生自主 Agent 从 [`AGENTS.md`](./AGENTS.md) 与 [`CONTRIBUTING.md`](./CONTRIBUTING.md) 开始参与。

## 核心特性

- **单二进制 Rust 内核，零运行时负担**：基于 `Axum` + `Tokio` 构建（全仓启用 `unsafe_code = "forbid"`），内嵌 SQLite（`FTS5` + 纯 Rust 余弦重排）与双语 Svelte 控制台（`zh-CN` / `en`），CLI 命令为 `gw`。
- **双平面安全解耦**：官方原版编码 CLI 保持原生订阅登录态，仅挂载本地 MCP 控制平面；后台自动化 Harness 经无状态算力平面路由与熔断。
- **零明文凭证与流式脱敏**：从操作系统原生钥匙串解析 `vault://` 引用，基于 Aho-Corasick 在 SSE 跨分块边界实时擦除意外泄露的密钥（替换为 `[GATEWAY_REDACTED_SECRET]`）。
- **Prefix Cache 守护与工具降级**：锁定 `(模型档位 × 工作流阶段)` 静态前缀桶，动态记忆与 SOP 统一以 `<system-reminder>` 追加到尾部；为轻量 Flash 模型提供强 Schema 虚拟工具与安全宏降级（Tool Lowering）。
- **Agent-Friendly 开源协作**：覆盖 5 大趋势赛道的 41 个结构化垂直切片 Issue（含无需写 Rust 的 5 分钟首 PR），**零付费 API Key**，全部可通过 `bash ./scripts/check.sh` 纯离线验证。

## 第二期愿景（M4–M5）：Bifrost 级生产网关 + Agentic 原生护城河

我们正在一个**零运行时膨胀的 Rust 单二进制**内融合生产级网关五件套与 Harness 感知智能治理（完整设计见[第二期总体蓝图](./docs/plans/phase2-bifrost-class-gateway-blueprint.md)）：

- **自适应负载均衡与智能故障转移**：加权多 Key 池与 EWMA 延迟感知路由（[#77](https://github.com/UnknownObject777/ratatoskr/issues/77)）、跨厂商语义 `FailureClass`（[#64](https://github.com/UnknownObject777/ratatoskr/issues/64)）与参数兼容门（[#65](https://github.com/UnknownObject777/ratatoskr/issues/65)）。
- **双层缓存（前缀 + 语义）**：锁定静态 `(tier × scene)` 前缀桶（[#57](https://github.com/UnknownObject777/ratatoskr/issues/57)）并叠加按密级与角色严格隔离的语义缓存（[#78](https://github.com/UnknownObject777/ratatoskr/issues/78)），杜绝 `secret_L3` 跨租户泄露。
- **集中鉴权与分级预算控制**：受限虚拟密钥（[#56](https://github.com/UnknownObject777/ratatoskr/issues/56)）、`Org → Team → Key` 软告警与硬顶拦截（[#80](https://github.com/UnknownObject777/ratatoskr/issues/80)）、入站 HTTP 卫生护栏（[#68](https://github.com/UnknownObject777/ratatoskr/issues/68)）与 Casbin/JWKS 原子热重载（[#69](https://github.com/UnknownObject777/ratatoskr/issues/69)）。
- **联邦集中鉴权 MCP Gateway**：统一 `/mcp` 聚合上游 HTTP/STDIO MCP 服务，由 `vault://` 集中代填 Token 并强守“空列表永不回退默认放行”（[#79](https://github.com/UnknownObject777/ratatoskr/issues/79)），联动工具投毒拦截（[#54](https://github.com/UnknownObject777/ratatoskr/issues/54)）与 MCP Tasks（[#51](https://github.com/UnknownObject777/ratatoskr/issues/51)）。
- **四层网关埋点体系（L0–L3）**：流式 `TTFT`/`TPOT`（[#71](https://github.com/UnknownObject777/ratatoskr/issues/71)）、解耦 W3C `traceparent`（[#72](https://github.com/UnknownObject777/ratatoskr/issues/72)）、`limit - 1` 溢出桶 `MetricDef`（[#73](https://github.com/UnknownObject777/ratatoskr/issues/73)）、Prometheus `/metrics`（[#59](https://github.com/UnknownObject777/ratatoskr/issues/59)）及可选 Linux Beyla/OBI 伴生观测配方（[#76](https://github.com/UnknownObject777/ratatoskr/issues/76)）。

## 架构与 Crate 划分

| 平面 / Crate | 核心职责 |
| :--- | :--- |
| `crates/gw-core` | 共享消息 IR、流式中间件 Trait、定价目录与 `PseudonymRuleKind` |
| `crates/gw-vault` | 系统钥匙串 `vault://` 凭证解析 + Aho-Corasick 流式密钥反向擦除（`[GATEWAY_REDACTED_SECRET]`） |
| `crates/gw-proxy` | 无状态 `/v1/chat/completions` SSE 代理、OpenAI/Anthropic/Gemini 无损协议归一化、`verified_3rd` / `untrusted_relay` 熔断池与回退控制台 |
| `crates/gw-mcp` | 本地 MCP 服务，暴露健康探针、`SKILL.md` 索引、极薄看板工具、归档日志读取与密级记忆水闸工具 |
| `crates/gw-workflow` | 基于 SQLite 的极薄看板（`cards`、租约与阻塞提问）及五大场景（`ask`、`tutor`、`refactor`、`review`、`migration`） |
| `crates/gw-compiler` | 能力自适应上下文编译器：守护 Prefix Cache + 面向轻量模型的虚拟工具宏降级 |
| `crates/gw-guards` | 超长构建日志折叠（`inspect_archived_log` / `GET /api/blobs/{blob_id}`）与轨迹级“鬼打墙”三阶破局 |
| `crates/gw-memory` | 双层混合记忆（`SQLite FTS5` + 纯 Rust 余弦重排，或企业级 `Postgres pgvector` + `Redis`）、共享黑板、睡眠蒸馏 Worker 与密级单向水闸 |
| `crates/gw-bots` | 零阻塞事件总线与 5 类后台拾荒 Bot（`Flywheel & Eval`、`SRE & FinOps`、`Skill-Smith`、`SecOps Auditor`、`Memory Gardener`），支持人工确认门禁 |
| `crates/gw-enterprise` | Casbin RBAC/三维配额、OIDC/SSO、SSE 可逆假名化沙箱与 OTLP/HTTP 链路追踪 |
| `crates/gw-bench` | `Agentic-Gateway-Bench` 暗流量回放评测与对照实验 A/B/C（`gw bench`） |
| `crates/gw-cli` | 单二进制 CLI（`gw serve`、`gw secret`、`gw attach`、`gw report`、`gw bot`、`gw bench`） |
| `companion/dsh-plugin-gateway-bridge` | 轻量 TypeScript `dsh` 桥接插件，注入 `X-Workflow-*` 扩展头并响应 `X-Harness-Policy` 控制头 |
| `web/packages/ui` & `web/apps/console` | 净室 `@gateway/ui` 设计系统（`base-0..1000` 亮暗 Token）与 6 标签页中英双语 Svelte 控制台 |

## 控制台预览

| 暗色模式（`v0.1.0`） | 简体中文控制台 |
| :---: | :---: |
| ![Dark Mode Console](./docs/assets/e2e/issue-27-m3-release-dark-e2e.png) | ![Chinese Console](./docs/assets/e2e/issue-31-i18n-console-zh.png) |

## 快速开始

### 环境依赖

- Rust 工具链（`cargo`、`rustfmt`、`clippy`）
- Node.js 20+ 与 `pnpm`（用于 `web/` 与 `companion/dsh-plugin-gateway-bridge/`）
- Python 3.10+（用于 `scripts/flywheel_ingest.py --self-test`）

### 本地运行

```bash
git clone https://github.com/UnknownObject777/ratatoskr.git
cd ratatoskr

# 1. 初始化环境配置（严禁提交 .env）
cp .env.example .env
# 或直接将 API Key 存入系统钥匙串：
# cargo run -p gw-cli -- secret set NVIDIA_API_KEY

# 2. 启动双平面网关（默认仅绑定环回地址 127.0.0.1:8787）
cargo run -p gw-cli -- serve

# 3. 查看中文终端遥测报告
cargo run -p gw-cli -- report --lang zh-CN
```

### 全量门禁验证（与 CI 完全同构）

```bash
# 治理检查、相对链接、ADR 双向索引、密钥扫描、债务棘轮、源码锚点、飞轮自检
bash ./scripts/check.sh --only-governance

# Rust 工作区（fmt、clippy -D warnings、测试）
bash ./scripts/check.sh --only-rust

# TypeScript 桥接插件 + Svelte Web 控制台
bash ./scripts/check.sh --only-node
```

Windows PowerShell 下请运行 `./scripts/check.ps1`。

## Agent 友好型目录导航

本仓库专为自主编码 Agent 与新贡献者设计，无需通读整仓即可快速定位接缝：

- [`AGENTS.md`](./AGENTS.md) — 单一权威协作规范（`CLAUDE.md` 引用 `@AGENTS.md`）
- [`CONTRIBUTING.md`](./CONTRIBUTING.md) — 外部贡献者与野生自主 Agent 参与指南
- [`CODING_STANDARDS.md`](./CODING_STANDARDS.md) — 安全、错误处理与模块接缝规范
- [`GLOSSARY.md`](./GLOSSARY.md) — 统一领域术语表
- [`CHANGELOG.md`](./CHANGELOG.md) — 版本变更日志（`v0.1.0`）
- [`docs/README.md`](./docs/README.md) — `research/`、`adr/`、`plans/`、`architecture/`、`agents/`、`assets/` 分区总索引
- [`docs/plans/roadmap-milestones.md`](./docs/plans/roadmap-milestones.md) — M0–M3 与 M2.5 完整交付记录
- [`docs/plans/architecture-debt-ledger.md`](./docs/plans/architecture-debt-ledger.md) — 架构债务重构棘轮台账（`BASELINE_COMMIT`）

## 开放任务看板（面向自主 Agent 与外部贡献者）

以下每个任务都是**零付费 API Key**、可通过 `bash ./scripts/check.sh` 纯离线验证的独立垂直切片。初次参与可先挑战 **5 分钟非 Rust 首 PR**（[#60](https://github.com/UnknownObject777/ratatoskr/issues/60)、[#61](https://github.com/UnknownObject777/ratatoskr/issues/61)），详见[开源贡献者吸引路线图](./docs/plans/contributor-growth-roadmap.md)与[五大演进赛道调研](./docs/research/2026-12-30-ecosystem-trends-and-agent-roadmap.md)。欢迎评论认领后按 [`CONTRIBUTING.md`](./CONTRIBUTING.md) 提交 PR：

```bash
gh issue list --repo UnknownObject777/ratatoskr --state open --label "ready-for-agent"
```

### 赛道 1 — 多协议计算平面、MCP 2026 与 A2A（`track/protocols`）

| Issue | 任务范围 | 标签 | 状态 |
| :--- | :--- | :--- | :--- |
| [#48](https://github.com/UnknownObject777/ratatoskr/issues/48) | Anthropic Messages API（`POST /v1/messages`）入口适配与 SSE 流式翻译 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#49](https://github.com/UnknownObject777/ratatoskr/issues/49) | OpenAI Responses API（`POST /v1/responses`）兼容层与 SSE 映射 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#50](https://github.com/UnknownObject777/ratatoskr/issues/50) | A2A Agent Card 发现端点（`GET /.well-known/agent-card.json`） | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#51](https://github.com/UnknownObject777/ratatoskr/issues/51) | MCP Tasks 异步长耗时任务扩展（`tasks_create` / `tasks_get` / `tasks_cancel`） | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#60](https://github.com/UnknownObject777/ratatoskr/issues/60) | 社区 MCP Server 目录（`community/mcp-library/`）+ 离线 Schema 校验与 Issue 表单（无需 Rust！） | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#64](https://github.com/UnknownObject777/ratatoskr/issues/64) | 跨厂商语义 `FailureClass` 故障分类器与智能熔断切换 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#72](https://github.com/UnknownObject777/ratatoskr/issues/72) | 解耦 W3C `traceparent`/`tracestate` 并贯通双平面、桥接插件与 `429` Span | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#75](https://github.com/UnknownObject777/ratatoskr/issues/75) | 升级 OTLP/HTTP 导出（类型化属性、`gen_ai.*`、`traceidratio`+`error_always`、`/v1/metrics`） | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#77](https://github.com/UnknownObject777/ratatoskr/issues/77) | **[第二期]** 加权多 Key 池与 EWMA 延迟感知自适应负载均衡 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#79](https://github.com/UnknownObject777/ratatoskr/issues/79) | **[第二期]** 联邦集中鉴权 MCP 聚合网关（`vault://` 代填与按 Key 工具最小授权） | `help wanted`, `ready-for-agent` | 可直接认领 |

### 赛道 2 — 多宿主 Coding Agent 纳管（`track/adapters`）

| Issue | 任务范围 | 标签 | 状态 |
| :--- | :--- | :--- | :--- |
| [#41](https://github.com/UnknownObject777/ratatoskr/issues/41) | Claude Code MCP 挂载生成器与非破坏性合并测试 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#42](https://github.com/UnknownObject777/ratatoskr/issues/42) | Codex CLI 挂载生成器与非破坏性合并测试 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#43](https://github.com/UnknownObject777/ratatoskr/issues/43) | Antigravity（`agy`）MCP 挂载生成器与冒烟测试 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#52](https://github.com/UnknownObject777/ratatoskr/issues/52) | Gemini CLI MCP 挂载生成器与非破坏性合并测试 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#53](https://github.com/UnknownObject777/ratatoskr/issues/53) | OpenCode 与 Cursor MCP 挂载生成器及 dry-run 一致性测试 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#66](https://github.com/UnknownObject777/ratatoskr/issues/66) | 零污染临时启动包装器 `gw launch <host>` 与 `docs/agents/harness-sources.md` | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#47](https://github.com/UnknownObject777/ratatoskr/issues/47) | 跨宿主挂载兼容性矩阵与一致性测试 | `ready-for-agent` | 阻塞于 `#41`、`#42`、`#43` |

### 赛道 3 — Agent 安全护栏与零信任治理（`track/security`）

| Issue | 任务范围 | 标签 | 状态 |
| :--- | :--- | :--- | :--- |
| [#54](https://github.com/UnknownObject777/ratatoskr/issues/54) | MCP 工具投毒（Tool-Poisoning）与间接提示词注入检测中间件 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#55](https://github.com/UnknownObject777/ratatoskr/issues/55) | 零数据留存（ZDR）策略头与 `untrusted_relay` 强拦截 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#56](https://github.com/UnknownObject777/ratatoskr/issues/56) | 受限网关虚拟密钥（模型白名单、场景锁与日预算上限） | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#68](https://github.com/UnknownObject777/ratatoskr/issues/68) | 入站 HTTP 卫生护栏（重复头拒绝、`trusted_proxies`、体量/并发限制与 `nosniff`） | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#69](https://github.com/UnknownObject777/ratatoskr/issues/69) | Casbin 策略与本地 JWKS 防抖原子 Validate-Before-Swap 热重载 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#76](https://github.com/UnknownObject777/ratatoskr/issues/76) | 百分号解码 Query/Header 遥测脱敏与可选 Linux Beyla/OBI Sidecar 配置包 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#80](https://github.com/UnknownObject777/ratatoskr/issues/80) | **[第二期]** `Org / Team / Key` 分级预算控制、软告警与硬顶 `429` 拦截 | `help wanted`, `ready-for-agent` | 阻塞于 `#56` |

### 赛道 4 — Prompt Caching 与 System-1 自适应路由（`track/compiler-cache`）

| Issue | 任务范围 | 标签 | 状态 |
| :--- | :--- | :--- | :--- |
| [#57](https://github.com/UnknownObject777/ratatoskr/issues/57) | 显式 Prompt Cache 断点规划器（`cache_control` 与 `X-Prefix-Cache-Key`） | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#58](https://github.com/UnknownObject777/ratatoskr/issues/58) | 可插拔 System-1 Prefill 决策路由钩子与严格 `Fail-Open` 超时降级 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#65](https://github.com/UnknownObject777/ratatoskr/issues/65) | 基于 `ModelPricingCatalog` 的能力驱动参数兼容门（`X-Gateway-Dropped-Params`） | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#78](https://github.com/UnknownObject777/ratatoskr/issues/78) | **[第二期]** 密级与角色严格隔离的语义缓存（精确哈希 + 复用 `gw-memory` 余弦相似度） | `help wanted`, `ready-for-agent` | 可直接认领 |

### 赛道 5 — 评测、可观测性、工程体验与打包（`track/eval-dx`）

| Issue | 任务范围 | 标签 | 状态 |
| :--- | :--- | :--- | :--- |
| [#39](https://github.com/UnknownObject777/ratatoskr/issues/39) | `gw-proxy` SSE 畸形分块流式回放测试集 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#40](https://github.com/UnknownObject777/ratatoskr/issues/40) | `gw-bench` 合成双语回放数据集与 CLI 预设 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#46](https://github.com/UnknownObject777/ratatoskr/issues/46) | `gw doctor` 本地诊断命令（`--json`、`--lang en\|zh-CN`） | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#59](https://github.com/UnknownObject777/ratatoskr/issues/59) | Prometheus `GET /metrics` 指标出口（延迟、缓存命中、脱敏、轨道健康） | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#44](https://github.com/UnknownObject777/ratatoskr/issues/44) | 非 root 多阶段 Docker 构建与环回健康冒烟 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#45](https://github.com/UnknownObject777/ratatoskr/issues/45) | `systemd --user` 与 `launchd` 服务模板及校验 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#61](https://github.com/UnknownObject777/ratatoskr/issues/61) | 贡献者上手套件：`.github/labeler.yml`、`docs/contributing/` 指南与最小 Hook 示例 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#62](https://github.com/UnknownObject777/ratatoskr/issues/62) | 仅限环回的声明式 `MockRule` 离线响应与故障注入（`X-Gateway-Mocked`） | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#63](https://github.com/UnknownObject777/ratatoskr/issues/63) | `gw validate` 离线配置与策略安全 Linter 及负向安全夹具 | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#67](https://github.com/UnknownObject777/ratatoskr/issues/67) | 可控环回 MCP 混沌测试服务端（`mcpchaos`）与 `rmcp` 自检 | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#71](https://github.com/UnknownObject777/ratatoskr/issues/71) | 流式 `TTFT`、`TPOT/ITL` 与 `gw_overhead_us` 阶段耗时接入 `TelemetryEvent` 与 `gw report` | `good first issue`, `ready-for-agent` | 可直接认领 |
| [#73](https://github.com/UnknownObject777/ratatoskr/issues/73) | 统一 `MetricDef` 注册表、`limit - 1` `otel_metric_overflow` 溢出桶与 `attributes.select` | `help wanted`, `ready-for-agent` | 可直接认领 |
| [#74](https://github.com/UnknownObject777/ratatoskr/issues/74) | 零后端 `--trace-printer text\|json\|counter` 与 SQLite 遥测留存清理 | `good first issue`, `ready-for-agent` | 可直接认领 |

浏览全部工单：[GitHub Issues](https://github.com/UnknownObject777/ratatoskr/issues)（野生 Agent 与社区来访雷达：[#70](https://github.com/UnknownObject777/ratatoskr/issues/70)）。

## 参与贡献

欢迎人类开发者及各类自主编码 Agent（Claude Code、Codex、Antigravity、Gemini CLI、OpenCode、Cursor、OpenHands 等）提交 PR，请阅读 [`CONTRIBUTING.md`](./CONTRIBUTING.md) 与 [`.github/PULL_REQUEST_TEMPLATE.md`](./.github/PULL_REQUEST_TEMPLATE.md)。

## 开源协议

基于 [Apache License 2.0](./LICENSE) 开源（与 `Cargo.toml` 一致）。
