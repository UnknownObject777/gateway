# Agentic AI Gateway

面向多智能体并行研发的双平面状态感知型网关与极薄本地执行层协同领域，统一治理算力轨道调度、按能力上下文编译、无头看板流转与跨项目记忆密级边界。

## 三层拓扑与双平面

**ADE**:
位于三层协同架构顶层的多任务工作空间编排环境，统筹并行隔离工作区与本地 **Thin Harness** 生命周期，并充当过滤后台未决干扰的人类注意力边界。
_Avoid_: IDE, workspace manager

**Thin Harness**:
剥离了长期记忆、多模态解析与外部凭证管理的极简本地沙箱执行环境，专注于受控命令执行、原子文件修改与实时语言诊断。
_Avoid_: client agent, local runner

**Gateway Bridge**:
嵌入 **Thin Harness** 内部的轻量协同桥接组件，用于向 **Compute Plane** 传递当前 **Workflow Scene** 上下文并在本地落实网关下发的读写权限约束。
_Avoid_: client SDK, proxy wrapper

**Control Plane**:
网关面向各类本地智能体与 **Thin Harness** 暴露的认知资产与状态治理平面，统一托管技能目录、**Thin Kanban**、长期记忆、**Blackboard** 与多模态解析能力而不接管推理流量。
_Avoid_: admin API, management service

**Compute Plane**:
网关面向 **Thin Harness** 暴露的无状态推理流量调度平面，负责抹平跨厂商思考过程与工具调用语义差异并在多条 **Compute Track** 之间执行弹性路由。
_Avoid_: forwarding proxy, model adapter

## 算力轨道与上下文编译

**Compute Track**:
按合规资质、服务稳定性与数据信任等级划分的上游推理算力通道类别，构成 **Compute Plane** 与 **Classification Sluice** 实施分流路由的信任基准。
_Avoid_: provider group, upstream channel

**Capability-Adaptive Compiler**:
根据目标模型能力档位与当前 **Workflow Scene** 动态塑形请求上下文与可用工具形态的网关编译器，在维持静态前缀可缓存性的同时适配不同档位模型的规划能力。
_Avoid_: prompt builder, template engine

**Tool Lowering**:
**Compute Plane** 将轻量模型输出的受限高层虚拟工具调用经参数安全校验后展开为 **Thin Harness** 原生底层执行原语的流式语义降级机制。
_Avoid_: tool translation, command wrapping

**Workflow Scene**:
界定特定研发阶段（询问、教学、重构、审查或迁移）下本地 **Thin Harness** 物理读写边界与网关 **Compute Track** 路由策略的标准协同场景契约。
_Avoid_: chat mode, prompt preset

## 运行期护栏、看板与记忆治理

**Thin Kanban**:
由 **Control Plane** 托管的无头任务流转状态机，通过列状态、**Card Lease** 与结构化阻塞提问协调多工作区智能体的并行认领与异构审查交接。
_Avoid_: project board, task manager

**Card Lease**:
将 **Thin Kanban** 中处于执行态的任务卡片独占绑定至单一并行工作区的临时所有权契约，防止多智能体重复认领并在卡片完结时失效。
_Avoid_: session token, worker lock

**Tool Output Folding**:
将 **Thin Harness** 回传的超长工具原始输出归档保留、仅向模型上下文注入关键首尾诊断摘要与按需分页检视入口的入站信息压缩机制。
_Avoid_: log truncation, output clipping

**Spot Escalation**:
当任务在连续推理轮次陷入重复错误振荡时，由 **Compute Plane** 临时单轮借调高阶旗舰模型生成破局方案、随后回归常规算力池继续执行的救援机制。
_Avoid_: model fallback, permanent upgrade

**Blackboard**:
由 **Control Plane** 托管的跨工作区短期共享公告区，供同一批次并行任务广播高层模块接口变更摘要以预防盲改冲突。
_Avoid_: shared cache, message bus

**Classification Sluice**:
约束异步蒸馏记忆继承源项目密级、并在检索注入与路由时强制要求资产密级同时不高于当前项目密级与目标 **Compute Track** 信任等级的单向防泄密边界。
_Avoid_: permission filter, access middleware

**Credential Broker**:
集中托管外部服务敏感凭证的零明文代填与擦除组件，按 **Workflow Scene** 最小权限代表本地沙箱注入访问授权并在入站响应中反向抹除意外回显的明文密钥。
_Avoid_: secret store, env loader

**Reversible Pseudonymization**:
在请求离开安全边界前将敏感业务标识符映射为等语法临时符号、并在返回流中实时还原真实标识符的会话级双向脱敏机制。
_Avoid_: static masking, redaction

**Scavenger Bot**:
旁路异步订阅网关运行事件、仅利用空闲或临期廉价配额执行评测、调优与治理巡检，且所产策略变更须经人工确认后生效的后台常驻数字员工。
_Avoid_: background cron, daemon worker
