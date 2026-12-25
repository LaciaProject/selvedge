# 项目进度、功能与局限

截至 2026-12-24。

Selvedge 是一个开源、高可用、兼容 Cloudflare Workers 的平台：用 `wrangler` 部署的 Worker 不用改代码，就能在自己的 Kubernetes 集群上运行。规划中的主要产品都已实现，并通过了单节点、多 runner 集群和 3 可用区 Kubernetes 高可用测试。设计细节见 [RFC 0001](rfcs/0001-architecture.md)，逐项兼容性差异见 [compatibility.md](compatibility.md)。

## 设计约束

- **未修改的 workerd**：直接使用 Cloudflare 开源的运行时，不 fork、不打补丁，能跟随上游升级。
- **Rust 实现**：控制面、网关、runner agent 都用 Rust 编写，workspace 禁止 `unsafe`。
- **单集群**：在一个 Kubernetes 集群内跨可用区做高可用，不做跨地域的全球分发。
- **依赖可替换的开源组件**：元数据存在 PostgreSQL，对象存在任意 S3 兼容服务（测试用 SeaweedFS），用 Helm 部署。
- **API 兼容**：实现 wrangler 实际会调用的那部分 Cloudflare API（`/client/v4/...`），用 API token 认证。

## 当前进度

最新发布是 v0.16.0：镜像 `ghcr.io/laciaproject/selvedge:0.16.0`，Helm chart `oci://ghcr.io/laciaproject/charts/selvedge`。v0.16.0 在 v0.15.0 的基础上新增了 **零修改 `workerd` 出站域名白名单、Cloudflare One 风格用户/设备/活动会话管理与实时撤销、Access 域名归属强校验与跨租户隔离、AI Gateway 托管 Access 应用协同，以及平台模型目录与用量（`Platform Models & Usage`）**（迁移 0037）：Runner Agent 自动放行 `SELVEDGE_AI_GATEWAY_HOST` 并支持 `--outbound-allow-domain` / `SELVEDGE_OUTBOUND_ALLOW_DOMAINS` / Helm `runner.outboundAllowDomains`（精确域名与 `*.suffix` 通配符），在配置白名单时注入 `selvedge-outbound` 作为 `globalOutbound`，Rust 侧二次校验域名、禁用 3xx 重定向并支持 SSE 零缓冲流式转发，未放行的私网/回环 IP 仍由 `workerd` 原生拦截；Selvedge Access 新增 `GET /access/available_domains` 接口并在创建/更新应用时强校验域名归属当前账号（Zones / Workers / R2 自定义域名 / 本账号 AI Gateway 路径）及全局去重（未授权 403、冲突 409），Gateway 数据面 `enforce_access` 强制按 `app.account_id == route.account_id` 隔离，彻底消除跨租户劫持；新增 `access_sessions` 表与 JWT `sid` 实时撤销同步机制，OAuth/OIDC 登录自动解析记录设备 OS/浏览器/类型与 IP，控制台 Access 页面新增 **Users & Sessions（用户与会话）** 标签页与详情抽屉（支持查看身份、活动会话、设备列表、访问活动时间线及按单会话或按用户一键撤销）；AI Gateway 开启 Access 时自动创建/绑定 `type = ai_gateway` 专属托管应用（自动锁定 `<ai_gateway_host>/v1/<account>/<gw>`，支持在网关弹窗直接勾选可复用 Access 策略）；AI Gateway 新增对齐 `workers-ai/usage` 的 **Platform Models & Usage（平台模型与用量）** 标签页，展示平台管理员开放的模型目录、每百万 Token 单价、平台计费（`wholesale`）用量与余额流水，并在 BYOK 页签明示凭据优先级与覆盖徽章。v0.15.0 在 v0.14.0 的基础上完成了 **标准 SDK 原生单 `apiKey` 鉴权、Cloudflare 风格细粒度 API Token 权限矩阵、AI Gateway × Selvedge Access 身份集成与 AI Gateway Policies (Beta)**（迁移 0035、0036）：AI Gateway 数据面全面支持原生 `Authorization: Bearer <token>`、`x-api-key`、`x-goog-api-key` 与 `cf-aig-authorization` 并彻底剥离平台凭据防止上游泄露，开箱兼容 OpenAI / Anthropic SDK 及第三方客户端，同时保留双头透传；API Token 升级为 11 类控制面资源 × `none`/`read`/`write` 细粒度权限矩阵 + 5 套快捷模板 + 独立 `ai_gateway_run` 推理开关与指定网关白名单（在控制面 API、AI Gateway、R2 S3 与控制台登录全链路强制执行，并在 AI Gateway 接入抽屉支持一键生成锁定当前网关的最小权限密钥）；AI Gateway 新增 `disabled` / `optional`（混合兼容 Access 与 API Key）/ `required`（强制零信任 Access）三档身份模式并打通 `/cdn-cgi/access/*` 回调与 `ai_gateway_policies`（启用即进入 Deny-by-Default，支持按 Access 邮箱/域名/IdP 分组/Service Token/API Token/Metadata × 模型通配符控制模型访问 `403` 与按小时/天/周/月及按身份/共享池控费 `429`，5 秒批量结算）；同时全局修复了多列表单 Kumo `Field` 错位、页头控件高度与协议标签对齐细节。v0.14.0 在 v0.13.0 的基础上对 **AI Gateway 接入体验、自定义模型 API、多密钥池调度与 Web 控制台 UI/UX** 进行了全面升级（迁移 0034）：AI Gateway 通过 API 与 Helm 暴露真实 `SELVEDGE_AI_GATEWAY_HOST`，在控制台完整展示统一 `/compat` Base URL 与交互式 API 接入抽屉（提供 **OpenAI Chat Completions**、**OpenAI Responses**、**Anthropic Messages**、Universal Fallback 与 `env.AI` 的 cURL / TypeScript 接入代码）；数据面原生支持 `/compat/messages`（`v1/messages`）与 `/compat/responses` 跨协议互转，以及 `custom/<slug>/<model>` 自定义模型 API 路由，支持按 Provider 配置显示名称、API 协议（`openai-chat` / `openai-responses` / `anthropic-messages` / `gemini`）、模型列表与一键上游自动拉取可用模型（`discover-models`）；Tenant BYOK 与 Admin Platform Wholesale 双端均支持单供应商**多 API Key 密钥池**（AES-GCM 加密存储 `key_pool_enc`、备注名、独立启停开关与脱敏预览），网关侧实现原子 Round-Robin 负载均衡并在上游返回 `429`（冷却 30 秒）或 `401`/`403`（冷却 120 秒）时零等待自动故障转移；同时全面打磨了控制台细节（中文界面统一保持 `AI Gateway` 英文命名、重构 Observability KPI 卡片与嵌套边框、修复 Kumo `Select` 表单溢出遮挡并增加弹窗滚动）。v0.13.0 在 v0.12.0 的基础上完成了 **Workers Observability 持久化日志、错误聚类与分布式追踪**（[RFC 0013](rfcs/0013-workers-observability.md)，迁移 0032）与 **Selvedge AI Gateway 完整大模型网关**（[RFC 0014](rfcs/0014-ai-gateway.md)，迁移 0033）：Workers Observability 支持 `wrangler.jsonc` `observability` 配置同步、无需 Live Tail 的按日分区持久化日志（UUIDv7 分区裁剪、`UNNEST` 批量写入、`DROP TABLE` O(1) 保留期回收与自动敏感凭据脱敏）、未捕获异常自动聚类 Issues、W3C `traceparent` 分布式链路追踪、OTLP HTTP/JSON 导出及控制台查询/聚合可视化；Selvedge AI Gateway 全面对齐 Cloudflare AI Gateway 外部契约（Provider Native、`/compat/*` OpenAI 兼容、Universal 多渠道自动 Fallback 与 WebSocket 四种数据面入口，完整 `cf-aig-*` 头与错误码 `2016`/`2017`/`2044`），支持 `Request > BYOK > Platform Wholesale` 三级凭据回退链、管理员共享 Provider（含内网 vLLM/Ollama 白名单）与 5 秒批量扣费预付 Credits 账本、7 节点 Dynamic Routing DAG、三层可插拔 Guardrails & DLP、零缓冲 SSE `StreamTap`、EdgeCache、RPM/TPM 限流、不修改官方 `workerd` 的 `env.AI` / `env.AI.gateway(id)` Workers 绑定，以及租户 AI Gateway 与平台管理员托管控制台。v0.12.0 在 v0.11.0 的基础上实现了 **混合 Worker 级进程隔离、网关有界负载动态扩缩容与 Helm 内置 HPA**：Runner Agent 新增默认开启的 `worker` 隔离模式（`SELVEDGE_ISOLATION_MODE` / `runner.isolationMode`，支持回退 `account`），将独立 Worker（含 KV、R2、Queues、Cron、Static Assets、经绑定代理转发的 D1、`worker_loader`、Cache、Tail 与灰度 Canary）拆分到各自的 `workerd` 进程，拥有独立的内存/CPU cgroup 或 Watchdog 限额、`--hang-timeout` 探活、闲置回收与按内容指纹精准热更新（部署单个 Worker 不再重启同账号未变动的其他 Worker），同时把承载或绑定 Durable Objects / Workflows / 跨脚本 Service Binding 的脚本保留在账号共享 Cluster 进程中以实现零存储迁移与平滑升级；网关侧将用户脚本路由散列粒度细化至 `(account, script)`，并新增基于在途并发数（`SELVEDGE_SCALE_INFLIGHT_THRESHOLD` / `gateway.scaleInflightThreshold`，默认 16）的有界负载动态扩副本集与最少在途请求（Least-Inflight）调度（配套暴露 `selvedge_gateway_inflight_requests` 与 `selvedge_gateway_scale_out_requests_total` 指标）；Helm Chart 新增 `autoscaling/v2` `HorizontalPodAutoscaler` 模板，支持为 `runner`、`gateway`、`data`、`api` 启用自动水平扩缩容与缩容冷却窗口。v0.11.0 在 v0.10.1 的基础上实现了 **现代 Workers 运行时三大核心能力**（[RFC 0012](rfcs/0012-modern-workers-runtime.md)，迁移 0031）并修复了 DO 集群时钟回拨下的线性一致性竞态：支持动态 Worker 加载器绑定 `worker_loader`（`env.LOADER.get(id, loaderFn)`）、完整支持 `ctx.exports` 与未通过显式绑定声明的 Unbound Durable Objects（从 `migrations` / `exports` / `containers` 元数据解析类清单并在 `< 2025-11-17` 兼容日期自动注入 `enable_ctx_exports`）、Access JWT 升级为默认 `RS256`（RSA-2048，兼容 Cloudflare Access 标准）并与既有 `EdDSA`（Ed25519）双算法共存及控制台算法展示/按算法轮换；同时在 Runner `S3Proxy` 中新增租约 `expires_ms` 单调性守卫与基于对象存储 `Date` 头的单调 RTT 区间时钟偏移检测，在时钟回拨时立即 fencing 终止偏斜的 `workerd` 进程并安全释放租约，消除 DO 双主读重叠窗口。v0.10.1 在 v0.10.0 的基础上修复了容器应用按需实例运行状态未同步至控制面 API 与控制台的问题：容器控制器新增带 2 秒单飞缓存和按路由 mTLS 角色校验（仅允许 `Role::Api`）的 `GET /internal/v1/containers` 只读列表接口，API 通过 `SELVEDGE_CONTAINERS_URL` 与 `Role::Containers` mTLS 客户端实时汇总运行实例数与实例列表（对齐 `/applications`、`/applications/{id}/status`、`/applications/{id}/instances` 与 `/dash/applications/{id}/instances`），Helm Chart 同步放行 `api` 访问 `containers:8792` 的 NetworkPolicy 并注入连接地址，控制台列表与详情页支持 10 秒轮询与状态徽章展示。v0.10.0 在 v0.9.0 的基础上完成了开源云基础设施 **Phase 1 & Phase 2**、**Wrangler API 自动化兼容性审计与报告**，以及 **Web 控制台三阶段全模块 CRUD 与可视化体验升级**：Phase 1（[RFC 0010](rfcs/0010-open-cloud-phase1.md)，迁移 0029）新增 R2 CORS 配置与预检支持、Access App Launcher 应用启动器与认证审计日志、零外部依赖内置 MaxMind GeoIP `.mmdb` 解析器及 Docker Compose 自托管一键部署方案；Phase 2（[RFC 0011](rfcs/0011-open-cloud-phase2.md)，迁移 0030）新增网关 Edge Rules 规则引擎（WAF / 限流 / 重定向 / 请求响应头改写）、两层边缘缓存（Worker `caches.default` / `caches.open()` + 网关 HTTP 边缘缓存与分布式 `purge_epoch` 清除）、Logpush（HTTP NDJSON 与 R2 归档）及 HMAC-SHA256 Webhook 指标告警，同时补齐 Wrangler Containers / Custom Domains / KV 批量读取等兼容端点并在项目与 CI 中自动生成 [wrangler-compatibility.md](wrangler-compatibility.md) 兼容报告；Web 控制台分三批对标 Cloudflare Dashboard 完成全量 CRUD 与可视化体验升级（**D1 可视化 Studio** 表浏览/行增删改/可视化建表与索引/SQL 历史与 CSV·JSON 导出、KV 改名与批量导入导出及抽屉编辑、R2 拖拽上传/对象在线预览抽屉/可视化 CORS·Lifecycle·事件通知、Queues 消费者 CRUD 与 HTTP Pull 消息调试台、Workflows 步骤时间线抽屉与批量清理、Containers 独立详情页与全量 CRUD/Rollout、Workers 原地编辑/多模块草稿/HTTP 调试台/Tail 日志抽屉、Domains Route 原地编辑、Edge Rules 优先级排序与预设模板、Observability 投递详情抽屉、Durable Objects 概览与容器关联、Access 模块拆分与 Settings 检索优化）。v0.9.0 在 v0.8.0 的基础上完成了 **Selvedge Access v2（对齐 Cloudflare Zero Trust Access）**（[RFC 0009](rfcs/0009-access-v2.md)，迁移 0028，将访问策略彻底与应用解耦升级为账号级可复用策略库并支持有序挂载与单策略会话时长覆写、新增可复用 Access Groups 访问组、支持租户自建加密存储的 OIDC / OAuth 2.0 / GitHub / Google 自定义身份提供方与统一回调/多 IdP 选择页/单 IdP 自动跳转、支持 `self_hosted_domains` 多域名保护、Cookie `HttpOnly`/`SameSite` 属性及零停机 Ed25519 密钥轮换），并对 **Web 控制台整体 UI 与交互体验按 Cloudflare Dashboard 体系完成全面重构**（分组侧边栏与 Account ID 快捷栏、顶栏 Omnibox 搜索框与 `+ 添加` 快捷创建菜单、分组 `⌘K` 全局命令面板、双栏 Account Home 工作台与交互式流量分析图表、Workers/Access/存储页内嵌筛选排序工具栏与一键悬停快捷操作、Access 四卡片零信任概览条与点阵登录页）。v0.8.0 在 v0.7.0 的基础上补齐了面向多租户云平台的三大核心治理与可观测支柱：**租户配额、网关限流与账号冻结**（[RFC 0006](rfcs/0006-quotas-ratelimit.md)，迁移 0025，支持平台默认 + 按账号覆写两级配额、控制面 429 硬配额拦截、网关零 DB 热路径令牌桶 429 限流与冻结账号 403 熔断、控制台配额水位卡片/冻结横幅/平台管理操作）、**持久化审计日志、账号内 RBAC 与分级/有时效 API Token**（[RFC 0007](rfcs/0007-governance-rbac-audit.md)，迁移 0026，自动持久化记录所有控制面变更并保留 90 天、成员支持 `owner`/`developer`/`viewer` 角色、API Token 支持 `full`/`deploy`/`read` 最小权限范围、有效期与最近使用追踪、控制台审计日志与角色/范围管理），以及**租户与 Worker 级流量与延迟分析**（[RFC 0008](rfcs/0008-tenant-analytics.md)，迁移 0027，Gateway 内存小时桶聚合 5 秒批量上报、30 天自动保留清理，控制台 Overview 与 Worker 详情页原生展示请求量、成功率、4xx/5xx/429/Access 拦截数与响应延迟柱状图）。v0.7.0 在 v0.6.0 的基础上新增了 **Selvedge Access 零信任应用访问控制**（[RFC 0005](rfcs/0005-access.md)，迁移 0024，支持在网关层按域名及路径前缀拦截 Worker 流量、有序 `allow`/`deny`/`bypass`/`non_identity` 策略与邮箱/域名/OIDC 组/IP CIDR/国家/Service Token 规则、Ed25519 JWT 签发验签与 `/cdn-cgi/access/{certs,callback,logout}`、标准 `Cf-Access-Jwt-Assertion` 请求头注入及控制台可视化策略管理与实时模拟器），并完成了控制台 UI/布局与交互优化（修复侧边栏收起时上方遮挡、账号切换器上移至 58px 顶栏、折叠态 Tooltip、移除独立声明文案、概览卡片图标化与快捷复制、统一可清除搜索框与登录页主题/语言切换）。v0.6.0 在 v0.5.0 的基础上新增了默认关闭（opt-in）的 Kubernetes 每账号 `workers.dev` 自动 HTTPS 集成（[RFC 0004](rfcs/0004-workers-ingress-tls.md)，通过 `workersIngress.*` 为已发布 `workers.dev` Worker 的账号自动声明式管理 `*.<subdomain>.<workersDevZone>` `Ingress` 与 `cert-manager` 通配符证书签发/续签，支持子域名改名更新与孤儿清理、PostgreSQL 建议锁多副本协调与最小命名空间 RBAC），并在控制台 Overview、Worker 页头与 Triggers 中展示各账号的 HTTPS 就绪状态（迁移 0023）。v0.5.0 在 v0.4.0 的基础上默认开启 OIDC 首次登录自动开通个人账号（`dash.autoCreateAccount`，新增 `dash.oidc.trustUnverifiedEmail` 兼容开关），并对 Web 控制台做了一次面向 Cloudflare 控制台体验的重构：分组侧边栏、Account Home 账号主页、个人资料页、统一 Domains & Routes 管理页、`Cmd+K` 全局快捷搜索、明暗主题切换，以及 Worker 在线模板创建、Quick Edit 源码编辑部署、Bindings/运行时可视化编辑、账号改名与 `workers.dev` 子域名修改。v0.4.0 在 v0.3.3 的基础上新增了 Web 管理控制台（RFC 0003，基于 Cloudflare 开源的 Kumo 组件，支持中英文、独立域名与端口、标准 OIDC 单点登录和 API token 登录，覆盖 Workers、KV、D1、R2、Queues、Workflows、Durable Objects、Containers 以及账号成员与平台管理）、面向 Prometheus 指标的 Grafana 监控面板（含 Helm ConfigMap 模板），并将 workerd 升到 1.20261129.1。v0.3.3 在 v0.3.2 的基础上让 runner 向 API 拉取配置的 GET 请求在连接失败、超时或复用的连接被关闭时重试，API 滚动重启时 runner 不再偶发拿不到 Worker 的配置。v0.3.2 修复了 v0.3.1 及更早版本的一个问题：镜像里没有 `kill` 程序，runner 停止 workerd 进程时 SIGTERM 发不出去，所以部署新版本、闲置回收和 runner 停止时，旧进程都要过 30 秒才被强杀，Durable Object 没有交接，那一刻发往这些对象的请求会失败。v0.3.2 还让 API 和数据服务停止时先继续接受连接 5 秒，组件之间的长连接在应答前被关闭时重发无请求体的请求，并把 workerd 升到 1.20261116.1。v0.3.1 在 v0.3.0 的基础上让网关停止时先排空、启动时等加载完路由并看到健康的 runner 才接流量，滚动升级网关不再丢请求（新增 chart 参数 `gateway.drainDelaySeconds`），并加了 DO 故障注入测试和从上一个发布版本升级的测试。v0.3.0 在 v0.2.0（Containers）的基础上加了容器安全加固、任意信号、内置镜像仓库的垃圾回收，以及 workerd 进程死掉后 Durable Object 不到 1 秒就转移。第一个发布版本是 v0.1.1（`v0.1.0` 标签的发布因镜像路径大小写问题失败，没有产出任何制品）。代码分 66 个 PR 依次合并进 `main`，每个 PR 合并前都通过了 CI。

| PR | 内容 |
| --- | --- |
| [#1](https://github.com/LaciaProject/selvedge/pull/1) | v0.1：Workers、KV、R2、Durable Objects、D1、Cron、Queues、Helm、高可用测试 |
| [#2](https://github.com/LaciaProject/selvedge/pull/2) | Static Assets |
| [#3](https://github.com/LaciaProject/selvedge/pull/3) | `wrangler tail` 实时日志 |
| [#4](https://github.com/LaciaProject/selvedge/pull/4) | 租户隔离：每个账号用独立的 Linux 用户运行，DO 存储经 S3 代理访问，禁用 experimental 标志 |
| [#5](https://github.com/LaciaProject/selvedge/pull/5) | Workflows |
| [#6](https://github.com/LaciaProject/selvedge/pull/6) | R2 的 S3 兼容 API |
| [#7](https://github.com/LaciaProject/selvedge/pull/7) | 组件间 mTLS、按账号资源限制、灰度发布、zone 路由、静态资源回收、修复连接池死锁 |
| [#8](https://github.com/LaciaProject/selvedge/pull/8) | 本文档 |
| [#9](https://github.com/LaciaProject/selvedge/pull/9) | mTLS 按组件角色签发证书，两端都核对角色 |
| [#10](https://github.com/LaciaProject/selvedge/pull/10) | 超内存重启先注销租约，DO 不再停 20 秒 |
| [#11](https://github.com/LaciaProject/selvedge/pull/11) | R2 公开访问 URL 和自定义域名 |
| [#12](https://github.com/LaciaProject/selvedge/pull/12) | R2 事件通知；支持 `inherit` 绑定 |
| [#13](https://github.com/LaciaProject/selvedge/pull/13) | 发布工作流：打标签后发布镜像和 Helm chart |
| [#14](https://github.com/LaciaProject/selvedge/pull/14) | R2 事件通知与写入同一事务入队 |
| [#15](https://github.com/LaciaProject/selvedge/pull/15) | `request.cf` 从负载均衡的请求头映射地理和网络字段 |
| [#16](https://github.com/LaciaProject/selvedge/pull/16) | Queues HTTP pull 消费者和 HTTP 推送 |
| [#17](https://github.com/LaciaProject/selvedge/pull/17) | Queues 暂停投递、默认延迟、保留期、清空、`max_batch_timeout` |
| [#18](https://github.com/LaciaProject/selvedge/pull/18) | D1 导出和文件导入 |
| [#19](https://github.com/LaciaProject/selvedge/pull/19) | R2 生命周期规则 |
| [#20](https://github.com/LaciaProject/selvedge/pull/20) | R2 S3 接口的虚拟主机寻址 |
| [#21](https://github.com/LaciaProject/selvedge/pull/21)–[#23](https://github.com/LaciaProject/selvedge/pull/23) | 本文档更新到 #20；发布工作流的镜像路径改小写；v0.1.1 |
| [#24](https://github.com/LaciaProject/selvedge/pull/24) | 卡死检测：账号进程 30 秒不响应就杀掉重启 |
| [#25](https://github.com/LaciaProject/selvedge/pull/25) | workerd 1.20261109.1：进程停止前先交接 Durable Object |
| [#26](https://github.com/LaciaProject/selvedge/pull/26) | 组件之间复用连接，加请求路径基准测试 |
| [#27](https://github.com/LaciaProject/selvedge/pull/27) | 每个组件的 Prometheus 指标 |
| [#28](https://github.com/LaciaProject/selvedge/pull/28) | 每天自动检查 workerd 新版本 |
| [#29](https://github.com/LaciaProject/selvedge/pull/29) | RFC 0002：Containers（沙箱选用 Kata） |
| [#30](https://github.com/LaciaProject/selvedge/pull/30) | Containers：实现 RFC 0002，含 `exec()`、Helm 和 Kata 集群测试；v0.2.0 |
| [#31](https://github.com/LaciaProject/selvedge/pull/31) | Containers：安全审查和加固，支持发送任意信号，内置镜像仓库的垃圾回收 |
| [#32](https://github.com/LaciaProject/selvedge/pull/32) | workerd 进程死掉而 agent 还在时，由 agent 立即放弃它的集群租约，DO 不再停 20 秒 |
| [#33](https://github.com/LaciaProject/selvedge/pull/33) | workerd 自动更新不再改动 RFC 里写明的版本 |
| [#34](https://github.com/LaciaProject/selvedge/pull/34) | v0.3.0 |
| [#35](https://github.com/LaciaProject/selvedge/pull/35) | Kubernetes：用 Chaos Mesh 注入故障，检查 DO 的线性一致性 |
| [#36](https://github.com/LaciaProject/selvedge/pull/36) | 从上一个发布版本升级的测试；网关停止时先排空 |
| [#37](https://github.com/LaciaProject/selvedge/pull/37) | v0.3.1 |
| [#38](https://github.com/LaciaProject/selvedge/pull/38) | Chaos 测试：创建故障时 Chaos Mesh 的 webhook 拒绝连接则重试 |
| [#39](https://github.com/LaciaProject/selvedge/pull/39) | 网关新增 `/__selvedge/readyz`：加载完路由并看到健康的 runner 之前不进负载均衡 |
| [#40](https://github.com/LaciaProject/selvedge/pull/40) | Chaos 测试：调高 inotify 上限避免 Chaos Mesh 控制器崩溃，创建故障重试 2 分钟，失败时保留控制器日志 |
| [#41](https://github.com/LaciaProject/selvedge/pull/41) | 升级测试：失败请求记下 curl 退出码和耗时，并保留停掉的 pod 的日志 |
| [#42](https://github.com/LaciaProject/selvedge/pull/42) | 本文档更新到 #41 |
| [#43](https://github.com/LaciaProject/selvedge/pull/43) | workerd 自动更新只改 Dockerfile 里的版本，机器人才能推送分支 |
| [#44](https://github.com/LaciaProject/selvedge/pull/44) | README 不再称项目为 v0.1 |
| [#46](https://github.com/LaciaProject/selvedge/pull/46) | 镜像构建：每个平台用自己的 Cargo 缓存 |
| [#49](https://github.com/LaciaProject/selvedge/pull/49) | API 和数据服务停止时先继续接受连接 5 秒；runner 连数据服务失败时退避重试 |
| [#51](https://github.com/LaciaProject/selvedge/pull/51) | workerd 1.20261116.1；升级脚本不再改写本表里的版本号 |
| [#52](https://github.com/LaciaProject/selvedge/pull/52) | 组件之间的长连接在应答前被关闭时，无请求体的 GET、HEAD、OPTIONS 换一条连接重发 |
| [#54](https://github.com/LaciaProject/selvedge/pull/54) | runner 直接给 workerd 发 SIGTERM：镜像里没有 `kill` 程序，之前信号从未送达，旧进程 30 秒后被强杀，不交接 DO |
| [#55](https://github.com/LaciaProject/selvedge/pull/55) | Chaos 测试：先等正在退出的 runner 消失，再等其余的就绪 |
| [#56](https://github.com/LaciaProject/selvedge/pull/56) | v0.3.2 |
| [#57](https://github.com/LaciaProject/selvedge/pull/57) | runner 向 API 发的 GET 在连接失败、超时或长连接被关闭时重试（最多 4 次） |
| [#59](https://github.com/LaciaProject/selvedge/pull/59) | v0.3.3 |
| [#60](https://github.com/LaciaProject/selvedge/pull/60) | workerd 升级脚本不再改动发布说明里的历史版本号 |
| [#62](https://github.com/LaciaProject/selvedge/pull/62) | workerd 1.20261117.1 |
| [#63](https://github.com/LaciaProject/selvedge/pull/63) | RFC 0003：Web 管理控制台（Kumo、独立域名、标准 OIDC、中英文） |
| [#64](https://github.com/LaciaProject/selvedge/pull/64) | Grafana 监控面板（RFC 0003 P0）：覆盖 Prometheus 指标，含生成脚本、promtool 校验与 Helm ConfigMap |
| [#65](https://github.com/LaciaProject/selvedge/pull/65) | Web 管理控制台：实现 RFC 0003，含后端会话/OIDC、中英文 Kumo 前端、Helm/Docker、Playwright 与 Dex 端到端测试 |
| [#78](https://github.com/LaciaProject/selvedge/pull/78) | workerd 1.20261129.1 |
| [#82](https://github.com/LaciaProject/selvedge/pull/82) | v0.4.0 |
| [#84](https://github.com/LaciaProject/selvedge/pull/84) | Web 控制台重构与 SSO 自动开通个人账号：分组导航、Account Home、个人资料、域名与路由、Cmd+K 搜索、明暗主题、Worker 在线创建与 Quick Edit、Bindings/运行时可视化编辑、账号改名与子域名修改 |
| [#85](https://github.com/LaciaProject/selvedge/pull/85) | v0.5.0 |
| [#86](https://github.com/LaciaProject/selvedge/pull/86) | RFC 0004：Kubernetes 每账号 `workers.dev` 自动 HTTPS（声明式 Ingress 与 `cert-manager` 调谐器、Helm 最小权限 RBAC、控制台 TLS 就绪状态与 Kind E2E） |
| [#87](https://github.com/LaciaProject/selvedge/pull/87) | v0.6.0 |
| [#88](https://github.com/LaciaProject/selvedge/pull/88) | RFC 0005：Selvedge Access 零信任应用访问控制（网关策略拦截、Ed25519 JWT、OIDC 跨域名授权、Service Tokens、控制台管理与策略模拟器）及控制台 UI/布局全面优化 |
| [#89](https://github.com/LaciaProject/selvedge/pull/89) | v0.7.0 |
| [#90](https://github.com/LaciaProject/selvedge/pull/90) | RFC 0006：租户配额、网关令牌桶限流与账号冻结治理（控制面 429 硬配额、网关 403/429 熔断与限流、Helm 默认配额与控制台管理） |
| [#91](https://github.com/LaciaProject/selvedge/pull/91) | RFC 0007：持久化审计日志、账号内 RBAC（`owner`/`developer`/`viewer`）与分级/有时效 API Token（`full`/`deploy`/`read`） |
| [#92](https://github.com/LaciaProject/selvedge/pull/92) | RFC 0008：租户与 Worker 级流量、错误率与延迟分析（Gateway 内存聚合上报与控制台可视化图表） |
| [#93](https://github.com/LaciaProject/selvedge/pull/93) | v0.8.0 |
| [#96](https://github.com/LaciaProject/selvedge/pull/96) | RFC 0009：Selvedge Access v2（策略与应用解耦复用、Access Groups 访问组、租户自建 OIDC/OAuth 2.0/GitHub/Google 身份提供方、多域名保护、Cookie 属性与 Ed25519 密钥轮换） |
| [#97](https://github.com/LaciaProject/selvedge/pull/97) | Web 控制台整体 UI / UX 对齐 Cloudflare Dashboard 重构（分组侧边栏与快捷创建、双栏 Account Home、交互式流量图表、内嵌工具栏与悬停快捷操作、Access KPI 概览条与登录页焕新） |
| [#98](https://github.com/LaciaProject/selvedge/pull/98) | v0.9.0 |
| [#99](https://github.com/LaciaProject/selvedge/pull/99) | RFC 0010（Phase 1）：R2 CORS、Access App Launcher 与认证日志、内置零依赖 MaxMind GeoIP `.mmdb` 解析器、Docker Compose 一键自托管部署栈 |
| [#100](https://github.com/LaciaProject/selvedge/pull/100) | RFC 0011（Phase 2）：网关 Edge Rules 引擎、两层边缘缓存（`caches.default` + 网关缓存与分布式清除）、Logpush 与 HMAC Webhook 告警、Wrangler Containers/Domains/KV 兼容补齐与自动化兼容性报告（项目文档 + CI 产物） |
| [#103](https://github.com/LaciaProject/selvedge/pull/103) | 控制台 Batch 1：统一 Drawer / BulkBar / 导出工具、D1 可视化 Studio、KV 改名与批量导入导出、R2 拖拽上传/预览抽屉/可视化通知与 CORS·Lifecycle、Queues 消费者 CRUD 与 Pull/Ack 消息调试台 |
| [#104](https://github.com/LaciaProject/selvedge/pull/104) | 控制台 Batch 2：Workflows 步骤时间线抽屉与 CRUD、Containers 独立详情页与全量 CRUD/Rollout/Instances、Workers 原地编辑/多模块草稿/HTTP 调试台/Tail 日志抽屉、Domains Route 编辑 |
| [#105](https://github.com/LaciaProject/selvedge/pull/105) | 控制台 Batch 3：Edge Rules 优先级调整与预设模板、Observability 投递详情抽屉与筛选、Durable Objects 概览与容器关联、Settings 检索与 Access 模块拆分；v0.10.0 |
| [#106](https://github.com/LaciaProject/selvedge/pull/106) | 修复 Containers 按需实例运行状态同步：控制器只读列表接口与按路由 mTLS 角色校验、API 实时聚合、Helm NetworkPolicy 与环境变量放行、控制台轮询与状态展示；v0.10.1 |
| [#108](https://github.com/LaciaProject/selvedge/pull/108) | RFC 0012 现代 Workers 运行时能力与 DO 时钟偏斜 fencing：`worker_loader` 动态加载器、`ctx.exports` 与 Unbound Durable Objects、Access `RS256`/`EdDSA` 双算法、Runner `S3Proxy` 租约单调性与时钟偏斜即时 fencing；v0.11.0 |
| [#119](https://github.com/LaciaProject/selvedge/pull/119) | 混合 Worker 级进程隔离、网关有界负载动态扩缩容与 Helm HPA：独立 Worker 拆单进程（独立内存/CPU/卡死/闲置/热更新，D1 经绑定代理转发，DO/Workflow/跨脚本 RPC 零迁移保留共享 Cluster）、网关按 Worker 散列 + 最少在途/溢出扩副本集、Helm `autoscaling/v2` HPA；v0.12.0 |
| [#120](https://github.com/LaciaProject/selvedge/pull/120) | RFC 0013 Workers Observability：无需 Live Tail 的按日分区持久化日志与敏感信息脱敏、未捕获异常自动聚类 Issues、W3C `traceparent` 分布式链路追踪、OTLP Destinations、亿级请求分区与批量写入设计及控制台查询页面 |
| [#121](https://github.com/LaciaProject/selvedge/pull/121) | RFC 0014 Selvedge AI Gateway：对齐 Cloudflare AI Gateway 的 4 种数据面入口与 `cf-aig-*` 协议、三级凭据链（Request / BYOK / Platform Wholesale 共享 Provider 与 5 秒批量扣费 Credits 账本）、7 节点 Dynamic Routing DAG、三层 Guardrails & DLP、零缓冲 SSE `StreamTap`、`env.AI` / `env.AI.gateway(id)` Workers 绑定及控制台；v0.13.0 |
| [#122](https://github.com/LaciaProject/selvedge/pull/122) | AI Gateway 与控制台全面打磨：真实 Base URL 与交互式 API 接入抽屉、OpenAI Chat / OpenAI Responses / Anthropic Messages 三协议通用兼容、自定义模型 API（`custom/<slug>`）与自动模型发现、BYOK/平台托管双端多 API Key 密钥池（Round-Robin + `429`/`401`/`403` 自动冷却故障转移），以及 Observability/Access 表单细节优化；v0.14.0 |
| [#123](https://github.com/LaciaProject/selvedge/pull/123) | 标准 SDK 单 `apiKey` 零泄露鉴权、Cloudflare 风格细粒度 API Token 权限矩阵与网关白名单（迁移 0035）、AI Gateway × Selvedge Access 身份集成与 AI Gateway Policies (Beta) 模型访问/周期预算控制（迁移 0036），以及表单对齐/页头工具栏/协议胶囊视觉优化；v0.15.0 |
| [#124](https://github.com/LaciaProject/selvedge/pull/124) | 零修改 `workerd` 出站域名白名单（`globalOutbound` 路由器 + Runner 防 SSRF 流式代理 + Helm）、Access 域名归属强校验与 Gateway 租户隔离、Cloudflare One 风格用户/设备/活动会话管理与 `sid` 实时撤销（迁移 0037）、AI Gateway 自动托管 Access 应用协同、平台模型目录与用量（`Platform Models & Usage`）及 BYOK 覆盖明示；v0.16.0 |

CI 包含以下几项，测试都由真实的 `wrangler` 和 AWS SDK 发起请求：

- `rust`：单元测试，以及 Grafana 面板生成一致性与 `promtool` 查询校验；
- `dash`：Web 控制台的 TypeScript 类型检查、ESLint、中英文文案完整性、Vitest 单元测试、构建与首屏体积上限校验；
- `e2e`：单节点、双 runner 集群、root 模式（每个账号切换到独立用户运行）、开启 mTLS 的集群，以及基于 Playwright 和 Dex 的 Web 控制台端到端测试；
- `kind-ha`：3 可用区 Kubernetes 高可用测试（含 API 滚动重启期间控制台会话保持）；
- `kind-containers`：容器跑在 Kata 虚拟机里的 Kubernetes 测试，覆盖镜像推送和拉取、出站隔离、NetworkPolicy、随 runner 回收。单节点的 Docker 版容器测试在 `e2e` 里；
- `kind-chaos`：DO 在故障下的一致性。客户端不停地对几十个 DO 追加和读取，同时用 Chaos Mesh 和 kubectl 依次让 runner 崩溃、杀 workerd、把一个 runner 和对象存储或其他 runner 隔开、让对象存储变慢丢包、把一个 runner 的时钟调快或调慢 30 秒、滚动重启，最后检查整段历史是否线性一致。每天的 workerd 更新也会跑它；
- `kind-upgrade`：先装上一个发布版本（GHCR 上的 chart 和镜像），写入各类数据（KV、密钥、R2、DO 存储、D1、队列积压、等待事件的 Workflow、静态资源），然后在压测下 `helm upgrade` 到当前代码，检查数据都在、升级后能继续部署，再滚动重启新版本的网关、数据服务和 API，要求一个请求都不失败。

## 已实现功能

Cloudflare Workers 的核心产品都已可用。把 `CLOUDFLARE_API_BASE_URL` 指向 Selvedge 的 API，对应的 `wrangler` 命令就能直接使用。

| 产品 | 支持的内容 | 实现方式 |
| --- | --- | --- |
| Workers 运行时 | ES module、多模块（ES、CommonJS、Wasm、JSON、Python 等）、兼容日期与标志、出站 `fetch()` 和 `connect()` | workerd `1.20261129.1`，每个账号一个进程 |
| 部署与版本 | `deploy`、`versions upload/deploy`、`rollback`、`delete`、`secret`，约 2 秒内生效 | agent 跟随变更流，先启动新版本再退掉旧版本 |
| 灰度发布 | 两个版本按百分比分流，支持 `Cloudflare-Workers-Version-Key` 和 `-Overrides` 头 | 每个版本是单独的 workerd 服务 |
| 路由 | workers.dev 式子域名、自定义域名、zone 路由（如 `*.example.com/*`），最具体的规则优先 | 由网关匹配；zone 由管理员分配给账号 |
| KV | 全部绑定操作、TTL、元数据、`wrangler kv` | PostgreSQL，强一致 |
| R2 | 全部绑定操作、条件请求、分片上传、`wrangler r2`；公开访问 URL（`pub-<id>.<zone>`，相当于 r2.dev）和自定义域名；对象变更通知到队列；生命周期规则 | 元数据存 PostgreSQL，数据存 S3；公开读取由 data 服务的 S3 端口提供 |
| R2 S3 API | 常用的桶、对象、分片操作，SigV4（含预签名 URL），`aws-chunked` 请求体 | 与绑定共享同一批对象，已用 AWS SDK 测试 |
| Durable Objects | fetch、RPC、WebSocket 休眠、SQLite 与 KV 存储、alarms | workerd 集群模式，存储写入 S3 后才确认 |
| D1 | `prepare/bind/first/all/run/raw/batch/exec`，以及 `wrangler d1` 的常用命令、迁移、导出和文件导入 | 每个数据库是一个 SQLite Durable Object |
| Queues | 生产者、Worker 消费者和 HTTP pull 消费者、HTTP 推送、重试、延迟、死信队列、暂停投递、清空、保留期，至少投递一次 | 消息存在 PostgreSQL，投递时加租约 |
| Cron Triggers | 每个脚本最多 5 个，支持 `L`、`W`、`#` | 数据服务的多个副本抢同一次触发，每次只执行一次 |
| Static Assets | `html_handling`、SPA 和 404 页、`run_worker_first`、`_headers`、`_redirects`，只上传有变化的文件，自动回收不再用的文件 | 未修改的 Cloudflare asset worker 和 router worker |
| Workflows | `step.do`、`sleep`、`sleepUntil`、`waitForEvent`，实例管理，`wrangler workflows` 全部子命令 | 未修改的 Cloudflare Workflows 引擎，每个实例一个 Durable Object |
| `wrangler tail` | pretty 和 json 两种格式及全部过滤器，包括 console 日志与异常 | tail worker 加 PostgreSQL `LISTEN/NOTIFY` |
| Containers | DO 通过 `ctx.container` 控制容器：`start`、`getTcpPort().fetch()`、`monitor`、`destroy`、出站拦截、`enableInternet`、`exec()`；`wrangler deploy` 构建、推送镜像并创建应用；`max_instances` 和实例规格 | 运营方开启后可用。每个实例是一个跑在 Kata 虚拟机里的 Pod，由唯一持有集群凭证的控制组件创建；镜像仓库用 API 签发的 token 认证。见 [containers.md](containers.md) |
| Web 控制台 | 类似 Cloudflare 控制台的管理界面，中英文、明暗主题与 `Cmd+K` 快捷搜索：Account Home、个人资料、统一域名与路由管理；Worker 在线模板创建、Quick Edit 源码编辑、版本、部署、分流、可视化绑定与运行时设置、密钥、Cron、实时日志与小时级流量延迟分析；KV、D1（SQL 控制台、导入导出）、R2（对象浏览、公开访问、生命周期）、Queues、Workflows、Durable Objects、Containers、Access 零信任策略与模拟器；账号配额与用量水位、改名/子域名、成员 RBAC 角色、分级/有时效 API Token 与持久化审计日志；平台管理员管理账号、配额、冻结、用户、zone 与全平台审计日志 | Cloudflare 开源的 Kumo 组件；API 进程上的独立端口和独立域名，标准 OIDC 单点登录（支持首次登录自动开通个人账号），见 [dashboard.md](dashboard.md) |
| 服务绑定、环境变量、密钥 | 支持命名入口点；密钥用 AES-256-GCM 加密存储 | 只能在同一账号内使用 |

## 高可用与安全

在 3 可用区的 kind 集群上开启 mTLS 测试：

- 滚动重启期间发出 57 个请求，没有一个失败；
- 断掉一个可用区时，17 个无状态请求失败 1 个，是被杀节点上正在处理的那个；
- 滚动重启网关、数据服务和 API 期间发出 311 个请求，没有一个失败。从 v0.3.0 升级时 200 个无状态请求失败 3 个：被换掉的是旧版本的网关，它们停止时还不会排空。

在同样的集群上做 DO 故障注入（`kind-chaos`）：9 种故障下约 4.8 万次操作、54 个对象，历史线性一致，没有丢失已确认的写入，也没有出现两个所有者。各故障下单个对象最长的不可用时间：runner 崩溃 21 秒（等租约），和对象存储隔开 22 秒，杀 workerd 0.5 秒，对象存储变慢丢包、滚动重启时没有失败。时钟偏差超过 2 秒的 workerd 会自行隔离（fence），不再服务。

**高可用**

- API、网关、数据服务和 runner 都是多副本，分散在不同可用区。状态只存在 PostgreSQL 和 S3 里。
- 网关停止时先排空：收到 SIGTERM 后健康检查失败，但继续服务 5 秒（`gateway.drainDelaySeconds`），让 kube-proxy 和负载均衡先把新连接转走；然后不再接受连接，等正在处理的请求完成（最多 20 秒）再退出。API 和数据服务停止时同样先继续接受连接 5 秒（`SELVEDGE_DRAIN_DELAY`），等 Service 的 endpoints 去掉自己再关闭监听；runner 连数据服务失败时会退避重试，换到其他副本。组件之间复用长连接，一条连接在应答前被对端关闭时，没有请求体的 GET、HEAD、OPTIONS 会换一条连接重发，其他请求可能已被处理过，直接报错。runner 向 API 拉取配置的 GET 在连接失败或超时时也会退避重试。
- runner 在本地缓存配置和静态资源，数据服务不可用时，已部署的 Worker 照常服务。
- 每个 Durable Object 同一时间只有一个所属进程。正常关闭（如部署新版本、滚动升级、超内存重启、闲置回收）时，agent 向 workerd 发 SIGTERM，workerd 逐个交接对象：先让对象上正在处理的请求完成（最多 4 秒），再交给下一个请求所在的进程；进程崩溃或被杀而 agent 还在时，由 agent 代它放弃租约，对象约 1 秒内转移；整个 runner 宕机时要等租约过期，最多约 20 秒。
- Cron 和 Queues 靠数据库里的抢占和租约避免重复执行。副本崩溃后租约过期，消息会重新投递。

**可观测性**

- 每个组件在单独的端口上提供 Prometheus 指标，Helm 默认开启：请求数和延迟、runner 健康、连接复用、账号进程的启动和停止原因（含内存超限和卡死）、进程崩溃、CPU 降权、各类绑定调用。指标不带账号 id，序列数不随租户增长；配套提供开箱即用的 Grafana 面板（可经 Helm `metrics.grafanaDashboard.enabled` 生成 ConfigMap）。详见 [metrics.md](metrics.md)。

**安全与隔离**

- **Web 控制台**：使用单独的域名和端口，只认会话 cookie（HttpOnly、SameSite=Lax），不认 Bearer token；API 端口只认 Bearer token。改动类请求必须来自控制台自己的 Origin，并带自定义请求头；页面配严格的 CSP，不能被嵌入 iframe。OIDC 用授权码加 PKCE，ID token 的签名、签发方、受众、`nonce` 和有效期都会校验。成员资格每次请求时重新读取，移除成员立即生效。

- **组件间 mTLS**：Helm 默认开启，自动生成 CA，并为 API、data、gateway、runner 各签发一张证书。每个内部端口只接受调用它的角色，所以 runner 的证书连不上其他 runner，也不能把请求路由进账号进程。内部接口在单独的端口上监听，公共端口拒绝内部请求，NetworkPolicy 限制可访问的端口。
- **按账号隔离进程**：每个账号一个 workerd 进程，用独立的 Linux 用户运行，账号之间互相访问不到对方的文件和 socket。
- **不给 workerd 存储凭证**：workerd 只能通过 agent 的 S3 代理访问 DO 存储，每个进程一把自己的密钥，只能访问自己账号的那部分数据，进程结束后密钥即失效。
- **资源限制**：按账号限制内存（默认 1024 MB）、CPU 和进程数。
- **卡死检测**：workerd 不限制单个请求的 CPU 时间，死循环会卡住整个账号进程（连 SIGTERM 都不响应）。agent 每 2 秒探测一次每个进程里的健康检查 Worker，超过 30 秒（`--hang-timeout`）没有响应就直接杀掉，下一个请求会启动新进程。
- **出站限制**：拒绝访问私有地址、回环地址和链路本地地址。
- **禁用 experimental 标志**：上传时拒绝 workerd 的 experimental 兼容标志，与 Cloudflare 一致。
- **`request.cf` 不可伪造**：由网关设置，客户端无法自己指定。
- **容器**：runner 不持有集群凭证，只能请求启动本账号已部署的应用镜像，镜像、规格、沙箱和拉取凭证都由控制组件决定。实例默认跑在 Kata 虚拟机里，不挂 ServiceAccount token，NetworkPolicy 只允许它连 runner 的出站中转和公共 DNS；中转按来源地址把流量交给所属 DO 的 workerd。

## 已知局限

下表中，对多数 Worker 影响最大的是前三项。

| 方面 | 局限 |
| --- | --- |
| DO 故障转移 | 整个 runner 宕机（节点故障、Pod 被杀）后，对它所持对象的调用最多失败约 20 秒。这是 workerd 内部固定的租约时长：agent 也不在了，没人能确认进程已死，只能等租约过期。只是 workerd 进程崩溃、被 OOM 杀掉或因卡死被杀时，agent 代它放弃租约，对象约 1 秒内转移，只有正在处理的请求会失败。部署新版本、滚动升级和超内存重启会先交接对象，不用等，正在处理的请求也能完成。一个 runner 和其他 runner 断开、但仍连得上对象存储时，它的租约照常续约，对象不会转移；落到其他 runner 上的这些对象的请求会挂起，直到客户端超时（故障注入测试里有对象 15–45 秒没有响应）。存储写入的延迟取决于 S3。S3 必须支持条件写（已测 SeaweedFS 4.50） |
| CPU 和内存限制 | 限制针对受管 `workerd` 进程（默认 `worker` 模式下为单个独立 Worker 进程，或 DO/Workflow/跨脚本 Service Binding 共享 Cluster 进程），仍不针对单个请求。单个进程内失控请求会导致该进程重启并影响该进程内其他在途请求（不再连累同账号的其他独立 Worker）。cgroup 不可写时（K8s 里常见）由 agent 自己监控：内存超限约 2 秒内重启进程（有 DO 的进程先给 10 秒交接，期间新请求已由新进程处理；没有 DO 的给 3 秒），CPU 超限只降低优先级，不会被硬性封顶。陷入死循环的请求要等卡死检测超时（默认 30 秒）才会被终止，期间该进程内的所有请求都会挂起；被杀进程上的 DO 随即转移 |
| `request.cf` | 地理和网络字段来自前面负载均衡注入的请求头（`--cf-header` 映射），Selvedge 自己没有 GeoIP 数据库；没有 `botManagement` 等 Cloudflare 专有字段 |
| 灰度发布 | 定义了 DO 或带静态资源的 Worker 不能分流。服务绑定、Cron 和队列只发往占比大的版本 |
| mTLS | runner 的证书仍能读取 API 内部接口提供的所有账号配置，因为任何账号都可能被调度到任何 runner 上。`selvedge all` 单进程模式不支持 TLS |
| 路由 | zone 只能由管理员分配，Selvedge 不验证域名所有权 |
| R2 | 生命周期规则不做存储类别转换（只有 `Standard`）。公开 URL 没有限流和缓存，TLS 由前面的负载均衡终止。S3 API 没有 tagging、ACL、版本控制和 CORS（虚拟主机寻址需要运营方配置域名） |
| D1 | 没有读副本和 Time Travel；导入文件最大 64 MB，导入导出都在 Durable Object 内存中完成 |
| Queues | 不支持 `v8` 内容类型；`queue.metrics()` 只有积压数 |
| Workflows | 不跟踪版本；`schedules`、`concurrency` 和保留期配置会被忽略 |
| `wrangler tail` | 尽力投递，超过约 7.9 KB 的事件会被截断 |
| Web 控制台 | 流量分析为小时级聚合（5 秒批量入库，保留 30 天），不提供秒级原始请求明细；支持纯文本模块在线创建与 Quick Edit，不提供浏览器内 TypeScript 编译打包或 Git 自动部署。删除账号时，Durable Object（含 D1）的存储留在 runner 的集群 bucket 里，需要运维删除 |
| 运行时与 API | 不支持 service-worker 语法和 Global API key |
| Containers | 冷启动是秒级（Pod 调度、首次拉取镜像、虚拟机启动），比 Cloudflare 慢；沙箱要求节点支持 KVM。不支持快照；SIGKILL 以外的信号要求镜像里有 `/bin/sh`；Kubernetes 上 `exec()` 不能指定用户；rollout 立即生效；删除应用后镜像层要等仓库的定期 GC（捆绑仓库默认每天一次） |

**不在范围内**：Workers AI、Vectorize、Hyperdrive 和 Analytics Engine 是 Cloudflare 自己托管的服务，不属于基础设施，使用这些绑定的上传会被拒绝。跨地域多集群也不在当前范围内。

## 下一步

按上面局限表的优先级继续。Durable Object 故障转移只剩整个 runner 宕机这一种情况要等约 20 秒的租约；要缩短它，需要 workerd 把租约时长做成可配置项。
