# RFC 0014：Selvedge AI Gateway（对齐 Cloudflare AI Gateway 的大模型网关、BYOK、平台 Wholesale 额度账本、动态路由、Guardrails 与 `env.AI` 绑定）

- 状态：**草案（待评审）**
- 日期：2026-12-23
- 依赖：[RFC 0001](0001-architecture.md)、[RFC 0003](0003-dashboard.md)、[RFC 0006](0006-quotas-ratelimit.md)、[RFC 0009](0009-access-v2.md)、[RFC 0011](0011-open-cloud-phase2.md)、[RFC 0013](0013-workers-observability.md)
- 目标版本：`v0.14.0`

---

## 1. 背景与目标

越来越多部署在 Selvedge 上的现代 Workers 应用（例如多租户 AI Agent 平台 Weft）需要统一接入 OpenAI、Anthropic、Google Gemini、DeepSeek 以及企业内网自建的 vLLM / SGLang / Ollama 模型服务，同时解决密钥防泄漏、流式 Token/成本归因、多渠道主备切换、限流防刷、内容安全护栏以及内网模型访问等核心诉求。

本 RFC 严格对齐 [Cloudflare AI Gateway](https://developers.cloudflare.com/ai-gateway/) 的外部协议、请求/响应头、凭据优先级、Dynamic Routing、Guardrails 与 `env.AI` Workers 绑定设计，同时结合 Selvedge 自托管平台特性提供完整的 **Platform Wholesale（管理员共享 Provider + 预付 Credits 账本）** 能力，使面向 Cloudflare AI Gateway 编写的应用零改动即可运行在 Selvedge 上。

### 核心设计原则
1. **严格对齐 Cloudflare AI Gateway 外部契约**：4 种数据面入口、完整 `cf-aig-*` 请求与响应头、三级凭据回退链、错误码（`2016` / `2017` / `2044`）、Dynamic Routing JSON Schema 与 `env.AI.gateway(id)` API。
2. **零新增有状态中间件**：复复用 Selvedge 现有 `Rust + PostgreSQL + S3/Blob + selvedge-gateway` 架构；热路径配置内存同步、零 DB 同步阻塞。
3. **不修改官方 `workerd`**：通过内置轻量系统模块 `ai.js` + Runner 绑定代理实现 `wrangler.jsonc` 中的 `"ai": { "binding": "AI" }`，同时让 Worker 可安全调用平台托管的内网模型服务而不破坏租户公网出站隔离。
4. **与 RFC 0013 可观测性深度打通**：共享 W3C `traceparent`、OTLP Destinations、Logpush 与控制台查询体系。

### 明确的非目标
- 不在 Selvedge 进程内运行 GPU 模型推理（推理交由外部商业 API 或管理员接入的自建 vLLM / SGLang / Ollama 集群）。
- 不内置第三方支付渠道（Stripe/支付宝等）；平台 Credits 余额通过管理面 API / Dashboard 划拨或由外部计费系统对接充值接口。

---

## 2. 总体架构与部署形态

### 2.1 独立 AI Gateway 域名 + 复用 `selvedge-gateway` 进程
为了与 `gateway.ai.cloudflare.com` 形态保持一致且不增加额外 Deployment 运维复杂度：
- 在 `selvedge-gateway` 中新增 `ai_gateway` 模块，通过配置 **`--ai-gateway-host`** / **`SELVEDGE_AI_GATEWAY_HOST`**（Helm `gateway.aiGateway.host`，例如 `ai.<zone>`）识别发往独立 AI Gateway 域名的流量；
- 同时在 `gateway-internal`（mTLS 内部端口 `8779`）暴露内部 AI Gateway 入口，供 Runner 的 `env.AI` 绑定直连，**免公网绕行**；
- `selvedge-gateway` 维持一套专用于 LLM 上游的 HTTP/WS 客户端池，与普通 Worker 代理彻底隔离：
  - 连接超时：`5s`；
  - 响应首字节 / SSE chunk 间空闲读超时：可配置（默认 `120s`，适配长思考推理模型）；
  - **不设短总请求超时**，支持持续数分钟的长流式生成；
  - 优雅停机（`drain`）期间等待在途流式响应结束或达到 `aiGateway.drainLimitSeconds`（默认 `60s`）。

```text
外部客户端 / SDK ──▶ https://ai.<zone>/v1/{account}/{gateway}/... ──┐
                                                                    ▼
Worker (env.AI) ──▶ binding_socket (x-selvedge-ai) ──▶ runner ──▶ selvedge-gateway (ai_gateway)
                                                                    │
   ┌────────────────────────────────────────────────────────────────┤
   │ 1. cf-aig-authorization / Access JWT 校验 (注入 cf.user_id)    │
   │ 2. Guardrails 输入审查 (DLP / 审核模型 / Worker Hook → 2016)    │
   │ 3. RPM / TPM 限流 + 非流式缓存查询 (EdgeCache / Blob)           │
   │ 4. Dynamic Routing / Universal Fallback 路由求值                │
   │ 5. 三级凭据解析 (Request Key > BYOK > Platform Wholesale)       │
   │ 6. 零缓冲 SSE StreamTap 透传 + TTFT/Token/微美元计费 + 账本扣款  │
   │ 7. 异步批量写 ai_gateway_logs / ai_analytics_hourly / OTLP      │
   └────────────────────────────────────────────────────────────────┘
          │                                       │
          ▼ (公网 + SSRF 防护)                    ▼ (仅管理员托管 Platform Provider)
   OpenAI / Anthropic / Gemini / DeepSeek    集群内网 vLLM / SGLang / Ollama
```

---

## 3. 四种数据面入口与协议头规范

### 3.1 数据面端点（1:1 对齐 Cloudflare）

| 入口 | 路径 | 行为 |
| --- | --- | --- |
| **Provider 原生直通** | `POST /v1/{account}/{gateway}/{provider}/{...path}` | 零协议改写透传；内置支持 `openai`、`anthropic`、`google-ai-studio`、`deepseek`、`groq`、`mistral`、`openrouter`、`azure-openai`、`openai-compatible`（及自定义 `custom/{slug}`） |
| **OpenAI 兼容统一端点（Compat）** | `POST /v1/{account}/{gateway}/compat/chat/completions`<br>`POST /v1/{account}/{gateway}/compat/responses`<br>`POST /v1/{account}/{gateway}/compat/embeddings` | 统一 OpenAI Schema，通过 `model` 前缀路由：`openai/gpt-4.1-mini`、`anthropic/claude-sonnet-4-5`、`google-ai-studio/gemini-2.5-pro`、`deepseek/deepseek-chat`、`dynamic/<route_name>`；内部自动完成 OpenAI ↔ Anthropic / Gemini 请求体与 SSE 事件转换 |
| **Universal Endpoint** | `POST /v1/{account}/{gateway}` | 请求体为 JSON 数组 `[{ "provider", "endpoint", "headers", "query" }, ...]`；按顺序执行，仅在**首字节返回前**遇到连接失败/超时/`429`/`5xx` 时自动切换下一步；响应头返回 `cf-aig-step: 0\|1\|2` |
| **WebSockets** | `WSS /v1/{account}/{gateway}/{provider}`（Realtime）<br>`WSS /v1/{account}/{gateway}`（Non-realtime Universal WS） | 握手阶段校验 `cf-aig-authorization`、解析 BYOK/Wholesale 凭据并双向透传 OpenAI Realtime API / Gemini Live 等长连接；Non-realtime WS 返回与 CF 一致的 `{ type: "universal.created", metadata: { cacheStatus, eventId, logId, step, contentType }, response }` 封装 |

### 3.2 `cf-aig-*` 请求头与响应头规范

#### 请求头（转发给上游前**全部剥离**，防凭据与元数据泄露）
| Header | 语义 |
| --- | --- |
| `cf-aig-authorization` | `Bearer <token>`，Authenticated Gateway 鉴权（新建网关默认开启 `auth_required = true`）；支持绑定作用域限定到单个 Gateway 的 API Token |
| `cf-aig-byok-alias` | 仅在 **Provider 直通** 路径生效，选择该 Provider 的非 `default` 托管密钥别名（如 `production` / `staging`）；Compat 与 `env.AI.run()` 按 CF 规范只查 `default` 别名 |
| `cf-aig-no-wholesale` | 设为 `true` 时禁止本次请求回退到 Platform Wholesale（管理员共享 Provider）；若无可用请求头 Key 或 BYOK，直接返回 `400`（错误码 `2044`） |
| `cf-aig-metadata` | JSON 对象（最多 10 个标量键：string/number/boolean）；`cf.*` 为保留前缀，客户端传入时拒绝或剥离；经 Selvedge Access 保护的请求由网关自动注入 `cf.user_id` 与 `cf.email` |
| `cf-aig-cache-ttl` / `cf-aig-cache-key` / `cf-aig-skip-cache` | 单请求覆盖缓存 TTL（秒）、自定义缓存键或跳过缓存 |
| `cf-aig-collect-log` | `true` / `false`，单请求覆盖是否记录日志 |
| `cf-aig-max-attempts` / `cf-aig-retry-delay` / `cf-aig-backoff` | 单请求控制重试次数（上限 5）、初始延迟与退避策略（`constant` / `linear` / `exponential`） |
| `cf-aig-allowed-providers` / `cf-aig-provider-order` | 逗号分隔的 Provider 白名单与回退顺序覆写 |

#### 响应头
| Header | 语义 |
| --- | --- |
| `cf-aig-log-id` | 本次请求的唯一 UUIDv7 日志 ID（用于 `getLog` / `patchLog` 回填用户评分与自定义 metadata） |
| `cf-aig-cache-status` | `HIT` 或 `MISS`（流式或跳过缓存时为 `MISS`） |
| `cf-aig-step` | 命中的 Fallback 步骤索引（`0` 为主模型，`1` 为首个备用，以此类推） |

---

## 4. 三级凭据链、BYOK 与 Platform Wholesale（对标 CF Unified Billing）

### 4.1 严格三级凭据解析顺序
对于每一次目标为 `(account_id, gateway_id, provider)` 的请求，网关按固定顺序解析上游凭据：

1. **Tier 1：请求自带上游凭据头**
   - 检查该 Provider 对应的原生认证头（如 OpenAI/DeepSeek 的 `Authorization`、Anthropic 的 `x-api-key`、Gemini 的 `x-goog-api-key`）；若存在则直接透传使用，**不扣减平台 Credits**。
2. **Tier 2：账号/网关托管 BYOK（Stored Keys）**
   - 逻辑键对齐 CF Secrets Store 命名 `{gateway_id}_{provider_slug}_{alias}`，底层使用 Selvedge 现有 AES-256-GCM（`SecretBox`）加密存储；
   - 直通路径读取 `cf-aig-byok-alias`（默认 `"default"`）；Compat / `env.AI.run()` 路径仅读取 `"default"`；
   - 命中后按 Provider 规范自动注入认证头，**不扣减平台 Credits**，并支持在控制台零发版轮换。
3. **Tier 3：Platform Wholesale（管理员共享 Provider，对标 CF Unified Billing）**
   - 触发前提：未命中 Tier 1/2，且网关 `byok_only == false`，且请求头 `cf-aig-no-wholesale != "true"`；
   - 若被 `byok_only` 或 `cf-aig-no-wholesale: true` 阻止，立即返回 **HTTP `400`**，标准 JSON 错误体：
     ```json
     { "success": false, "errors": [{ "code": 2044, "message": "Customer-provided provider credentials are required for this request" }] }
     ```
   - 校验目标账号是否有权使用该 Platform Provider（支持按平台默认开放或按账号白名单）以及 **Credits / 月预算检查**；额度不足或月预算耗尽时返回 **HTTP `402`**（在 Dynamic Routing 中触发 `budget_limit` fallback 分支）；
   - 注入平台管理员加密托管的上游密钥（或指向集群内网的受信任 vLLM / SGLang / Ollama Endpoint，支持多上游 Key 池轮询与健康剔除）。

### 4.2 预付 Credits 余额与月预算账本设计
所有金额统一使用 **整数微美元（`1 USD = 1_000_000 micros`，`BIGINT`）**，杜绝浮点精度误差：
- **账号额度模式（`ai_account_credits`）**：
  - `billing_mode`:
    - `unlimited`：企业内部免费共享池模式（仅统计成本与可选月预算告警，不拦截）；
    - `prepaid`：预付 Credits 余额模式（对标 CF Unified Billing），`balance_micros <= 0` 时返回 `402`；
    - `monthly_budget`：按自然月美元预算上限模式（超出 `monthly_limit_micros` 返回 `402`）；
  - 可同时配置 `monthly_limit_micros` 作为 `prepaid` 模式的二级防刷上限。
- **亿级并发防热点行锁与批量合并结算（Batch Credit Settlement）**：
  - 绝不在单请求热路径中直接 `UPDATE ai_account_credits` 或逐条写 `ai_credit_ledger`（高并发大客户会立即造成单行锁争抢与亿行账本膨胀）；
  - 请求前网关基于本地内存缓存的余额快照（+ 本地预扣减）做零 DB 锁 `402` 预检，每 2 秒与控制面同步最新余额；
  - 流式/非流式响应完成后，按真实 `usage` 与 `ai_model_prices`（区分 `input`、`output`、`cache_read`、`cache_write` 单价）计算 `cost_micros`，在 Gateway 内存按 `account_id` 累加，**每 5 秒合并结算一次**：每个活跃账号仅执行 1 次原子 `UPDATE ai_account_credits` + 写入 1 条窗口聚合 `usage` 流水（`reference_id = settle:<gateway_pod>:<epoch>:<seq>` 幂等防重）；
  - 管理员通过 `/client/v4/admin/ai-gateway/accounts/{account}/credits`（`POST` 充值/扣减、`GET` 查询余额与流水）与 Dashboard Platform Admin 界面统一管理。

### 4.3 SSRF 防护与内网模型接入边界
- **租户自定义 Provider（`custom/{slug}`）**：URL 在创建时与请求解析 DNS 后均做严格公网 IP 校验（拒绝 `10.0.0.0/8`、`172.16.0.0/12`、`192.168.0.0/16`、`127.0.0.0/8`、`169.254.169.254`、IPv6 ULA/LLA 及 Selvedge 内部 mTLS 端口）；
- **平台管理员配置的 Platform Provider**：显式支持 `allow_private_network = true`，允许安全指向集群内网部署的 vLLM / SGLang / Ollama / TGI 服务，兼顾自托管内网推理需求与多租户安全边界。

---

## 5. Dynamic Routing、缓存、限流与 SSE 流式引擎

### 5.1 Dynamic Routing（对齐 CF 节点图 JSON Schema）
租户通过控制台可视化编辑器或 API 创建命名且带版本的路由（调用时设 `model: "dynamic/<route_name>"`），支持 CF 全部 7 类核心节点：
1. `start`：唯一入口；
2. `conditional`：安全表达式求值器（仅访问 `metadata.*` 与 `metadata.cf.*`，支持 `==`、`!=`、`in`、`>`、`<`、`&&`、`||`，无任意代码执行风险）；
3. `percentage`：最多 5 路加权分流（权重总和 100%，支持按 `metadata.cf.user_id` 一致性哈希粘性或纯随机 A/B）；
4. `rate_limit`：按 `gateway` / `metadata.<key>` 维度的滑动窗口限流节点，超限时走 `fallback` 分支而非直接报错；
5. `budget_limit`：按 `1d` / `7d` / `1mo` 周期与 `max_cost` 检查累计费用，超限时走 `fallback` 分支降级至便宜模型；
6. `model`：绑定目标 `(provider, model, extra_params)`，支持配置节点级超时与失败回退边；
7. `end`：终止并返回响应。

保存路由时做 DAG 拓扑校验（禁止环路、限制最大节点数 32、最大跳数 16）。

### 5.2 零缓冲 SSE `StreamTap` 与 Fallback 边界
- **零缓冲透传**：对 `text/event-stream` 响应使用自定义 `StreamTap` Body 包装器，chunk 到达即刻 flush 给客户端，记录首个非空 chunk 时间作为 **TTFT（`ttft_ms`）**；
- **Usage 提取**：
  - OpenAI Compat/直通流式请求若未显式设置 `stream_options.include_usage`，网关在开启日志/计费时可配置自动注入 `stream_options: { include_usage: true }`，从尾部帧解析精准 `prompt_tokens` / `completion_tokens` / `cached_tokens`；
  - Anthropic 解析 `message_start` + `message_delta` 的 `usage`（含 `cache_creation_input_tokens` / `cache_read_input_tokens`）；
  - Gemini 解析末帧 `usageMetadata`；
  - 上游未返回 usage 时（如部分自定义模型），降级使用字符/字节估算并标记 `usage_estimated = true`；
- **严格 Fallback 语义**：重试与 Fallback **仅发生在首字节吐出之前**（连接失败、首字超时、HTTP `429`/`5xx`）；一旦 `200 OK` 开始向客户端流式发送数据，不再静默切备。

### 5.3 缓存与限流
- **缓存**：仅对非流式且确定性可缓存请求生效（默认按 `SHA-256(gateway_id, provider, path, normalized_body)` 或 `cf-aig-cache-key` 生成缓存键），小响应（≤ 2 MiB）复用网关 `EdgeCache`，超期自动失效，返回 `cf-aig-cache-status: HIT | MISS`；
- **限流**：网关级 + Dynamic Routing 级支持 **RPM（请求/分钟）** 与 **TPM（Token/分钟）** 双令牌桶限流（超限返回 `429` + `Retry-After`）。

---

## 6. 三层可插拔 Guardrails & DLP

完全对齐 Cloudflare Guardrails 语义：每个网关可配置按类别（PII、Prompt Injection、Harassment、Hate、Secrets 等）分别设为 **`ignore` | `flag` | `block`**，拦截时严格返回 Cloudflare 错误码：
- **Prompt 被拦截**：HTTP `400`，错误码 **`2016`**；
- **Response 被拦截**：HTTP `400`，错误码 **`2017`**（仅在非流式或启用缓冲审查模式下对输出生效；流式模式下默认执行异步事后 `flag` 标注以免破坏 TTFT）。

三层可插拔执行引擎（按需组合）：
1. **Layer 1：内置零依赖正则 DLP（默认内置，亚毫秒开销）**
   - 预置规则：邮箱、手机号、信用卡号（Luhn 校验）、常见云厂商与 LLM API Key（`sk-`、`AKIA`、`ghp_`、PEM 私钥）及租户自定义静态关键词；支持 `flag`、`block` 或 `redact`（脱敏替换后继续发送给上游模型）。
2. **Layer 2：外部兼容审核模型（可选）**
   - 指向管理员或租户配置的审核模型（例如自建 `llama-guard-3-8b` / `prompt-guard-2-86m` 或 OpenAI Moderation 端点），通过超时保护（默认 3s）并发判定风险类别。
3. **Layer 3：账号内 Worker Guardrail Hook（Selvedge 特色能力）**
   - 允许绑定同账号下的任意 Worker（通过 Gateway 内部路由调用，带 `POST /guardrail`，超时默认 2s），输入 `{ phase: "prompt" | "response", gateway, model, metadata, messages }`，返回 `{ action: "allow" | "flag" | "block" | "rewrite", categories, reason, rewritten_body? }`，让企业可以用几行 JS 编写任意合规/业务护栏逻辑。

---

## 7. 原生 Workers Binding（`env.AI` 与 `env.AI.gateway(id)`）

不修改官方 `workerd`，在 `selvedge-core` 与 `selvedge-workerd` 中开放 `"ai": { "binding": "AI" }` 绑定（移除此前上传时的拒绝校验）：
- `selvedge_core::Binding` 新增 `Ai { name: String }`；
- `selvedge-workerd` 内置轻量系统模块 `ai.js`，将用户的 `Binding::Ai` 渲染为 `wrapped` 服务，底层通过 `binding_socket`（注入 `x-selvedge-ai: 1` 头）经 Runner 内部 mTLS 转发至 `selvedge-gateway-internal`；
- `ai.js` 完整实现 Cloudflare Workers `Ai` 接口：
  - `await env.AI.run(model, input, { gateway?: { id, skipCache, cacheTtl, metadata, ... } })`（支持 `"openai/..."`、`"anthropic/..."`、`"dynamic/<route>"` 及平台配置的默认模型别名），执行后自动填充 `env.AI.aiGatewayLogId`；
  - `const gw = env.AI.gateway(id)`：
    - `await gw.getUrl(provider?)` → 返回配置的公开 `https://<ai-gateway-host>/v1/{account}/{id}/{provider?}`
    - `await gw.run(universalRequests)` → 调用 Universal Endpoint
    - `await gw.getLog(logId)` → 读取日志详情
    - `await gw.patchLog(logId, { score, metadata })` → 回传用户反馈与自定义元数据。

---

## 8. 控制面 API 与数据库迁移（`0033_ai_gateway.sql`）

### 8.1 控制面 REST API（对齐 `/client/v4`）
- **Gateways**：`GET/POST /client/v4/accounts/{account}/ai-gateway/gateways`、`GET/PUT/DELETE .../gateways/{id}`
- **Logs & Feedback**：`GET .../gateways/{id}/logs`、`GET/PATCH .../gateways/{id}/logs/{log_id}`、`DELETE .../gateways/{id}/logs`
- **BYOK Keys**：`GET/PUT/DELETE .../gateways/{id}/provider-keys`（支持 `provider` + `alias`）
- **Dynamic Routes**：`GET/POST/PUT/DELETE .../gateways/{id}/routes`
- **Datasets & Analytics**：`GET/POST/DELETE .../gateways/{id}/datasets`、`GET .../gateways/{id}/analytics`
- **平台管理面（Platform Admin）**：
  - `GET/POST/PUT/DELETE /client/v4/admin/ai-gateway/providers`（托管 Wholesale Provider、内网白名单、多 Key 池）
  - `GET/PUT /client/v4/admin/ai-gateway/prices`（全局模型单价表）
  - `GET/POST /client/v4/admin/ai-gateway/accounts/{account}/credits`（额度模式、余额充值/调整、账本流水）

### 8.2 数据库迁移（`0033_ai_gateway.sql`）

```sql
-- 1. AI Gateway 实例配置
CREATE TABLE ai_gateways (
  id                       TEXT NOT NULL,          -- 用户可读 slug，如 "default" / "weft-prod"
  account_id               TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  auth_required            BOOLEAN NOT NULL DEFAULT TRUE,
  byok_only                BOOLEAN NOT NULL DEFAULT FALSE,
  collect_logs             BOOLEAN NOT NULL DEFAULT TRUE,
  log_retention_days       INTEGER NOT NULL DEFAULT 7,
  cache_enabled            BOOLEAN NOT NULL DEFAULT FALSE,
  cache_ttl_secs           INTEGER NOT NULL DEFAULT 300,
  rate_limit_rpm           INTEGER NOT NULL DEFAULT 0,
  rate_limit_tpm           INTEGER NOT NULL DEFAULT 0,
  rate_limit_technique     TEXT NOT NULL DEFAULT 'sliding',
  guardrails_json          JSONB NOT NULL DEFAULT '{}'::jsonb,
  otlp_destinations        JSONB NOT NULL DEFAULT '[]'::jsonb, -- 关联 RFC 0013 OTLP Destinations
  created_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at               TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (account_id, id)
);

-- 2. 账号/网关级 BYOK 密钥（对齐 {gateway_id}_{provider}_{alias}）
CREATE TABLE ai_provider_keys (
  id              TEXT PRIMARY KEY,
  account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  gateway_id      TEXT NOT NULL,
  provider        TEXT NOT NULL,                   -- openai | anthropic | deepseek | custom/<slug>
  alias           TEXT NOT NULL DEFAULT 'default',
  base_url        TEXT,                            -- custom provider 必填，经 SSRF 校验
  secret_enc      BYTEA NOT NULL,                  -- AES-256-GCM 加密上游 API Key
  extra_headers   JSONB NOT NULL DEFAULT '{}'::jsonb,
  enabled         BOOLEAN NOT NULL DEFAULT TRUE,
  created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  UNIQUE (account_id, gateway_id, provider, alias),
  FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);

-- 3. 平台级 Wholesale 共享 Provider（对标 CF Unified Billing）
CREATE TABLE ai_platform_providers (
  id                    TEXT PRIMARY KEY,
  provider              TEXT NOT NULL UNIQUE,      -- openai | anthropic | deepseek | internal-vllm
  display_name          TEXT NOT NULL,
  base_url              TEXT NOT NULL,
  allow_private_network BOOLEAN NOT NULL DEFAULT FALSE,
  secret_enc            BYTEA,                     -- AES-256-GCM 加密平台共享上游 Key（内网免密可空）
  extra_headers         JSONB NOT NULL DEFAULT '{}'::jsonb,
  default_allowed       BOOLEAN NOT NULL DEFAULT TRUE, -- 是否默认对所有账号开放
  allowed_accounts      JSONB NOT NULL DEFAULT '[]'::jsonb,
  enabled               BOOLEAN NOT NULL DEFAULT TRUE,
  created_at            TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 4. 账号 Wholesale 预付 Credits 与预算配置
CREATE TABLE ai_account_credits (
  account_id           TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
  billing_mode         TEXT NOT NULL DEFAULT 'unlimited', -- unlimited | prepaid | monthly_budget
  balance_micros       BIGINT NOT NULL DEFAULT 0,         -- 预付余额（微美元）
  monthly_limit_micros BIGINT NOT NULL DEFAULT 0,         -- 月上限（0 = 不限）
  month_spent_micros   BIGINT NOT NULL DEFAULT 0,
  month_bucket         TEXT NOT NULL DEFAULT '',          -- YYYY-MM
  updated_at           TIMESTAMPTZ NOT NULL DEFAULT now()
);

-- 5. 不可变 Credits 账本流水
CREATE TABLE ai_credit_ledger (
  id              TEXT PRIMARY KEY,                -- UUIDv7
  account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  entry_type      TEXT NOT NULL,                   -- topup | usage | adjustment | refund
  delta_micros    BIGINT NOT NULL,                 -- 正数充值，负数扣费
  balance_after   BIGINT NOT NULL,
  reference_id    TEXT,                            -- 幂等键（外部订单号或聚合批次号）
  note            TEXT,
  created_by      TEXT,
  created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  UNIQUE (account_id, reference_id)
);
CREATE INDEX idx_acl_account_time ON ai_credit_ledger (account_id, created_at DESC);

-- 6. 模型单价表（平台默认 + 账号覆写，单位：微美元 / 1M tokens）
CREATE TABLE ai_model_prices (
  id                       TEXT PRIMARY KEY,
  account_id               TEXT REFERENCES accounts(id) ON DELETE CASCADE, -- NULL = 平台默认
  provider                 TEXT NOT NULL,
  model                    TEXT NOT NULL,
  input_per_1m_micros      BIGINT NOT NULL DEFAULT 0,
  output_per_1m_micros     BIGINT NOT NULL DEFAULT 0,
  cache_read_per_1m_micros BIGINT NOT NULL DEFAULT 0,
  cache_write_per_1m_micros BIGINT NOT NULL DEFAULT 0,
  updated_at               TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX idx_amp_scope_model ON ai_model_prices (COALESCE(account_id, ''), provider, model);

-- 7. Dynamic Routing 声明式路由图
CREATE TABLE ai_dynamic_routes (
  id          TEXT PRIMARY KEY,
  account_id  TEXT NOT NULL,
  gateway_id  TEXT NOT NULL,
  name        TEXT NOT NULL,                       -- 通过 model="dynamic/<name>" 调用
  version     INTEGER NOT NULL DEFAULT 1,
  graph_json  JSONB NOT NULL,                      -- 对齐 CF elements[] schema
  enabled     BOOLEAN NOT NULL DEFAULT TRUE,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
  UNIQUE (account_id, gateway_id, name),
  FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);

-- 8. AI Gateway 请求明细日志（按天 RANGE 分区 + UUIDv7 分区裁剪 + DROP TABLE 淘汰；大 Payload 按需外置 R2/S3）
CREATE TABLE ai_gateway_logs (
  id               TEXT NOT NULL,                  -- UUIDv7，即 cf-aig-log-id（内嵌毫秒时间戳，支持单分区裁剪）
  account_id       TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  gateway_id       TEXT NOT NULL,
  trace_id         TEXT,                           -- 与 RFC 0013 W3C traceparent 关联
  provider         TEXT NOT NULL,
  model            TEXT,
  route_name       TEXT,
  credential_tier  TEXT NOT NULL,                  -- request | byok | wholesale
  step             SMALLINT NOT NULL DEFAULT 0,
  cached           BOOLEAN NOT NULL DEFAULT FALSE,
  status           SMALLINT NOT NULL,
  ttft_ms          INTEGER,
  duration_ms      INTEGER NOT NULL DEFAULT 0,
  input_tokens     INTEGER NOT NULL DEFAULT 0,
  output_tokens    INTEGER NOT NULL DEFAULT 0,
  cache_read_tokens  INTEGER NOT NULL DEFAULT 0,
  cache_write_tokens INTEGER NOT NULL DEFAULT 0,
  usage_estimated  BOOLEAN NOT NULL DEFAULT FALSE,
  cost_micros      BIGINT NOT NULL DEFAULT 0,
  metadata_json    JSONB NOT NULL DEFAULT '{}'::jsonb,
  cf_user_id       TEXT,                           -- Access 自动注入，供 User Insights 聚合
  score            SMALLINT,                       -- patchLog 用户评分
  guardrail_status TEXT,                           -- passed | flagged | blocked_prompt | blocked_response
  guardrail_detail JSONB,
  request_preview  TEXT,                           -- 脱敏截断摘要（<= 16 KiB）；大正文外置 payload_blob_key
  response_preview TEXT,
  payload_blob_key TEXT,                           -- 可选：完整请求/响应体存于 S3/BlobStore 的键
  occurred_at      TIMESTAMPTZ NOT NULL,
  created_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (id, occurred_at)
) PARTITION BY RANGE (occurred_at);
CREATE INDEX idx_agl_account_gw_time ON ai_gateway_logs (account_id, gateway_id, occurred_at DESC);
CREATE INDEX idx_agl_user ON ai_gateway_logs (account_id, gateway_id, cf_user_id, occurred_at DESC) WHERE cf_user_id IS NOT NULL;
CREATE INDEX idx_agl_trace ON ai_gateway_logs (account_id, trace_id) WHERE trace_id IS NOT NULL;

-- 9. 小时级聚合统计（Dashboard 秒开图表）
CREATE TABLE ai_analytics_hourly (
  account_id         TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  gateway_id         TEXT NOT NULL,
  hour_bucket        BIGINT NOT NULL,              -- Unix epoch 秒（整点）
  provider           TEXT NOT NULL,
  model              TEXT NOT NULL,
  credential_tier    TEXT NOT NULL,
  requests           BIGINT NOT NULL DEFAULT 0,
  errors             BIGINT NOT NULL DEFAULT 0,
  cached_requests    BIGINT NOT NULL DEFAULT 0,
  input_tokens       BIGINT NOT NULL DEFAULT 0,
  output_tokens      BIGINT NOT NULL DEFAULT 0,
  cost_micros        BIGINT NOT NULL DEFAULT 0,
  ttft_ms_sum        BIGINT NOT NULL DEFAULT 0,
  duration_ms_sum    BIGINT NOT NULL DEFAULT 0,
  PRIMARY KEY (account_id, gateway_id, hour_bucket, provider, model, credential_tier)
);

-- 10. Datasets（按日志筛选保存，供成本/反馈评估）
CREATE TABLE ai_datasets (
  id           TEXT PRIMARY KEY,
  account_id   TEXT NOT NULL,
  gateway_id   TEXT NOT NULL,
  name         TEXT NOT NULL,
  filter_json  JSONB NOT NULL DEFAULT '{}'::jsonb,
  created_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
  UNIQUE (account_id, gateway_id, name),
  FOREIGN KEY (account_id, gateway_id) REFERENCES ai_gateways(account_id, id) ON DELETE CASCADE
);
```

---

## 9. Web 控制台与 Helm 配置

### 9.1 Dashboard 体验
- **租户侧新增 `AI Gateway` 导航模块（`/ai-gateway`）**：
  - 概览指标卡（请求数、缓存命中率、平均 TTFT、Token 总量、预估成本、Wholesale 剩余 Credits）；
  - 分模型/分渠道/分 `cf_user_id`（User Insights）交互式趋势图；
  - **BYOK Provider Keys** 管理（支持多 `alias` 与 Custom Provider）；
  - **Dynamic Routes** 节点编辑器（支持可视化配置 + JSON 双向编辑与 Dry-Run 模拟器）；
  - **Guardrails & DLP** 规则配置页；
  - **Logs & Feedback** 检索列表与详情抽屉（展示 TTFT、凭据层级 `request`/`byok`/`wholesale`、`cf-aig-step`、Token 明细、Guardrail 判定与点赞/点踩评分，支持保存为 Dataset）。
- **平台管理侧（`/admin`）新增 `AI Wholesale` 标签页**：管理平台共享 Provider（含内网模型开关）、全局模型单价表、各账号 Credits 余额充值与流水审计。

### 9.2 Helm / CLI 新增配置
- `gateway.aiGateway.enabled`（默认 `true`）
- `gateway.aiGateway.host`（`SELVEDGE_AI_GATEWAY_HOST`，如 `ai.example.com`）
- `gateway.aiGateway.idleReadTimeoutSeconds`（默认 `120`）
- `gateway.aiGateway.drainLimitSeconds`（默认 `60`）
- 配套自动更新 `tools/wrangler-compat.mjs` 兼容性矩阵（将 `ai` 绑定状态由 Unsupported 升级为 Supported）。

---

## 10. 分阶段落地与验证计划

| 阶段 | 范围 | 验收标准 |
| --- | --- | --- |
| **P1（核心闭环）** | 迁移 `0033`、独立 Host 分流、Provider 直通 + `/compat/chat/completions` + Universal 数组 Fallback、三级凭据链（含 `cf-aig-byok-alias` / `byok_only` / `cf-aig-no-wholesale` / `400:2044`）、Platform Wholesale Credits 账本（`unlimited`/`prepaid`/`monthly_budget` + `402`）、零缓冲 SSE `StreamTap`、RPM/TPM 限流、异步日志 + `patchLog` + 小时统计、控制台基础页面与 Admin Wholesale 管理 | 真实 OpenAI SDK / Anthropic SDK 指向 `ai.<zone>` 跑通直通与 Compat 流式/非流式；缺 Key 时 `byok_only`/`cf-aig-no-wholesale` 精准返回 `400/2044`；Wholesale 余额耗尽精准返回 `402` 且账本流水金额逐微美元一致；主渠道模拟 502 时 Universal 自动切备并返回 `cf-aig-step: 1` |
| **P2（生态兼容与高级路由）** | Dynamic Routing 节点引擎（7 类节点 + `dynamic/<route>`）、`env.AI` / `env.AI.gateway(id)` Workers 绑定（含访问管理员内网模型 E2E）、非流式精确缓存（`cf-aig-cache-*`）、Realtime / Universal WebSocket 透传、与 RFC 0013 OTLP/Trace 串联 | `wrangler deploy` 带 `"ai": { "binding": "AI" }` 零修改跑通 `env.AI.run` / `gateway().getUrl/getLog/patchLog`；Dynamic Routing 条件/百分比/预算降级单测与 E2E 通过；Realtime WS 握手与双向帧透传通过 |
| **P3（安全护栏与评测）** | 三层可插拔 Guardrails（内置正则 DLP + 外部审核模型 + 账号内 Worker Hook，严格 `2016`/`2017` 错误码）、Datasets 与 User Insights（Access `cf.user_id` 联动）、预算 Webhook 告警 | 含敏感 Key/违规 Prompt 请求被精准拦截返 `2016` 或脱敏放行；Worker Guardrail Hook 超时保护生效；Access 登录用户请求自动归因至 User Insights |
