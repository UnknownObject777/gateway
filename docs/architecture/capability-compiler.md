# 能力自适应上下文编译器与跨平台工具降维契约（`capability-compiler`）

本契约定义 `gw-compiler`（领域概念：**Capability-Adaptive Compiler** 与 **Tool Lowering**）的公开接缝（Seams）、前缀缓存（Prefix Cache）保持不变式、`TargetShell` 检测顺序、四类严格 JSON-Schema 虚拟工具契约、Fail-Closed 参数校验与单引号转义规则、有界 SSE 增量累加器以及跨档位历史虚拟工具调用归一化契约。

- **决策依据**：[ADR-0001](../adr/0001-dual-plane-gateway-and-thin-harness.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **一手调研溯源**：[`docs/research/m2-compiler-kanban-and-ui-seams.md`](../research/m2-compiler-kanban-and-ui-seams.md)
- **当前代码锚点**：[`crates/gw-compiler/src/lib.rs`](../../crates/gw-compiler/src/lib.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **前缀缓存字节稳定性（Prefix-Cache Byte Identity）**：
   - `static_system_prompt(tier, scene, target_shell, exposed_virtual_tools)` 对相同的 `(ActiveTier, WorkflowScene, TargetShell, exposed_virtual_tools)` 集合输出**字节级完全一致**的静态前缀（对 `exposed_virtual_tools` 先做规范排序去重）。
   - `static_virtual_tools(target_shell, include_inspect_archived_log, lock_file_edit)` 对相同参数输出**字节级完全一致**的 JSON-Schema 工具数组，且所有虚拟工具均声明 `"additionalProperties": false`。
   - 若入站 `messages[0]` 角色为 `"system"` 或 `"developer"`，仅在其顶部合并一次静态网关前缀（以 `\n\n` 分隔），**绝不**插入第二个连续 `"system"` 消息。
2. **单一尾部 `<system-reminder>` 动态注入**：
   - 所有动态上下文（`FlashGuided` SOP 检查单、`tutor` 苏格拉底引导教学指令、经由 `skills_dirs` 匹配并按数量/字符上限截断且经脱敏处理的 `SKILL.md` 片段、折叠日志提示、Stage 1/2 **Spot Escalation** 提醒，以及 M3 经由 `CompileInput::with_memory_reminders` 传入并经可选 `redact` 回调擦除的按轨道长期认知记忆与 **Blackboard** 摘要片段 `memory_reminders`）仅作为**单个尾部 `<system-reminder>...</system-reminder>` 块**追加到最新一条 `"user"` 消息末尾；`static_system_prompt`、`static_virtual_tools` 与历史更早消息保持 100% 字节级不变。
3. **跨平台 `Tool Lowering` 失败关闭（Fail-Closed）与只读桥接兼容**：
   - 任何参数均先执行预转义字符拒止，再执行严格白名单正则/长度/无前导 `-` 校验与目标 Shell 单引号转义；任何异常或越界均直接拒绝，绝不拼接未转义原串。
   - 生成的底层命令与 `companion/dsh-plugin-gateway-bridge` 的只读命令分类器兼容，确保在 `ask` / `tutor` / `review` 场景下只读检索与只读状态查询安全通过。

---

## 2. 公开接口接缝（Public Seams）

| 类型 / 函数 | 职责与契约 |
| :--- | :--- |
| `AdaptiveCompiler::compile(&self, ir: &mut ChatRequestIr, input: &CompileInput<'_>) -> Result<CompiledRequest, CompilerError>` | 主编译入口：检测 `TargetShell`，在 `FlagshipMinimal` 下归一化历史虚拟工具调用，按档位编译 `ir.tools`，合并唯一前导系统前缀，加载并裁剪 `SKILL.md` 片段，向最新 `user` 消息追加单个 `<system-reminder>`。 |
| `CompileInput::with_memory_reminders(mut self, reminders: &'a [String]) -> Self` | M3 动态记忆与 `Blackboard` 注入构建器（`memory_reminders: &'a [String]`，默认 `&[]`）：每条非空提醒经 `CompileInput.redact` 擦除后追加至同一尾部 `<system-reminder>` 内部，绝不污染静态系统前缀缓存。 |
| `TargetShell::detect(tools: Option<&[Value]>, header_hint: Option<&str>) -> TargetShell` | 按优先级判定目标 Shell：含 `"pwsh"` 且不含 `"bash"` → `Pwsh`；含 `"bash"` → `Bash`；均缺失时读取 `X-Target-Shell`（`bash` \| `pwsh`），默认回退 `Bash`。 |
| `static_system_prompt(tier, scene, target_shell, exposed_virtual_tools) -> String` | 生成与编译后工具集严格对齐的确定性静态前缀（仅描述实际暴露的虚拟工具）。 |
| `static_virtual_tools(target_shell, include_inspect_archived_log, lock_file_edit) -> Vec<Value>` | 生成严格 `additionalProperties: false` 的虚拟工具声明；仅当入站 `tools` 未声明 `inspect_archived_log` 时注入该工具。 |
| `load_matching_skill_snippets(skills_dirs, scene, query_text, max_snippets, max_total_chars, redact) -> Vec<SkillSnippet>` | 规范化路径并阻断符号链接逃逸，按场景与关键字匹配 `SKILL.md`，限制片段数与总字符数并调用可选脱敏回调。 |
| `lower_virtual_tool_call(kind, arguments, target_shell, bind_addr)` / `lower_virtual_tool_call_json(...)` | 对单个虚拟工具调用执行 `deny_unknown_fields` 反序列化、Fail-Closed 参数校验、Shell 单引号转义并输出 `LoweredToolCall`。 |
| `VirtualToolAccumulator`（`MAX_VIRTUAL_TOOL_ARGS_BYTES = 65_536`） | 按 `(choice_index, tool_index)` 有界缓冲流式 SSE 虚拟工具分片（硬上限 `64 KiB`），原生工具透传，槽位轮换或结束时统一校验降维或失败关闭。 |
| `normalize_historical_virtual_tool_calls(messages, target_shell, bind_addr) -> usize` | 跨档位切换（如 Stage 2 `Spot Escalation` 切至 `FlagshipMinimal`）时，将历史 `assistant.tool_calls` 中的虚拟工具调用重写为原生 `"bash"`/`"pwsh"` 调用或安全注释无效旧参。 |

### 出站可选参数兼容性

每次尝试一条 **Compute Track** 时，代理在该次请求的独立副本上调用 `drop_unsupported_params`。只有 `ModelPricingCatalog` 解析出的能力为 `Some(false)` 才移除下表中实际存在的顶层字段。`None` 和 `Some(true)` 均保留原值。

| 能力 | 可移除字段 |
| :--- | :--- |
| `supports_logprobs` | `logprobs`、`top_logprobs` |
| `supports_reasoning` | `reasoning_effort` |
| `supports_function_calling` | `parallel_tool_calls` |
| `supports_prompt_caching` | `prompt_cache_key`、`prompt_cache_retention` |

此步骤不修改消息、工具定义、工具选择或安全控制字段，也不按模型名称推测 `temperature` 或 `stream_options` 的兼容性。既有的流式重试独立处理。返回的字段名按字典序排列，在普通和 SSE 响应中以逗号连接，例如 `X-Gateway-Dropped-Params: logprobs,top_logprobs`。没有移除字段时省略该响应头。故障切换时不继承前一次尝试的移除记录。

---

## 3. 档位编译与 `Workflow Scene` 策略矩阵

1. **`FlagshipMinimal`（`Thin Harness` 模式）**：
   - 原生 `ir.tools`（`bash`、`pwsh`、`edit`、`write`、`apply_patch` 与 MCP 工具）原样透传；
   - 扫描历史 `assistant.tool_calls` 并归一化残留虚拟工具调用至当前 `TargetShell`。
2. **`FlashGuided`（`Thick Harness` 模式）**：
   - 隐藏原始 `"bash"` 与 `"pwsh"`；当 `scene.harness_policy() == HarnessPolicy::LockFileEdit`（`ask`、`tutor`、`review`）时同步隐藏 `"edit"`、`"write"`、`"apply_patch"`；
   - 在 `ir.tools` 为 `Some(...)` 时暴露受控虚拟工具：`safe_code_search`、`run_scoped_test`、`git_status_or_diff`，以及仅当入站工具列表尚未包含 `inspect_archived_log` 时补充 `inspect_archived_log`。
3. **`tutor` 场景约束**：
   - 无论处于 `FlagshipMinimal` 还是 `FlashGuided`，均在尾部 `<system-reminder>` 中追加苏格拉底引导教学指令。

---

## 4. 虚拟工具 JSON Schema 与 `Tool Lowering` 规约

### 4.1 预转义拒止与字段白名单

- **预转义拦截（`Bash` 与 `Pwsh` 通用）**：在任何转义之前拒绝 NUL（`\0`）、CR（`\r`）、LF（`\n`）、Unicode 行/段分隔符（`\u{0085}`、`\u{2028}`、`\u{2029}`）及 Unicode 智能/弯引号（`\u{2018}`–`\u{201F}`、`\u{2039}`、`\u{203A}`）。
- **Flag 注入阻断**：`path`、`glob`、`filter`、`package` 严禁以 `-`（含 `--`）开头。
- **严格字段校验**：
  - `path`：非空且 `<= 256` 字符，禁止前导 `/`、`\`、盘符/UNC（`:`、`\`）及 `..` 分段，匹配 `^[A-Za-z0-9._/@+][A-Za-z0-9._/@+-]*$`。
  - `glob`：非空且 `<= 128` 字符，禁止 `..`，匹配 `^[A-Za-z0-9_.*?/{}][A-Za-z0-9_.*?/{}-]*$`。
  - `filter`：匹配 `^[A-Za-z0-9_.:/][A-Za-z0-9_.:/-]{0,127}$`。
  - `package`：匹配 `^[A-Za-z0-9_.][A-Za-z0-9_.-]{0,63}$`。
  - `pattern`：非空且 `<= 256` 字符，通过预转义字符拒止检查。
  - `blob_id`：匹配 `^blob_[A-Za-z0-9_-]{8,64}$`，且 `1 <= start_line <= end_line`、`end_line - start_line < 400`。
- **单引号转义**：
  - `TargetShell::Bash`：`'` + `s.replace('\'', "'\\''")` + `'`
  - `TargetShell::Pwsh`：`'` + `s.replace('\'', "''")` + `'`

### 4.2 降维命令映射表

| 虚拟工具 | `Bash` 降维命令 | `Pwsh` 降维命令 |
| :--- | :--- | :--- |
| `safe_code_search` | `rg -n --fixed-strings --max-count <1..=100> [--glob <q_glob>] -- <q_pattern> <q_path_or_dot>` | 同左（使用 `Pwsh` 单引号转义） |
| `run_scoped_test` (`cargo_test`) | `cargo test [--package <q_pkg>] [<q_filter>]` | 同左（使用 `Pwsh` 单引号转义） |
| `run_scoped_test` (`cargo_check`) | `cargo check [--package <q_pkg>]` | 同左（使用 `Pwsh` 单引号转义） |
| `run_scoped_test` (`npm_test` / `pnpm_test`) | `npm test [-- <q_filter>]` / `pnpm test [-- <q_filter>]` | `npm test ['--' <q_filter>]` / `pnpm test ['--' <q_filter>]` |
| `run_scoped_test` (`pytest`) | `pytest [-k <q_filter>]` | 同左（使用 `Pwsh` 单引号转义） |
| `git_status_or_diff` (`status`\|`diff`\|`diff_stat`) | `git <subcmd> [-- <q_path>] \| head -n <1..=200>` | `git <subcmd> [-- <q_path>] \| Select-Object -First <1..=200>` |
| `git_status_or_diff` (`log_oneline`) | `git log --oneline -n <1..=200> [-- <q_path>]` | 同左（使用 `Pwsh` 单引号转义） |
| `inspect_archived_log` | `curl -fsS 'http://<bind_addr>/api/blobs/<blob_id>?start_line=<s_>&end_line=<e_>'` | `Invoke-RestMethod -Uri 'http://<bind_addr>/api/blobs/<blob_id>?start_line=<s_>&end_line=<e_>'` |

<!-- code-anchor: crates/gw-compiler/src/lib.rs -->
<!-- code-anchor: crates/gw-compiler/src/compat.rs -->
