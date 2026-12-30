# `dadrus/heimdall` 一手架构调研与可吸收设计沉淀

- **调研日期**：2026-12-30
- **参考仓库**：`dadrus/heimdall`（Apache-2.0，本地浅克隆 `.reference/heimdall`，commit `b2e9ff2`）
- **对标范围**：Identity-Aware Proxy / Access Control Proxy（NIST SP 800-207 Zero Trust PEP）、声明式规则流水线、可插拔 Mechanism 接口、动态规则热重载、安全与缓存键设计、低基数可观测性及离线校验 DX。
- **关联文档**：[`docs/architecture/core-ir-and-pipeline.md`](../architecture/core-ir-and-pipeline.md)、[`docs/architecture/compute-plane-proxy.md`](../architecture/compute-plane-proxy.md)、[`docs/architecture/enterprise-governance-and-dlp.md`](../architecture/enterprise-governance-and-dlp.md)、[`docs/research/2026-12-30-ecosystem-trends-and-agent-roadmap.md`](./2026-12-30-ecosystem-trends-and-agent-roadmap.md)。

> 注：文中所有源码引用均直接核验自 `.reference/heimdall`（commit `b2e9ff2`），使用行内路径标注（避免失效的本地忽略目录链接）。

---

## 1. 核心设计哲学与流水线心智模型

Heimdall 定位为云原生 **Policy Enforcement Point（PEP）**，强调四大优先级：**安全（Fail-Closed 默认拒绝与显式信任边界）**、**性能（热路径低分配）**、**清晰抽象（独立可替换的步骤类型）**与**简洁性**。

### 1.1 隐式阶段化规则流水线（Implicitly Staged Pipeline）

所有入站请求经 HTTP/gRPC 中间件链后，匹配到一条 `Rule`，并严格按隐式阶段执行（`internal/rules/rule_pipeline.go:25-186`、`internal/rules/rule_pipeline_builder.go:111-259`）：

```mermaid
flowchart LR
    Req["Incoming Request"] --> MW["Middleware Chain<br/>(ioprogress -> trustedproxy -> recovery -> otel -> limits -> validation -> cache)"]
    MW --> Match["RuleRepository.FindRule<br/>(copy-on-write RadixTrie)"]
    Match --> AuthN["Authentication Stage<br/>(grouped by principal fallback chain)"]
    AuthN --> Subj["Subject Handlers<br/>(contextualizer & authorizer interleaved)"]
    Subj --> View["PrepareUpstreamView(target)"]
    View --> Fin["Finalization Stage<br/>(header / cookie / jwt / client_creds)"]
    Fin --> Commit["Committer<br/>(Decision 200 / ext_authz OK / Proxy Hop)"]
    AuthN -. error .-> Err["Error Pipeline<br/>(conditional on_error -> default)"]
    Subj -. error .-> Err
    Fin -. error .-> Err
```

核心不变式：
1. **构建期阶段顺序锁死**：`authenticators` 必须最前，`contextualizer` 与 `authorizer` 归属同一 `subjectHandlers` 阶段且**可按需交错排列**（例如先查外部上下文再授权，或先粗粒度放行再补上下文），`finalizers` 必须最后（`rule_pipeline_builder.go:186-259`）。
2. **默认身份要求**：每条合法流水线必须至少包含一个产出 `"default"` Principal 的 Authenticator（`rule_pipeline.go:170-186`）。
3. **决策与变更分离**：`PrepareUpstreamView(target)` 在 `subjectHandlers` 与 `finalizers` 之间显式调用（`rule_pipeline.go:69`），隔离“授权判定”与“出站头/凭证改写”。

### 1.2 单协调器三接入面（One Coordinator, Three Surfaces）

Heimdall 通过统一的 `requestcoordinator.New(exec, contextFactory, committer)` 支撑三种运行模式：
- **`decision`（`forward_auth` HTTP）**：返回 `acceptedCode`（默认 `200`）与改写后的响应头，无 Body（`internal/handler/decision/service.go:49-126`）。
- **`envoyextauth/grpcv3`**：Envoy `ext_authz` gRPC v3 适配器（`internal/handler/envoyextauth/grpcv3/`）。
- **`proxy`（直接反向代理）**：复用 `httputil.ReverseProxy` 与 `profileRoundTripper`（区分 HTTP/1.1 Upgrade、HTTP/2 原生 gRPC/H2C 与普通连接池，`internal/handler/proxy/round_tripper.go:66-160`）。

---

## 2. 关键子系统与一手源码机制

### 2.1 规则引擎与路由匹配

- **双层 copy-on-write `radixtrie.Trie[rule.Route]`**（`internal/x/radixtrie/trie.go:36-200`、`internal/rules/repository_impl.go:73-78,126-221`）：
  - 先按 `host`（`.` 分隔）再按 `path`（`/` 分隔）匹配，支持静态段、命名参数（`:param`）与尾部通配符（`*`）。
  - **跨 `RuleSet` 冲突前置拦截**：`AddRuleSet` / `UpdateRuleSet` 先在临时 Trie 上校验冲突，仅允许同一 `RuleSet` 共享节点，且禁止新规则引入更宽泛路由覆盖其他 `RuleSet`；校验通过后 `Clone()` 并在短写锁内原子替换 `r.index`。
- **路径与编码斜杠防护**：
  - `allow_encoded_slashes` 默认 `off`（`internal/rules/rule_factory_impl.go:127-130`）；
  - `urlx.InspectPath`（`internal/x/urlx/path.go:42-120`）单遍扫描 `%2e`、`%2f`、`%5c`、字面 `\` 与 `#` 片段，在路由查找前即拦截路径穿越。
- **`default_rule` 兜底与模板继承**：若配置 `default_rule`，既在未命中路由时兜底（否则 Fail-Closed 返回 `ErrNoRuleFound`），也作为缺失 `execute`/`on_error` 规则的阶段继承模板（`rule_factory_impl.go:268-330`）。
- **核验澄清**：源码与文档中**不存在**可配置的 `backtracking_limit` 字段；`backtracking` 一词仅出现在测试 `internal/rules/repository_impl_test.go:1279,1345` 中描述 Trie 回退匹配行为。

### 2.2 可插拔 `Mechanism` 与条件执行模型

核心接口极其克制（`internal/pipeline/step.go:19-48`、`internal/rules/mechanisms/types/mechanism.go:25-55`）：

- `Mechanism`：`Name()`、`Kind()`（`authenticator | authorizer | contextualizer | finalizer | error_handler`）、`CreateStep(resolver, def)`；
- `Step`：`ID()`、`Type()`、`Kind()`、`Execute(ctx, sub)`、`Accept(visitor)`（支持 `VisitInsecure` 与 `VisitPrincipalNamer` 静态安全巡检！）。
- **Prototype / Instance 配置覆盖锁**：全局默认实例可通过 `CreateStep` 按规则覆盖配置，但安全关键字段以 `validate:"not_allowed"` 严格禁止单条规则覆写（`internal/validation/built_in.go:30-44`、`jwt_authenticator.go:289-295`）。
- **无 `continue` 标志，靠组合表达回退**：同名 `principal` 的 Authenticator 自动编组为 `compositePrincipalCreator`（`internal/rules/composite_principal_creator.go:29-66`），按序降级回退；唯独包含 `"tls:"` 的错误立即中断并升级为 `pipeline.ErrInternal`。
- **CEL 条件装饰器（`if`）与遥测装饰器**：`conditionalStep` 基于 `cel-go` 预编译 `Request + Subject`（或 `Request + Error`）条件表达式（`cel_execution_condition.go:29-75`）；`telemetryStep` / `telemetryRule` 仅在开启 `tracing.cover_rules` 时包裹执行，保护关闭态热路径。

### 2.3 动态规则源、防抖合并与**源码级反面警示**

| Provider | 触发机制 | 变更检测 | 关键行为 |
| :--- | :--- | :--- | :--- |
| `filesystem` | `fsnotify` | YAML 原始 SHA-256 | 解析/校验失败保留旧规则；未使用 `fswatch/coalescer.go` |
| `httpendpoint` | `gocron` 轮询 | Body SHA-256 + `httpcache` | 开启 `WithErrorOnUnused(true)` 严格校验未知字段 |
| `cloudblob` | S3/GCS/Azure 轮询 | `attrs.MD5` | 支持单对象或前缀列表 |
| `kubernetes` | Informer + Webhook | CRD UID / `auth_class` | 含 Admission Validating/Conversion Webhook |

- **值得借鉴的亮点**：
  - `fswatch/coalescer.go:35-199` 实现 `debounce` + `maxDebounce` 防饥饿上限 + `mergeOp`（如 `OpDeleted + OpAdded -> OpChanged`），用于密钥/JWKS 文件监听；
  - `ruleset_processor_impl.go:105-197` 先为新 `RuleSet` 创建 `secrets.ScopedResolver`，完成全部编译并 `awaitReady(ctx)` 后再原子切入 `Repository`，失败则在 `defer` 中释放 scoped watcher。
- **需要显式规避的真实 Bug（反面教材）**：
  - 在 `provider/httpendpoint/provider.go:184-224` 与 `provider/cloudblob/provider.go:180-236` 中，`ErrInternal` / `ErrConfiguration` 会提前返回保留旧规则，但**瞬时网络错误（`ErrCommunication` / `ErrCommunicationTimeout`）会穿透返回空 `RuleSet` 并触发 `OnDeleted` 卸载已有规则**！Ratatoskr 在实现任何热重载时必须保持“任意读取/网络/解析错误一律保留 Last-Known-Good”。

### 2.4 安全与零信任工程细节

1. **Header 分类学与防伪造**：`internal/headerpolicy/policy.go:24-94` 将请求头显式分为 `Ordinary`、`ProxyOwned`（`Forwarded`、`X-Forwarded-*`、`X-Envoy-*`）与 `Transport`（hop-by-hop、伪头、`Content-Length`），禁止规则改写非 `Ordinary` 头；`trustedproxy` 中间件（`trustedproxy/handler.go:29-43`）对非受信任来源剥离所有转发头；`requestvalidation`（`requestvalidation/handler.go:27-56`）拒绝非法 `Host` 与**重复的 `X-Forwarded-{Host,Method,Proto,Uri}`**。
2. **默认禁用弱算法与错误脱敏**：`default_allowed_algorithms.go:21-29` 默认禁用 RSA PKCS#1 v1.5；错误处理器默认 `verbose: false`（不返回 Body，`formatter.go:74-92`），开启时附带 `X-Content-Type-Options: nosniff`。
3. **模板引擎风险点（勿照搬）**：虽删去了 Sprig 的 `env` / `expandenv`（`template/template.go:56-57`），但 `header_finalizer.go:107` 按 `"\n"` 拆分渲染结果生成多值响应头，存在换行注入风险。
4. **CLI 安全默认值**：`cmd/flags/enforcement.go:25-53` 默认强制 TLS、禁止 `0.0.0.0/0` / `::/0` 进入 `trusted_proxies`、禁止 `default_rule` 以不安全认证器起手，除非显式传 `--insecure-skip-*`。
5. **前置资源限流**：`bodylimit`、`requestlimit`、`ioprogress`（空闲与最小速率超时）位于规则匹配与反序列化之前。

### 2.5 领域隔离缓存键（`cachekey.Builder`）

- `internal/cache/cachekey/builder.go:30-107` 使用 `"heimdall-cache-key:v1"` 域标签 + **8 字节大端长度前缀**拼接每个字段后做 SHA-256，从根本上消灭 `("ab","c")` 与 `("a","bc")` 的哈希拼接碰撞。
- `internal/cache/memory/cache.go:32-114` 默认设 `128 MB` 字节预算上限（单条目额外计入 `184B` 结构体开销）。
- `internal/httpcache/round_tripper.go:37-250` 仅缓存 `GET/HEAD`，明确拒绝对包含易变头（如 `Signature`、`traceparent`）的 `Vary` 响应落缓存。

### 2.6 可观测性、基数纪律与离线校验 CLI

- **Prometheus 独立环回监听**：默认 `127.0.0.1:9464/metrics`（GET-only），未知 HTTP Method 统一折叠为 `"_OTHER"` 防标签基数爆炸（`internal/handler/middleware/http/otelmetrics/handler.go:128-145`）。
- **核心自定义指标**：`cache.get.requests`、`cache.set.requests`、`certificate.expiry`、`rule.execution.duration`（微秒级桶，受 `cover_rules` 开关保护）、`rules.loaded`。
- **只读管理端**：`GET /health` 与支持 ETag 的 `GET /.well-known/jwks`（`internal/handler/management/handler.go:46-69`）。
- **离线校验神器**：`heimdall validate config` 与 `heimdall validate ruleset`（`cmd/validate.go:31-43`）在不监听端口的情况下复用真实配置解码器、SecretManager 与安全策略校验；配套 `cmd/validate/test_data/` 下 **20+ 个负向安全夹具**（如 `config-insecure-trusted-proxies.yaml`、`config-no-tls-in-redis-cache.yaml`），让安全不变量一目了然！

---

## 3. 吸引贡献者（Contributor Experience）的亮点做法

1. **视觉先行的概念文档**：11 张职责清晰的 SVG 架构图（`docs/assets/diagrams/*.svg`）+ JSON Schema（`schema/config.schema.json`）+ `vacuum` 校验的 OpenAPI，新人 5 分钟即可建立流水线心智模型。
2. **负向安全夹具即活文档**：`cmd/validate/test_data/` 里的每一个非法配置夹具都直观告诉贡献者“系统守护哪条红线”，比干瘪文字更容易触发首次 PR（新增一条安全检查 + 对应负向夹具）。
3. **极简扩展面**：新增 Mechanism 只需实现小接口、注册名称、补单测；`// GIVEN / // WHEN / // THEN` 测试风格统一，评审门槛清晰。
4. **应规避的贡献摩擦**：`CONTRIBUTING.md:29,44-52` 强制要求 GPG 签名提交及庞杂本地工具链（`golangci-lint`、`hadolint`、`helm`、`go-licenses`、`kubeconform`），会劝退野生贡献者与自主编码 Agent。Ratatoskr 继续保持 `./scripts/check.sh` 零付费 Key 纯离线单命令即可。

---

## 4. 与 Ratatoskr 的对标映射：已拥有 vs 值得吸收 vs 拒绝照搬

### 4.1 Ratatoskr 已拥有（避免重复建设）

- **零明文凭证与流式擦除**：`gw-vault`（`vault://` + 系统钥匙串 + `ArcSwap`/`AhoCorasick` 擦除）。
- **OIDC/JWT 严格键源隔离**：`gw-enterprise` 已禁止 JWKS `kty: "oct"`、强制校验 `iss`/`aud`/`exp` 并具备环回豁免边界。
- **授权、配额、脱敏与 OTel**：`CasbinGovernor` 五元组、`QuotaLedger`（SQLite WAL + Redis Lua）、`ReversiblePseudonymizer` 与 `OtelTracer` 环形快照。
- **Fail-Closed 头部解析与有界 SSE**：`gw-proxy` 严格校验 `X-Workflow-*` / `X-Project-Classification` / `X-Card-Lease`，1 MiB 有界 SSE 解析与 `TrackHealthRegistry`。

### 4.2 值得吸收的新高杠杆设计（含与现有开放工单 `#39–#59` 的关系）

| Ratatoskr 落点 | 吸收的 Heimdall 设计 | 与现有开放工单关系 |
| :--- | :--- | :--- |
| `crates/gw-cli/` + `configs/` | `validate config` 离线安全 Linter + `test_data/` 负向安全夹具集合（校验 `vault://`、非环回未开 OIDC、空 Casbin 策略等） | **新切片**（与偏重运行环境探针的 `#46 gw doctor` 互补，可单独成卡或作为 `gw validate` 子命令！） |
| `crates/gw-proxy/` | HTTP 入站卫生护栏：重复敏感头拒绝（`400`）、`trusted_proxies` 剥离转发头、反序列化前 `max_body_bytes`（`413`）与 `max_in_flight`（`503`）、API 错误 `nosniff` | **全新缺口**（现有 `#39–#59` 均未覆盖！） |
| `crates/gw-enterprise/` + `crates/gw-vault/` | `ReloadCoalescer`（`debounce` + `max_debounce` + 操作合并）+ `ArcSwap` 原子 Validate-Before-Swap 热重载 Casbin 策略与本地 JWKS（**修复瞬时错误卸载 Bug**） | **全新缺口**（现有 `#39–#59` 均未覆盖！） |
| `crates/gw-compiler/` | `PrefixKeyBuilder` 域隔离 + 8 字节大端长度前缀 SHA-256（消灭哈希拼接碰撞） | 直接赋能并可补充评论至开放工单 **`#57`** |
| `crates/gw-proxy/` | `_OTHER` 未知方法折叠、GET-only 环回暴露、`ETag`/`If-None-Match` `304` 模式 | 直接赋能并可补充评论至 **`#59`**（Prometheus `/metrics`）与 **`#50`**（A2A Agent Card） |

### 4.3 明确拒绝照搬（避免过度设计）

- Kubernetes CRD Operator、Admission/Conversion Webhooks 与 Helm Charts。
- `forward_auth` 与 Envoy `ext_authz` gRPC v3 接入面。
- 面向任意 REST URL 的双层 Host/Path/Regex `radixtrie`（Ratatoskr 路由面是固定的 `/v1/*`、`/mcp`、`/api/*`、`/.well-known/*`）。
- Sprig / `text/template` 动态头模板渲染及 `\n` 拆分多值头。
- `init()` 全局可变注册表、Uber Fx DI 与 `sync.Pool` 微优化（Rust 的 `ProxyRuntime` + `Arc` 所有权模型更安全）。
- `httpendpoint`/`cloudblob` 瞬时网络错误触发 `OnDeleted` 卸载活跃规则的缺陷行为。
- DPoP / mTLS PoP / Basic Auth / HTML 重定向错误处理。
