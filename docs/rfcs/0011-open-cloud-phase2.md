# RFC 0011：开源 Cloudflare 云基础设施 Phase 2（网关规则引擎、边缘缓存与 `caches.default`、Logpush 与 Webhook 告警）

- 状态：**已实现**（2026-12-07）
- 日期：2026-12-07
- 依赖：[RFC 0001](0001-architecture.md)、[RFC 0003](0003-dashboard.md)、[RFC 0008](0008-analytics-web-editor.md)、[RFC 0010](0010-open-cloud-phase1.md)

## 1. 目标

在 Phase 1 补齐 R2 CORS、Access App Launcher/认证日志、内置 MaxMind GeoIP 与 Docker Compose 自托管栈后，Phase 2 补齐 **Cloudflare Edge Network + Edge Cache + Production Observability** 三大核心能力，使 Selvedge 具备完整的边缘网络控制与生产可观测闭环：

1. **网关规则引擎（Edge Rules）**
   - 每个账号可配置按阶段（`waf` → `rate_limit` → `redirect` → `transform`）与优先级（`priority ASC`）执行的边缘规则；
   - 支持结构化安全匹配条件（无不可信正则 ReDoS 风险）：`hosts`（精确或 `*.suffix`）、`path_prefix`、`methods`、`countries`（直接复用 Phase 1 内置 GeoIP / `--cf-header`）、`ip_cidrs`、`user_agent_contains`、`header_match`；
   - 支持四类动作：
     - **WAF**：`block`（自定义状态码与响应体 + `X-Selvedge-Waf-Rule`）或 `allow`（放行并跳过后续 WAF 规则）；
     - **路径级限流（Rate Limit）**：按 `ip` / `ip_path` / `account` 维度的令牌桶限流（返回 `429` + `Retry-After` + `X-RateLimit-*`）；
     - **重定向（Redirect）**：`301`/`302`/`307`/`308` 跳转与可选 `preserve_query`；
     - **Header 改写（Transform）**：增删请求头与响应头（自动阻止改写内部 `x-selvedge-*` 头）。
2. **双层边缘缓存（Edge Cache）**
   - **Worker Cache API（`caches.default` / `caches.open(name)`）**：通过 `workerd` 原生 `cacheApiOutbound = "selvedge-cache"` 接入 Runner Agent 的每账号有界内存缓存（支持 `GET` / `PUT` / `PURGE`、`CF-Cache-Namespace`、`Cache-Control` TTL 与 `CF-Cache-Status: HIT/MISS`），让 OpenNext、Astro 与自定义 Worker 的 `caches` API 零改动生效；
   - **网关 HTTP 边缘缓存与分布式 Purge**：网关内置有界内存 HTTP 响应缓存（`--edge-cache-mb` / `SELVEDGE_EDGE_CACHE_MB`，默认 64 MiB），自动缓存带 `Cache-Control: public, max-age/s-maxage` 或 `CDN-Cache-Control` 的可缓存响应并标注 `CF-Cache-Status: HIT | MISS | BYPASS | DYNAMIC` 与 `Age`；提供 `POST /client/v4/accounts/{account}/selvedge/cache/purge` 与兼容接口 `POST /client/v4/zones/{zone}/purge_cache`，通过 `purge_epoch` 与前缀记录在 2 秒内同步至全部网关副本。
3. **Logpush 与 Webhook 告警闭环**
   - **Logpush**：支持 `http_requests` 与 `access_events` 两类数据集，推送至 **HTTP/Webhook（NDJSON + 加密认证头）** 或直接归档写入账号自有 **R2 Bucket（`.ndjson` 对象）**，支持采样率、统计计数、错误追踪与一键测试；
   - **Webhook 告警**：支持账号级可复用 Webhook（加密 Secret + `X-Selvedge-Signature-256` HMAC-SHA256 签名）、阈值告警规则（5xx 数量/错误率、限流次数、Access 拒绝次数、平均延迟）与冷却期控制，后台每 30 秒自动评估并记录最近 30 天的投递历史。
4. **控制台 Edge 与 Observability 管理界面**
   - 侧边栏新增 **Edge Rules & Cache**（`/edge`）与 **Observability**（`/observability`），按路由懒加载，保持首屏体积 < 300 KB。

## 2. 数据库迁移（0030）

- `edge_rules`：账号级网关规则表；
- `edge_cache_purges`：账号级边缘缓存失效 epoch 与前缀记录；
- `logpush_jobs`：Logpush 任务配置、加密凭据与投递统计；
- `alert_webhooks`、`alert_rules`、`alert_deliveries`：Webhook、阈值规则与投递历史。
