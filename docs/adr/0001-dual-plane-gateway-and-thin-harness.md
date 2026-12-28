# 双平面网关解耦与极薄本地 Harness 协同架构

将系统划分为 **ADE（多 Worktree 空间编排） → Thin Harness（本地物理沙箱执行） → Agentic Gateway（认知编译、看板状态机与算力治理）** 三层，并将网关内部正交拆分为两个标准平面：**资产与控制平面（`MCP Server`）** 与 **无状态算力路由平面（`LLM Proxy API`）**。官方订阅 CLI（Claude Code、Codex CLI、Gemini CLI）保持原生直连厂商推理服务器，仅挂载本地网关 `MCP Server` 共享记忆、看板与 OCR；高并发后台任务由裁剪后的 `dsh`（DeepSeek Harness）挂载 200–300 行薄插件 `dsh-plugin-gateway-bridge` 经网关 `LLM Proxy API` 统一调度。

## Considered Options

- **提取个人订阅凭证统一反代推理流量**：虽能统一入口，但违反主流厂商订阅条款且极易触发封号风控，无法兼顾主号安全与企业合规报销。
- **在每个客户端 Harness 内重复内置记忆、路由与多模态插件**：导致多 CLI 配置扇出度高、6+ Worktree 并行时本地子进程内存膨胀，且切换轻量模型时频繁出现脚手架错配。

## Consequences

- 新增 MCP、Skill 或备用算力节点只需在网关侧配置 1 处即可跨所有 CLI 生效。
- 网关可根据最终路由的模型档位执行能力自适应上下文编译（旗舰档透传原生 `bash`/`edit`，轻量 Flash 档注入 SOP 并通过 SSE 流式拦截器将虚拟工具宏降级为安全 `bash`）。
