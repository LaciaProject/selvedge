# RFC 0004：Kubernetes 每账号 Worker 域名自动 HTTPS

- 状态：**已实现**（2026-12-03）
- 日期：2026-12-03
- 依赖：[RFC 0001](0001-architecture.md) §4（网关路由）、[RFC 0003](0003-dashboard.md)（Web 管理控制台与自动开通个人账号）

## 1. 背景与问题

从 Selvedge v0.5.0 开始，用户通过 OIDC 登录即可自动获得个人账号（`dash.autoCreateAccount: true`），并在控制台直接创建与部署 Worker。

然而，Selvedge 为每个 Worker 分配的默认访问地址包含两级子域名：

```text
https://<script>.<account-subdomain>.<workersDevZone>
```

按照 RFC 6125 / RFC 9525，单张通配符证书 `*.<workersDevZone>` 只能覆盖一级子域名，无法覆盖 `<script>.<account-subdomain>.<workersDevZone>`。因此在 Kubernetes 上，运营方仍需为每个新账号（以及每次修改 `workers.dev` 子域名后）手工维护 `Ingress` 与 TLS 证书，破坏了自助接入体验。

## 2. 目标与非目标

**目标**

- 提供**默认关闭（opt-in）**的 Kubernetes 集成，通过 Helm 配置开启后，为每个已启用 `workers.dev` Worker 的账号自动管理 `*.<subdomain>.<workersDevZone>` 的 `networking.k8s.io/v1` `Ingress` 与 TLS 配置。
- 复用集群已有的 `cert-manager`（通过 `ingress-shim` 注解自动签发与续签 `Certificate` 和 TLS `Secret`），同时支持 `ClusterIssuer` 与命名空间级 `Issuer`，以及自定义 `ingressClassName` 和额外注解。
- 声明式幂等调谐：覆盖首次发布 Worker 自动创建、修改子域名（`PUT /workers/subdomain`）自动更新、删除账号或全部关闭 `workers.dev` 后自动清理孤儿 `Ingress`。
- 在控制台（Overview、Worker 详情页与 Triggers 页签）展示每账号 `workers.dev` 的 HTTPS 签发就绪状态（`ready` / `pending` / `failed` 及原因）。
- 延续最小权限原则：`gateway` 与 `runner` 保持零 Kubernetes 凭证；开启该功能时仅向 `api` 授予本命名空间内管理 `Ingress` 与只读 `Certificate`/`Secret` 状态的最小 RBAC。

**非目标**

- 不内置 ACME 客户端或自建 CA，证书签发与续签完全交由集群的 `cert-manager`（或其他基于 Ingress 注解的 TLS 控制器）处理。
- 不修改 `workers.dev` 域名格式（保留 `<script>.<subdomain>.<workersDevZone>` 与 Cloudflare 兼容）。
- 不为自定义域名（`workers/domains`）自动签发证书（自定义域名由运营方在对应 Zone 上统一配置）。

## 3. 架构设计

### 3.1 运行位置与高可用协调

不新增独立 Deployment 组件：调谐器作为后台任务运行在 `selvedge api` 进程内（仅当显式启用 `--workers-ingress-enabled` 时启动）。

- 多副本 `api` 通过 PostgreSQL 会话级建议锁（`pg_try_advisory_lock`）协调，同一时刻仅有一个副本执行调谐写入 Kubernetes API，避免并发写冲突。
- 调谐由两类事件驱动：
  1. **即时唤醒**：部署 Worker、开关 `workers.dev`、修改账号子域名或删除账号时，触发内存 `Notify` 立刻调度一次调谐；
  2. **周期兜底**：默认每 30 秒执行一次全量声明式调谐（`--workers-ingress-interval`），自愈瞬时网络失败、跨副本写入或人工误删的 `Ingress`，并刷新 `cert-manager` 签发状态。

### 3.2 Kubernetes 资源与命名

- 每个需要默认地址的账号对应**唯一一个** `Ingress` 和**唯一一个** TLS `Secret`：
  - `Ingress` 名称：`{prefix}-{account_id}`（默认前缀 `slv-acct`，如 `slv-acct-0123456789abcdef0123456789abcdef`，固定 41 字符，满足 DNS-1123 长度限制）；
  - TLS `Secret` / `cert-manager` `Certificate` 名称：`{prefix}-{account_id}-tls`；
  - 统一标签：
    - `app.kubernetes.io/managed-by: selvedge`
    - `app.kubernetes.io/component: workers-ingress`
    - `app.kubernetes.io/instance: <release>`
    - `selvedge.dev/account: <account_id>`
    - `selvedge.dev/subdomain: <subdomain>`
  - `spec.rules[0]`：`host: "*.<subdomain>.<workersDevZone>"`，`path: /` (`Prefix`) 指向 `<gateway-service>:<gateway-port>`；
  - `spec.tls[0]`：`hosts: ["*.<subdomain>.<workersDevZone>"]`，`secretName: "{prefix}-{account_id}-tls"`；
  - 注解：按配置附加 `cert-manager.io/cluster-issuer` 或 `cert-manager.io/issuer`，并合并运营方指定的额外 `annotations`。
- 当账号修改子域名时，调谐器更新该 `Ingress` 的 `host`、`tls[0].hosts` 与标签；`cert-manager` 的 `ingress-shim` 检测到变更后自动更新 `Certificate.spec.dnsNames` 并重签，不会残留旧的 `Ingress` 或 `Secret`。
- 当账号被删除，或其下不再有任何开启 `workers.dev` 的 Worker 时，调谐器根据管理标签筛选出多余的 `Ingress` 并删除。

### 3.3 证书就绪状态探测与持久化

新增迁移 `0023_workers_tls.sql` 建立 `account_workers_tls` 表，缓存每个受管账号的最新 HTTPS 状态：

```sql
CREATE TABLE account_workers_tls (
    account_id  TEXT PRIMARY KEY REFERENCES accounts(id) ON DELETE CASCADE,
    host        TEXT NOT NULL,
    status      TEXT NOT NULL, -- 'pending' | 'ready' | 'failed'
    message     TEXT,
    updated_at  TIMESTAMPTZ NOT NULL DEFAULT now()
);
```

调谐器按以下顺序判断状态：

1. 优先查询 `GET /apis/cert-manager.io/v1/namespaces/{ns}/certificates/{secretName}`：
   - 若存在 `Ready=True` 条件且 `spec.dnsNames` 包含当前目标 `host`，标记为 `ready`；
   - 若存在 `Issuing=True` 或 `Ready=False`，区分 `Failed` / 限流等错误与正常签发中，记录 `reason` 与 `message`；
2. 若集群未安装 `cert-manager` `Certificate` CRD（404）或权限仅限核心资源，降级查询 `GET /api/v1/namespaces/{ns}/secrets/{secretName}`：存在且包含非空 `tls.crt` 与 `tls.key` 时标记为 `ready`，否则为 `pending`。

控制面 API 暴露只读端点 `GET /client/v4/accounts/{account}/selvedge/workers-tls`，直接读取数据库缓存，避免前端刷新放大对 Kubernetes API Server 的压力。

### 3.4 Kubernetes 客户端与 RBAC

延续 `crates/selvedge-server/src/containers/kube.rs` 的做法，不引入 `kube-rs` 依赖树，直接通过 `reqwest` 使用 Pod 挂载的 ServiceAccount token（每次请求重读以兼容 kubelet 轮换）与 CA 证书访问 `KUBERNETES_SERVICE_HOST`。

仅在 Helm `workersIngress.enabled: true` 时创建：

- `ServiceAccount`：`<release>-api`（挂载到 `api` Deployment）；
- `Role` / `RoleBinding`（命名空间级）：
  - `networking.k8s.io` / `ingresses`：`get`, `list`, `create`, `update`, `patch`, `delete`
  - `cert-manager.io` / `certificates`：`get`, `list`
  - `""` / `secrets`：`get`（仅用于无 `Certificate` CRD 时的就绪降级检查）

## 4. ACME 通配符与运维注意事项

- 公共 ACME CA（如 Let's Encrypt）签发通配符证书 `*.<subdomain>.<workersDevZone>` 必须使用 **DNS-01** 校验，`HTTP-01` 无法签发通配符证书。
- Let's Encrypt 对同一主域有每周 50 张证书限额；高租户密度集群建议结合私有 CA、多 `workersDevZone` 或自有 DNS-01 商业/内部签发器使用。
- 需将 `*.<workersDevZone>`（以及通配子域）的 DNS 记录指向集群 Ingress Controller 入口。

## 5. Helm 与 CLI 配置

Helm `values.yaml`：

```yaml
workersIngress:
  enabled: false
  ingressClassName: ""
  namePrefix: ""              # default: "<release>-acct"
  reconcileIntervalSeconds: 30
  certManager:
    issuerName: ""            # e.g. letsencrypt-dns01
    issuerKind: ClusterIssuer # ClusterIssuer or Issuer
  annotations: {}
  labels: {}
```

对应 `selvedge api` 环境变量 / 参数：

- `--workers-ingress-enabled` / `SELVEDGE_WORKERS_INGRESS_ENABLED`
- `--workers-ingress-class` / `SELVEDGE_WORKERS_INGRESS_CLASS`
- `--workers-ingress-issuer-name` / `SELVEDGE_WORKERS_INGRESS_ISSUER_NAME`
- `--workers-ingress-issuer-kind` / `SELVEDGE_WORKERS_INGRESS_ISSUER_KIND`
- `--workers-ingress-prefix` / `SELVEDGE_WORKERS_INGRESS_PREFIX`
- `--workers-ingress-instance` / `SELVEDGE_WORKERS_INGRESS_INSTANCE`
- `--workers-ingress-gateway-service` / `SELVEDGE_WORKERS_INGRESS_GATEWAY_SERVICE`
- `--workers-ingress-gateway-port` / `SELVEDGE_WORKERS_INGRESS_GATEWAY_PORT`
- `--workers-ingress-annotations` / `SELVEDGE_WORKERS_INGRESS_ANNOTATIONS`（JSON 对象）
- `--workers-ingress-labels` / `SELVEDGE_WORKERS_INGRESS_LABELS`（JSON 对象）
- `--workers-ingress-interval` / `SELVEDGE_WORKERS_INGRESS_INTERVAL`
