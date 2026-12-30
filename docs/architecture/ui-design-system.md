# 前端设计系统与 `@gateway/ui` 组件库契约（`ui-design-system`）

本契约定义本仓库所有 Web 可视化界面（本地 `127.0.0.1` **Thin Kanban** 单页看板、网关观测与配置控制台、`FinOps` 算力遥测大盘、`Scavenger Bot` 提案审批台、`Flight Recorder` 轨迹查看器）必须遵循的 **Open WebUI 同款设计系统与内部组件库（`@gateway/ui`）公开边界**。

- **决策依据**：[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)
- **视觉基线溯源**：[`docs/research/2026-12-28-open-webui-design-system-extraction.md`](../research/2026-12-28-open-webui-design-system-extraction.md)

---

## 1. 模块边界与不变式（Invariants）

1. **净室零拷贝边界（Clean-Room Isolation）**：
   - `@gateway/ui` 仅依据本契约定义的 CSS 变量数学模型、几何尺寸与无障碍状态机自行实现，**严禁复制** `.reference/open-webui` 中的源码文件、图标商标、Splash 静态资源或任何受 Open WebUI 自定义许可证品牌条款约束的标识符。
2. **零业务逻辑耦合（Zero Business Logic Seam）**：
   - `web/packages/ui`（包名 `@gateway/ui`）是纯展示与交互原语深模块（Deep Module），**严禁直接依赖**网关 HTTP/SSE 客户端、MCP RPC 状态库、路由上下文或全局业务 Store（含全局 i18n Store、`localStorage`、`navigator` 或 `document.documentElement.lang`）；所有业务数据、动作与本地化文案一律通过显式类型化 `props`（含可选 `labels?: Partial<...Labels>` 接缝）与回调事件传入。
3. **单一视觉出口（Single UI Source of Truth）**：
   - 上层前端应用（如 `web/apps/console`）仅允许通过 `@gateway/ui` 公开入口导入组件与主题样式；**严禁**在应用层引入异构视觉组件库（Ant Design、Material UI、Chakra UI 或未按本契约覆写 Token 的默认 Shadcn 样式），**严禁**在业务页面硬编码 Hex/RGB 色值或使用带蓝偏色的 Tailwind `slate-*` / `zinc-*` 替代 `base-*` 语义阶梯。

---

## 2. CSS Design Tokens 公开契约（`@gateway/ui/tokens.css`）

所有组件与页面布局统一消费以下 CSS Custom Properties 契约：

### 2.1 色彩阶梯与双种子动态混色契约

| Token 名称 | 默认基底（无彩色 OKLCH, `C = 0`） | 动态主题混色规则（`--app-bg` / `--app-fg` 激活时） | 典型语义职责 |
| :--- | :--- | :--- | :--- |
| `--color-base-0` | `#ffffff` | Light: `0% fg` / Dark: `100% fg` | 亮色主卡片底色 / 暗色最高对比度文字与激活开关底色 |
| `--color-base-50` | `oklch(0.98 0 0)` | Light: `2% fg` / Dark: `97.5% fg` | 亮色次级面板、悬浮项浅底（`/40`–`/60`） |
| `--color-base-100` | `oklch(0.94 0 0)` | Light: `6% fg` / Dark: `92.5% fg` | 亮色发丝边框、胶囊次级背景 |
| `--color-base-200` | `oklch(0.92 0 0)` | Light: `8% fg` / Dark: `90% fg` | 亮色默认分割线、浮动舱边框（`/60`） |
| `--color-base-300` | `oklch(0.85 0 0)` | Light: `15% fg` / Dark: `81.25% fg` | 亮色未激活 `Switch` 轨道、滚动条滑块 |
| `--color-base-400` | `oklch(0.77 0 0)` | Light: `23% fg` / Dark: `71.25% fg` | 占位符文本（Placeholder）、`shimmer` 基础字色 |
| `--color-base-500` | `oklch(0.69 0 0)` | Light: `31% fg` / Dark: `61.25% fg` | 次要说明文字（Muted Text / Icon） |
| `--color-base-600` | `oklch(0.51 0 0)` | Light: `49% fg` / Dark: `38.75% fg` | 正文弱化引用、次级标签 |
| `--color-base-700` | `oklch(0.42 0 0)` | Light: `58% fg` / Dark: `27.5% fg` | 亮色正文 / 暗色未激活 `Switch` 轨道与滚动条 |
| `--color-base-800` | `oklch(0.32 0 0)` | Light: `68% fg` / Dark: `15% fg` | 暗色下拉菜单悬停项（`/60`）、行内代码底色 |
| `--color-base-850` | `oklch(0.27 0 0)` | Light: `73% fg` / Dark: `8.75% fg` | **标志性暗色中间阶**：暗色下拉菜单底色、卡片/模态发丝边框 |
| `--color-base-900` | `oklch(0.18 0 0)` | Light: `80% fg` / Dark: `0% fg` (`#121212`) | 亮色主标题与主按钮底色 / **暗色主工作区与模态框底色** |
| `--color-base-950` | `oklch(0.14 0 0)` | Light: `84% fg` / Dark: `mix(bg, black 20%)` | 暗色侧边栏深底、深层 Tooltip 底色 |
| `--color-base-1000` | `#000000` | Light: `100% fg` / Dark: `mix(bg, black 60%)` | 模态遮罩基底（`/45` 亮、`/60` 暗）、OLED 纯黑画布 |

**主题模式状态机契约**：
- 根节点 `<html class="light | dark">`（可选叠加 `high-contrast` 类）控制主题状态；在 `<head>` 内置同步无闪烁初始化脚本（No-FOUC）。
- 内置三档标准预设：`light`（`#ffffff` / `#000000`）、`dark`（`#121212` / `#ffffff`）、`oled-dark`（`#000000` / `#ffffff`）及 `system` 跟随系统。
- **单色主强调原则**：主按钮（Primary CTA）与选中态控件默认采用反差单色（`bg-base-900 text-base-0 dark:bg-base-0 dark:text-base-1000`）；彩色仅限四类语义态（`info` 蓝、`success` 绿、`warning` 琥珀/黄、`error` 红，徽章底色统一 `20%` Alpha，Callout 底色 `8%–10%` Alpha）与键盘焦点环（`2px solid` 蓝色内缩焦点环）。

### 2.2 排版、圆角与动效契约

- **排版与全局缩放**：
  - `--font-sans`: `'Inter', -apple-system, BlinkMacSystemFont, system-ui, sans-serif`（`font-variant-ligatures: no-contextual`）。
  - `--font-mono`: `'JetBrains Mono', ui-monospace, SFMono-Regular, monospace`。
  - `--app-text-scale`: 默认 `1`（支持 `0.85`–`1.25` 连续调节），根字号 `calc(1rem * var(--app-text-scale, 1))`。
  - 标准字号密度：菜单/边栏项 `0.8125rem`（`13px`）、正文/Prose `0.90625rem`（`14.5px`）、折叠状态头 `0.9375rem`（`15px`）、徽章/快捷键提示 `0.6875rem–0.75rem`（`11px–12px`）；标题统一使用 `font-medium`（`500`）。
- **几何圆角阶梯**：
  - `rounded-3xl` (`24px`)：`Modal` 对话框与 `FloatingComposerShell`（配合 `backdrop-blur-md` 与 `border-base-200/60 dark:border-base-850/40`）。
  - `rounded-2xl` (`16px`)：看板列容器、详情卡片与设置分区容器。
  - `rounded-xl` (`12px`)：`DropdownMenu` 容器（`p-0.5`）及其内部菜单项（`h-[1.6875rem] px-2`）。
  - `rounded-lg` (`8px`)：紧凑设置输入框（`h-7`）、代码块与大写状态 `Badge`。
  - `rounded-full`：`Switch`（`h-4 w-7`）、状态点、过滤胶囊（Pill）与 `0.45rem` 自动隐藏滚动条。
- **标准过渡曲线**：
  - 浮层进出场：`flyAndScale`（`y: -8px -> 0`, `scale: 0.95 -> 1`, `200ms cubic-bezier(0.215, 0.61, 0.355, 1)`）。
  - 折叠区展开：`slide`（`300ms quintOut`）。
  - 活跃推理/后台执行流光：`.shimmer`（`1.5s` 线性遮罩亮度扫光，替代侵入式大尺寸 Loading 遮罩）。

---

## 3. `@gateway/ui` 包公开入口与分层契约

工程目录固定为 `web/packages/ui/`，对外仅暴露以下四个子路径入口（内部实现细节封装于私有 `internal/` 目录，遵循 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §1 深模块规范）：

```text
web/
├── packages/
│   └── ui/                           # @gateway/ui — Open WebUI 风格净室组件库
│       ├── package.json              # exports: ".", "./tokens.css", "./primitives", "./layout", "./agentic"
│       └── src/
│           ├── tokens.css            # Layer 0: base-0..1000、双种子混色、shimmer、scrollbar-hidden、prose
│           ├── index.ts              # 统一公开导出入口
│           ├── labels.ts             # 可选 *Labels 本地化接缝类型与 DEFAULT_*_LABELS 英文默认常量
│           ├── primitives/           # Layer 1: 原子表单与反馈控件
│           ├── layout/               # Layer 2: 浮层、抽屉、侧栏壳层与焦点管理
│           ├── agentic/              # Layer 3: AI 网关与 Thin Kanban 专属纯展示原语
│           └── internal/             # 私有焦点陷阱、浮层定位、过渡曲线与键盘导航辅助（禁止外部导入）
└── apps/
    └── console/                      # 网关本地单页控制台与 Thin Kanban 宿主（由 Rust Axum 静态嵌入或独立构建）
```

### 3.1 四层公开组件契约清单

| 层级与入口 | 公开组件（Seam） | 核心职责与无障碍契约 |
| :--- | :--- | :--- |
| **Layer 0 (`@gateway/ui/tokens.css`)** | `applyTheme` / `NO_FOUC_THEME_INIT_SCRIPT`、`tokens.css` | 管控 `light` / `dark` / `oled-dark` / `system`、`--app-bg`/`--app-fg` 自定义种子、`high-contrast` 模式与 `--app-text-scale` |
| **Layer 1 (`@gateway/ui/primitives`)** | `Button`、`IconButton`、`Switch`、`Checkbox`、`Badge`、`KeyPill`、`Input`、`SensitiveInput`、`Select`、`Textarea`、`Tooltip`、`Skeleton` | 完整 ARIA 属性与键盘可达；`SensitiveInput` 原生支持 `vault://` 引用高亮与密文遮罩切换（严禁自动回显真实明文密钥） |
| **Layer 2 (`@gateway/ui/layout`)** | `Modal`、`ConfirmDialog`、`Drawer`、`DropdownMenu`、`Collapsible`、`ResizableSidePanel`、`AppSidebarShell`、`FloatingShell`、`Toaster` | `Modal` 与 `Drawer` 内置栈顶感知 `Escape` 关闭、焦点陷阱（Focus Trap，兼容内部 Portaled Menu）与关闭后焦点归还 |
| **Layer 3 (`@gateway/ui/agentic`)** | `ReasoningCollapsible`、`ToolCallTrace`、`ArchivedLogViewer`、`DiffBlock`、`KanbanBoard` / `KanbanCard`、`TrackStatusBadge`、`ProposalApprovalCard` | 纯数据 Props 驱动：承载网关流式 `reasoning_content` 流光折叠、`Tool Lowering` 宏展开对照、`Tool Output Folding` (`blob_id`) 分页查阅、五列 **Thin Kanban**（含 **Card Lease** 倒计时与结构化 `Ask` 表单）、四轨 **Compute Track** 健康度与 **Scavenger Bot** 提案 Diff 审批 |

### 3.2 `*Labels` 本地化 Props 接缝（无全局 Store）

- `@gateway/ui` 通过 `src/labels.ts` 导出 16 个 `*Labels` 接口及 15 个 `DEFAULT_*_LABELS` 英文默认常量（详见 [`i18n-localization.md`](./i18n-localization.md) §1）。
- 所有内置可读文案与 ARIA 标签组件均接受 `labels?: Partial<...Labels>`，通过 Svelte 5 `$derived({ ...DEFAULT_*_LABELS, ...labels })` 实现无刷新切换；同时保留显式顶层字符串 Props 的最高优先级（`explicitTopLevelProp ?? mergedLabels.field`），而 `vault://` 等协议字面量保持非本地化。

<!-- code-anchor: web/package.json -->
<!-- code-anchor: web/pnpm-workspace.yaml -->
<!-- code-anchor: web/packages/ui/package.json -->
<!-- code-anchor: web/packages/ui/src/tokens.css -->
<!-- code-anchor: web/packages/ui/src/index.ts -->
<!-- code-anchor: web/packages/ui/src/theme.ts -->
<!-- code-anchor: web/packages/ui/src/labels.ts -->
<!-- code-anchor: web/packages/ui/src/primitives/index.ts -->
<!-- code-anchor: web/packages/ui/src/layout/index.ts -->
<!-- code-anchor: web/packages/ui/src/agentic/index.ts -->
<!-- code-anchor: web/apps/console/package.json -->
<!-- code-anchor: web/apps/console/index.html -->
<!-- code-anchor: web/apps/console/vite.config.ts -->
<!-- code-anchor: web/apps/console/src/App.svelte -->

---

## 4. 验证与防漂移门禁

当 `web/` 工作区初始化落地后，`./scripts/check.ps1` 与 `./scripts/check.sh` 自动纳入以下确定性校验：
1. **依赖边界校验（`lint:boundaries`）**：阻断 `web/packages/ui` 反向引用 `web/apps/*` 或任何业务 API 客户端；阻断 `web/apps/*` 绕过公开入口深层导入 `@gateway/ui/src/internal/*`，或安装异构第三方视觉组件库。
2. **Token 纯洁度静态扫描**：拦截 `web/` 源码中绕过 `base-*` 语义阶梯的裸 `slate-*` / `zinc-*` / `neutral-*` 类名与硬编码背景/文字 Hex 色值（语义状态色与 `tokens.css` 定义处除外）。
3. **组件契约测试**：通过公开 Props 与无障碍角色选择器（`getByRole`）测试焦点陷阱、键盘操作与主题切换行为，不耦合内部 DOM 私有类名。
