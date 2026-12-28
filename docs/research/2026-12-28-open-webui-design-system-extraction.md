# Open WebUI (`v0.14.3`) 视觉语言剖析与净室组件库抽离调研

- **调研日期**：2026-12-28
- **一手源码基线**：本地 `.reference/open-webui`（上游 `https://github.com/open-webui/open-webui`，版本 `0.14.3`）
- **关联决策与契约**：[ADR-0005](../adr/0005-open-webui-design-system-and-component-library.md)、[`docs/architecture/ui-design-system.md`](../architecture/ui-design-system.md)

---

## 1. 调研背景与许可证边界（关键合规约束）

项目后续所有前端界面（包括个人版 `127.0.0.1` 极薄看板 **Thin Kanban**、网关控制面控制台、`FinOps` 算力遥测战报、`Scavenger Bot` 候选草案审批台与 `Flight Recorder` 轨迹回放器）统一采用 **Open WebUI 同款视觉与交互风格**，并将其沉淀为工程内独立复用的前端组件库（**`@gateway/ui`**）。

### 1.1 许可证审计结论（严禁直接复制源码或品牌资产）

核查 `.reference/open-webui/LICENSE` 与 `.reference/open-webui/LICENSE_HISTORY`：
- Open WebUI 自特定历史提交后已由早期 MIT / BSD-3-Clause 切换为自定义 **Open WebUI License**（非 OSI 标准开源协议），其第 4 条对分发源码或二进制产物施加了严格的品牌保留限制，并在 `src/app.html` 等文件中标记了品牌保护声明。
- 同时，Open WebUI 仓库并非现成组件库：其 `src/lib/components/common/*.svelte`（82 个通用组件）在内部直接耦合了全局业务 Store（`$lib/stores`）、后端 API 调用（`$lib/apis/*`）与 `i18n` 上下文，无法直接作为无状态 UI 包跨应用复用。

**工程结论**：必须采用 **净室设计系统重实现（Clean-Room Design System Implementation）** 路线——基于 Tailwind CSS v4 原生 `@theme` CSS 变量与无头无障碍原语（Headless A11y Primitives），1:1 提炼其色彩数学模型、排版密度、圆角毛玻璃表面与微交互物理曲线，严禁拷贝 `.reference/open-webui` 的业务源码、Logo 或品牌标识。

---

## 2. 一手源码视觉 Token 拆解

### 2.1 无彩色 OKLCH 基底与双种子 Oklab 动态混色引擎

溯源 `.reference/open-webui/src/tailwind.css` 与 `src/lib/utils/theme.ts`：

1. **无彩色感知均匀灰阶（Chroma = `0`）**：
   - 区别于 Tailwind 默认带冷蓝偏色的 `slate`/`gray`，Open WebUI 定义了纯中性 `oklch(L 0 0)` 12 级灰阶，并额外插入标志性的中间暗色阶 **`850`**（`oklch(0.27 0 0)`）用于暗色模式下的悬浮菜单背景与发丝边框：
     - `50`: `oklch(0.98 0 0)` | `100`: `oklch(0.94 0 0)` | `200`: `oklch(0.92 0 0)` | `300`: `oklch(0.85 0 0)`
     - `400`: `oklch(0.77 0 0)` | `500`: `oklch(0.69 0 0)` | `600`: `oklch(0.51 0 0)` | `700`: `oklch(0.42 0 0)`
     - `800`: `oklch(0.32 0 0)` | **`850`: `oklch(0.27 0 0)`** | `900`: `oklch(0.18 0 0)` | `950`: `oklch(0.14 0 0)`
2. **语义化 `base-0 .. base-1000` 双种子混色公式**：
   - 组件不写死静态灰阶，而是引用 `--color-base-0` 至 `--color-base-1000`（共 14 阶）。
   - 仅需注入两个种子变量 `--app-bg` 与 `--app-fg`，即可在 `oklab` 空间自动混合出完整表面梯度：
     - **Light 默认种子**：`--app-bg: #ffffff`，`--app-fg: #000000`
     - **Dark 默认种子**：`--app-bg: #121212`，`--app-fg: #ffffff`
     - **OLED Dark 纯黑种子**：`--app-bg: #000000`，`--app-fg: #ffffff`
   - **克制的单色主强调（Monochrome Primary Accent）**：主操作按钮与激活态 `Switch` 直接采用高反差中性色（亮色 `bg-base-900 text-base-0`、暗色 `bg-base-0 text-base-1000`），避免廉价的高饱和品牌色泛滥；彩色仅用于语义状态（Info 蓝、Success 绿、Warning 黄/琥珀、Error 红）与键盘焦点环（`blue-500`）。

### 2.2 字体栈、高密度微排版与全局比例缩放

溯源 `.reference/open-webui/src/app.css` 与 `src/tailwind.css`：

- **字体栈**：`Inter` 可变字体领衔的无衬线栈（`--font-sans`），代码与终端轨迹采用 `JetBrainsMono` 等宽字体；全局开启 `font-variant-ligatures: no-contextual`。
- **全局 UI 比例尺**：根节点通过 `html { font-size: calc(1rem * var(--app-text-scale, 1)); }` 支持高分屏/紧凑屏整体无损缩放。
- **标志性微字号阶梯（紧凑而不拥挤）**：
  - 侧边栏条目与下拉菜单项：`0.8125rem`（`13px`），单行高度 `27px–32px`（`h-[1.6875rem]` / `min-height: 32px`）。
  - 对话流、Markdown 正文与输入框：`0.90625rem`（`14.5px`），标题仅用 `font-medium`（`500` 字重）而非厚重的 `font-bold`。
  - 思考折叠栏与工具调用行：`0.9375rem`（`15px`），常态低对比度 `text-base-400 dark:text-base-500`，悬停提亮。
  - 状态徽章（`Badge`）与辅助元信息：`0.6875rem`（`11px`）或 `0.75rem`（`12px` uppercase）。

### 2.3 几何圆角、发丝边框与半透明毛玻璃层级

溯源 `MessageComposerShell.svelte`、`Modal.svelte`、`DropdownMenu.svelte`、`SensitiveInput.svelte`：

| 表面层级 | 圆角半径 | 背景与毛玻璃 | 边框与阴影特征 |
| :--- | :--- | :--- | :--- |
| **模态框与浮动输入舱（Shell / Modal）** | `rounded-3xl` (`24px`) | `bg-base-0 dark:bg-base-900` 或浮动舱 `bg-base-0/60 dark:bg-base-900/50 backdrop-blur-md` | 发丝边 `border-base-200/60 dark:border-base-850/40` + 柔和弥散阴影 `shadow-[0_6px_24px_-4px_rgba(0,0,0,0.1)]` |
| **面板与业务卡片（Card / Panel）** | `rounded-2xl` (`16px`) | `bg-base-0 dark:bg-base-900`（次级底板 `bg-base-50 dark:bg-base-950`） | `border border-base-100 dark:border-base-850` |
| **悬浮下拉菜单（DropdownMenu）** | `rounded-xl` (`12px`) | 外框 `p-0.5 bg-base-0 dark:bg-base-850`；子项同为 `rounded-xl px-2` | `border border-base-100 dark:border-base-800 shadow-lg`，悬停态 `bg-base-50/60 dark:bg-base-800/60` |
| **设置项紧凑输入框（Settings Input）** | `rounded-lg` (`8px`) | `h-7 px-2 bg-base-50/40 dark:bg-base-0/[0.03]` | 极淡边 `border-base-100/50 dark:border-base-0/[0.04]`，聚焦变 `border-blue-400 dark:border-blue-500` |
| **胶囊开关与标签（Switch / Pill）** | `rounded-full` | 轨道 `h-4 w-7`，滑块 `size-3`（内缩 `2px`） | 状态徽章采用 `20%` 透明度底色（如 `bg-green-500/20 text-green-700 dark:text-green-200`） |

### 2.4 微交互动效与 Agent 专属交互原语

溯源 `src/lib/utils/transitions/index.ts`、`Collapsible.svelte`、`ToolCallDisplay.svelte`、`app.css`：

1. **`flyAndScale` 弹出曲线**：位移 `y: -8px → 0`、缩放 `0.95 → 1.0`、时长 `200ms`、缓动 `cubicOut`；模态内容微缩放 `0.985 → 1.0`（`100ms ease-out`）。
2. **`shimmer` 流光推理态**：当模型处于 `Thinking...` 或 `Working...` 时，不在界面堆砌刺眼的旋转菊花，而是对 `base-400` 文本施加 `110deg` 线性遮罩配合 `backdrop-filter: brightness(1.256) contrast(1.06)` 的 `1.5s` 扫光动画。
3. **无障碍渐进披露（`.hover-reveal`）**：行内次要操作按钮默认隐藏（`opacity-0 pointer-events-none`），在鼠标 `:hover`、键盘 `:focus-visible` 或关联下拉菜单展开（`[aria-expanded="true"]`）时同步显现，兼顾极简视觉与全键盘可达性。
4. **幽灵细滚动条（`.scrollbar-hidden`）**：宽 `0.45rem`（约 `7.2px`）胶囊圆角滑块，静止态隐藏，仅在容器 `:hover` / `:focus` / `:active` 时浮现。

---

## 3. 组件库化分层拆解方案（从耦合应用到 `@gateway/ui`）

Open WebUI 原仓库 `src/lib/components/` 下的组件按职责可重整为四层纯展示（Zero-Business-Logic）组件体系，作为本仓库 `web/packages/ui` 的标准清单：

1. **Layer 0 — Tokens & Theme Engine (`@gateway/ui/tokens`)**：
   - `tokens.css`（`base-0..1000` OKLCH/Oklab 变量、`--app-bg`/`--app-fg`、`--app-text-scale`、`html.high-contrast`、`.shimmer`、`.hover-reveal`、`.scrollbar-hidden`、`.markdown-prose`）与防闪烁无阻塞主题初始化脚本。
2. **Layer 1 — Atomic Primitives (`@gateway/ui/primitives`)**：
   - `Button`、`IconButton`、`Switch`、`Checkbox`、`Badge`、`KeyPill` / `HotkeyHint`、`Input`、`SensitiveInput`（契合网关 `vault://` 引用与密钥遮罩交互）、`Select`、`Textarea`、`Tooltip`、`Spinner` / `Skeleton`。
3. **Layer 2 — Overlay & Layout Shells (`@gateway/ui/layout`)**：
   - `Modal`、`ConfirmDialog`、`Drawer`、`DropdownMenu`、`Collapsible`、`ResizableSidePanel`、`AppSidebarShell`（可折叠窄边栏 + 顶部面包屑毛玻璃栏）、`FloatingComposerShell`、`Toaster`。
4. **Layer 3 — Agentic & Gateway Domain Primitives (`@gateway/ui/agentic`)**：
   - 专为网关控制台与 **Thin Kanban** 提炼的纯数据驱动组件：`ReasoningCollapsible`（流光思考块）、`ToolCallTrace`（含 `Tool Lowering` 展开与折叠日志 `blob_id` 分页抽屉）、`DiffViewer`、`KanbanColumn` / `KanbanCard`（展示 `Card Lease`、密级标签与阻塞 `Ask` 选择题）、`TrackHealthPill`（四轨算力池延迟/熔断状态胶囊）。
