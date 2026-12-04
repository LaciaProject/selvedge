# RFC 0006：租户配额、网关限流与账号冻结治理

- 状态：**已实现**（2026-12-04）
- 日期：2026-12-04
- 依赖：[RFC 0001](0001-architecture.md)（网关与多租户架构）、[RFC 0003](0003-dashboard.md)（管理控制台）、[RFC 0005](0005-access.md)（应用访问控制）

## 1. 背景与目标

截至 Selvedge v0.7.0，平台已具备完整的数据面运行时、自动 HTTPS 与零信任访问控制，但多租户资源治理仍停留在“集群统一限制”阶段：

- 单个账号可以无限创建 Worker、KV 命名空间、D1 数据库、R2 存储桶、队列或 Access 应用，容易造成 PostgreSQL 与对象存储膨胀；
- 网关层没有按账号维度的请求速率限制，单个租户的突发流量或恶意刷量可能挤占共享网关与 Runner 资源；
- 发现租户滥用或欠费时，平台管理员只能直接删除账号（不可逆），缺乏可恢复的“冻结（Suspend）”熔断机制。

本 RFC 为 Selvedge 建立云平台级的**租户配额、网关限流与账号状态治理**能力：

**目标**

- **两级配额体系（平台默认值 + 按账号覆写）**：运营方可通过 CLI/Helm 设定平台默认配额（默认不限制，保持向后兼容），平台管理员可针对任意账号独立调整配额上限（`NULL` 继承平台默认、`0` 表示无限制、正整数表示明确上限）。
- **控制面硬配额校验**：在创建新 Worker 脚本、KV 命名空间、D1 数据库、R2 存储桶、队列与 Access 应用时实时校验当前用量，超限时返回 `429 Too Many Requests`（更新既有 Worker 版本不受脚本数量配额阻塞）。
- **网关层账号熔断与令牌桶限流**：通过现有 `/internal/v1/routes` 同步冻结账号表与每账号 `requests_per_minute` 限流值，热路径零数据库查询：
  - 被冻结账号的外部流量在网关直接返回 `403 Forbidden`（带 `X-Selvedge-Suspended: 1`），不唤醒 Runner；
  - 触发限流返回 `429 Too Many Requests`（带 `Retry-After`、`X-RateLimit-Limit`、`X-RateLimit-Remaining`）。
- **控制面冻结保护**：账号冻结后，非平台管理员的写操作（`POST`/`PUT`/`PATCH`/`DELETE`）统一返回 `403 Forbidden`，但保留只读访问以便用户在控制台查看冻结原因。
- **控制台与平台运营视图**：租户在 Overview 与 Settings 可查看实时配额水位；平台管理员在 `/admin` 中可视化编辑每账号配额、一键冻结/解冻账号。

## 2. 数据模型（迁移 0025）

在 `accounts` 表新增冻结状态字段，并新增 `account_quotas` 覆写表：

- `accounts.suspended`（`BOOLEAN NOT NULL DEFAULT FALSE`）、`suspended_reason`（`TEXT`）、`suspended_at`（`TIMESTAMPTZ`）
- `account_quotas`（主键 `account_id`，`ON DELETE CASCADE`）：
  - `max_scripts`、`max_kv_namespaces`、`max_d1_databases`、`max_r2_buckets`、`max_queues`、`max_access_apps`
  - `requests_per_minute`
  - `updated_at`

## 3. 配额解析与令牌桶语义

### 3.1 生效配额解析

对任意配额项 `Q`：

1. 若 `account_quotas` 中该字段为 `Some(0)` → **无限制**；
2. 若为 `Some(n)`（`n > 0`）→ 上限为 `n`；
3. 若为 `None` → 继承平台默认配额 `DefaultQuotas`（若平台默认也为 `0`，则无限制）。

### 3.2 网关令牌桶限流

每个 Gateway 副本在内存中为每个配置了 `requests_per_minute = L`（`L > 0`）的账号维护一个令牌桶：

- 填充速率：`L / 60.0` tokens/s；
- 桶容量（最大突发）：`min(L, max(1, min(60, L)))`（小配额如 `L = 3` 时容量即 3，保证短突发行为可预测；大配额时平滑限制持续速率，防止瞬间洪峰）；
- 请求放行时响应头附带 `X-RateLimit-Limit` 与 `X-RateLimit-Remaining`；耗尽时立即返回 `429 Too Many Requests` 并附带 `Retry-After`。

## 4. API 与配置接口

| 接口 | 权限 | 说明 |
| --- | --- | --- |
| `GET /client/v4/accounts/{account}/selvedge/quotas` | 账号成员 / 管理员 | 查询账号实时资源用量、生效配额、自定义覆写与冻结状态 |
| `PUT /client/v4/accounts/{account}/selvedge/quotas` | 平台管理员 | 设置或清除账号配额覆写 |
| `PUT /client/v4/accounts/{account}/selvedge/suspend` | 平台管理员 | 冻结或解冻账号（`{"suspended": true, "reason": "..."}`） |

平台默认配额通过 `selvedge api` / Helm `quotas.*` 配置：

- `SELVEDGE_DEFAULT_MAX_SCRIPTS`
- `SELVEDGE_DEFAULT_MAX_KV_NAMESPACES`
- `SELVEDGE_DEFAULT_MAX_D1_DATABASES`
- `SELVEDGE_DEFAULT_MAX_R2_BUCKETS`
- `SELVEDGE_DEFAULT_MAX_QUEUES`
- `SELVEDGE_DEFAULT_MAX_ACCESS_APPS`
- `SELVEDGE_DEFAULT_REQUESTS_PER_MINUTE`
