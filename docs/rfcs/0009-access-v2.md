# RFC 0009：Selvedge Access v2（对齐 Cloudflare Access：策略分离、访问组、自定义 OAuth/OIDC 客户端与多域名应用）

- 状态：**已实现**（2026-12-07）
- 日期：2026-12-07
- 依赖：[RFC 0005](0005-access.md)（Selvedge Access v1）、[RFC 0003](0003-dashboard.md)（控制台与 OIDC）

## 1. 背景与重构目标

RFC 0005 交付了 Selvedge Access v1（应用内嵌策略、复用平台全局 OIDC 登录、Service Token 与网关 JWT 校验），但与生产级 **Cloudflare Zero Trust Access** 相比存在四个核心差距：

1. **策略与应用强耦合**：策略必须隶属于单个应用，无法跨多个 Worker/域名复用（例如“仅限工程团队”、“公司办公网 Bypass”或“CI Service Auth”需要重复配置）；
2. **缺少可复用的 Access Groups（访问组）**：无法将一组常用规则（邮箱域、IP 段、组名）抽离为命名访问组供多条策略引用；
3. **不支持租户自建 OAuth / OIDC 身份提供方（IdP）**：租户只能被动使用平台管理员配置的单一全局 OIDC，无法为自己的应用配置专属 GitHub / Google / 通用 OIDC / 通用 OAuth 2.0 客户端，也无法按应用指定允许的登录方式或开启单 IdP 自动跳转；
4. **应用模型单一**：仅支持单一 `domain`，缺少 `self_hosted_domains` 多域名保护、Cookie `SameSite`/`HttpOnly` 属性、单策略 `session_duration` 覆写以及签名密钥轮换能力。

本 RFC 将 Selvedge Access 全面重构并对齐 Cloudflare Access 模型，同时对 RFC 0005 已有数据和 API 保持 100% 向后兼容：

- **策略与应用彻底解耦**：
  - 策略升级为账号级独立可复用资源（`/access/policies`），支持可选 `session_duration` 覆写；
  - 应用通过有序关联表 `access_app_policies(app_id, policy_id, precedence)` 挂载一条或多条复用策略；
  - 保留原有 `/access/apps/{app}/policies` 端点作为兼容层（创建并自动挂载，或解绑）。
- **Access Groups（访问组）**：
  - 新增账号级 `/access/groups` 资源（包含 `include` / `exclude` / `require` 规则）；
  - 策略规则新增 `access_group: { id }`，求值时递归展开访问组（带防循环保护）。
- **租户自定义 Identity Providers（OAuth / OIDC 客户端）**：
  - 新增账号级 `/access/identity_providers` 资源，支持四种类型：
    - `oidc`（通用 OpenID Connect：自动 Discovery、PKCE `S256`、ID Token 验签与 UserInfo 补齐）
    - `oauth2`（通用 OAuth 2.0：自定义 Authorization / Token / UserInfo 端点与邮箱/组字段映射）
    - `github`（GitHub OAuth 一键预设，自动拉取 `/user` 与 `/user/emails` 主验证邮箱）
    - `google`（Google OIDC 一键预设，`https://accounts.google.com`）
  - 所有 `client_secret` 均经 `SecretBox`（AES-256-GCM）加密落库，永不明文回显；
  - 统一回调地址 `<dash_url>/auth/access/idp/callback`；
  - 应用支持 `allowed_idps`（限定可用登录方式）与 `auto_redirect_to_identity`（单 IdP 自动跳过选择页直跳）；多 IdP 时 `/auth/access/authorize` 渲染 Cloudflare Access 风格的身份选择页；
  - 策略规则新增 `login_method: { id }`（限定必须经由特定 IdP 登录）。
- **多域名自托管应用与密钥轮换**：
  - 应用新增 `self_hosted_domains`（保护多个域名/路径共享同一 `aud` 与策略集）、`http_only_cookie_attribute`、`same_site_cookie_attribute`（`lax`/`strict`/`none`）；
  - 新增 `POST /access/keys/rotate` 支持平滑轮换 Ed25519 签名密钥（旧公钥继续保留在 JWKS 中用于存量会话平滑过渡）。

## 2. 数据模型（迁移 0028）

- 扩展 `access_apps`：`app_type`、`self_hosted_domains`、`allowed_idps`、`auto_redirect_to_identity`、`http_only_cookie_attribute`、`same_site_cookie_attribute`、`app_launcher_visible`。
- 升级 `access_policies`：补充 `account_id`（回填）、`session_duration`，解除 `app_id` 非空与级联删除约束，将存量关联迁移至 `access_app_policies(app_id, policy_id, precedence)`。
- 新增 `access_groups(id, account_id, name, include, exclude, require, created_at, updated_at)`。
- 新增 `access_identity_providers(id, account_id, name, provider_type, client_id, client_secret_sealed, config, enabled, created_at, updated_at)`。

## 3. API 总览（对齐 Cloudflare `/client/v4/accounts/{account}/access/...`）

| 端点 | 说明 |
| --- | --- |
| `GET/POST /access/apps`, `GET/PUT/DELETE /access/apps/{app}` | 多域名应用管理，支持传入有序 `policies`（策略 ID 列表）与 `allowed_idps` |
| `GET/POST/PUT /access/apps/{app}/policies`, `PUT/DELETE /access/apps/{app}/policies/{policy}` | 兼容应用级策略创建/修改/解绑，并支持 `PUT` 批量覆盖挂载与顺序 |
| `GET/POST /access/policies`, `GET/PUT/DELETE /access/policies/{policy}` | 账号级可复用策略库（含 `app_count` 引用计数） |
| `GET/POST /access/groups`, `GET/PUT/DELETE /access/groups/{group}` | 账号级可复用 Access Groups |
| `GET/POST /access/identity_providers`, `GET/PUT/DELETE /access/identity_providers/{idp}` | 租户自管理 OIDC / OAuth2 / GitHub / Google 客户端 |
| `GET/POST /access/service_tokens`, `DELETE /access/service_tokens/{token}` | 机器访问 Service Tokens |
| `GET /access/certs`, `POST /access/keys/rotate` | Ed25519 JWKS 公钥查看与平滑轮换 |
| `POST /access/apps/{app}/test` | 策略模拟器（支持模拟 Access Group 与 Login Method / IdP） |

## 4. 登录与网关执行流

1. 浏览器访问受保护域名（命中 `app.domain` 或任一 `app.self_hosted_domains` 最长路径前缀）；
2. Gateway 零 DB 热路径按顺序校验：`Bypass` → `Service Token` → `CF_Authorization` / `Cf-Access-Jwt-Assertion` Ed25519 JWT；
3. 未认证浏览器跳转至 `<dash_url>/auth/access/authorize?app=<id>&redirect=<url>`：
   - 解析该应用允许的登录方式（`allowed_idps` 对应的账号自定义 IdP，若未配置自定义 IdP 则回退到平台 SSO）；
   - 若仅 1 个登录方式且 `auto_redirect_to_identity = true`，直接 302 跳转至该 IdP 授权页；否则展示 Access 登录选择页；
   - 点击自定义 IdP 后跳转 `/auth/access/idp/login?app=<id>&idp=<idp_id>&redirect=<url>`，写入 `SecretBox` 密封状态 Cookie（PKCE `S256` + `state` + `nonce`），回调 `/auth/access/idp/callback` 完成换票、身份解析与策略求值，签发含 `idp_id` 的 Ed25519 JWT 并重定向回应用 `/cdn-cgi/access/callback` 写入 Cookie（遵循应用的 `HttpOnly`/`SameSite` 属性）。
