# Milestone 2.5 双语国际化与本地化规范（`zh-CN` / `en`）

本规范定义 Agentic AI Gateway 在 **Milestone 2.5（M2.5）** 阶段落地中英双语（`zh-CN` / `en`）界面与终端报告的永久架构契约、严格非本地化边界与四阶段增量交付矩阵。

- **路线图归属**：[`roadmap-milestones.md`](./roadmap-milestones.md)（`Milestone 2.5`）
- **活体架构契约**：[`i18n-localization.md`](../architecture/i18n-localization.md)、[`ui-design-system.md`](../architecture/ui-design-system.md)
- **领域术语来源**：[`GLOSSARY.md`](../../GLOSSARY.md)
- **设计系统决策**：[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)

---

## 1. 目标与总体原则

1. **受众与语言集合**：面向多智能体并行研发工程师，全量支持 **简体中文（`zh-CN`）** 与 **英文（`en`）**，在 Web 控制台支持免刷新实时切换，在 `gw-cli` 人类终端战报支持按语言输出。
2. **零外部运行时膨胀**：`@gateway/ui` 与 `@gateway/console` 均不引入任何第三方 i18n 运行时库（零额外 `dependencies`）；Rust `gw-cli` 不引入额外国际化 crate。
3. **默认向后兼容**：`@gateway/ui` 组件缺省 `labels` 时渲染英文默认文案；`gw-cli` 未指定 `--lang` 与 `GW_LANG` 时默认英文输出，确保既有自动化测试与调用方契约不变。
4. **领域术语对齐**：中文译文严格遵循 [`GLOSSARY.md`](../../GLOSSARY.md)（保留或对照 `Thin Kanban`、`Card Lease`、`Workflow Scene`、`Compute Track`、`Tool Output Folding`、`Classification Sluice`、`Spot Escalation` 等规范词）。

---

## 2. 分层架构边界

### 2.1 `@gateway/ui` 零全局状态 `*Labels` 接缝（PR 1）

- **深模块隔离**：`web/packages/ui`（`@gateway/ui`）是纯展示与交互原语组件库，**严禁**导入全局 i18n store、访问 `localStorage` / `navigator` / `document.documentElement.lang`，或引用 `@gateway/console` 与第三方 i18n 库。
- **可选局部覆盖**：所有含用户可见文本或 ARIA 标签的组件（`SensitiveInput`、`Modal`、`Drawer`、`ConfirmDialog`、`AppSidebarShell`、`Toaster`、`ResizableSidePanel`、`DropdownMenu`、`KanbanBoard`、`KanbanCard`、`ArchivedLogViewer`、`ProposalApprovalCard`、`ReasoningCollapsible`、`ToolCallTrace`、`TrackStatusBadge`）均暴露 `labels?: Partial<...Labels>` 属性，并在 `web/packages/ui/src/labels.ts` 集中定义精确接口与 `DEFAULT_*_LABELS` 英文常量。
- **实时响应式合并**：组件内部必须使用 Svelte 5 `$derived({ ...DEFAULT_*_LABELS, ...labels })` 计算 `mergedLabels`，确保上层切换语言时 DOM 文本与 `aria-label` 立即更新。
- **显式顶层 Prop 优先**：对于已提供顶层文案属性的历史接口（`ConfirmDialog.confirmLabel` / `cancelLabel`、`SensitiveInput.placeholder` / `ariaLabel`、`DropdownMenu.label`），遵循 `explicitTopLevelProp ?? mergedLabels.field` 优先级。

### 2.2 `@gateway/console` 类型安全字典与 CI 一致性门禁（PR 2 & PR 3）

- **目录布局（`web/apps/console/src/lib/i18n/`）**：
  - `en.ts`：纯静态字面量 `export const en = { ... } as const;`（零运行时导入）。
  - `types.ts`：`ConsoleLocale = 'en' | 'zh-CN'`、`LOCALE_STORAGE_KEY = 'gw-console-locale'`、`WidenStrings<T>` 与 `TranslationCatalog = WidenStrings<typeof en>`。
  - `zh-CN.ts`：满足 `TranslationCatalog` 的完整中文翻译表。
  - `parity.ts`：纯函数 `validateCatalogParity(enCatalog, zhCatalog)`，供 `web/apps/console/scripts/lint.mjs` 与 Vitest 共用。
  - `locale-state.ts`：语言规范化（`normalizeLocale`）、初始探测（`detectInitialLocale`）、DOM 同步（`syncLocaleToDom`）、切换持久化（`selectLocale`）、单遍占位符插值（`formatMessage`，防止参数值含 `{...}` 引发二次插值）、仅用于 UI 展示的枚举格式化器，以及面向 `@gateway/ui` 的 `build*Labels(locale)` 适配器。
- **持久化与回退优先级**：
  1. 读取 `localStorage.getItem('gw-console-locale')`（包裹在 `try/catch` 中兼容受限存储环境）。
  2. 回退读取 `navigator.language` / `navigator.languages?.[0]`：匹配 `zh` / `zh-*` / `zh_*`（大小写不敏感）时解析为 `'zh-CN'`，否则 `'en'`。
  3. 默认回退 `'en'`。
- **无闪烁 `<html lang>` 同步**：`web/apps/console/index.html` `<head>` 内联脚本在首帧渲染前同步写入 `document.documentElement.lang`；运行时切换通过 `syncLocaleToDom(locale, true)` 同步更新 `<html lang>`、`document.title` 与 `localStorage`。
- **CI 静态门禁（`web/apps/console/scripts/lint.mjs`）**：在 `--lint` / `--all` 模式下通过 TypeScript 编译并在受限 `node:vm` 上下文加载 `en.ts` 与 `zh-CN.ts`，强制校验：（1）双向键路径 100% 对等；（2）每个叶子值为非空字符串；（3）每组译文的 `{placeholder}` 占位符集合完全一致。

### 2.3 `crates/gw-proxy/src/console.rs` 内置回退观测台（PR 3）

- 当构建期未内嵌 `web/apps/console/dist` 时，`gw-proxy` 提供零外部依赖的回退 HTML `/console` 页面：
  - 保留现有 Rust 集成测试依赖的英文初始静态字面量（`"Agentic AI Gateway — Observability Console"`、`"Probe /v1/models"`、`"Probe /mcp"`、`id="probe-healthz"`、`id="probe-models"`、`id="probe-mcp"`、`--color-base-900` 等）。
  - 在 `.actions` 工具栏新增 `#toggle-lang`（`中文 / EN`）按钮，结合 `data-i18n` 标记、`gw-console-locale` 与 `navigator.language` 探测、`<html lang>` 同步，以及脚本状态缓存（`lastHealthzData` / `lastModelsData`），支持点击后立即重绘静态与动态观测数据。

### 2.4 `crates/gw-cli` 双语终端报告（PR 4）

- **CLI 与环境变量**：`ReportArgs` 与 `ServeArgs` 新增 `--lang <en|zh>`（`value_name = "en|zh"`），支持 `GW_LANG` 环境变量。
- **优先级与 Fail-Closed 校验**：`resolve_cli_lang(flag, env_val)` 严格按 `--lang` > `GW_LANG` > `CliLang::En` 解析；接受 `en`/`en-us`/`en_us` 与 `zh`/`zh-cn`/`zh_cn`（忽略首尾空白与大小写）；显式传入空值或未知语言代码时在启动/命令执行前失败返回 `CliError::InvalidArgument`。
- **报告渲染与脱敏一致性**：`gw report` 非 JSON 模式与 `gw serve` 优雅停机汇总调用 `format_terminal_report_with_lang(&snapshot, lang)`，并统一经过 `SecretRedactor`（`[GATEWAY_REDACTED_SECRET]`）擦除；`track_id`、数字指标与 `$0.xxxxxx` USD 金额保持精确原样。

---

## 3. 严格非本地化区（Prefix Cache、线缆协议与机器输出不变式）

无论浏览器 Locale、`localStorage`、`--lang` 或 `GW_LANG` 如何设置，以下表面**必须保持 100% 字节级不变**：

1. **LLM 上下文与 Prefix Cache（`gw-compiler`、`gw-guards`）**：`(model_tier × workflow_scene)` 静态系统提示词前缀、`<system-reminder>` 结构标记、SOP 模板及虚拟工具 JSON Schema。
2. **HTTP 扩展头与 REST / MCP 线缆载荷（`gw-proxy`、`gw-mcp`、`gw-core`、`gw-workflow`）**：
   - `X-Workflow-*`、`X-Project-Classification`、`X-Harness-Policy`、`X-Active-Tier`、`X-Route-Trust-Level`、`X-Card-Lease`、`X-Origin-Model`、`X-Target-Shell`、`X-Local-Diagnostics`。
   - `/healthz`、`/v1/models`、`/v1/chat/completions`、`/api/kanban/cards*`、`/api/blobs/{blob_id}` 与 `/mcp` 的 JSON 键名、枚举线缆值及工具名。
   - 看板流转审计默认原因字符串（如 `'Approved at Human Gate'`、`'Returned from Human Gate'`）。
3. **机器可读 CLI 输出（`gw-cli`）**：`gw report --json` 在 `--lang en`、`--lang zh` 与 `GW_LANG=zh-CN` 下标准输出必须**字节完全一致**。
4. **用户与运行期原始数据 + 脱敏标记**：卡片标题/描述、`ask_blocker` 提问与选项、`track_id`、`model.id`、`blob_id`、归档日志内容、`vault://` 协议前缀徽章、后端原始错误及 `SecretRedactor` 固定标记 `[GATEWAY_REDACTED_SECRET]` 均不做翻译。

---

## 4. 四阶段 PR 交付矩阵与工单映射（已完成）

Parent `[Spec]` Issue：**#28**（`[M2.5] Bilingual zh-CN / en Internationalization & Localization`），已按四阶段顺序全量交付并永久保留本规范作为活体契约索引：

| PR 序号 | 关联 Issue | 状态 | 分支 / Worktree | 职责范围与核心交付物 | 关键验收门禁 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **PR 1** | **#29** | 已交付 | `feat/m2.5-pr1-i18n-spec-ui-labels`（`.worktrees/i18n-pr1`） | 落盘本规范与 [`i18n-localization.md`](../architecture/i18n-localization.md)，更新 [`ui-design-system.md`](../architecture/ui-design-system.md)；在 `@gateway/ui` 实现 `labels.ts`（16 个 `*Labels` 接口 + 15 个 `DEFAULT_*_LABELS` 常量）并接入全部 15 个含文本组件与 `kanban-columns.ts` | `./scripts/check.ps1` 全绿；`@gateway/ui` 覆盖英文默认、中文局部覆盖、`$derived` 实时响应与 ARIA 测试；Playwright 浏览器实测截图归档至 `docs/assets/e2e/issue-29-*.png` |
| **PR 2** | **#30** | 已交付 | `feat/m2.5-pr2-console-core`（`.worktrees/i18n-pr2`） | 落地 `web/apps/console/src/lib/i18n/` 全套字典/类型/一致性校验/状态引擎、`index.html` No-FOUC `lang` 初始化、`lint.mjs` CI 门禁、`App.svelte` 壳层与 `TelemetryGrid.svelte` 双语化及顶栏 `中文 / EN` 切换器 | `./scripts/check.ps1` 全绿；`lint.mjs` 拦截缺键/多余键/空串/占位符失配；Vitest 验证探测优先级与顶栏切换；Playwright 实测截图归档至 `docs/assets/e2e/issue-30-*.png` |
| **PR 3** | **#31** | 已交付 | `feat/m2.5-pr3-console-tabs-e2e`（`.worktrees/i18n-pr3`） | 完成 `App.svelte` 子视图 `{locale}` 透传、`KanbanTab` / `CardDialogs` / `TracksTab` / `ModelsMcpTab` 全量双语化，以及 `crates/gw-proxy/src/console.rs` 回退控制台双语化与动态数据缓存重绘 | `./scripts/check.ps1` + `cargo build --release --locked` 全绿；针对真实 `gw serve` `/console` 运行 Playwright 中英双语全页 E2E 验收并归档 `docs/assets/e2e/issue-31-*.png` |
| **PR 4** | **#32** | 已交付 | `feat/m2.5-pr4-cli-report-closeout`（`.worktrees/i18n-pr4`） | 实现 `gw-cli` `CliLang` 与 `resolve_cli_lang`、`gw report --lang` / `GW_LANG` 双语终端战报、`gw serve` 停机双语战报、`--json` 不变性及跨语言密钥脱敏验证；更新 [`gateway-bridge-protocol.md`](../architecture/gateway-bridge-protocol.md) 与路线图收口 | `./scripts/check.ps1` + `cargo test` + `cargo clippy -- -D warnings` 全绿；CLI E2E 与浏览器报告验收截图归档至 `docs/assets/e2e/issue-32-*.png`；关闭 #32 与 #28 |
