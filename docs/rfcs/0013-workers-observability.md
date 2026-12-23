# RFC 0013：Workers Observability 升级（持久化 Workers Logs、分布式 Traces、OTLP Destinations、Query Builder 与 Issues）

- 状态：**已实现**
- 日期：2026-12-23
- 依赖：[RFC 0001](0001-architecture.md)、[RFC 0003](0003-dashboard.md)、[RFC 0008](0008-tenant-analytics.md)、[RFC 0011](0011-open-cloud-phase2.md)
- 目标版本：`v0.13.0`

---

## 1. 背景与目标

截至 `v0.12.0`，Selvedge 的可观测性包含四块：组件级 Prometheus 指标、网关小时级流量聚合（RFC 0008）、网关层 `http_requests` Logpush 与 Webhook 告警（RFC 0011），以及 `wrangler tail` 实时日志流。但在真实生产排障中存在四项明显短板：

1. **无人 Tail 时 Worker 日志完全丢失**：[tail.js](../../crates/selvedge-workerd/src/tail.js) 与 [tail.rs](../../crates/selvedge-server/src/tail.rs) 仅在有活跃 `wrangler tail` / 控制台实时流会话时转发事件；无人在线时 agent 返回 `204` 静默丢弃，所有 `console.log`、未捕获异常堆栈和 Invocation 明细无法事后回溯；且经 PostgreSQL `LISTEN/NOTIFY` 投递导致单条事件受限于 ~7.9 KB。
2. **`wrangler.jsonc` 的 `observability` 配置未生效**：控制面上传与查询脚本时目前硬编码 `"observability": { "enabled": false }`（见 `api/scripts.rs`），现代 Workers 常用的 `observability.logs` / `observability.traces` / `head_sampling_rate` / `persist` / `destinations` 配置未解析也未生效。
3. **缺少全链路 Traces 与异常聚类（Issues）**：慢请求无法定位耗时发生在网关、Worker 执行还是 KV / R2 / D1 / Queue / AI Gateway 哪一次 Binding 调用；线上重复抛出的异常无法按指纹聚合成可追踪的 Issue。
4. **缺少 OpenTelemetry（OTLP）原生导出**：自托管集群中常见的 Grafana Loki / Tempo、VictoriaLogs、ClickHouse、Datadog、Honeycomb 等后端无法通过标准 OTLP Destinations 接入。

本 RFC 对齐 [Cloudflare Workers Observability](https://developers.cloudflare.com/workers/observability/) 规范，在严格遵守 RFC 0001 约束（**不修改官方 `workerd`、不引入 ClickHouse/Redis/Elasticsearch 等新强制有状态依赖、不阻塞请求热路径**）的前提下，补齐以下五大能力：

1. 原生支持 `wrangler.jsonc` / API 的 `observability` 配置与头部采样（`head_sampling_rate`）；
2. **Workers Logs 持久化**（默认 7 天保留、自动敏感信息脱敏、支持 `persist: false` 零落库直推）；
3. **Workers Traces 分布式追踪**（基于 W3C `traceparent` 覆盖 Gateway → Agent → Worker → 各 Binding 全链路 Span）；
4. **OTLP Destinations**（标准 OTLP/HTTP Logs & Traces 外发，供 Workers 与后续 RFC 0014 AI Gateway 共用）；
5. **控制台 Query Builder、Trace 瀑布图与 Issues 自动错误聚合**。

### 明确的非目标
- 不将 ClickHouse / Elasticsearch / Loki 设为 Selvedge 的强制安装依赖（默认仅依赖既有 PostgreSQL；大规模集群可通过 `persist: false` + OTLP Destination 外接任意专业时序/日志存储）。
- 不依赖修改 `workerd` C++ 代码或开启实验性 `workerd` tracing flag 来实现基础 Span 采集。

---

## 2. `wrangler.jsonc` 与脚本级 `observability` 配置

### 2.1 数据模型（对齐 Cloudflare 规范）
在 `selvedge_core::model` 新增 `ObservabilityConfig`（挂在 `ScriptMetadata`、`BundleScript` 及 `script_versions.observability JSONB`）：

```json
{
  "enabled": true,
  "head_sampling_rate": 1.0,
  "logs": {
    "enabled": true,
    "invocation_logs": true,
    "head_sampling_rate": 1.0,
    "persist": true,
    "destinations": ["loki-prod"]
  },
  "traces": {
    "enabled": true,
    "head_sampling_rate": 0.1,
    "persist": true,
    "destinations": ["tempo-prod"]
  },
  "issues": {
    "enabled": true
  }
}
```

兼容与归一化规则（与 Cloudflare 一致）：
- `observability.enabled = true` 是 `logs.enabled = true` 的简写（**不自动开启 `traces.enabled`**，Traces 必须显式配置 `traces.enabled = true`）；
- `logs.head_sampling_rate` 未指定时继承顶层 `head_sampling_rate`，默认 `1.0`，合法范围 `[0.0, 1.0]`；
- `logs.invocation_logs` 默认 `true`，`logs.persist` / `traces.persist` 默认 `true`；
- `destinations` 为账号内已创建的 OTLP Destination 名称列表，允许设 `persist: false` 仅流式外发而不写入 Selvedge PostgreSQL。

### 2.2 控制面兼容
- `PUT /client/v4/accounts/{account}/workers/scripts/{script}` 与 `POST .../versions` 上传 multipart `metadata` 时解析并校验 `observability`；
- `GET .../scripts` 与 `GET .../scripts/{script}/settings` 返回真实持久化的 `observability` 对象（替代原硬编码 `{"enabled": false}`）；
- `PATCH .../scripts/{script}/settings` 允许在控制台或 API 中直接调整采样率、开关与绑定的 OTLP Destinations 而无需重新部署代码。

---

## 3. Workers Logs 持久化与脱敏采集链路

### 3.1 架构流程（热路径零阻塞）

```
workerd (user script)
   │ 每次调用触发 tail()
   ▼
selvedge-tail (系统 Worker，轻量过滤/头部采样)
   │ POST http://tail/ (Unix binding_socket)
   ▼
runner agent (bindings.rs)
   ├─ 实时通道：若脚本存在活跃 wrangler tail 会话 → 立即转发至 API tail::Hub (PG NOTIFY)
   └─ 持久/OTLP通道：若脚本开启 observability.logs.enabled 且命中 head_sampling_rate
         → 写入 Runner 内存有界队列 (默认上限 10,000 条，满队列丢弃并递增指标)
         → 后台每 2s 或每 200 条 gzip 批量 POST /internal/v1/accounts/{id}/observability/ingest-logs
   ▼
selvedge-api (ingest worker)
   ├─ 敏感头与凭据脱敏 (Redaction)
   ├─ 若 persist = true 且未超账号日配额 → 批量 INSERT 写入 worker_invocation_logs
   ├─ 若 issues.enabled 且存在未捕获异常 → 异步更新 worker_issues 聚合计数
   └─ 若配置了 destinations / workers_trace_events Logpush → 异步批量投递 OTLP Logs / Logpush
```

### 3.2 `selvedge-tail` 升级要点
- 渲染配置（`selvedge-workerd/src/render.rs`）向 `tails` 的 `props` 透传 `{ script, logsEnabled, sampleRate, invocationLogs }`；
- 当 `logsEnabled == false` 且无活跃 `wrangler tail` 会话时，保持现有 `204` 静默机制（零额外 I/O）；
- 当 `logsEnabled == true` 时，优先复用请求头 `x-selvedge-trace-id` 推导的**确定性头部采样结果**（同一 `trace_id` 在 Gateway、Agent、Tail 中采样决策一致），未命中采样且无人 tail 时在 `tail.js` 内直接早退，零跨进程开销；
- 取消持久化路径上 7.9 KB 的 PG `NOTIFY` 限制：单条 `worker_invocation_logs` 的 `logs_json` / `exceptions_json` 上限放宽至 **64 KiB**（超出部分截断并标记 `truncated = true`）。

### 3.3 自动脱敏规范（对齐 Cloudflare Invocation Logs）
入库与外发 OTLP 前，强制执行两层脱敏：
1. **请求/响应头脱敏**：自动将 `authorization`、`proxy-authorization`、`cookie`、`set-cookie`、`x-api-key`、`cf-access-jwt-assertion`、`cf-aig-authorization`、`x-selvedge-*` 的值替换为 `[REDACTED]`；不记录原始 HTTP 请求体/响应体；
2. **日志正文凭据模式脱敏**（可选开关，默认开启）：对常见密钥前缀（`sk-`、`ghp_`、`AKIA`、`Bearer <jwt>`）做掩码替换。

### 3.4 存储保护、按天分区与上亿级请求扩展设计

针对从中小自托管集群到 **日均上亿请求（100M+ req/day，持续 >1,150 RPS、峰值 10k+ RPS）** 的平滑扩展，RFC 0013 在保持“零新增强制中间件”前提下采用四层保护机制：

1. **PostgreSQL 原生按天范围分区（Daily Range Partitioning）+ `DROP TABLE` O(1) 淘汰**：
   - `worker_invocation_logs` 与 `worker_trace_spans` 均采用 `PARTITION BY RANGE (occurred_at)`（按 UTC 自然日分区，后台自动预建未来 3 天分区）；
   - 超过保留期（`SELVEDGE_OBSERVABILITY_RETENTION_DAYS`，默认 `7` 天）直接执行 **`DROP TABLE`** 秒级回收整日分区，**零死元组膨胀、零 autovacuum 风暴、零 WAL 写放大**（取代传统逐批 `DELETE`）；
   - 批量入库采用 `UNNEST` 数组批量单 SQL 写入（每批 500–2,000 条），避免逐行 INSERT 网络往返；仅保留轻量局部索引，不对大 JSONB 建 GIN 索引。
2. **头部采样 + 异常必采（Error-Biased Sampling）**：
   - 亿级流量下建议设置 `head_sampling_rate = 0.01`（1% 正常请求采样，本地 PG 日写入降至 ~100 万行）并保持 **`always_sample_errors = true`**（`status >= 500` 或 `has_exception = true` / `outcome != "ok"` 100% 强制采集），保证 Issues 聚类与故障排查零漏报。
3. **三层分级存储与 `persist: false` 零落库直推（亿级 100% 全量留存方案）**：
   - **L0 指标与小时汇总**：Prometheus 与 `analytics_hourly` 在 Gateway 内存聚合后每 5–10 秒 flush 一次增量，亿级请求仅产生极少量聚合行；
   - **L1 PG 分区热表**：服务 7 天内交互式 Query Builder 与 Trace 瀑布图（受单账号 `max_log_events_per_day` 内存配额熔断保护）；
   - **L2 零落库直推 OTLP / R2 归档**：若业务需 **100% 全量留存上亿条原始日志/Trace**，将脚本设为 **`persist: false`**（彻底绕过 PG 明细表写入），通过 OTLP Destinations 直推 ClickHouse / Grafana Loki / VictoriaLogs / Tempo，或经 `workers_trace_events` Logpush 按批次压缩归档至 R2/S3（gzip NDJSON）。
4. **有界内存队列与热路径优雅降级**：
   - Runner 与 Gateway 均使用固定容量有界内存队列；当下游存储/OTLP 变慢时直接丢弃最旧/新遥测并递增 `selvedge_observability_dropped_total{reason="queue_full"}`，**绝不反压业务流量或引发 OOM**。

---

## 4. 分布式 Workers Traces（零修改 `workerd` 方案）

### 4.1 W3C `traceparent` 全链路透传
- **Gateway 入口**：解析客户端传入的 W3C `traceparent`（`00-<trace_id>-<parent_span_id>-<flags>`）；若无则生成新的 128-bit `trace_id`（与 64-bit `span_id`）。结合目标脚本的 `traces.head_sampling_rate` 在请求入口做出头部采样决策（设置 `flags = 01` 或 `00`）。
- **内部透传**：Gateway 将 `x-selvedge-traceparent` 随请求传给 Runner Agent；Agent 转发给 `workerd` 时同时以标准 `traceparent` 头传给用户代码（用户主动发起的出站 `fetch` 或日志中可直接读取 `trace_id`）。

### 4.2 自动采集的 Span 树（无需改动用户代码）
当请求命中 `traces.enabled && sampled` 时，Selvedge 自动记录以下层级 Span：

```text
[Gateway] http.server (root span: host, method, path, status, waf_rule, cache_status, access_decision)
  └─ [Agent] worker.invoke (account, script, version_id, process_key, cold_start, outcome, duration_ms)
       ├─ [Bindings] kv.get / kv.put / kv.list (namespace_id, status, duration_ms)
       ├─ [Bindings] r2.get / r2.put / r2.list (bucket, status, duration_ms)
       ├─ [Bindings] d1.query / d1.batch (database_id, status, duration_ms)
       ├─ [Bindings] queue.send (queue_name, status, duration_ms)
       ├─ [Bindings] cache.match / cache.put (cache_status, duration_ms)
       └─ [Bindings] ai_gateway.request (gateway_id, provider, model, ttft_ms, tokens, cost_micros)  # RFC 0014 联动
```

*注：如果同一 `workerd` 进程内并发处理多请求，`bindings.rs` 无法仅凭连接区分是哪个父请求发起了某次 KV 调用；因此在 P1 中 `bindings.rs` 优先记录同请求关联的 Span（对于经过 `x-selvedge-traceparent` 显式透传的 `d1`/`ai_gateway` 以及单并发场景可精确挂接 `parent_span_id`，其余标记到同一 `(account, script)` 时间窗口）；后续待上游 `workerd` 的 `streamingTail` Span 事件稳定后，可直接无缝切换为 `workerd` 内部精准子 Span 源，存储与 OTLP 协议零变更。*

---

## 5. OpenTelemetry (OTLP) Destinations

### 5.1 控制面 API（对齐 Cloudflare REST 路径）
- `GET /client/v4/accounts/{account}/workers/observability/destinations`
- `POST /client/v4/accounts/{account}/workers/observability/destinations`
- `GET /client/v4/accounts/{account}/workers/observability/destinations/{slug}`
- `PATCH /client/v4/accounts/{account}/workers/observability/destinations/{slug}`
- `DELETE /client/v4/accounts/{account}/workers/observability/destinations/{slug}`
- `POST /client/v4/accounts/{account}/workers/observability/destinations/{slug}/test`（一键连通性探测）

Destination 配置结构：
```json
{
  "slug": "grafana-otlp",
  "type": "otlp",
  "signals": ["logs", "traces"],
  "endpoint": "https://otlp-gateway.example.com/otlp",
  "protocol": "http/json",
  "headers": {
    "Authorization": "Basic ***"
  },
  "enabled": true
}
```

### 5.2 导出规范与安全
- 支持标准 **OTLP/HTTP**（`POST <endpoint>/v1/logs` 与 `POST <endpoint>/v1/traces`，`Content-Type: application/json`，P2 可选 `application/x-protobuf` + gzip）；
- 认证头使用既有 `SecretBox`（AES-256-GCM）加密存储；
- 复用 `observability::validate_webhook_url` 的 SSRF 校验（受 `SELVEDGE_ALLOW_PRIVATE_WEBHOOKS` 控制，自托管集群内推送至集群内部 Loki/Tempo/OpenTelemetry Collector 时由运营方显式放行）；
- 投递采用异步批次（每 5 秒或每 500 条），指数退避重试 3 次，失败记录至 `last_error` 并在控制台展示健康状态，绝不反压业务请求；
- **复用价值**：RFC 0014（AI Gateway）的 `ai_gateway_logs` 与 LLM Spans 直接复用同一套 OTLP Destinations 导出。

---

## 6. Issues 自动错误聚合与 Query Builder

### 6.1 Issues 自动聚类
- 每当上报的 Invocation Log 中 `exceptions` 非空（或 `outcome` 为 `exception` / `exceededMemory` / `exceededCpu`），自动计算错误指纹：
  `fingerprint = sha256(script_name + "\0" + exception_name + "\0" + normalized_top_frame)`
- `UPSERT` 到 `worker_issues`（累加 `occurrences`、更新 `last_seen_at`、`last_invocation_id`、保留最近样例堆栈）；
- 支持在控制台将 Issue 标记为 `open` / `resolved` / `ignored`（已 `resolved` 的 Issue 若再次出现自动回退为 `open` 为 Regression，并可触发 RFC 0011 的 Webhook 告警）。

### 6.2 Query Builder API
- `POST /client/v4/accounts/{account}/workers/observability/telemetry/query`
  - 参数：`timeframe`（`from` / `to`）、`view`（`events` | `invocations` | `calculations`）、`filters`（结构化字段过滤：`script`、`status`、`outcome`、`level`、`trace_id`、`method`、`path_prefix`、`search`、`min_duration_ms`）、`calculations`（`count` / `avg` / `p50` / `p95` / `p99`）、`group_by`（`script` / `status` / `outcome` / `hour`）、`limit`、`cursor`；
- `GET / POST / DELETE /client/v4/accounts/{account}/workers/observability/queries`（保存常用查询，支持分享链接）；
- `GET /client/v4/accounts/{account}/workers/observability/traces/{trace_id}`（返回完整 Span 树与关联日志）。

---

## 7. 数据库迁移设计（`0032_workers_observability.sql`）

```sql
-- 1. 脚本版本持久化 wrangler observability 配置
ALTER TABLE script_versions
  ADD COLUMN IF NOT EXISTS observability JSONB NOT NULL DEFAULT '{"enabled":false}'::jsonb;

-- 2. 账号配额扩展：单日最大持久化日志条数（0 表示不限）
ALTER TABLE account_quotas
  ADD COLUMN IF NOT EXISTS max_log_events_per_day INTEGER NOT NULL DEFAULT 0;

-- 3. 持久化 Workers Invocation Logs（按天 RANGE 分区，DROP TABLE O(1) 淘汰）
CREATE TABLE worker_invocation_logs (
  id              TEXT NOT NULL,                  -- UUIDv7，按时间有序
  account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  script_name     TEXT NOT NULL,
  version_id      TEXT,
  trace_id        TEXT,
  span_id         TEXT,
  event_type      TEXT NOT NULL,                  -- fetch | scheduled | queue | rpc | alarm
  outcome         TEXT NOT NULL,                  -- ok | exception | canceled | exceededMemory
  method          TEXT,
  host            TEXT,
  path            TEXT,
  status          SMALLINT,
  duration_ms     INTEGER NOT NULL DEFAULT 0,
  cold_start      BOOLEAN NOT NULL DEFAULT FALSE,
  has_exception   BOOLEAN NOT NULL DEFAULT FALSE,
  max_log_level   TEXT,                           -- debug | info | log | warn | error
  request_meta    JSONB NOT NULL DEFAULT '{}'::jsonb,
  logs_json       JSONB NOT NULL DEFAULT '[]'::jsonb,
  exceptions_json JSONB NOT NULL DEFAULT '[]'::jsonb,
  truncated       BOOLEAN NOT NULL DEFAULT FALSE,
  occurred_at     TIMESTAMPTZ NOT NULL,
  created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (id, occurred_at)
) PARTITION BY RANGE (occurred_at);
CREATE INDEX idx_wil_account_time ON worker_invocation_logs (account_id, occurred_at DESC);
CREATE INDEX idx_wil_account_script_time ON worker_invocation_logs (account_id, script_name, occurred_at DESC);
CREATE INDEX idx_wil_trace ON worker_invocation_logs (account_id, trace_id) WHERE trace_id IS NOT NULL;
CREATE INDEX idx_wil_exceptions ON worker_invocation_logs (account_id, occurred_at DESC) WHERE has_exception = TRUE;

-- 4. 分布式 Trace Spans（按天 RANGE 分区，DROP TABLE O(1) 淘汰）
CREATE TABLE worker_trace_spans (
  trace_id        TEXT NOT NULL,
  span_id         TEXT NOT NULL,
  parent_span_id  TEXT,
  account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  script_name     TEXT NOT NULL,
  service_name    TEXT NOT NULL,                  -- gateway | agent | kv | r2 | d1 | queue | cache | ai_gateway
  operation       TEXT NOT NULL,
  status_code     TEXT NOT NULL DEFAULT 'ok',     -- ok | error
  start_time_us   BIGINT NOT NULL,
  duration_us     BIGINT NOT NULL,
  attributes      JSONB NOT NULL DEFAULT '{}'::jsonb,
  occurred_at     TIMESTAMPTZ NOT NULL,
  created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  PRIMARY KEY (trace_id, span_id, occurred_at)
) PARTITION BY RANGE (occurred_at);
CREATE INDEX idx_wts_account_time ON worker_trace_spans (account_id, occurred_at DESC);
CREATE INDEX idx_wts_trace ON worker_trace_spans (account_id, trace_id);

-- 5. 自动错误聚合（Issues）
CREATE TABLE worker_issues (
  id                 TEXT PRIMARY KEY,
  account_id         TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  script_name        TEXT NOT NULL,
  fingerprint        TEXT NOT NULL,
  exception_name     TEXT NOT NULL,
  message_sample     TEXT NOT NULL,
  stack_sample       TEXT,
  status             TEXT NOT NULL DEFAULT 'open', -- open | resolved | ignored
  occurrences        BIGINT NOT NULL DEFAULT 1,
  first_seen_at      TIMESTAMPTZ NOT NULL,
  last_seen_at       TIMESTAMPTZ NOT NULL,
  last_invocation_id TEXT,
  UNIQUE (account_id, script_name, fingerprint)
);
CREATE INDEX idx_wi_account_last ON worker_issues (account_id, status, last_seen_at DESC);

-- 6. OpenTelemetry (OTLP) Destinations
CREATE TABLE observability_destinations (
  id              TEXT PRIMARY KEY,
  account_id      TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  slug            TEXT NOT NULL,
  kind            TEXT NOT NULL DEFAULT 'otlp',
  signals         JSONB NOT NULL DEFAULT '["logs","traces"]'::jsonb,
  endpoint        TEXT NOT NULL,
  protocol        TEXT NOT NULL DEFAULT 'http/json',
  headers_enc     BYTEA,                          -- AES-256-GCM 加密 JSON headers
  enabled         BOOLEAN NOT NULL DEFAULT TRUE,
  delivered_count BIGINT NOT NULL DEFAULT 0,
  failed_count    BIGINT NOT NULL DEFAULT 0,
  last_error      TEXT,
  last_success_at TIMESTAMPTZ,
  created_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  updated_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
  UNIQUE (account_id, slug)
);

-- 7. Query Builder 已保存查询
CREATE TABLE observability_saved_queries (
  id          TEXT PRIMARY KEY,
  account_id  TEXT NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
  name        TEXT NOT NULL,
  query_json  JSONB NOT NULL,
  created_by  TEXT,
  created_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

---

## 8. Web 控制台与配置项

### 8.1 Dashboard 升级（`dash/src/pages/Observability.tsx` & `workers/Logs.tsx`）
- **Observability 中心**扩展为 5 个标签页：`Query Builder（Logs & 图表）`、`Traces（瀑布图）`、`Issues（错误聚类）`、`Destinations（OTLP + Logpush）`、`Alerts`；
- **Worker 详情 → Logs 页**：顶部提供 `历史日志` / `实时 Tail` 切换，历史视图支持点击行打开右侧 Drawer 展示完整 Invocation 元数据、`console.*` 时间线、异常堆栈以及一键跳转同 `trace_id` 瀑布图；
- **Worker 详情 → Settings**：增加可视化的 `Observability` 配置卡片（开启/关闭 Logs & Traces、调节采样率滑块、勾选 OTLP Destinations）。

### 8.2 新增 CLI / Helm 配置
- `SELVEDGE_OBSERVABILITY_RETENTION_DAYS`（Helm `api.observability.retentionDays`，默认 `7`）
- `SELVEDGE_DEFAULT_MAX_LOG_EVENTS_PER_DAY`（Helm `quotas.maxLogEventsPerDay`，默认 `0` 不限，生产建议按需设置）
- 新增 Prometheus 指标：`selvedge_observability_ingested_total{signal}`、`selvedge_observability_dropped_total{reason}`、`selvedge_otlp_exports_total{signal,status}`。

---

## 9. 分阶段落地与验证计划

| 阶段 | 范围 | 验收标准 |
| --- | --- | --- |
| **P1（核心闭环）** | 迁移 `0032`、`wrangler.jsonc` `observability` 解析与 API、`selvedge-tail` 批量持久上报与脱敏、7 天自动清理与日配额、Issues 自动聚类、OTLP/HTTP JSON Logs 导出、控制台 Query Builder（Logs）+ Issues + Destinations 页面 | `wrangler deploy` 开启 `observability.enabled = true` 后，无需开 `wrangler tail` 即可在控制台查询历史 `console.log` 与异常堆栈；异常自动归入 Issues；模拟 OTLP 接收端收到合规 OTLP Logs JSON；`persist: false` 时 DB 零写入但 OTLP 正常收到 |
| **P2（全链路 Traces）** | Gateway/Agent/Bindings W3C `traceparent` 透传与 Span 批量上报、OTLP Traces 导出、Query Builder 聚合图表与 Trace 瀑布图抽屉、Issue Regression Webhook 告警、与 RFC 0014 AI Gateway Span 串联 | 单次 Worker → KV/D1/AI Gateway 请求生成完整 `trace_id` 瀑布图并正确导出至 OTLP Traces 端点；采样率 `0.0` 时零 Span 开销 |
