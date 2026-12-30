# Matt 软件工厂研发闭环操作手册

本文件是 [`AGENTS.md`](../../AGENTS.md) 五大工程门禁的操作细则，供所有在本仓库工作的编码与审查 Agent 执行。

---

## 1. 前置 CI/CD 与本地同构门禁

在编写任何业务代码以及每次 `git push` 之前，在本地运行与 GitHub Actions 完全同构的门禁脚本：

- **Windows (PowerShell)**: `powershell -NoProfile -ExecutionPolicy Bypass -File ./scripts/check.ps1`
- **Linux / macOS / Git Bash**: `bash ./scripts/check.sh`
- **按分片单独运行**：支持 `--only-governance` / `-OnlyGovernance`、`--only-rust` / `-OnlyRust`、`--only-node` / `-OnlyNode`（默认全量运行；未知参数直接以非零退出码报错）。
- **Git 钩子安装（克隆后执行一次，同时启用 `pre-commit` `+x` 自动守护与 `pre-push` CI 同构门禁）**:
  - Windows: `powershell -NoProfile -ExecutionPolicy Bypass -File ./scripts/install-hooks.ps1`
  - Linux / macOS: `bash ./scripts/install-hooks.sh`

门禁依次执行 **7 项确定性治理检查（`1/7..7/7`）** 与 **2 类按需激活的语言栈检查**：

1. **`1/7` 治理与分区索引完整性**：校验 `AGENTS.md`、`CLAUDE.md`、`GLOSSARY.md`、`CODING_STANDARDS.md`、`docs/` 各分区 `README.md`（含 `docs/assets/README.md`）及 `.github/workflows/{ci,cd}.yml` 全部在位，且 `CLAUDE.md` 引用 `@AGENTS.md`。
2. **`2/7` Markdown 上下文指针与相对链接校验**：扫描根目录规范文档（含可选 `README.md`）与 `docs/**/*.md`，剥离三反引号代码块与行内反引号代码段后，要求所有本地链接统一使用 `./` 或 `../` 相对路径（拦截 `/` 开头根相对路径）且目标真实存在。
3. **`3/7` ADR 严格递增编号与双向索引一致性**：校验 `docs/adr/NNNN-*.md` 四位编号唯一且严格递增，并强制磁盘文件集合与 [`docs/adr/README.md`](../adr/README.md) 索引链接双向一一对应。
4. **`4/7` `.env` 入库拦截与全工作区密钥特征扫描**：拦截任何已跟踪 `.env` 文件（保留仅含 `<PLACEHOLDER>` 占位符的 `.env.example`），并对已跟踪文件、暂存区与未忽略的未跟踪文件执行明文 API Key / Token 正则扫描。
5. **`5/7` 架构债务棘轮与基线祖先校验**：校验 [`docs/plans/architecture-debt-ledger.md`](../plans/architecture-debt-ledger.md) 中的 `BASELINE_COMMIT` 在完整克隆历史中真实存在且为 `HEAD` 的祖先，统计 `--no-merges` 非合并提交数与排除文档及显式锁文件后的代码变更行数（5–9 提交且 ≥ 2,000 行预警；≥ 10 提交且 ≥ 2,000 行阻断）。
6. **`6/7` GitHub Actions 工作流、PS 5.1 纯 ASCII 编码、飞轮自检与容器编排校验**：校验 `.github/workflows/*.yml` 为非空合法 UTF-8、无 Tab 缩进、具备 `name:` / `on:` / `jobs:` 顶层键并通过 PyYAML / Ruby YAML 完整 AST 解析；强制校验所有无 UTF-8 BOM 的 `scripts/*.ps1` 仅包含 7-bit ASCII 字节（`0x00..0x7F`，彻底阻断 Windows PowerShell 5.1 代码页乱码）；自动运行 `python3 scripts/flywheel_ingest.py --self-test` 验证 L0 脱敏与分流基线；在 `docker compose version` 可用时校验 `deploy/docker-compose.dev.yml` 语法。
7. **`7/7` 架构源码锚点、契约漂移探针与脚本可执行位校验**：校验 `docs/architecture/**/*.md` 中所有 `<!-- code-anchor: ... -->` 路径真实存在，对触碰契约路径（含 Rust crates、`companion/*` 及 `web/packages/ui` 公开层 `package.json` / `src/tokens.css` / `src/index.ts` / `src/{primitives,layout,agentic}/`）但未更新 `docs/architecture/` 或 `docs/adr/` 的改动发出漂移预警，并校验已纳入 Git 索引的全部 `.githooks/*` 与 `scripts/*.sh` 具备 `100755` 可执行模式（`.githooks/pre-commit` 会在提交时自动将新暂存的脚本修正为 `100755`）。
8. **激活语言栈检查**：
   - **Rust**（存在 `Cargo.toml` 时）：`cargo fmt --all -- --check`、`cargo clippy --workspace --all-targets --all-features -- -D warnings`、`cargo test --workspace --all-features`。
   - **Node / TypeScript & Web UI**（存在根 `package.json`、`companion/*/package.json` 或 `web/` 工作区时）：按锁文件确定性安装依赖（`web/package.json` 存在时仅在 `web/` 根目录统一安装一次，随后在 `web/` 及 `web/packages/*`、`web/apps/*` 执行脚本），依次执行已声明的 `lint:boundaries`、`typecheck`、`lint`、`test`；且当 `web/` 存在时强制运行 **`@gateway/ui` Design Token 纯洁度门禁**，阻断源码（排除 `tokens.css` 与构建产物）中出现绕过 `base-0..1000` 的 `slate-*` / `zinc-*` / `neutral-*` 类名。

---

## 2. Matt Issue 生命周期与 `ready-for-agent` 自动认领

### 2.1 从想法到可认领工单（Upstream Shaping）

1. **复杂模糊需求**：调用 `wayfinder` 创建 `wayfinder:map` 决策地图，通过 `research`、`prototype`、`grilling` 子工单逐项扫清迷雾；每拍板一个子系统边界，同步固化至 [`docs/architecture/`](../architecture/README.md) 对应专题契约文档。
2. **单会话设计**：调用 `grill-with-docs`（串联 `grilling` + `domain-modeling`）压实边界，实时更新 [`GLOSSARY.md`](../../GLOSSARY.md)、[`docs/adr/`](../adr/README.md) 与 [`docs/architecture/`](../architecture/README.md)。
3. **生成规格与切片**：调用 `to-spec` 发布结构化父级 Spec Issue，再调用 `to-tickets` 拆解为端到端垂直切片（Tracer Bullets），设置 GitHub 原生 `blocked_by` 依赖并由 `triage` 标记 `ready-for-agent`。

### 2.2 自动巡检与区分父 Spec / 叶子工单认领（Autonomous Claim）

先列出所有处于 `OPEN`、带 `ready-for-agent` 标签且无负责人的候选工单：

```bash
gh issue list --state open --label "ready-for-agent" --json number,title,assignees \
  --jq '.[] | select((.assignees | length) == 0) | .number'
```

对每个候选 `<n>` 调用 GitHub Issues API 读取子工单计数、原生阻塞计数与正文：

```bash
gh api repos/UnknownObject777/gjallar-gw/issues/<n> \
  --jq '{number: .number, sub_total: (.sub_issues_summary.total // 0), blocked_by: (.issue_dependencies_summary.blocked_by // 0), body: (.body // "")}'
```

按工单角色分流处理：

- **父级 Spec 工单（`sub_issues_summary.total > 0`）**：作为 `implement-spec` 的顶层编排目标进入集成分支调度循环，聚焦驱动其下属无阻塞子工单前沿（Frontier），由各子工单执行者分别认领对应叶子工单，保持父 Spec 与叶子工单职责层次清晰分离。
- **独立叶子工单（`sub_issues_summary.total == 0`）**：同时确认以下两项条件满足后立即认领：
  1. 原生依赖 `issue_dependencies_summary.blocked_by == 0`；
  2. 若正文存在 `Blocked by:` 回退声明行，逐一查询其中引用的每个 `#<m>`（`gh api repos/UnknownObject777/gjallar-gw/issues/<m> --jq '.state'`），确认开放阻塞工单数为 `0`（全部为 `"closed"`）。

校验通过后，**第一步写操作立即认领叶子工单**以锁定所有权：

```bash
gh issue edit <n> --add-assignee @me
```

### 2.3 走 `implement-spec` 并发落地

认领后按 `implement-spec` 推进：
1. 创建集成开发分支（如 `feat/spec-<parent-or-issue>`）。
2. 为当前无阻塞前沿的每个叶子工单分配独立 `git worktree` 与全新上下文的 **Implementer Subagent**。
3. 每个 Implementer Subagent 调用 `tdd` 技能以“红 → 绿 → 重构”实现验收标准；改动涉及公开契约面（参见 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) §5）时，在同一提交内同步更新所属的 `docs/architecture/<subsystem>.md`，完成后合入最新集成分支顶端。
4. 由 **Merger Subagent** 合入集成分支并校准跨模块总纲文档；前沿解锁新叶子工单时继续并发派发，直至整张任务图全部闭合。
5. **实机浏览器 E2E 验收与受控关单（`ADR-0003` 制动器 #3）**：每个叶子工单通过第 3 节双轴 `code-review` 后，必须经真实浏览器 E2E 验收并在 Issue 评论附上可渲染的 `https://` 截图凭证，随后统一调用 `./scripts/close-issue.ps1 <n>` 或 `bash ./scripts/close-issue.sh <n>` 受控关单（严禁裸跑 `gh issue close`）。

---

## 3. 每次提交强制双轴 `code-review` 循环与受控关单门禁

**完成标准（Completion Criterion）**：`Standards` 与 `Spec` 双轴均报告 0 项未解决问题，本地门禁脚本退出码为 `0`，且关单前满足真实浏览器 E2E 截图门禁。每一次提交及集成分支交付前均须执行以下闭环：

1. 调用 `code-review` 技能，基于固定基线（单工单取分叉点，集成分支取与 `main` 的 merge-base）并行拉起两个全新上下文子 Agent：
   - **Standards 轴**：对照 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md)（含 §5 同提交契约同步规则）、[`GLOSSARY.md`](../../GLOSSARY.md)、[`docs/adr/`](../adr/README.md)、[`docs/architecture/`](../architecture/README.md) 及 Fowler 代码坏味道基线逐处核查。
   - **Spec 轴**：对照源 Issue / Spec 验收标准核查需求覆盖度、范围边界与语义一致性。
2. 当任一轴报告未决违规、缺陷或代码坏味道时：
   - 启动全新 **Implementer Subagent** 一次性修复全部发现项并补齐回归测试；
   - 若某项提示确属刻意的架构权衡，在同一提交内记入 [`docs/adr/`](../adr/README.md)（满足三要件时）或 [`CODING_STANDARDS.md`](../../CODING_STANDARDS.md) 阐明依据；
   - 修复后重新运行双轴 `code-review` 与 `./scripts/check.ps1`（或 `bash ./scripts/check.sh`）。
3. 持续迭代步骤 1–2，直至双轴零遗留问题且本地 `scripts/check` 全绿。
4. **按工单类型执行浏览器 E2E 验收与 `scripts/close-issue.{ps1,sh}` 受控关单**：
   - **前端 / UI 切片**（`@gateway/ui`、`web/apps/console`、`Thin Kanban` 等）：使用真实浏览器（`browser` 子 Agent、Chrome DevTools MCP 或 Playwright）验证交互与主题渲染，将 `https://` 验收截图（推送 `docs/assets/e2e/issue-<n>-<slug>.png` 后的 `raw.githubusercontent.com` 链接或浏览器上传的 `user-attachments` 链接）附带 E2E 说明评论至 Issue 后调用 `close-issue.{ps1,sh}`。
   - **后端 / API / CLI 切片**（`gw-core`、`gw-vault`、`gw-proxy`、`gw-mcp`、`companion/dsh-plugin-gateway-bridge`、`gw-cli`）：通过真实浏览器访问本地控制台健康/遥测观测页、HTTP/SSE/MCP 调试端点、Jaeger Trace UI 或生成的 HTML E2E 验收报告完成实机验证并附上 `https://` 截图后关单。
   - **父级 `Spec` 伞状工单**（`sub_issues_summary.total > 0`）：`close-issue.{ps1,sh}` 会自动查询子工单进度——若仍有未关闭子工单（`completed < total`）则直接阻断关单；当全部子工单均已附截图关闭（`completed == total`）后，附上集成交付总结评论即可通过 `close-issue.{ps1,sh}` 干净关单（无需重复上传冗余截图）。
   - **规划 / 分诊 / 显式豁免工单**（`wayfinder:*`、`wontfix` 或经人工批准无浏览器观测面的 `e2e:exempt` 标签）：附上决议或说明评论后统一经 `close-issue.{ps1,sh}` 受控关闭。

---

## 4. 架构债务重构棘轮（每 5–10 非合并提交 + 2,000 行变更）

当 `scripts/check` 提示或 `git rev-list --no-merges --count <BASELINE_COMMIT>..HEAD` 满足 **非合并提交数 ∈ [5, 10] 且非文档/非显式锁文件代码变更行数（新增 + 删除）≥ 2,000 行** 时：

1. 暂停认领新的业务特性工单。
2. 调用 `improve-codebase-architecture`（联动 `codebase-design`、[`GLOSSARY.md`](../../GLOSSARY.md) 与 [`docs/adr/`](../adr/README.md)）：
   - 聚焦近期高频修改热点路径，通过删除测试（Deletion Test）识别浅模块、跨接缝泄漏与测试摩擦点；
   - 在系统临时目录生成可视化架构深化对比报告辅助审阅；
   - 通过 `grilling` + `domain-modeling` 敲定模块深化方案。
3. 落地模块深化重构提交（或拆解高优深化重构工单立即闭环），同步校准 [`docs/architecture/`](../architecture/README.md) 全景总纲与子系统契约、[`GLOSSARY.md`](../../GLOSSARY.md) 及必要的 ADR。
4. **专用台账提交推进基线**：在深化重构提交完成后，立即创建一笔独立的台账提交，在 [`docs/plans/architecture-debt-ledger.md`](../plans/architecture-debt-ledger.md) 追加本次巡检记录并将 `BASELINE_COMMIT` 设为上述已完成重构提交的 SHA，确保重构自身的变更行数不计入下一轮窗口。

---

## 5. 关键决策留档与架构契约双向同步清单

### 5.1 历史决策留档（`docs/adr/`）

仅当一项决策**同时满足**以下三项条件时，在同一提交内写入 `docs/adr/NNNN-<slug>.md` 并建立 [`docs/adr/README.md`](../adr/README.md) 双向索引：

1. **逆转成本高**：语言/框架选型、存储 Schema、公开 HTTP/MCP 协议头、模块核心 Seam 或安全密级边界；
2. **脱离背景令人意外**：缺少当时约束背景时令后续阅读者困惑的取舍；
3. **源于真实方案权衡**：在多个真实可行方案间基于明确理由做出了选择。

推翻既有 ADR 时，保留旧 ADR 文件与索引并在其顶部标注 `Status: Superseded by ADR-NNNN`，同时新建后续编号 ADR 记录替代方案。

### 5.2 代码与架构文档双向同步（`docs/architecture/`）

架构契约同步由编码/审查 Agent 与确定性门禁在代码变更同一提交内受控完成，构成**三层闭环**：

1. **同提交同步公开契约面**：模块公开入口签名/Trait、HTTP 扩展头与 SSE 帧协议、MCP 工具 Schema、数据库表结构与状态机跃迁、`configs/` 配置结构发生变更时，在同一提交同步更新 `docs/architecture/<subsystem>.md`；模块私有辅助函数与局部算法保留在源码内部。
2. **独立上下文 `Standards` 核验**：当实现与既有 `docs/architecture/` 存在偏差时，`code-review` 的 `Standards` 子 Agent 区分无意缺陷（修复代码）与合理契约演进（同提交更新子系统架构文档及必要 ADR）。
3. **`pre-push` 机械锚点与漂移探针**：`scripts/check.ps1` 与 `scripts/check.sh` 自动校验 `docs/architecture/**/*.md` 中的相对链接与 `<!-- code-anchor: ... -->` 路径真实存在，并在契约路径发生变更而架构文档未更新时输出显式漂移预警。
