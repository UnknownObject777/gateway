# 双语国际化与本地化契约（`i18n-localization`）

本契约定义 Agentic AI Gateway 在 Web UI（`@gateway/ui`、`@gateway/console`）、内置回退观测台（`gw-proxy`）与命令行终端报告（`gw-cli`）中的双语（`zh-CN` / `en`）公开接口接缝、一致性门禁与严格非本地化边界。

- **实施规范**：[`i18n-localization-spec.md`](../plans/i18n-localization-spec.md)
- **关联界面契约**：[`ui-design-system.md`](./ui-design-system.md)
- **领域术语来源**：[`GLOSSARY.md`](../../GLOSSARY.md)

---

## 1. `@gateway/ui` `*Labels` 接缝契约（已落地）

`web/packages/ui`（`@gateway/ui`）严格维持无业务逻辑、无全局状态与零外部运行时依赖边界（见 [`ui-design-system.md`](./ui-design-system.md) §1.2）：

1. **禁止全局状态与环境嗅探**：`@gateway/ui` 源码中禁止引入全局 i18n store、访问 `localStorage`、`navigator`、`document.documentElement.lang` 或导入 `@gateway/console`。
2. **统一局部 Props 接缝（`src/labels.ts`）**：
   - 所有包含内置可读文案或 ARIA 标签的公开组件均接受可选 `labels?: Partial<...Labels>` 属性，并在 `web/packages/ui/src/labels.ts` 导出对应接口与 `DEFAULT_*_LABELS` 英文默认常量：
     - 看板与代理原语：`KanbanColumnLabel`、`KanbanCardLabels`、`KanbanBoardLabels`、`ArchivedLogViewerLabels`、`ProposalApprovalCardLabels`、`ReasoningCollapsibleLabels`、`ToolCallTraceLabels`、`TrackStatusBadgeLabels`（其中 `KanbanBoard` 通过 `resolveKanbanColumns(showDone, labels?.columns)` 动态解析列标题并向 `KanbanCard` 透传 `labels?.card`）。
     - 原子与布局原语：`SensitiveInputLabels`（`vault://` 协议徽章保持非本地化）、`ModalLabels`、`DrawerLabels`、`ConfirmDialogLabels`（转发 `closeAriaLabel` 至内部 `Modal`）、`AppSidebarShellLabels`、`ToasterLabels`、`ResizableSidePanelLabels`、`DropdownMenuLabels`。
3. **Svelte 5 `$derived` 实时响应不变式**：组件内部必须使用 `$derived({ ...DEFAULT_*_LABELS, ...labels })` 计算 `mergedLabels`，保证宿主切换语言时所有可见文本与 `aria-label` 无刷新实时更新。
4. **顶层显式 Prop 优先级**：当组件同时提供历史顶层文案属性时，按 `explicitTopLevelProp ?? mergedLabels.field` 解析，确保现有调用方与测试 100% 向后兼容。

<!-- code-anchor: web/packages/ui/src/labels.ts -->
<!-- code-anchor: web/packages/ui/src/index.ts -->
<!-- code-anchor: web/packages/ui/src/primitives/index.ts -->
<!-- code-anchor: web/packages/ui/src/layout/index.ts -->
<!-- code-anchor: web/packages/ui/src/agentic/index.ts -->
<!-- code-anchor: web/packages/ui/src/agentic/kanban-columns.ts -->

---

## 2. `@gateway/console` 字典与一致性门禁契约（PR 2 & PR 3 增量锚定）

- **类型系统与状态边界（`web/apps/console/src/lib/i18n/`）**：
  - `ConsoleLocale = 'en' | 'zh-CN'`；存储键固定为 `gw-console-locale`。
  - `TranslationCatalog = WidenStrings<typeof en>` 确保 `zh-CN.ts` 在 TypeScript 编译期与 `en.ts` 结构同构；`validateCatalogParity` 在 `web/apps/console/scripts/lint.mjs` 中以隔离 `node:vm` 沙箱执行键路径对等、非空叶子串及 `{placeholder}` 占位符集合校验。
  - `detectInitialLocale()` 按 `localStorage['gw-console-locale']` → `navigator.language`（`zh*` 归约为 `'zh-CN'`）→ `'en'` 解析；`web/apps/console/index.html` `<head>` 内联脚本在首帧前同步设置 `<html lang>`。
  - `formatMessage(template, params)` 执行单遍正则替换，防止参数值内嵌 `{...}` 产生二次展开。
  - 枚举格式化函数（含 `WorkflowScene`、`ProjectClassification`、`KanbanColumn`、`RouteTrustLevel`、`TrackCircuitState`、`ActiveTier`、`HarnessPolicy`、`MemoryKind` 与 `BotKind`）仅转换 UI 展示文本，禁止改写发送至 `/api/kanban/cards*`、`/api/blobs/*`、`/api/{memory,blackboard,bots,governance,bench}/*` 或 `/mcp` 的原始枚举字段；M3 新增的 `Memory & Blackboard`、`Scavenger Bots`（含 `ProposalApprovalCard` `labels` 透传、`Scavenger Policy` 与 `MorningBrief` 计数指标）与 `Governance & Bench`（含三维配额徽章与 `BenchTriageSamplesTable`）三大页签同步纳入 `en` / `zh-CN` 同构字典与 `validateCatalogParity` 门禁。

<!-- code-anchor: web/apps/console/index.html -->
<!-- code-anchor: web/apps/console/src/lib/i18n/types.ts -->
<!-- code-anchor: web/apps/console/src/lib/i18n/en.ts -->
<!-- code-anchor: web/apps/console/src/lib/i18n/zh-CN.ts -->
<!-- code-anchor: web/apps/console/src/lib/i18n/parity.ts -->
<!-- code-anchor: web/apps/console/src/lib/i18n/locale-state.ts -->
<!-- code-anchor: web/apps/console/src/lib/i18n/index.ts -->
<!-- code-anchor: web/apps/console/src/App.svelte -->
<!-- code-anchor: web/apps/console/src/components/TelemetryGrid.svelte -->
<!-- code-anchor: web/apps/console/src/components/KanbanTab.svelte -->
<!-- code-anchor: web/apps/console/src/components/CardDialogs.svelte -->
<!-- code-anchor: web/apps/console/src/components/TracksTab.svelte -->
<!-- code-anchor: web/apps/console/src/components/ModelsMcpTab.svelte -->
<!-- code-anchor: web/apps/console/src/components/MemoryBlackboardTab.svelte -->
<!-- code-anchor: web/apps/console/src/components/BlackboardBroadcastPanel.svelte -->
<!-- code-anchor: web/apps/console/src/components/ScavengerBotsTab.svelte -->
<!-- code-anchor: web/apps/console/src/components/GovernanceBenchTab.svelte -->
<!-- code-anchor: web/apps/console/src/components/BenchTriageSamplesTable.svelte -->
<!-- code-anchor: web/apps/console/scripts/lint.mjs -->

---

## 3. `gw-proxy` 回退观测台与 `gw-cli` 终端战报契约（PR 3 & PR 4 增量锚定）

- **`gw-proxy` 回退 `/console`（`crates/gw-proxy/src/console.rs`）**：保留现有 Rust 测试断言所依赖的英文初始静态字面量与 DOM ID，通过 `data-i18n` 与 `#toggle-lang`（`中文 / EN`）共享 `gw-console-locale` 与 `navigator.language` 探测逻辑，并在切换时重绘缓存的 `/healthz` 与 `/v1/models` 数据。

<!-- code-anchor: crates/gw-proxy/src/console.rs -->
- **`gw-cli` `CliLang` 契约（`crates/gw-cli/src/{cli,report,serve}.rs`）**：
  - `gw report` 与 `gw serve` 接受 `--lang <en|zh>` 并读取 `GW_LANG`，由 `resolve_cli_lang(flag, env_val)` 按 `--lang` > `GW_LANG` > `CliLang::En` 解析。
  - 对显式传入的无效/空语言参数执行 Fail-Closed 拒绝（`CliError::InvalidArgument`），且 `gw serve` 在绑定 TCP 端口前完成前置校验。
  - 终端人类战报与 `gw report --json` 输出前均须经统一预注册全部轨道及 M3 `vault://` 引用的 `SecretRedactor`（`[GATEWAY_REDACTED_SECRET]`）脱敏，且 `gw report --json` 保持跨语言（`--lang en` / `--lang zh`）字节级一致。

<!-- code-anchor: crates/gw-cli/src/cli.rs -->
<!-- code-anchor: crates/gw-cli/src/report.rs -->
<!-- code-anchor: crates/gw-cli/src/serve.rs -->

---

## 4. 严格非本地化区（Strict Non-Localization Zones）

以下契约面在任何语言配置下均**不得翻译或改写**：

1. **Prefix Cache 与模型上下文**：`gw-compiler` / `gw-guards` 静态系统提示词前缀、`<system-reminder>` 结构标记、SOP 模板及虚拟工具 JSON Schema。
2. **HTTP 扩展头与 REST/MCP 线缆协议**：`X-Workflow-*`、`X-Project-Classification`、`X-Harness-Policy`、`X-Active-Tier`、`X-Route-Trust-Level`、`X-Card-Lease`、`X-Origin-Model`、`X-Target-Shell`、`X-Local-Diagnostics`，REST/MCP JSON 键名与线缆枚举值，以及看板流转默认审计原因（`'Approved at Human Gate'`、`'Returned from Human Gate'`）。
3. **机器可读 CLI 输出与密钥脱敏标记**：`gw report --json`、`gw bot --json`、`gw bench --json` stdout、卡片与日志原始运行数据、`TriageRecordOutput` 六字段 Schema 键名、`vault://` 协议前缀徽章及 `SecretRedactor` 替换标记 `[GATEWAY_REDACTED_SECRET]`。
