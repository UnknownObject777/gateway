# 统一采用 Open WebUI 风格视觉语言并自建净室前端组件库（`@gateway/ui`）

本仓库后续所有 Web 与可视化前端界面（涵盖单页本地 **Thin Kanban** 看板、网关控制与观测台、`FinOps` 遥测面板、`Scavenger Bot` 草案审批台及轨迹回放视图）统一锁定 **Open WebUI 同款设计语言**，并在 `web/packages/ui`（包名 `@gateway/ui`）下以**净室重实现（Clean-Room Implementation）**方式将其构建为内部独立、零业务逻辑耦合的组件库。核心技术栈采用 **Tailwind CSS v4 CSS-First `@theme` 变量体系**（`base-0..1000` 无彩色 OKLCH 基底 + `--app-bg`/`--app-fg` 双种子 Oklab 动态混色引擎 + `--app-text-scale` 全局比例缩放）配合无头无障碍交互原语（Headless A11y Primitives）；所有页面级应用仅允许通过 `@gateway/ui` 公开入口组装界面，禁止在业务页面散落硬编码色值、自行拼凑原生弹层，或混入第三方异构视觉组件库。详见一手调研 [`docs/research/2026-12-28-open-webui-design-system-extraction.md`](../research/2026-12-28-open-webui-design-system-extraction.md) 与架构契约 [`docs/architecture/ui-design-system.md`](../architecture/ui-design-system.md)。

## Considered Options

- **直接 Fork 或拷贝 `open-webui/open-webui` 前端 Svelte 组件源码**：Open WebUI 现行自定义许可证（`LICENSE` 第 4 条）包含非 OSI 标准的品牌保留限制，直接拷贝源码或静态品牌资产会污染本仓库 Open-Core 开源与商业交付边界；同时其原版组件强耦合全局 Store 与后端 API，并非可独立复用的组件库。
- **直接采用默认 Shadcn / Ant Design / Material UI 等通用后台组件库**：通用 SaaS 后台组件库视觉厚重、边框生硬且缺乏针对流式思考块（Reasoning Shimmer）、工具调用折叠轨迹、浮动输入舱与高密度暗色/OLED 模式打磨的 AI 原生呼吸感，易造成多页面风格割裂。
- **不封装组件库，仅靠口头约定在各页面手写 Tailwind 类名模仿风格**：在多 Agent 并行 `git worktree` 开发下，极易退化为各自硬编码 `gray-*`/`slate-*`、圆角尺寸不一与焦点陷阱（Focus Trap）缺失的浅模块碎片。

## Consequences

- **视觉高度统一与合规免责**：通过净室提炼 CSS Design Tokens 与交互曲线，既 100% 还原 Open WebUI 极简克制的无彩色表面、毛玻璃圆角、紧凑微排版与流光反馈体验，又彻底规避上游自定义品牌许可证传染风险。
- **深模块边界（Deep UI Module）**：`@gateway/ui` 内部消化焦点管理、键盘快捷键、`light`/`dark`/`oled` 主题无闪烁切换、`high-contrast` 高对比度无障碍以及流式渲染动效，向上层业务视图暴露极简纯数据 Props 接口，可通过组件级单元测试与视觉快照独立验证。
