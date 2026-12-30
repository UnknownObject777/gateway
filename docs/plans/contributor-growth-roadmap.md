# 开源贡献者吸引路线图与 Wave-2 开放工单矩阵

- **更新日期**：2026-12-30
- **一手调研来源**：
  - [`docs/research/2026-12-30-bifrost-architecture-and-takeaways.md`](../research/2026-12-30-bifrost-architecture-and-takeaways.md)（`maximhq/bifrost` `74ee83a`）
  - [`docs/research/2026-12-30-heimdall-architecture-and-takeaways.md`](../research/2026-12-30-heimdall-architecture-and-takeaways.md)（`dadrus/heimdall` `b2e9ff2`）
  - [`docs/research/2026-12-30-ecosystem-trends-and-agent-roadmap.md`](../research/2026-12-30-ecosystem-trends-and-agent-roadmap.md)
- **核心目标**：把 Ratatoskr 从“功能完备的 M0–M3 个人/企业双平面网关”升级为**人类开发者与自主 AI 编码 Agent 都能 5 分钟上手并乐意反复贡献的开源项目**。

---

## 1. 三层贡献者转化漏斗（Contributor Funnel）

吸收 Bifrost 与 Heimdall 经实践验证的开源增长做法，同时摒弃其过重贡献门槛（如强制 GPG 签名、臃肿本地工具链、50 方法巨型 Trait）：

```mermaid
flowchart LR
    V["Visitor / GitHub Star"] --> L1["Tier 1: 5 分钟零门槛首 PR<br/>(无需 Rust · 纯 JSON / Docs / 配置夹具)"]
    L1 --> L2["Tier 2: 零付费 Key 爽点体验<br/>(MockRule · gw launch · gw validate)"]
    L2 --> L3["Tier 3: 硬核 Rust 系统切片<br/>(FailureClass · mcpchaos · HTTP 护栏 · 热重载)"]
    L1 --> M["Merged PR + Auto-Labeled"]
    L2 --> M
    L3 --> M
```

### 为什么这套组合更能吸引 Contributor？

1. **零付费 API Key、纯离线验证**：所有开放工单均不依赖真实厂商密钥，克隆后一条 `./scripts/check.sh`（或 `./scripts/check.ps1`）即可完整闭环。
2. **先开“非 Rust 贡献门”**：`#60`（社区 MCP 目录 JSON）与 `#61`（贡献者套件与示例）让不写 Rust 的开发者也能在 5 分钟内成为 Contributor。
3. **负向安全夹具与混沌服务端即“活文档”**：`#63`（`gw validate` 负向配置夹具）让安全红线一眼看懂；`#67`（`mcpchaos` 混沌 MCP 服务端）趣味性强且直接惠及 `#51` / `#54`。
4. **先试后改配置（Zero-Dotfile-Mutation）**：`#66`（`gw launch <host>`）配合 `#62`（`MockRule` 离线响应器），让新人敢在不改动自己 `~/.claude` / `~/.codex` / `~/.gemini` 且不绑卡的情况下立刻体验网关价值。
5. **双向反哺现有工单（零重复造轮子）**：已将 Heimdall/Bifrost 的关键不变量补充评论至既有工单 `#50`（`GET`-only + `ETag`/`304` + `nosniff`）、`#56`（空工具白名单不回退默认放行）、`#57`（域隔离 8 字节大端长度前缀 SHA-256）、`#59`（未知 HTTP Method 归一化为 `"_OTHER"` 防基数爆炸）。

---

## 2. Wave-2 新增开放工单矩阵（`#60`–`#69`，与 `#39`–`#59` 零重叠）

| Issue | 漏斗层级 | 赛道 | 难度标签 | 灵感来源 | 核心价值 |
| :--- | :--- | :--- | :--- | :--- | :--- |
| [#60](https://github.com/UnknownObject777/ratatoskr/issues/60) | Tier 1 | `track/protocols` | `good first issue` | Bifrost `community/mcp-library/` | 社区 MCP Server JSON 目录 + 离线 Schema 校验 + Issue 表单（**非 Rust 5 分钟首 PR**） |
| [#61](https://github.com/UnknownObject777/ratatoskr/issues/61) | Tier 1 | `track/eval-dx` | `good first issue` | Bifrost `.github/labeler.yml` + `examples/` | PR 自动分类标签、3 篇实战扩展指南、最小可运行 Hook 示例与升级版 PR 模板 |
| [#62](https://github.com/UnknownObject777/ratatoskr/issues/62) | Tier 2 | `track/eval-dx` | `good first issue` | Bifrost `plugins/mocker/` | 仅限环回的声明式 `MockRule` 离线响应与故障注入（`X-Gateway-Mocked: true`） |
| [#63](https://github.com/UnknownObject777/ratatoskr/issues/63) | Tier 2 | `track/eval-dx` | `good first issue` | Heimdall `cmd/validate/` + `test_data/` | `gw validate` 离线配置与策略安全 Linter + 6–8 个负向安全夹具（互补 `#46`） |
| [#64](https://github.com/UnknownObject777/ratatoskr/issues/64) | Tier 3 | `track/protocols` | `help wanted` | Bifrost `core/failureclass.go` | 跨厂商语义 `FailureClass`（识别 Anthropic `529`/额度、Gemini `400` 坏 Key、`CallerFault` 不误熔断） |
| [#65](https://github.com/UnknownObject777/ratatoskr/issues/65) | Tier 3 | `track/compiler-cache` | `help wanted` | Bifrost `plugins/compat/` | 基于 `ModelPricingCatalog` 能力标记剥离不支持参数并回显 `X-Gateway-Dropped-Params` |
| [#66](https://github.com/UnknownObject777/ratatoskr/issues/66) | Tier 2 | `track/adapters` | `help wanted` | Bifrost `cli/internal/harness/` | `gw launch <host>` 零污染临时启动包装器 + 一手 `docs/agents/harness-sources.md`（互补 `gw attach`） |
| [#67](https://github.com/UnknownObject777/ratatoskr/issues/67) | Tier 3 | `track/eval-dx` | `help wanted` | Bifrost `chaosmock/` | 可控环回 MCP 混沌测试服务端（`/control/*` 动态改工具/注错）+ `rmcp` 自检 |
| [#68](https://github.com/UnknownObject777/ratatoskr/issues/68) | Tier 3 | `track/security` | `help wanted` | Heimdall `headerpolicy` + `trustedproxy` + `bodylimit` | 入站 HTTP 卫生护栏（重复敏感头 `400`、剥离伪造转发头、`max_body_bytes`/`max_in_flight`、`nosniff`） |
| [#69](https://github.com/UnknownObject777/ratatoskr/issues/69) | Tier 3 | `track/security` | `help wanted` | Heimdall `fswatch/coalescer` + `keyregistry` | Casbin 策略与本地 JWKS 防抖原子 Validate-Before-Swap 热重载（**修复瞬时错误卸载 Bug**） |

---

## 3. 推荐的后续节奏（面向社区运营）

1. **优先推进 `#60`、`#61`**：先打开非 Rust 首 PR 通道并上线 PR 自动打标与贡献指南。
2. **补齐 `#62`、`#63`、`#66`**：在 README 首屏强化“无需 API Key、无需改 dotfiles，一条命令试跑网关”。
3. **长期演进备选（待社区需求拉动后拆卡）**：
   - 面向 50+ MCP 工具场景的轻量沙箱 Code Mode（借鉴 Bifrost `Starlark` 模式）；
   - `npx` 预编译二进制分发包装器（带 SHA-256 强制校验）；
   - `TelemetrySink` 围栏 `flush` 精确返回增量 `dropped` 计数。
