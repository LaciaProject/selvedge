# RFC 0010：开源 Cloudflare 云基础设施 Phase 1（R2 CORS、Access App Launcher 与认证日志、内置 GeoIP 与 Docker Compose 一键自托管栈）

- 状态：**已实现**（2026-12-07）
- 日期：2026-12-07
- 依赖：[RFC 0001](0001-architecture.md)、[RFC 0003](0003-dashboard.md)、[RFC 0005](0005-access.md)、[RFC 0009](0009-access-v2.md)

## 1. 目标

面向「开源 Cloudflare 云基础设施」定位，优先扫除开发者自托管与真实全栈应用落地的前四个高频阻塞：

1. **R2 Bucket CORS（兼容 Cloudflare R2 REST API 与 S3 CORS XML API）**
   - 持久化每桶 CORS 策略（`r2_buckets.cors JSONB`）；
   - 控制面提供 `GET/PUT/DELETE /client/v4/accounts/{account}/r2/buckets/{bucket}/cors`（兼容 `wrangler r2 bucket cors`）；
   - S3 监听端口支持 `GET/PUT/DELETE /<bucket>?cors` XML 接口，并在预签名直传与公开桶访问路径上完整处理 `OPTIONS` 预检请求及 `Access-Control-Allow-*` / `Vary` 响应头；
   - 控制台 R2 存储桶 Settings 页提供 CORS 规则可视化编辑与“浏览器预签名上传”一键模板。
2. **Access App Launcher 门户与 Access 认证日志**
   - 新增 `access_auth_logs` 持久化表（自动 90 天清理），记录网关拦截/放行/Service Token 校验及 Dashboard Access 登录授予/拒绝事件；
   - 新增 `GET /client/v4/accounts/{account}/access/logs`（支持按应用与结果筛选）与内部批量写入 `POST /internal/v1/access/logs`；
   - Dashboard 新增独立零信任应用门户 `GET /auth/access/launcher`，向已登录用户展示其所有可见且启用的受保护应用卡片并支持一键直达，同时在控制台 Access 页新增「认证日志」标签页与 App Launcher 开关及入口。
3. **网关内置零依赖 MaxMind GeoIP（`.mmdb`）解析器**
   - 使用 100% 安全 Rust（`#![forbid(unsafe_code)]`，零外部依赖）实现标准 MaxMind DB v2 二进制树解析器（支持 GeoLite2-Country / GeoLite2-City / GeoLite2-ASN 及 DB-IP `.mmdb`，IPv4/IPv6，24/28/32 位记录）；
   - 通过 `--geoip-db` / `SELVEDGE_GEOIP_DB`（支持逗号分隔多文件，如 City + ASN）及 Helm `gateway.geoipDb` 接入网关，自动填充 `request.cf` 地理/ASN 字段并直接赋能 `AccessRule::Country`（显式 `--cf-header` 仍具更高优先级）。
4. **一键 Docker Compose 自托管栈**
   - 提供开箱即用的 `deploy/docker-compose/`（`docker-compose.yml`、`Caddyfile`、`.env.example`、`README.md`），集成 Selvedge `all`、PostgreSQL 17、SeaweedFS S3 与 Caddy 反向代理，5 分钟内完成本地或单机生产级部署。

## 2. 数据库迁移（0029）

- `r2_buckets` 新增 `cors JSONB NOT NULL DEFAULT '[]'::jsonb`；
- 新增 `access_auth_logs` 表与索引 `access_auth_logs_account_time_idx (account_id, created_at DESC)`。

## 3. 安全与兼容性

- R2 CORS `OPTIONS` 预检不要求 SigV4 签名，但仅在 `Origin`、`Access-Control-Request-Method` 与 `Access-Control-Request-Headers` 均匹配桶规则时返回允许头，绝不泄露未授权桶的对象内容；
- Gateway 认证日志采用有界内存缓冲异步批量上报（每 5 秒刷新，上限 2000 条防内存膨胀），热路径零 DB 依赖；
- GeoIP 解析器在启动时只读加载 `.mmdb` 至内存，单次查询为微秒级零分配树遍历，且保持 workspace `unsafe_code = "forbid"`。
