# RFC 0012：现代 Workers 运行时能力补齐（`worker_loader`、`ctx.exports` / Unbound DO、Access `RS256`）

- 状态：**实现中**
- 日期：2026-12-09
- 依赖：[RFC 0001](0001-architecture.md)、[RFC 0002](0002-containers.md)、[RFC 0009](0009-access-v2.md)
- 目标版本：`v0.11.0`

## 1. 背景与目标

现代 Cloudflare Workers 应用（如 AI Agent 沙箱、`@cloudflare/computer`、插件化运行时及新一代 `wrangler` / `cf` 项目）普遍依赖三项核心平台能力：

1. **Dynamic Worker Loading（`worker_loader` 绑定）**：在运行时通过 `env.LOADER.get(id, loaderFn)` 动态加载隔离的 JS/Wasm Worker，与 RFC 0002 的 Containers 形成「轻量 V8 沙箱 + 重型 Linux 沙箱」双层执行模型。
2. **`ctx.exports` 与 Unbound Durable Objects**：在脚本 `exports` 或 `migrations` 中声明命名 `WorkerEntrypoint` 与不挂在 `env` 绑定上的 Durable Object（尤其是容器宿主 DO），通过 `ctx.exports.<ClassName>` 直接调用。
3. **Cloudflare Access 标准 `RS256` JWT 签名与 JWKS**：生态内大量 Worker 与第三方库默认以 `RS256` 校验 `Cf-Access-Jwt-Assertion` 与 `/cdn-cgi/access/certs`。

本 RFC 在严格遵守 RFC 0001 约束（使用官方未修改 `workerd`、不引入新有状态组件、守住多租户进程级与网络级隔离边界）的前提下补齐上述三项能力。

### 明确的非目标
- 不内置 `Workers AI` 推理或 `Cloudflare Images` 服务（仍按 `NOT_YET` 明确拒绝）。
- 不放宽容器镜像仓库的多租户前缀校验（`<registry_host>/<account_id>/...`）。

## 2. `worker_loader` 绑定设计

### 2.1 模型与上传
- `selvedge_core::Binding` 新增：
  ```rust
  WorkerLoader {
      name: String,
      #[serde(default, skip_serializing_if = "Option::is_none")]
      id: Option<String>,
  }
  ```
- 对应上传 JSON：`{"type": "worker_loader", "name": "LOADER"}`（可选 `"id"` 字段，用于在同账号多个 Worker 之间共享缓存）。

### 2.2 workerd 配置渲染与多租户安全边界
- 在 `selvedge-workerd/src/render.rs` 中渲染为 workerd 原生绑定：
  - 未指定 `id`：`(name = "LOADER", workerLoader = ())`
  - 指定 `id`：`(name = "LOADER", workerLoader = (id = "..."))`
- **多租户隔离保证**：
  - 动态加载的 Worker 运行在所属账号自己的 `workerd` 进程内，受该账号的 Linux UID 与 cgroups（CPU/内存/PID）限额约束；
  - 动态 Worker 只能拿到父 Worker 显式传入的 `env` 绑定，无法获取平台凭证或跨账号服务；
  - 出站网络继续受父 Worker / 账号进程的 `internet` 网络规则（拒绝 `private` / `local`）和集群 Runner NetworkPolicy 约束。

## 3. `ctx.exports` 与 Unbound Durable Objects

### 3.1 元数据解析与持久化（迁移 `0031`）
- `ScriptMetadata` 新增解析：
  - `migrations`：支持单步对象、`{ steps: [...] }` 与数组格式，依次应用 `new_classes`、`new_sqlite_classes`、`renamed_classes`、`deleted_classes`；
  - `exports`：映射表，记录 `type: "durable-object" | "durable_object"` 的未绑定 DO 类及 `type: "worker"` 的命名 Entrypoint；
  - `containers`：记录显式 `class_name` 的容器宿主 DO 类。
- 数据库迁移 `0031_runtime_exports_rs256.sql` 在 `script_versions` 表新增：
  - `do_classes JSONB NOT NULL DEFAULT '[]'::jsonb`（当前版本托管的所有未绑定/迁移 DO 类名列表）
  - `exports JSONB NOT NULL DEFAULT '{}'::jsonb`（声明的 `exports` 元数据）
- 滚动升级兼容：`BundleScript` 新增 `#[serde(default)] pub do_classes: Vec<String>` 与 `#[serde(default)] pub has_exports: bool`，旧版 agent 反序列化时自动忽略。

### 3.2 DO 命名空间发现与 Containers 关联
- `api/containers.rs::do_namespaces` 同时汇总：
  1. `Binding::DurableObjectNamespace` 绑定的 DO 类；
  2. `script_versions.do_classes` 中声明的未绑定 DO 类。
- 由此 `GET /workers/durable_objects/namespaces` 与 `POST /containers/applications` 均能直接发现并关联仅在 `exports` / `migrations` 中声明的容器宿主 DO。

### 3.3 `workerd` 渲染
- `render.rs` 的 `do_classes` 集合合并来源：
  1. `Binding::DurableObjectNamespace`；
  2. `script.do_classes`（未绑定 DO）；
  3. `bundle.containers` 中的 `(script_name, class_name)`。
- 当脚本声明了 `exports`、`do_classes` 或其 `compatibility_flags` 包含 `enable_ctx_exports` 且未显式禁用 `no_enable_ctx_exports` 时，自动注入 `enable_ctx_exports`，确保 `ctx.exports.<Entrypoint>` 与 `ctx.exports.<UnboundDO>` 可用。

## 4. Access `RS256` + `EdDSA` 双算法支持

### 4.1 密钥存储与向后兼容（迁移 `0031`）
- `access_signing_keys` 新增列 `alg TEXT NOT NULL DEFAULT 'EdDSA'`，既有数据库行自动标记为 `EdDSA`。
- 新增密钥默认使用 **2048-bit RSA (`RS256`)**（纯 Rust `rsa` crate 生成 PKCS#8 DER，`ring::signature::RsaKeyPair` 签名与 `RSA_PKCS1_2048_8192_SHA256` 验签），同时完整保留 `Ed25519` (`EdDSA`) 签发/验签路径。
- `PublicJwk` 支持两种标准 RFC 7517 形状：
  - `RS256`：`{ kty: "RSA", alg: "RS256", use: "sig", kid, n, e }`
  - `EdDSA`：`{ kty: "OKP", crv: "Ed25519", alg: "EdDSA", use: "sig", kid, x }`
- `POST /client/v4/accounts/{account}/access/keys/rotate` 支持可选请求体 `{ "alg": "RS256" | "EdDSA" }`（默认 `RS256`）。零停机轮换期间 `/cdn-cgi/access/certs` 同时暴露新旧两把公钥，网关与下游 Worker 均可无缝验证新旧会话。

## 5. 验证计划
- `selvedge-core`：单元测试 `worker_loader` 绑定解析、`migrations`（新增/重命名/删除）与 `exports` DO 类提取。
- `selvedge-workerd`：配置渲染单测 + **真机 `workerd` 集成测试**（实测 `env.LOADER` 动态加载、`ctx.exports` 调用命名 `WorkerEntrypoint` 与未绑定 `DurableObject`）。
- `selvedge-server`：Access `RS256` 签发/验签、`EdDSA` 向后兼容、混合 JWKS 轮换重叠验证单测。
- `dash`：`worker_loader` 绑定类型显示与 Access Certs 页 `RS256` 公钥渲染校验。

