# RFC 0008：租户与 Worker 级流量、错误率与延迟分析（Tenant Analytics）

- 状态：**已实现**（2026-12-04）
- 日期：2026-12-04
- 依赖：[RFC 0001](0001-architecture.md)（Gateway 与 API 架构）、[RFC 0003](0003-dashboard.md)（控制台）、[RFC 0005](0005-access.md)（Access）、[RFC 0006](0006-quotas-ratelimit.md)（网关限流）

## 1. 背景与目标

Selvedge 现有的 Prometheus 指标（`metrics.rs`）面向集群运维，刻意不携带 `account_id` 或 `script_name` 标签以控制指标基数；但从云平台租户视角来看，开发者在控制台里仍缺少最基础的**业务可观测性**——看不到自己账号或单个 Worker 的请求量、状态码分布（2xx/4xx/5xx/429）、Access 拦截量以及响应延迟趋势。

本 RFC 提供一套轻量、无外部时序库依赖、零网关热路径数据库开销的租户级流量分析能力：

- **网关内存小时桶聚合**：Gateway 在内存中按 `(account_id, script_name, bucket_hour)` 聚合外部请求计数与耗时，热路径零数据库访问、零高基数 Prometheus 膨胀；
- **定期批量上报 + 原子合并**：每个 Gateway 副本每 5 秒（及优雅退出前）将增量批次通过 `POST /internal/v1/analytics` 上报给 API，API 以单事务 `INSERT ... ON CONFLICT DO UPDATE` 原子累加至 PostgreSQL（多副本并发安全）；
- **自动保留期清理**：`worker_analytics_hourly` 默认保留 30 天，定时任务自动清理过期小时桶；
- **控制台原生可视化**：在账号 **Overview** 与单个 **Worker → Analytics** 页面展示时间范围筛选（6h / 24h / 7d）、核心 KPI（总请求、成功率、4xx/5xx、平均延迟）、零依赖 SVG 堆叠柱状图与按 Worker 拆分的流量排行。

## 2. 数据模型（迁移 0027）

新增 `worker_analytics_hourly` 表（主键 `(account_id, script_name, bucket_hour)`，`ON DELETE CASCADE`）：

- `requests`、`status_2xx`、`status_3xx`、`status_4xx`、`status_5xx`
- `rate_limited`（网关 429 拦截数）、`access_denied`（Selvedge Access 401/403 拦截数）
- `total_duration_ms`、`max_duration_ms`

## 3. API 接口

| 接口 | 权限 | 说明 |
| --- | --- | --- |
| `POST /internal/v1/analytics` | 内部组件（Gateway） | 批量上报小时桶流量增量 |
| `GET /client/v4/accounts/{account}/selvedge/analytics` | 账号成员 / 管理员 | 查询账号或指定 `script` 在最近 `hours`（1–720，默认 24）小时内的总览、小时序列与按 Worker 拆分 |
