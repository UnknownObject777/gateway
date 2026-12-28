# 零明文凭证保险箱契约（`credential-broker`）

本契约定义 `gw-vault`（领域概念：**Credential Broker**）的 `vault://` URI 语法、`SecretProvider` 抽象接缝、运行时多级解析顺序、启动预加载与热重载行为，以及基于 `aho-corasick` SIMD 的跨分片实时密钥反向擦除（`[GATEWAY_REDACTED_SECRET]`）契约。

- **决策依据**：[ADR-0002](../adr/0002-single-core-open-core-storage-split.md)、[ADR-0004](../adr/0004-rust-axum-microkernel.md)
- **当前代码锚点**：[`crates/gw-vault/src/lib.rs`](../../crates/gw-vault/src/lib.rs)

---

## 1. 模块边界与不变式（Invariants）

1. **零明文落盘与零明文日志**：
   - `configs/` 与版本库内配置文件仅允许存储 `vault://<key_name>` 引用；日志、错误堆栈、`tracing` 事件与 HTTP/MCP 响应仅可输出 `key_name` 与回退原因，**严禁记录任何凭证值或片段**。
2. **可替换凭证后端接缝（Testable `SecretProvider` Seam）**：
   - 所有生产、CLI 与测试代码通过 `SecretProvider` trait 访问凭证；单元测试使用 `InMemorySecretProvider` 并发隔离执行，生产路径默认注入 `KeyringSecretProvider`。
3. **无锁高并发热路径擦除**：
   - `SecretRedactor` 基于 `arc_swap::ArcSwap` 实现无锁读取、互斥锁串行更新自动机，支持流式 SSE 跨分片边界的恒定内存重叠窗口（Overlap Tail）扫描。

---

## 2. `vault://` URI 语法与存储定位

- **URI 语法**：`vault://<key_name>`
- **严格校验正则**：`^[a-z0-9][a-z0-9_-]{0,63}$`（长度 `1..=64`，禁止大写、斜杠、`.`、`..` 路径穿越或空白字符）。
- **操作系统原生钥匙串定位**：
  - `service`: 固定常量 `"agentic-ai-gateway"`
  - `account` / `user`: `<key_name>`（如 `nvidia_nim`、`openrouter`）
- **API 入口**：`VaultUri::parse(&str) -> Result<VaultUri, VaultError>`；非法格式返回 `VaultError::InvalidUri`。

---

## 3. `SecretProvider` 接缝与运行时解析顺序

### 3.1 `SecretProvider` Trait

```rust
pub trait SecretProvider: Send + Sync {
    fn get_secret(&self, key_name: &str) -> Result<Option<String>, VaultError>;
    fn set_secret(&self, key_name: &str, value: &str) -> Result<(), VaultError>;
    fn delete_secret(&self, key_name: &str) -> Result<(), VaultError>;
}
```

- **`KeyringSecretProvider`**：基于 `keyring::Entry::new("agentic-ai-gateway", key_name)` 适配 macOS Keychain、Windows DPAPI Credential Manager 与 Linux Secret Service。
  - 将 `keyring::Error::NoEntry` 归一化为 `Ok(None)`（表示未写入钥匙串）。
  - 将无头环境常见后端不可用错误（`keyring::Error::PlatformFailure`、`keyring::Error::NoStorageAccess`）显式归类为可回退后端异常（如 `VaultError::Unavailable { key_name, reason }`）或受控诊断事件，供上层 `CredentialBroker` 执行安全回退。
- **`InMemorySecretProvider`**：内存 `RwLock<HashMap<String, String>>` 替身，校验 `key_name` 合法性并支持无平台依赖的并行单元与集成测试。

### 3.2 `CredentialBroker` 运行时解析顺序

给定 `VaultUri`（`<key_name>`）与配置 `(allow_env_fallback, env_mappings, dotenv_path)`，解析遵循严格三步状态机：

1. **Step 1 — 主后端查询（`SecretProvider::get_secret`）**：
   - 若返回 `Ok(Some(val))` 且非空，立即采用该凭证并退出回退链。
2. **Step 2 — 受控环境变量 / `.env` 回退（仅当 Step 1 为 `Ok(None)` 或后端返回 `NoEntry` / `PlatformFailure` / `NoStorageAccess`，且 `vault.allow_env_fallback == true` 时触发）**：
   - 确定目标环境变量名：优先取 `vault.env_mappings.get(key_name)`（如 `nvidia_nim -> NVIDIA_API_KEY`），否则取 `key_name.to_ascii_uppercase()`。
   - 优先级顺序：**进程环境变量（`std::env::var`）优先**于本地 `.gitignore` 忽略的 `.env` 文件。
   - 读取 `.env` 时使用 `dotenvy`（支持引号与 `\r\n` 行尾，对缺失 `.env` 文件容错跳过），且**绝不修改当前进程全局环境表以免并发污染**（通过 `dotenvy::from_path_iter` 等只读解析）。
   - 记录脱敏诊断日志（仅包含 `key_name`、目标 env 变量名与回退原因，例如 `keyring unavailable -> process env` 或 `dotenv fallback`）。
3. **Step 3 — 失败归因**：
   - 若 `allow_env_fallback == false` 或上述均未命中非空值，返回 `Err(VaultError::MissingSecret(key_name))`。

---

## 4. 启动预注册、局部降级与动态重载

1. **启动预解析（Eager Startup Registration）**：
   - `gw serve` 启动时通过 `CredentialBroker::register_tracks` 遍历已配置的 `tracks[*].api_key_ref`，逐条解析并向共享 `Arc<SecretRedactor>` 注册所有已获取的非空凭证。
   - 若某条 **Compute Track** 凭证缺失（`MissingSecret`），在 `TrackHealthRegistry` 中将其标记为 `configured = false` 并记录告警（仅含 `track_id` 与 `key_name`），**不得阻塞或崩溃其他已就绪轨道**的路由服务（若全部轨道均未就绪，请求时返回明确 `503` 错误而非 panic）。
2. **动态重载（Dynamic Reload / In-Process Update）**：
   - 暴露 `CredentialBroker::reload_options` / `set_secret` / `delete_secret` / `check_secret` 能力；当配置热加载或同一进程内调用 `set_secret` 更新凭证后，同步更新 `SecretRedactor` 内的 `AhoCorasick` 自动机，立即生效于后续出/入站擦除。

---

## 5. `SecretRedactor` SIMD 擦除与流式跨分片重叠窗口

### 5.1 自动机构建与匹配语义

- **最小可擦除长度**：`MIN_REDACTABLE_SECRET_LEN = 8` 字节（忽略短于 8 字节的值以防误伤常规文本与状态字）。
- **匹配语义**：`aho_corasick::MatchKind::LeftmostLongest`，防止短前缀凭证抢先匹配导致长密钥尾部残余明文泄露。
- **统一替换标记**：`REDACTION_MARKER = "[GATEWAY_REDACTED_SECRET]"`（参见 [`GLOSSARY.md`](../../GLOSSARY.md)）；`SecretRedactor::redact_and_count` 对已包含 `REDACTION_MARKER` 的片段保持原样幂等跳过，不触发重复计数或二次破坏。
- **原子快照**：`register_secret(&str)` 在 `write_lock` 内去重追加模式，重建 `AhoCorasick` 并通过 `ArcSwap::store` 原子切换，同时维护 `max_secret_len: usize`（空模式表时为 `0`）。

### 5.2 流式分片重叠尾（Overlap Tail）不变式

当 SSE 流增量下发 `delta.content`、`delta.reasoning_content`、`delta.tool_calls[*].function.arguments` 或原始文本块时，单个真实密钥可能被 TCP/SSE 分片劈成两段（例如 `"nvapi-abc"` 与 `"def123456"`）。

`SecretRedactor::new_stream_scrubber(&self) -> StreamingRedactor` 必须满足以下不变式：

1. **有界尾缓冲（Bounded Overlap Tail）**：
   - 内部 `pending` 缓冲严格只保存**未脱敏的原始输入字节**（绝不将新替换出的 `[GATEWAY_REDACTED_SECRET]` 回插到 `pending` 中），并对上游文本中已存在的完整或分片 `[GATEWAY_REDACTED_SECRET]` 标记保持原样幂等透传（不重复计数、不二次损坏）；
   - 计算当前安全回留字节数 `holdback = max(max_secret_len, REDACTION_MARKER.len()).saturating_sub(1)`（当无任何已注册模式即 `automaton == None` 时直接零延迟输出）及安全前缀上限 `safe_limit = floor_char_boundary(tail, tail.len() - holdback)`；
   - 在 `pending` 上运行 `LeftmostLongest` 自动机迭代匹配：仅当 `m.start() + max_secret_len <= pending.len()`（即所有以 `m.start()` 起始的更长前缀密钥均已完整落入 `pending`）时，才将前缀与原子 `[GATEWAY_REDACTED_SECRET]` 写入出站缓冲；否则在 `m.start()` 处挂起等待下一分片，彻底消除重叠前缀密钥（如 `secret_a` vs `secret_a_longer`）的尾部泄露。
2. **流结束冲洗（EOF Flush）**：
   - 在上游发送 `finish_reason`、`[DONE]` 或连接关闭时，调用 `finish()` 对残余原始 `pending` 执行一次 `LeftmostLongest` 替换并一次性吐出，确保零字节丢失与零重复计数。
3. **全链路覆写面（Full Scrubbing Surface）**：
   - 除流式 SSE 增量帧外，以下路径**必须**经过 `SecretRedactor::redact` 擦除后再返回或落盘：
     - 非流式 `/v1/chat/completions` JSON 响应体；
     - 上游 `4xx` / `5xx` 错误响应体与传输异常消息；
     - `GET /healthz` 序列化 JSON；
     - `gw-mcp` 工具（`gateway_health`、`skills_list`、`skills_read`）返回值与报错字符串；
     - 诊断/错误格式化输出。

<!-- code-anchor: crates/gw-vault/src/lib.rs -->
