# RFC 0005：Selvedge Access（零信任应用访问控制）

- 状态：**已实现**（2026-12-03）
- 日期：2026-12-03
- 依赖：[RFC 0001](0001-architecture.md) §4（网关路由）、[RFC 0003](0003-dashboard.md)（OIDC 登录与管理控制台）

## 1. 背景与目标

部署在 Selvedge 上的许多 Worker 并非面向公网匿名访问，而是内部管理后台、团队工具、预发环境或受保护的 API。若由每个 Worker 自行实现登录态、OIDC 验签、IP 白名单或机器凭证校验，不仅重复造轮子，而且容易出现鉴权遗漏。

参考 Cloudflare Zero Trust Access（Self-Hosted Applications），本 RFC 为 Selvedge 设计一套原生、网关强制执行的**应用访问控制（Selvedge Access）**：

**目标**

- **网关层零信任拦截**：在 `selvedge gateway` 上按域名（及可选路径前缀）拦截受保护的 Worker 流量（支持自定义域名与 `workers.dev` 地址），业务 Worker 无需编写登录逻辑。
- **兼容 Cloudflare Access 语义的策略引擎**：支持有序策略链与 `allow` / `deny` / `bypass` / `non_identity` 四种决策，每条策略支持 `include` / `exclude` / `require` 规则组合，涵盖：
  - 身份规则：`everyone`、`email`、`email_domain`、`group`（复用已有 OIDC 用户组）
  - 网络规则：`ip`（IPv4/IPv6 单地址或 CIDR）、`country`（复用 `request.cf.country`）
  - 服务凭证：`service_token`、`any_valid_service_token`
- **零额外 IdP 配置的跨域名 SSO 登录**：复用控制台既有的 OIDC PKCE 流程（`<dash.url>/auth/callback`），认证通过后由 `api` 签发 EdDSA（Ed25519）JWT 并安全回写应用域名的 `CF_Authorization` Cookie。
- **标准请求头透传与防伪造**：网关对所有外部请求先剥离客户端伪造的 `Cf-Access-*` 头；鉴权通过后注入 `Cf-Access-Jwt-Assertion` 与 `Cf-Access-Authenticated-User-Email`（服务凭证同时保留 `Cf-Access-Client-Id`），并在受保护域名上直接提供 `/cdn-cgi/access/certs` JWKS 端点与 `/cdn-cgi/access/logout` 登出端点。
- **最小权限与热路径性能**：Ed25519 签发私钥使用 `master_key` 加密存于 PostgreSQL，仅由 `api` 持有，绝不下发给 `gateway` 或 `runner`；网关通过现有 `/internal/v1/routes` 同步策略与公钥，在内存中微秒级完成 JWT 验签与策略求值。
- **控制台可视化管理**：在 Dashboard 中提供受保护应用管理、可视化策略编辑器、**实时策略模拟器**、Service Token 生命周期管理与 JWKS / Worker 验签示例。

**非目标（留作二期）**

- 应用级独立外部 OIDC IdP（当前复用平台 OIDC 提供方）。
- 一次性邮箱验证码（OTP）与客户端 mTLS 证书认证。
- 独立持久化审计日志查询表（一期记录结构化 `tracing` 审计日志）。

## 2. 数据模型（迁移 0024）

- `access_signing_keys`：平台 Ed25519 密钥对（`kid`、`pkcs8_sealed` 经 `SecretBox` 加密、`public_key` 32 字节原始公钥、`active`）。首次使用时自动生成。
- `access_apps`：账号下的受保护应用（`id`、`account_id`、`name`、`domain`、`aud`、`session_duration`、`enabled`）。`domain` 规范化为小写 `host` 或 `host/path` 前缀（不含 scheme、不带尾部 `/`）。
- `access_policies`：挂在应用下的有序策略（`id`、`app_id`、`name`、`decision`、`precedence`、`include`、`exclude`、`require` JSONB 规则数组）。
- `access_service_tokens`：账号级机器凭证（`id`、`account_id`、`name`、`client_id`、`secret_hash` SHA-256、`expires_at`、`last_seen_at`）。`client_secret` 仅在创建响应中返回一次。

## 3. 策略求值语义

当请求命中某个已启用的 `AccessApp`（按最长路径前缀匹配，同域名内路径越长优先级越高）时，按如下顺序求值：

1. **剥离伪造头**：对所有外部请求，先移除 `cf-access-jwt-assertion`、`cf-access-authenticated-user-email`。
2. **应用内置端点**：
   - `GET /cdn-cgi/access/certs`：直接返回当前激活公钥的 JWKS JSON。
   - `GET /cdn-cgi/access/logout`：清除 `CF_Authorization` Cookie 并重定向至 `/`（或返回 200）。
   - `GET /cdn-cgi/access/callback?token=...&redirect=...`：校验 `token`（EdDSA 签名、`aud == app.aud`、未过期、签发时间不超过 120 秒），校验 `redirect` 为站内相对路径，写入 `CF_Authorization`（`HttpOnly; SameSite=Lax`；HTTPS 请求带 `Secure`）并 `302` 跳回目标路径。
3. **Bypass 策略**：按 `precedence` 顺序检查所有 `decision = "bypass"` 策略。规则组命中条件为：`include` 至少命中一条、`exclude` 一条不命中、`require` 全部命中。命中即直接放行。
4. **Service Token 认证**：若请求携带 `CF-Access-Client-Id` 与 `CF-Access-Client-Secret`，网关在内存中用常量时间比对 SHA-256 哈希并校验未过期：
   - 凭证有效时先检查显式 `deny` 策略，再检查 `non_identity` 策略（`service_token` / `any_valid_service_token` + 可选 IP/国家条件）；命中则放行，并从 `api` 的 `/internal/v1/access/service-jwt` 获取并短时缓存（5 分钟）该 `(app_id, token_id)` 的 `Cf-Access-Jwt-Assertion` 注入请求头。
   - 凭证无效或被拒则返回 `403`。
5. **用户会话 JWT 认证**：从 `CF_Authorization` Cookie（或 `Cf-Access-Jwt-Assertion` 请求头）读取 EdDSA JWT，用内存公钥验证签名、`aud == app.aud` 与 `exp > now`：
   - 若有效，按当前最新策略重新求值（**显式 `deny` 优先于 `allow`**）：命中 `deny` 返回 `403`，命中 `allow` 放行并注入 `Cf-Access-Jwt-Assertion` 与 `Cf-Access-Authenticated-User-Email`，均未命中返回 `403`。
6. **未认证处理**：
   - 若已配置 `dash_url` 且为浏览器导航请求（`GET` / `HEAD` 且 `Accept` 包含 `text/html`），`302` 重定向至 `{dash_url}/auth/access/authorize?app={app_id}&redirect={encoded_url}`。
   - 否则返回 `401 Unauthorized` JSON。

## 4. 跨域名浏览器登录流

1. 浏览器访问 `https://admin.acme.workers.example.com/secret`，网关重定向至 `https://dash.example.com/auth/access/authorize?app=<id>&redirect=<encoded>`。
2. `dash` 校验 `app` 存在且启用，并严格校验 `redirect` 的主机名与路径前缀匹配 `app.domain`（防止开放重定向）。
3. 若用户尚未登录 `dash`（无有效 OIDC 用户会话），重定向至 `/auth/login?return_to=<authorize_path>` 复用现有 OIDC 登录；若已登录，直接用用户的 `(sub, email, groups)` 对 `app` 策略求值。
4. 策略通过时，`api` 用 Ed25519 私钥签发 `CF_Authorization` JWT（有效期 `session_duration`），`302` 跳回 `https://admin.acme.workers.example.com/cdn-cgi/access/callback?token=<jwt>&redirect=/secret`。
5. 网关验签写入 `CF_Authorization` Cookie 后 `302` 回到 `/secret`，请求顺利进入 Worker。

## 5. API 接口（`/client/v4/accounts/{account}/access/...`）

| 接口 | 说明 |
| --- | --- |
| `GET/POST /access/apps` | 列出 / 创建受保护应用 |
| `GET/PUT/DELETE /access/apps/{app}` | 查看 / 修改 / 删除应用 |
| `GET/POST /access/apps/{app}/policies` | 列出 / 创建应用策略 |
| `PUT/DELETE /access/apps/{app}/policies/{policy}` | 修改 / 删除策略 |
| `POST /access/apps/{app}/test` | 策略模拟器（输入邮箱/组/IP/国家/Service Token 实时验证决策） |
| `GET/POST /access/service_tokens`、`DELETE …/{token}` | 列出 / 创建（单次返回密钥）/ 吊销 Service Token |
| `GET /access/certs` | 获取用于验签 `Cf-Access-Jwt-Assertion` 的 JWKS 公钥集 |
