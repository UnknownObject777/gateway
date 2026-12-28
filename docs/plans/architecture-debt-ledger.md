# 架构重构债务棘轮台账（Architecture Debt Ratchet Ledger）

本台账配合 `improve-codebase-architecture` 技能与本地/CI 棘轮门禁（`scripts/check.ps1` / `scripts/check.sh`）运作，持续深化模块边界并控制高并发 Agent 落码过程中的架构熵增。

## 触发与门禁规则

统计自下方 **`BASELINE_COMMIT`**（须为当前 `HEAD` 的有效祖先提交）起至 `HEAD` 的**非合并提交数**（`git rev-list --no-merges --count <BASELINE_COMMIT>..HEAD`）与**非文档/非显式锁文件代码变更行数**（排除 `docs/**`、`*.md`、`Cargo.lock`、`package-lock.json`、`pnpm-lock.yaml`、`yarn.lock`、`bun.lock`、`bun.lockb`、`go.sum` 后的 `insertions + deletions`）：

- **预警窗口（5–9 个非合并提交 且 代码变更 ≥ 2,000 行）**：门禁脚本输出显式预警；当前集成任务收尾后暂停认领新功能 Issue，执行 `improve-codebase-architecture`。
- **硬性阻断（≥ 10 个非合并提交 且 代码变更 ≥ 2,000 行）**：本地门禁与 GitHub CI 阻断推送，直至完成一次 `improve-codebase-architecture` 巡检并落地模块深化重构（或拆出高优深化重构工单闭环）、归档必要的 ADR。
- **基线推进协议（Dedicated Ledger Commit）**：架构深化重构代码提交落盘后，紧随其后创建一个**独立的台账更新提交**，将下方 `BASELINE_COMMIT` 更新为该已完成重构提交的完整 Commit SHA 并追加巡检记录，使本次重构自身的变更行数不计入下一轮 5–10 提交窗口。

<!-- 机器可读基线标记：每次完成架构深化重构提交后，在紧随其后的专用台账提交中更新为该重构提交的 SHA -->
`BASELINE_COMMIT: cdc638bd73e660492178b3f250fe29f8c0c68fde`

## 历史架构深化巡检记录

| 日期 | 基线区间 | 代码变更规模 | 核心发现与模块深化决策 | 关联 ADR / Issues |
| :--- | :--- | :--- | :--- | :--- |
| 2026-12-28 | `b94d888..cdc638b` | 初始化基线（0 行源码） | 确立双平面微内核边界、深模块标准与 5–10 非合并提交 / 2,000 行重构棘轮门禁 | [ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md), [ADR-0003](../adr/0003-matt-workflow-ci-gate-and-architecture-ratchet.md) |
