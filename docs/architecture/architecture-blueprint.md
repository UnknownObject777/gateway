# Agentic AI Gateway 架构设计蓝图：双平面解耦、能力自适应编译与极薄看板编排

![Agentic AI Gateway Architecture](../assets/architecture-overview.jpg)

## 1. 核心愿景与三层解耦哲学

针对当前多 Agent 并行开发中常见的“客户端配置割裂、人类注意力耗竭、跨模型脚手架错配、订阅风控与企业密级难以兼顾”等痛点，本架构采用 **“ADE 分发 Harness，Gateway 分发模型与资产”** 的三层解耦设计，将重度认知、治理与路由能力下沉至高性能编译型网关（Rust 微内核 + 可插拔洋葱中间件，参见 [`ADR-0004`](../adr/0004-rust-axum-microkernel.md)）：

* **顶层：ADE（空间与并行任务编排层）**
  负责需求拆解、`git worktree` 物理隔离与进程生命周期管理（可对接 `Orca`、`Emdash` 等轻量开源编排器）。充当人类的**注意力防火墙**，后台任务未通过单测与网关侧交叉审查前尽量减少弹窗打扰。
* **中层：Harness（极简本地物理执行层）**
  剥离复杂的长期记忆、多模态桥接与第三方密钥配置，收敛为纯粹的本地沙箱执行器：
  * **主力自动化通道**：复用基于 Cordis 微内核的 **`dsh`（DeepSeek Harness）**，卸载冗余认知插件，仅保留 **LSP 实时类型/诊断感知 + 防卡死受控 PTY/Bash + 本地物理路径沙箱 + Git Worktree 快照回滚** 四件套，并挂载一个两三百行代码的薄桥接插件（`dsh-plugin-gateway-bridge`）。
  * **原生订阅通道**：保留 **Codex CLI、Gemini CLI、Claude Code** 等官方原版二进制工具，用于前台重度交互攻坚。
* **底层：Agentic Gateway（认知编译、状态机与算力治理中枢）**
  统一接管异构算力调度、System-1 前置意图分流、按模型能力动态组装 Prompt/Skills/MCP、双层记忆蒸馏、极薄看板状态流转以及常驻自动化 Bot 数据飞轮。

---

## 2. 双平面解耦与多轨合规算力池

为避免提取非官方个人订阅凭证反代带来的账号封禁风险，同时兼顾大陆网络连通性、科研/企业报销合规与算力性价比，网关在架构上拆分为两个正交的标准平面，统合多条算力轨道（具体稳定性、隐私水位与成本表现会随供应商策略及网络环境有所波动）：

### 2.1 网关双平面接口
1. **资产与控制平面（暴露为本地标准 `MCP Server`）**
   集中托管 `SKILL.md` 技能库、长期避坑记忆、并行 Worktree 共享黑板、极薄看板状态机以及弹性 OCR 工具。**官方原版 CLI 保持官方原生登录态直连厂商服务器**，仅在配置中挂载该本地 MCP 地址，实现推理不反代、大脑资产全共享。
2. **无状态算力路由平面（暴露为标准 `LLM Proxy API`）**
   接管本地 `dsh` 及后台并行子任务流量，统一抹平 OpenAI、Anthropic、Gemini 等协议的流式 Tool Calls 与思考块（`reasoning_content` / `thinking signature` 网关侧缓存补齐），底层对接可热插拔的无状态算力池。

### 2.2 四类算力轨道与信任分级

| 算力轨道 | 典型接入代表 | 网关信任标签 | 建议承担场景与防护策略 |
| :--- | :--- | :--- | :--- |
| **原生订阅通道** | Codex CLI、Gemini CLI、Claude Code | `official_direct` | 前台核心架构推演、疑难 Bug 攻坚；原生直连保主号安全，通过本地网关 MCP 读写记忆与看板。 |
| **正规第三方 API** | 硅基流动、火山方舟、百炼、OpenRouter (ZDR)、DeepInfra | `verified_3rd` | **高并发吞吐底座**：日常高频询问、多 Worktree 批量迁移、编译自愈微循环；正规结算易报销，优先吃满 Prefix Cache。 |
| **付费商业中转站** | 支持本地便捷结算的多模型聚合中转节点 | `untrusted_relay` | **弹性补充与异构交叉池**：仅用于 `@reviewer` 异构审查或单轮旗舰破局；网关强制开启出站脱敏、流式脏数据清洗与被动防掺水熔断。 |
| **私有与弹性算力** | AutoDL / 内网 vLLM & SGLang、Google Colab T4 隧道 | `intranet_private` | **高密级闭环与多模态卸载**：涉密代码不出内网；Colab T4 按需跑 `MinerU 4` / `PaddleOCR-VL` 处理复杂论文与 PDF，断线自动降级至云端多模态。 |

### 2.3 前置 System-1 毫秒级决策路由
网关入口可选挂载非自回归/单次前向传播（Prefill-only）的开源轻量决策模型（如基于 Qwen 底座的 **`Strands Decider 2B`**、**`Kev`**、免训练框架 **`AnyJev`**，或编码器路线的 **`Laya mmBERT`**），配合 Continuous Batching 与 Prefix Caching，在低延迟下一次性输出**任务难度档位、所需 MCP 工具子集、敏感度分流建议**的概率分布，并设计 `Fail-Open` 超时直接放行机制防止单点阻塞。

---

## 3. 核心机制一：面向模型能力的上下文编译器

传统网关切换模型时往往原样转发 `messages + tools`，容易导致“旗舰模型受繁琐工具束缚、轻量模型裸跑 `bash` 频繁翻车”的脚手架错配。本网关根据最终分发的模型能力档位动态编译上下文（不同模型的实际增益幅度取决于具体代码库与工具 Schema 设计）：

### 3.1 旗舰档 vs 轻量档差异化组装

| 组装维度 | 旗舰推理 / 编码档（Thin Harness 模式） | Flash / 轻量兜底档（Thick Harness 模式） |
| :--- | :--- | :--- |
| **System Prompt** | **目标导向**：仅声明验收标准、工作区契约与安全边界，减少过程干预。 | **SOP 步进导向**：注入明确的分步检查单（Checklist）、错误恢复指令与动态同库成功范例（DICL）。 |
| **Skills 注入方式** | 仅挂载按需检索目录索引，由模型自主调用拉取全文。 | 网关前置匹配当前微步骤强相关的 `SKILL.md` 规则片段，直接内联至请求尾部。 |
| **工具与 MCP 形态** | 直接透传本地 `dsh` 极简高自由度原语（`bash`、`edit`）及必要远程 MCP。 | **工具虚拟化与宏降级（Tool Lowering）**：隐藏高风险裸 `bash`，暴露带严格枚举/正则约束的细粒度虚拟工具。 |
| **记忆挂载方式** | 暴露 `memory_search` 等虚拟 MCP 工具供模型主动按需检索。 | 网关通过轻量检索（FTS5 + 向量重排）挑出 2～3 条高频避坑规则静默追加在最新消息尾部。 |

### 3.2 工具虚拟化与流式宏降级（Tool Lowering）
本地 `dsh` 无需维护臃肿的工具插件。网关面向 Flash 模型注入强类型虚拟工具（如 `safe_code_search`、`run_scoped_test`），当模型输出 JSON 工具调用时，网关在出站 SSE 流拦截器中将其安全转义并**宏展开为本地 `dsh` 认识的标准 `bash` 命令**（如 `rg -n --fixed-strings ...`）。同时吸收 `dsh` 的**作用域联动（Scoped Guidance）**机制，被权限裁掉的工具自动隐去配套提示词说明。

### 3.3 五大核心研发场景闭环与运行期保护
* **五大场景契约**：围绕 **询问（`Ask`）**、**教学（`Tutor`）**、**重构（`Refactor`）**、**对抗审查（`Review Loop`）**、**代码迁移（`Migration`）** 联动本地桥接插件——在 `Ask / Tutor` 场景下网关下发 `lock_file_edit` 物理锁死本地写操作并路由至宽裕配额池；在 `Review Loop` 强制切换至独立上下文的跨家族模型。
* **Prefix Cache 保卫战**：同一 `(模型档位 × 工作流阶段)` 的开头 System Prompt 与工具声明保持字节级静态固定；所有动态记忆、局部 Skills 和破局提示一律以 `<system-reminder>` 追加在最新 User 消息尾部。
* **入站工具输出折叠（Tool Output Folding）**：拦截本地返回的万行编译/测试日志，原始全量归档至网关临时存储（分配 `blob_id`），仅向模型发送首尾关键报错摘要并动态提供按行分页查阅工具。
* **轨迹“鬼打墙”熔断与单轮破局（Spot Escalation）**：计算连续多轮报错堆栈与修改摘要相似度，检测到死循环时先注入复盘提醒，继而**仅借调一轮顶配旗舰模型**诊断破局方向，随后切回低价池继续执行；三阶仍失败则挂起卡片呼叫人类。

---

## 4. 核心机制二：极薄看板状态机与双层分级记忆

### 4.1 极薄无头看板（Thin Kanban = 可视化路由状态机）
不做重型项目协作 SaaS 平台，仅在网关 SQLite 中维护一张极简 `cards` 表，浓缩 **列状态（Column）、防撞车租约（Lease）、结构化阻塞选择题（Ask）** 三个原语，并通过 5 个网关内置 MCP 工具（`board_list_ready`、`board_claim`、`board_move`、`board_block`、`board_complete`）向所有 CLI 开放：

1. **`Backlog / Ask`**：只读检索模式，分配宽裕/低成本探讨模型池，本地锁死写权限。
2. **`Ready`**：零算力排队，检查前置依赖卡片完结信号后自动解锁供后台 `dsh` 抢单认领。
3. **`In Progress`**：签发绑定 `card_id` 与 `worktree_id` 的临时受限 Token，按标签分配主力编码或批量迁移模型池。
4. **`AI Review`**：本地编译单测全绿后移入此列，网关自动锁定写操作并路由至异构推理模型审查 `git diff`，未通过则打回上一列（设最大打回阈值防烧钱）。
5. **`Human Gate / Done`**：集中呈递干净 Diff 供人类拍板；移入 `Done` 瞬间**自动吊销该卡片临时 Token**，防止残留进程偷跑额度，同时唤醒后台数据飞轮归档。

### 4.2 双层分级记忆与密级单向水闸
* **Harness 本地层（L1/L2 瞬时与锚点记忆）**：管理当前 Worktree 工具轨迹、LSP 实时报错栈、文件快照，以及随 Git 分支同步的仓库静态契约（`AGENTS.md`），确保具体代码事实始终以本地磁盘为准。
* **Gateway 共享层（L3 长期认知与并行黑板）**：
  * 存储跨 CLI 共享的**个人教学认知画像**、**仓库历史 Review 踩坑库**，以及多 Worktree 并行时的**高层接口变更广播黑板（Blackboard）**。
  * **企业密级单向水闸**：异步蒸馏写入的记忆强制继承源项目的密级标签（如 `public_L1 / internal_L2 / secret_L3`）；网关检索时严格校验“记忆密级不得高于当前项目密级，且不得超出目标出口模型的信任等级”，阻断跨项目检索导致的高密级经验外流。

---

## 5. 核心机制三：网关常驻数字员工（Bots）与数据飞轮

在不阻塞任何前台同步转发热路径的前提下，网关利用异步事件总线与后台低优先级协程运行 5 类常驻运维与飞轮 Bot：

* **三大工程铁律**：
  1. **零热路径阻塞**：主转发链路仅异步写环形缓冲区/本地日志，确保网关极低转发开销。
  2. **拾荒式算力调度（Scavenger Policy）**：后台 Bot 严格绑定本地空闲算力、免费通道或即将刷新窗口的富余低价批处理配额，前台一旦有活跃请求立即退避。
  3. **人工确认门禁（Proposal Ack）**：除紧急熔断劣化上游节点外，Bot 生成的路由修改与 `SKILL.md` 补丁一律写入候选草案库，需经 `gw bot approve` 确认后热加载。
* **五大自动化岗位**：
  * **`Flywheel & Eval Bot`（数据飞轮炼金师）**：自动捕获“Flash 鬼打墙 → 借调旗舰一轮破局成功”的天然正负样本对，脱敏后更新同仓库动态示例库（DICL），并支持抽取历史真实请求对新接入模型做**暗流量回放评测（Shadow Replay）**。
  * **`SRE & FinOps Bot`（算力巡检与采购员）**：低峰期向付费中转站发送低成本隐藏金丝雀探针题（Canary Probe）并核对 Prefix Cache 账单比，发现疑似掺水降智或吞缓存差价时自动降权熔断。
  * **`Skill-Smith Bot`（技能与工具修补匠）**：夜间聚类高频 `tool_call` 参数校验报错与审查驳回原因，自动起草更防呆的虚拟工具正则约束与 `SKILL.md` 补丁。
  * **`SecOps Auditor Bot`（旁路安全审计官）**：利用本地小模型对外发流量镜像做异步深度语义复查，弥补同步正则脱敏盲区。
  * **`Memory Gardener Bot`（记忆园丁）**：夜间清理已合并分支的过期黑板广播，校验记忆锚点路径有效性并生成次日终端晨报。

---

## 6. Open-Core 双形态演进与微内核实现骨架

采用 **“单内核编译型数据面（Rust，`Axum` + `Tokio`）+ 配置开关分化个人版与企业版”** 的路线，次要矛盾（权限引擎、SSO、大盘）直接复用成熟开源组件，集中精力攻坚核心调度与密级配额壁垒：

### 6.1 个人极客版 vs 企业治理版切分

| 模块维度 | 个人极客开源版（零依赖开箱即用） | 小团队 / 企业治理版（合规与资产沉淀） |
| :--- | :--- | :--- |
| **部署与存储** | 单二进制启动，内置 `SQLite`（`FTS5` + 纯 Rust L2 归一化余弦混合重排，见 [`ADR-0006`](../adr/0006-pure-rust-hybrid-memory-and-enterprise-governance-seams.md)）与单页本地看板（默认仅绑 `127.0.0.1` 带鉴权） | 无状态水平扩展集群，切换 `PostgreSQL (pgvector)` + `Redis`，双向 Webhook 投影至 Linear/Jira |
| **环境接入体验** | `gw attach --detect` 一条命令自动扫描并纳管本机官方 CLI（挂载 MCP）与 `dsh`（配置 Proxy） | 统一分发团队私有 Skill 仓库、受控 MCP 注册中心与异步长耗时 `Tasks`（SEP-2663）托管 |
| **权限与配额控制** | 个人多通道预算软提醒、单卡片额度上限与防死循环自动熔断 | 内嵌 **`Casbin`（ABAC/RBAC）**，实现 **项目密级 × 人员分工 × 看板阶段** 三维动态配额矩阵与出境硬拦截 |
| **安全脱敏与审计** | 基础本地密钥/Token 出站扫描拦截 + 任务结束终端遥测省钱战报 | **流式可逆脱敏沙箱**（出站标识符语义替换 + 入站 SSE 滑动窗口实时还原）+ OIDC/SSO + 全链路 OTEL 审计 |

### 6.2 洋葱圈流式中间件流水线示意

```yaml
# gateway_pipeline.yaml — 微内核可插拔中间件与看板路由绑定示意
kanban_stage_policies:
  backlog_ask:   { pool: "tier/daily-quota-fast", lock_edit: true,  skills_mode: "read_only" }
  in_progress:   { pool: "tier/adaptive-coding",  lock_edit: false, enable_spot_escalation: true }
  ai_review:     { pool: "tier/cross-family-pro", lock_edit: true,  require_heterogeneous_model: true }

middleware_pipeline:
  inbound_request:
    - auth_lease_and_casbin_abac      # 校验卡片租约、人员角色、项目密级与对应配额池
    - tool_output_surgical_folder     # 归档超长构建日志，保留首尾报错与分页查阅句柄
    - trajectory_thrashing_detector   # 堆栈指纹查重，触发死循环复盘或单轮旗舰借调破局
    - capability_context_compiler     # 识别目标模型档位：透传极简 bash 或编译 SOP + 虚拟细粒度工具
    - memory_and_dicl_tail_injector   # 经密级水闸过滤后，在消息尾部追加避坑记忆与历史成功范例
    - reversible_dlp_pseudonymizer    # [企业/不可信中转站开启] 敏感域名、表名与常量可逆符号替换

  outbound_sse_stream:
    - upstream_dirty_frame_normalizer # 修复中转站不规范 Tool Call 分块，对齐思考块与签名缓存
    - reversible_dlp_restorer         # SSE 滑动窗口实时还原真实业务标识符
    - virtual_tool_to_bash_lowerer    # 将 Flash 虚拟工具调用安全转义并宏展开为本地 dsh bash 原语
    - async_event_ringbuffer_tap      # 零阻塞旁路投递轨迹事件，唤醒后台 Scavenger Bots
```

---

## 7. 量化验收指标、对照实验与里程碑路线

为直观验证“双平面网关 + 极简 `dsh`”相比“传统 ADE + 散装本地多套 Harness”的工程优势，围绕以下四个维度建立可复现基准（具体实测提升幅度会随硬件环境、测试集复杂度与模型组合不同而变化）：

### 7.1 四维核心验收指标与三大基准实验
* **核心量化指标**：
  1. **环境运维摩擦**：配置扇出度（新增 1 个 MCP/Skill/备用节点需修改的配置处数收敛至 $1$ 处）、新机器冷启动接入耗时（TTFC）、6 路 Worktree 并行时的本地驻留 MCP 子进程内存占用。
  2. **注意力连续性**：每 10 个并行任务的**人类被迫救火率（HIR）**、官方 CLI 规划与后台 `dsh` 执行之间的上下文零粘贴接力率。
  3. **经济性与能力增益**：20+ 轮长循环的 **Prefix Cache 实际命中率**、工具日志折叠压缩比、同一廉价模型在开启网关外骨骼前后的编译一次通过率。
  4. **企业级底座性能**：剥离上游推理耗时后，数千并发 SSE 长连接下网关自身增加的 P99 首包转发附加延迟与单连接内存开销。
* **三大标志性对照实验（`Agentic-Gateway-Bench`）**：
  * **实验 A（外骨骼增益对照）**：同一低价 Flash 模型在 `dsh` 裸 `bash` 直连 vs 经网关“SOP 内联 + 虚拟工具宏降级 + DICL 示例注入”下的仓库级任务完结率与总账单对比。
  * **实验 B（多路并发混沌抗压）**：内置混沌上游模拟器（随机注入 `429` 限流、畸形 SSE 帧与死循环单测），对比直连模式与网关护航模式下的自动完结率与人工干预次数。
  * **实验 C（高并发密级治理压测）**：开启 `Casbin` 三维策略与流式可逆脱敏中间件跑高并发 SSE 压测，输出火焰图、延迟分布与涉密请求对不可信节点的拦截准确率。

### 7.2 分阶段实施路线图（`M0–M3`）
本项目按 **`Milestone 0`（工程底座与前置 CI/CD）→ `Milestone 1`（双平面最小闭环与零明文保险箱）→ `Milestone 2`（能力自适应编译器与极薄看板）→ `Milestone 3`（双层密级记忆、常驻拾荒 Bot 与企业 Open-Core 交付）** 四个阶段增量演进。
各里程碑（`M0–M3`）的详细交付物清单与验收标准统一维护于单一权威路线图 [`docs/plans/roadmap-milestones.md`](../plans/roadmap-milestones.md)。当前 `HEAD` 已完整交付 **M1 双平面最小闭环**、**M2 能力自适应编译器（[`capability-compiler.md`](./capability-compiler.md)）/ 运行期防护（[`runtime-guards.md`](./runtime-guards.md)）/ 极薄看板（[`thin-kanban-workflow.md`](./thin-kanban-workflow.md)）**，以及 **M3 双层密级记忆（`gw-memory` [`memory-and-classification-sluice.md`](./memory-and-classification-sluice.md)）、常驻拾荒数字员工与数据飞轮（`gw-bots` [`scavenger-bots-and-flywheel.md`](./scavenger-bots-and-flywheel.md)）、企业级合规治理与可逆脱敏（`gw-enterprise` [`enterprise-governance-and-dlp.md`](./enterprise-governance-and-dlp.md)）、开源基准评测套件（`gw-bench` [`agentic-gateway-bench.md`](./agentic-gateway-bench.md)）、`gw bot` / `gw bench` CLI 子命令与 6 标签页 `@gateway/console` SPA（[`ui-design-system.md`](./ui-design-system.md)）**。
