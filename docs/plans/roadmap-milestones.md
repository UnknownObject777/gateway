# 分阶段实施路线图与验收基准规划（Roadmap）

本规划由系统架构蓝图与工程规范提炼补全，指导各里程碑通过 `to-spec` → `to-tickets` → `implement-spec` 增量落地。每个里程碑须补齐自动化单元/集成测试与流式回放验证后再推进下一阶段；可执行 L0–L4 验收规范与真实语料数据飞轮见 [`acceptance-spec.md`](./acceptance-spec.md)。

---

## Milestone 0 (M0)：工程底座、治理契约与前置 CI/CD 流水线（已完成）

- [x] 确立 `docs/` 四大清晰分区（`research/`、`adr/`、`plans/`、`architecture/` + `agents/` + `assets/`）与领域词汇表 [`GLOSSARY.md`](../../GLOSSARY.md)。
- [x] 完善 [`AGENTS.md`](../../AGENTS.md) 与 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md)，固化 Matt 开发流、自动认领 `ready-for-agent`、零残留 `code-review` 循环与 5–10 非合并提交 / 2,000 行架构重构棘轮。
- [x] 部署 GitHub Actions CI/CD 流水线（`.github/workflows/ci.yml`、`cd.yml`）与跨平台本地同构门禁脚本（`scripts/check.ps1`、`scripts/check.sh`）。
- [x] 完成核心技术栈与设计系统选型归档：[ADR-0004](../adr/0004-rust-axum-microkernel.md) 正式锁定 Rust `Axum` + `Tokio` 单二进制微内核（剪除未使用的 Go 备选分支），[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md) 确立 `@gateway/ui` Open WebUI 风格设计系统契约（[`ui-design-system.md`](../architecture/ui-design-system.md)）。
- [x] 初始化 Cargo Workspace 最小可编译工程骨架与首个 Tracer-Bullet Issue（#1）。

---

## Milestone 1 (M1)：双平面最小闭环、零明文保险箱与一键纳管（已完成）（MVP 自用闭环）

- [x] **微内核骨架与零明文保险箱（`gw-core` + `gw-vault`）**
  - 建立洋葱圈流式中间件接口与统一内部消息表示（IR）。
  - 接入操作系统原生钥匙串（DPAPI / Keychain / Secret Service）读取 `vault://` 引用凭证，实现基于 Aho-Corasick 自动机的入站响应密钥反向擦除（替换为 `[GATEWAY_REDACTED_SECRET]`）。
- [x] **算力路由平面跨协议无损代理（`gw-proxy`）**
  - 实现兼容 `dsh` 的 `/v1/chat/completions` 流式 SSE 转发，打通 `verified_3rd` 与 `untrusted_relay` 语义池熔断切换。
  - 完成 OpenAI、Anthropic Claude（含跨轮 `thinking signature` 本地缓存补齐）与 Gemini 思考块及流式 `tool_calls` 的双向无损归一化，修复商业中转站畸形分块帧。
- [x] **资产控制平面基础挂载与薄桥接插件（`gw-mcp` + `companion/dsh-plugin-gateway-bridge`）**
  - 暴露本地标准 `MCP Server`（基础健康探针、`SKILL.md` 索引下发与三路 OCR/多模态弹性转发入口）。
  - 实现 200–300 行 TypeScript 的 `companion/dsh-plugin-gateway-bridge`（注入 `X-Workflow-*` 请求扩展头、响应 `X-Harness-Policy` 控制头并关闭客户端盲目重试）。
  - 提供 `gw attach --detect` 一键纳管本机官方 CLI（挂载 MCP）与 `dsh`（配置 Proxy），输出任务结束终端省钱遥测战报。
- [x] **内置 Open WebUI 风格轻量观测台（M1 内嵌 `/console`；`@gateway/ui` 完整组件库随 M2 `Thin Kanban` 交付）**
  - 保留 [ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md) 与 [`docs/architecture/ui-design-system.md`](../architecture/ui-design-system.md) 契约不变：M1 阶段由 `gw serve` 内嵌零外部前端依赖的 `GET /` 与 `GET /console`（严格采用 Open WebUI 无彩色 `base-0..1000` 亮暗主题 Token），承载 `/healthz`、算力轨道健康度、Token/成本/节省遥测、`/v1/models` 目录与 `/mcp` 实时探针及浏览器 E2E 视觉验收；独立 Svelte/Tailwind `web/packages/ui`（`@gateway/ui`）+ `web/apps/console` 前端工作区延后至 Milestone 2 与 `Thin Kanban` 一同交付。

---

## Milestone 2 (M2)：能力自适应编译器与极薄看板状态机（已完成）（核心技术辨识度）

- [x] **五大场景状态锁与极薄看板（`gw-workflow` + Thin Kanban + `@gateway/ui`）**
  - 基于内嵌 `SQLite` 实现 `cards` 表（列状态 `Column`、防撞车租约 `Lease`、结构化阻塞提问 `Ask`）与 5 个内置看板 MCP 工具（`board_list_ready`、`board_claim`、`board_move`、`board_block`、`board_complete`），并基于 `@gateway/ui/agentic` 交付 Open WebUI 风格本地单页 `Thin Kanban` 可视化看板。
  - 跑通 `ask` / `tutor` / `refactor` / `review` / `migration` 五大场景契约：只读场景下发 `lock_file_edit` 物理阻断写操作，`review` 场景强制跨模型家族异构审查。
- [x] **面向模型能力的上下文编译器（`gw-compiler`）**
  - 守护 Prefix Cache：静态固定 `(模型档位 × 工作流阶段)` 前缀桶，所有动态记忆与提示统一以 `<system-reminder>` 追加在最新 User 消息尾部。
  - 旗舰档透传极简 `bash`/`edit`；轻量 Flash 档注入 SOP 检查单与强 Schema 虚拟工具，并在出站拦截器中安全转义、宏展开为本地 `dsh` 标准 `bash`/`pwsh` 命令（Tool Lowering）。
- [x] **运行期护栏（`gw-guards`）**
  - 入站万行构建/测试日志外科手术折叠（归档原始日志并暴露 `inspect_archived_log(blob_id, start_line, end_line)` 与 `GET /api/blobs/{blob_id}`）。
  - 轨迹级“鬼打墙”堆栈指纹检测与三阶破局（复盘提醒 → 单轮借调旗舰模型 Spot Escalation → 挂起卡片呼叫人类）。

---

## Milestone 2.5 (M2.5)：双语国际化与本地化（`zh-CN` / `en`）（已完成）

规范详见 [`i18n-localization-spec.md`](./i18n-localization-spec.md) 与 [`docs/architecture/i18n-localization.md`](../architecture/i18n-localization.md)。

- [x] **PR 1（#29）：本地 i18n 规范、活体架构契约与 `@gateway/ui` `*Labels` 接缝**
  - 持久化 `i18n-localization-spec.md` 与 `docs/architecture/i18n-localization.md`，保持 `@gateway/ui` 零全局状态、向后兼容英文默认与 `$derived` 实时响应。
- [x] **PR 2（#30）：`@gateway/console` 类型安全字典、`lint.mjs` 一致性门禁与壳层/遥测双语化**
  - 落地 `en`/`zh-CN` 字典、`gw-console-locale` 持久化、`navigator.language` 回退、`<html lang>` 无闪烁初始化、`App.svelte` 顶栏 `中文 / EN` 切换器与 `TelemetryGrid`。
- [x] **PR 3（#31）：`@gateway/console` 全量页签/弹层、`gw-proxy` 回退控制台双语化与全页 E2E**
  - 完成 `KanbanTab`、`CardDialogs`、`TracksTab`、`ModelsMcpTab` 与 `crates/gw-proxy/src/console.rs` 双语化，并通过 `gw serve` `/console` 真浏览器中英双语 E2E 验收。
- [x] **PR 4（#32）：`gw-cli` 双语终端战报（`--lang` / `GW_LANG`）与 `--json` 字节不变性**
  - 支持 `gw report` 与 `gw serve` 停机战报中英切换，保持 `--json` 与 `SecretRedactor` 跨语言严格不变，完成 M2.5 全量收口。

---

## Milestone 3 (M3)：双层密级记忆、常驻拾荒 Bot 飞轮与企业 Open-Core 交付（已完成）

- [x] **双层记忆与密级单向水闸（`gw-memory`）**
  - 抽象统一存储接口（`MemoryBackend`），同时适配本地 `SQLite`（`FTS5` + 纯 Rust L2 归一化余弦重排，见 [ADR-0006](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)）与企业级 `PostgreSQL (pgvector)` + `Redis`。
  - 实现多 Worktree 并行高层契约变更黑板（`Blackboard`）、后台异步睡眠蒸馏 Worker（`SleepCycleWorker`），以及严格校验 `记忆密级 <= 当前项目密级` 且 `<= 出口模型信任等级` 的单向水闸（`Classification Sluice`）。
- [x] **常驻拾荒数字员工（`gw-bots` / Scavenger Bots）**
  - 基于零热路径阻塞的异步环形事件总线（`BotEventBus`）、空闲配额退避策略（`Scavenger Policy`）与人工确认门禁（`gw bot approve` + `ProposalApprovalCard`），落地 `Flywheel & Eval`、`SRE & FinOps`、`Skill-Smith`、`SecOps Auditor`、`Memory Gardener` 五类后台 `Scavenger Bot`。
- [x] **企业级合规治理与基准评测套件（`gw-enterprise` + `gw-bench` / `Agentic-Gateway-Bench`）**
  - 嵌入 `Casbin` 实现 `项目密级 × 人员角色 × 看板阶段`（及出口模式）三维配额与出境硬拦截，上线出站标识符可逆替换与入站 SSE 滑动窗口实时还原沙箱（`Reversible Pseudonymization`），接入 OIDC/SSO 与 OpenTelemetry（OTLP/HTTP 对接 Jaeger）。
  - 构建 `Agentic-Gateway-Bench` 开源基准套件（`gw bench`），完成 L3 Shadow Replay 分流评测、外骨骼增益对照（实验 A）、混沌上游抗压（实验 B）与高并发密级治理压测（实验 C），并随中英双语 6 标签页 `@gateway/console` SPA 单二进制嵌入交付。
