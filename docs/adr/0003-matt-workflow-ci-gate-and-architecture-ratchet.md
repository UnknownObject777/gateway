# Matt 工程闭环、前置 CI/CD 门禁与架构债务重构棘轮

仓库全面采用 Matt Pocock 技能体系驱动的软件工厂研发流程，并设立四道硬性质量制动器（Brakes）：
1. **Issue 全链路与自动认领**：需求经 `wayfinder` / `grill-with-docs` → `to-spec` → `to-tickets` 拆解为带原生阻塞依赖的垂直切片（Tracer Bullets）并经 `triage` 标记；对所有无未决阻塞（Frontier）的 `ready-for-agent` Issue，Agent 自动认领（`gh issue edit <n> --add-assignee @me`）并按 `implement-spec` 在独立 Worktree 中以 `tdd` 并发实现与合并。
2. **双轴干净审查与前置本地 CI 对齐**：在编写业务代码前先行部署 GitHub Actions CI/CD 与等价本地门禁脚本（`scripts/check.ps1` / `scripts/check.sh`）；每一次提交与集成交付都必须执行 `code-review`（`Standards` + `Spec` 双并行子 Agent），发现任何问题即启动新子 Agent 修复并重跑审查，循环直至双轴零遗留问题且本地 CI 全绿后方可推送。
3. **浏览器 E2E 实机验收与“无截图不关单”门禁**：每个功能切片开发与审查完成后，必须使用真实浏览器能力（`browser` 子 Agent、Chrome DevTools MCP 或 Playwright 浏览器运行器）执行端到端功能验收；实现类 Issue 必须在评论区附上可渲染的 `https://` 验收通过截图，并经受控脚本（`scripts/close-issue.ps1` / `scripts/close-issue.sh`）机械校验通过后方可关闭。
4. **定量架构债务棘轮**：每累计 **5–10 个提交** 且累计代码变更（新增 + 删除，不含纯文档与锁文件）达到 **2,000 行以上** 时，暂停新特性认领，强制执行 `improve-codebase-architecture` 扫描浅模块、输出可视化深化报告并更新 [`docs/plans/architecture-debt-ledger.md`](../plans/architecture-debt-ledger.md)、[`GLOSSARY.md`](../../GLOSSARY.md) 与 ADR。

## Considered Options

- **仅依赖人工事后 Review 或单次静态 Lint**：在高并发 Agent 自动认领与快速落码下，缺少双轴复审与周期性模块深化会导致浅模块（Shallow Modules）和跨文件耦合迅速堆积为不可逆的历史债务。
- **在业务代码成型后再补齐 CI/CD**：会导致早期每次推送到 GitHub 频繁出现环境或检查项不一致引发的红灯（CI Fail），打断自动化流水线。
