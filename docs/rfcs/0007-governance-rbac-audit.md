# RFC 0007：持久化审计日志、账号内 RBAC 与分级/有时效 API Token

- 状态：**已实现**（2026-12-04）
- 日期：2026-12-04
- 依赖：[RFC 0003](0003-dashboard.md)（控制台与 OIDC 身份）、[RFC 0006](0006-quotas-ratelimit.md)（租户配额与账号冻结）

## 1. 背景与目标

在完成 RFC 0006 的资源配额、网关限流与账号冻结后，Selvedge 的控制面治理还存在三个典型的云平台缺口：

1. **审计不可追溯**：控制台变更目前仅输出到进程 stdout 日志，API Token 发起的变更未统一记录，缺乏可按账号与平台维度检索的持久化审计日志；
2. **账号内无权限分级**：账号成员之间权限完全等同，无法区分“管理员/所有者”、“只部署运维的开发者”与“只读观察者”；
3. **API Token 缺乏最小权限与生命周期管理**：所有账号 Token 均为永久全权，无法为 CI/监控签发只读或部署专用 Token，也不支持到期自动失效与最近使用时间追踪。

本 RFC 补齐这三项核心治理能力，同时保持 100% 向后兼容：

- **持久化审计日志（Audit Logs）**：自动拦截并持久化记录所有 `/client/v4` 变更请求（含控制台会话与 Bearer Token），记录操作者、方法、路径、资源类型、HTTP 状态码与来源 IP，不记录任何敏感请求体或密钥；支持账号级与平台级分页检索，以及自动保留期清理（默认 90 天）。
- **账号内 RBAC 角色（`owner` / `developer` / `viewer`）**：
  - `owner`（及平台管理员）：完整账号权限，包括成员管理、角色变更、Token 管理、账号设置与所有工作负载；
  - `developer`：可部署与管理 Workers、KV、D1、R2、Queues、Workflows、Domains、Access 等工作负载，并可签发不高于自身权限的 `deploy`/`read` Token，但不可管理成员或修改/删除账号；
  - `viewer`：严格只读（仅允许 `GET`/`HEAD`/`OPTIONS`），禁止任何写入或 Token 签发。
  - 既有成员与默认邀请保持 `owner`，保证现有部署与测试零破坏。
- **分级与有时效 API Token（`full` / `deploy` / `read` + `expires_at` + `last_used_at`）**：
  - `full`：全权账号 Token（默认值，与现有 `wrangler` 行为完全一致）；
  - `deploy`：工作负载部署与运维权限（等同 `developer`）；
  - `read`：严格只读 Token（等同 `viewer`）；
  - 可选有效期（如 7/30/90/365 天或永不过期），过期后 API 与 R2 S3 立即拒绝；记录 `last_used_at` 便于安全盘点与清理僵尸 Token。

## 2. 数据模型（迁移 0026）

- `account_members`：新增 `role TEXT NOT NULL DEFAULT 'owner'`（`owner` / `developer` / `viewer`）。
- `api_tokens`：新增 `scope TEXT NOT NULL DEFAULT 'full'`（`full` / `deploy` / `read`）、`expires_at TIMESTAMPTZ`、`last_used_at TIMESTAMPTZ`。
- 新增 `audit_logs` 表：
  - `id TEXT PRIMARY KEY`
  - `account_id TEXT`（可空，平台级操作为空；不设外键级联删除，确保删除账号本身也可追溯）
  - `actor_type TEXT NOT NULL`（`user` / `token` / `admin_token`）
  - `actor_id TEXT NOT NULL`
  - `actor_label TEXT`（用户邮箱/名称或 Token 名称）
  - `method TEXT NOT NULL`
  - `path TEXT NOT NULL`
  - `resource TEXT NOT NULL`
  - `status INT NOT NULL`
  - `client_ip TEXT`
  - `created_at TIMESTAMPTZ NOT NULL DEFAULT now()`

## 3. API 扩展

| 接口 | 权限 | 说明 |
| --- | --- | --- |
| `POST /client/v4/accounts/{account}/selvedge/members` | 平台管理员 / 账号 `owner` | 邀请或添加成员，支持可选 `role`（默认 `owner`） |
| `PUT /client/v4/accounts/{account}/selvedge/members/{member}` | 平台管理员 / 账号 `owner` | 修改成员角色（`{"role": "owner" \| "developer" \| "viewer"}`） |
| `POST /client/v4/accounts/{account}/selvedge/tokens` | 平台管理员 / `owner` / `developer` | 创建 Token，支持可选 `scope`（默认 `full`）与 `expires_in_days`（`developer` 不可创建 `full`） |
| `GET /client/v4/accounts/{account}/selvedge/audit-logs` | 账号成员 / 管理员 | 查询当前账号审计日志（支持 `resource`、`limit`、`before`） |
| `GET /client/v4/selvedge/audit-logs` | 平台管理员 | 查询全平台审计日志（支持 `account_id`、`resource`、`limit`、`before`） |

## 4. 控制台体验

- **Settings → Members**：展示每位成员角色徽章；邀请时可选择角色；管理员与 `owner` 可直接调整成员角色。
- **Settings → API tokens**：创建时可选择权限范围（Full / Deploy / Read-only）与有效期；列表展示范围徽章、过期时间与最近使用时间。
- **Settings → Audit log** 与 **Admin → Audit log**：按资源类型筛选并分页浏览操作记录（时间、操作者、方法与路径、状态码）。
