#!/usr/bin/env node
/**
 * Automated Wrangler × Selvedge API Compatibility Auditor & Report Generator.
 *
 * 1. Parses every Axum `.route(...)` handler in `crates/selvedge-server/src/api/*.rs`
 *    (plus `r2s3.rs` and `dash/mod.rs`) to extract Selvedge's real route table.
 * 2. Evaluates a comprehensive Wrangler CLI × Cloudflare API compatibility matrix
 *    against Selvedge's real routes — failing `--check` if any claimed `supported`
 *    endpoint is missing from the Rust source or if `docs/wrangler-compatibility.md`
 *    is out of date.
 * 3. When `test/e2e/node_modules/wrangler` is installed, inspects the real pinned
 *    Wrangler CLI package version and bundled API call targets.
 *
 * Usage:
 *   node tools/wrangler-compat.mjs --write
 *   node tools/wrangler-compat.mjs --check [--github-summary] [--md <path>] [--json <path>]
 */

import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const ROOT = path.resolve(__dirname, "..");
const API_DIR = path.join(ROOT, "crates/selvedge-server/src/api");
const REPORT_DOC = path.join(ROOT, "docs/wrangler-compatibility.md");

function normalizePath(raw) {
  return raw
    .replace(/\{\{([^*][^}]*)\}\}/g, "{param}")
    .replace(/\{\{\*[^}]+\}\}/g, "{*param}")
    .replace(/\{([^*][^}]*)\}/g, "{param}")
    .replace(/\{\*[^}]+\}/g, "{*param}")
    .replace(/\/+$/, "") || "/";
}

/**
 * Extracts all implemented `(METHOD, normalized_path, source_file)` entries
 * from `crates/selvedge-server/src/api/*.rs`.
 */
function extractSelvedgeRoutes() {
  const routes = new Map(); // normalized_path -> { methods: Set<string>, files: Set<string> }
  const rawList = [];

  const files = fs.readdirSync(API_DIR).filter((f) => f.endsWith(".rs")).sort();
  for (const file of files) {
    const src = fs.readFileSync(path.join(API_DIR, file), "utf8");
    // Collect local string prefixes such as `let base = "...";` or `let ns = "...";`
    const vars = {};
    for (const m of src.matchAll(/let\s+([a-zA-Z0-9_]+)\s*=\s*"(\/[^"]+)";/g)) {
      vars[m[1]] = m[2];
    }

    // Balanced-paren scanner for every `.route(pathExpr, handlerExpr)` call.
    let idx = 0;
    while ((idx = src.indexOf(".route(", idx)) !== -1) {
      const startPos = idx + ".route(".length;
      let pos = startPos;
      let depth = 1;
      let inStr = false;
      let splitPos = -1;
      let endPos = -1;
      while (pos < src.length && depth > 0) {
        const ch = src[pos];
        if (inStr) {
          if (ch === "\\") {
            pos += 2;
            continue;
          }
          if (ch === "\"") inStr = false;
        } else if (ch === "\"") {
          inStr = true;
        } else if (ch === "(") {
          depth++;
        } else if (ch === ")") {
          depth--;
          if (depth === 0) {
            endPos = pos;
            break;
          }
        } else if (ch === "," && depth === 1 && splitPos === -1) {
          splitPos = pos;
        }
        pos++;
      }
      idx = pos + 1;
      if (splitPos === -1 || endPos === -1) continue;

      const pathExpr = src.slice(startPos, splitPos).trim();
      const handlerExpr = src.slice(splitPos + 1, endPos).trim();
      let resolved = null;

      const lit = pathExpr.match(/^"([^"]+)"$/);
      if (lit) {
        resolved = lit[1];
      } else if (/^[a-zA-Z0-9_]+$/.test(pathExpr) && vars[pathExpr]) {
        resolved = vars[pathExpr];
      } else {
        const fmt = pathExpr.match(/^&format!\(\s*"([^"]+)"\s*(?:,\s*[^)]*)?\)$/);
        if (fmt) {
          // Only expand single-brace Rust format variables (`{ns}`), never escaped `{{ns}}`.
          resolved = fmt[1].replace(/(?<!\{)\{([a-zA-Z0-9_]+)\}(?!\})/g, (full, v) => vars[v] ?? full);
        }
      }
      if (!resolved) continue;

      const methods = new Set();
      for (const hm of handlerExpr.matchAll(/\b(get|post|put|patch|delete|head|options)\s*\(/g)) {
        methods.add(hm[1].toUpperCase());
      }
      if (methods.size === 0) continue;

      const norm = normalizePath(resolved);
      if (!routes.has(norm)) {
        routes.set(norm, { methods: new Set(), files: new Set() });
      }
      const entry = routes.get(norm);
      for (const meth of methods) entry.methods.add(meth);
      entry.files.add(file);
      rawList.push({ path: resolved, normalized: norm, methods: [...methods].sort(), file });
    }
  }
  return { routes, rawList };
}

function detectWranglerInfo() {
  const pkgPath = path.join(ROOT, "test/e2e/package.json");
  const installedPkgPath = path.join(ROOT, "test/e2e/node_modules/wrangler/package.json");
  const cliPath = path.join(ROOT, "test/e2e/node_modules/wrangler/wrangler-dist/cli.js");

  let configuredSpec = "unknown";
  if (fs.existsSync(pkgPath)) {
    const pkg = JSON.parse(fs.readFileSync(pkgPath, "utf8"));
    configuredSpec = pkg.dependencies?.wrangler ?? pkg.devDependencies?.wrangler ?? "unknown";
  }

  let installedVersion = null;
  let cliDetectedCalls = null;
  if (fs.existsSync(installedPkgPath)) {
    installedVersion = JSON.parse(fs.readFileSync(installedPkgPath, "utf8")).version ?? null;
  }
  if (fs.existsSync(cliPath)) {
    const cliSrc = fs.readFileSync(cliPath, "utf8");
    const calls = new Set();
    const re = /(?:fetchResult|fetchListResult|fetchPagedListResult|fetchCursorResult|performApiFetch)\s*\([\s\S]{0,120}?[`"](\/[^`"\n]{2,140})[`"]/g;
    for (const m of cliSrc.matchAll(re)) {
      const p = m[1].replace(/\$\{[^}]+\}/g, "{param}").replace(/\?.*$/, "");
      if (p.startsWith("/")) calls.add(p);
    }
    const ccRe = /method:\s*"([A-Z]+)",\s*\n\s*url:\s*"([^"]+)"/g;
    let containersClientOps = 0;
    for (const _ of cliSrc.matchAll(ccRe)) containersClientOps++;
    cliDetectedCalls = { fetchResultPaths: calls.size, containersOpenApiOps: containersClientOps };
  }

  return { configuredSpec, installedVersion, cliDetectedCalls };
}

/**
 * Authoritative Wrangler CLI × Selvedge API capability matrix.
 * Each item declares the exact `(method, path)` routes that Selvedge must
 * implement for that Wrangler command / API feature to be considered `supported`.
 */
const MATRIX = [
  // ---- 1. Auth & Account ----
  {
    area: "Auth & Account",
    command: "wrangler whoami / token verify",
    e2e: true,
    required: [
      ["GET", "/client/v4/user"],
      ["GET", "/client/v4/user/tokens/verify"],
      ["GET", "/client/v4/accounts"],
      ["GET", "/client/v4/accounts/{account}"],
      ["GET", "/client/v4/accounts/{account}/tokens/verify"],
      ["GET", "/client/v4/memberships"],
    ],
    notes: "Bearer API tokens (`CLOUDFLARE_API_TOKEN`); Global API Keys & interactive OAuth login (`wrangler login`) are not used.",
  },

  // ---- 2. Workers Core ----
  {
    area: "Workers Core",
    command: "wrangler deploy / delete (ES module, multi-module, bindings)",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/workers/scripts"],
      ["PUT", "/client/v4/accounts/{account}/workers/scripts/{script}"],
      ["DELETE", "/client/v4/accounts/{account}/workers/scripts/{script}"],
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/settings"],
      ["PATCH", "/client/v4/accounts/{account}/workers/scripts/{script}/settings"],
      ["GET", "/client/v4/accounts/{account}/workers/services/{script}"],
      ["GET", "/client/v4/accounts/{account}/workers/workers/{script}"],
      ["GET", "/client/v4/accounts/{account}/workers/subdomain"],
      ["POST", "/client/v4/accounts/{account}/workers/scripts/{script}/subdomain"],
      ["GET", "/client/v4/accounts/{account}/workers/durable_objects/namespaces"],
    ],
    notes: "Service-worker syntax & experimental workerd flags are rejected; `wrangler dev --remote` preview sessions are not supported.",
  },
  {
    area: "Workers Core",
    command: "wrangler versions upload / list / view / deploy & rollback",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/versions"],
      ["POST", "/client/v4/accounts/{account}/workers/scripts/{script}/versions"],
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/versions/{version}"],
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/deployments"],
      ["POST", "/client/v4/accounts/{account}/workers/scripts/{script}/deployments"],
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/script-settings"],
      ["PATCH", "/client/v4/accounts/{account}/workers/scripts/{script}/script-settings"],
    ],
    notes: "Gradual traffic splits (`a@90% b@10%`) supported for Workers without DO classes or static assets.",
  },
  {
    area: "Workers Core",
    command: "wrangler secret put / list / delete",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/secrets"],
      ["PUT", "/client/v4/accounts/{account}/workers/scripts/{script}/secrets"],
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/secrets/{name}"],
      ["DELETE", "/client/v4/accounts/{account}/workers/scripts/{script}/secrets/{name}"],
    ],
    notes: "Secrets encrypted at rest (AES-256-GCM).",
  },
  {
    area: "Workers Core",
    command: "wrangler triggers deploy (Cron Triggers)",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/schedules"],
      ["PUT", "/client/v4/accounts/{account}/workers/scripts/{script}/schedules"],
    ],
    notes: "Dispatched by control-plane Cron scheduler.",
  },
  {
    area: "Workers Core",
    command: "wrangler tail (live logs & filters)",
    e2e: true,
    required: [
      ["POST", "/client/v4/accounts/{account}/workers/scripts/{script}/tails"],
      ["DELETE", "/client/v4/accounts/{account}/workers/scripts/{script}/tails/{id}"],
      ["GET", "/tail/v1/{token}"],
    ],
    notes: "Supports `--format`, `--status`, `--method`, `--header`, `--ip`, `--search`, `--sampling-rate`.",
  },

  // ---- 3. Static Assets ----
  {
    area: "Static Assets",
    command: "wrangler deploy (with `assets` directory & ASSETS binding)",
    e2e: true,
    required: [
      ["POST", "/client/v4/accounts/{account}/workers/scripts/{script}/assets-upload-session"],
      ["POST", "/client/v4/accounts/{account}/workers/assets/upload"],
    ],
    notes: "Runs Cloudflare's official asset & router workers (`_headers`, `_redirects`, `run_worker_first`, `not_found_handling`).",
  },

  // ---- 4. Domains, Routes & Zones ----
  {
    area: "Domains & Routes",
    command: "wrangler deploy (Custom Domains & Zone Routes)",
    e2e: true,
    required: [
      ["GET", "/client/v4/zones"],
      ["POST", "/client/v4/zones"],
      ["GET", "/client/v4/zones/{zone}"],
      ["GET", "/client/v4/zones/{zone}/workers/routes"],
      ["POST", "/client/v4/zones/{zone}/workers/routes"],
      ["PUT", "/client/v4/zones/{zone}/workers/routes/{route}"],
      ["DELETE", "/client/v4/zones/{zone}/workers/routes/{route}"],
      ["GET", "/client/v4/accounts/{account}/workers/scripts/{script}/routes"],
      ["PUT", "/client/v4/accounts/{account}/workers/scripts/{script}/routes"],
      ["GET", "/client/v4/accounts/{account}/workers/domains"],
      ["PUT", "/client/v4/accounts/{account}/workers/domains"],
      ["GET", "/client/v4/accounts/{account}/workers/domains/records"],
      ["PUT", "/client/v4/accounts/{account}/workers/domains/records"],
      ["GET", "/client/v4/accounts/{account}/workers/domains/records/{id}"],
      ["DELETE", "/client/v4/accounts/{account}/workers/domains/records/{id}"],
    ],
    notes: "Zones are operator-assigned via admin token (`POST /zones`); both `/workers/domains` and `/workers/domains/records` are supported.",
  },

  // ---- 5. KV ----
  {
    area: "KV",
    command: "wrangler kv namespace / key / bulk (put, get, delete)",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/storage/kv/namespaces"],
      ["POST", "/client/v4/accounts/{account}/storage/kv/namespaces"],
      ["PUT", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}"],
      ["DELETE", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}"],
      ["GET", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/keys"],
      ["GET", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/values/{*key}"],
      ["PUT", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/values/{*key}"],
      ["DELETE", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/values/{*key}"],
      ["GET", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/metadata/{*key}"],
      ["PUT", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/bulk"],
      ["POST", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/bulk/get"],
      ["POST", "/client/v4/accounts/{account}/storage/kv/namespaces/{ns}/bulk/delete"],
    ],
    notes: "Strongly consistent reads backed by PostgreSQL; 25 MiB values, 1024 B metadata, 60s min TTL.",
  },

  // ---- 6. D1 ----
  {
    area: "D1",
    command: "wrangler d1 create / list / info / delete / execute / export / migrations",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/d1/database"],
      ["POST", "/client/v4/accounts/{account}/d1/database"],
      ["GET", "/client/v4/accounts/{account}/d1/database/{db}"],
      ["DELETE", "/client/v4/accounts/{account}/d1/database/{db}"],
      ["POST", "/client/v4/accounts/{account}/d1/database/{db}/query"],
      ["POST", "/client/v4/accounts/{account}/d1/database/{db}/raw"],
      ["POST", "/client/v4/accounts/{account}/d1/database/{db}/import"],
      ["POST", "/client/v4/accounts/{account}/d1/database/{db}/export"],
      ["GET", "/d1/v1/transfers/{token}"],
    ],
    notes: "Runs on Durable Object SQLite (`cloudflare-internal:d1-api`). Time Travel & read replicas are not yet implemented.",
  },
  {
    area: "D1",
    command: "wrangler d1 time-travel (bookmark / restore)",
    e2e: false,
    expectedStatus: "unsupported",
    required: [
      ["GET", "/client/v4/accounts/{account}/d1/database/{db}/time_travel/bookmark"],
      ["POST", "/client/v4/accounts/{account}/d1/database/{db}/time_travel/restore"],
    ],
    notes: "Planned for a future release (use `d1 export` / `d1 execute --file` for snapshots today).",
  },

  // ---- 7. R2 ----
  {
    area: "R2",
    command: "wrangler r2 bucket create / list / delete & r2 object put / get / delete",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/r2/buckets"],
      ["POST", "/client/v4/accounts/{account}/r2/buckets"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}"],
      ["DELETE", "/client/v4/accounts/{account}/r2/buckets/{bucket}"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/objects"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/objects/{*key}"],
      ["PUT", "/client/v4/accounts/{account}/r2/buckets/{bucket}/objects/{*key}"],
      ["DELETE", "/client/v4/accounts/{account}/r2/buckets/{bucket}/objects/{*key}"],
    ],
    notes: "Includes full S3-compatible API (SigV4, presigned URLs, multipart, conditional writes).",
  },
  {
    area: "R2",
    command: "wrangler r2 bucket cors / lifecycle / dev-url / domain / notification",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/cors"],
      ["PUT", "/client/v4/accounts/{account}/r2/buckets/{bucket}/cors"],
      ["DELETE", "/client/v4/accounts/{account}/r2/buckets/{bucket}/cors"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/lifecycle"],
      ["PUT", "/client/v4/accounts/{account}/r2/buckets/{bucket}/lifecycle"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/managed"],
      ["PUT", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/managed"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/custom"],
      ["POST", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/custom"],
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/custom/{domain}"],
      ["PUT", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/custom/{domain}"],
      ["DELETE", "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/custom/{domain}"],
      ["GET", "/client/v4/accounts/{account}/event_notifications/r2/{bucket}/configuration"],
      ["PUT", "/client/v4/accounts/{account}/event_notifications/r2/{bucket}/configuration/queues/{queue}"],
      ["DELETE", "/client/v4/accounts/{account}/event_notifications/r2/{bucket}/configuration/queues/{queue}"],
    ],
    notes: "R2 CORS also supports S3 XML `?cors` and unsigned `OPTIONS` preflight on public & presigned S3 endpoints.",
  },
  {
    area: "R2",
    command: "wrangler r2 bucket lock / sippy / catalog",
    e2e: false,
    expectedStatus: "unsupported",
    required: [
      ["GET", "/client/v4/accounts/{account}/r2/buckets/{bucket}/lock"],
      ["PUT", "/client/v4/accounts/{account}/r2/buckets/{bucket}/sippy"],
    ],
    notes: "R2 Bucket Lock, Sippy incremental migration, and Iceberg Data Catalog are not implemented.",
  },

  // ---- 8. Queues ----
  {
    area: "Queues",
    command: "wrangler queues create / list / info / update / delete / purge / consumer (worker & http)",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/queues"],
      ["POST", "/client/v4/accounts/{account}/queues"],
      ["GET", "/client/v4/accounts/{account}/queues/{queue}"],
      ["PUT", "/client/v4/accounts/{account}/queues/{queue}"],
      ["DELETE", "/client/v4/accounts/{account}/queues/{queue}"],
      ["POST", "/client/v4/accounts/{account}/queues/{queue}/purge"],
      ["GET", "/client/v4/accounts/{account}/queues/{queue}/consumers"],
      ["POST", "/client/v4/accounts/{account}/queues/{queue}/consumers"],
      ["PUT", "/client/v4/accounts/{account}/queues/{queue}/consumers/{consumer}"],
      ["DELETE", "/client/v4/accounts/{account}/queues/{queue}/consumers/{consumer}"],
      ["POST", "/client/v4/accounts/{account}/queues/{queue}/messages"],
      ["POST", "/client/v4/accounts/{account}/queues/{queue}/messages/batch"],
      ["POST", "/client/v4/accounts/{account}/queues/{queue}/messages/pull"],
      ["POST", "/client/v4/accounts/{account}/queues/{queue}/messages/ack"],
    ],
    notes: "Supports `json`, `text`, `bytes` (not `v8` structured clone).",
  },

  // ---- 9. Workflows ----
  {
    area: "Workflows",
    command: "wrangler workflows list / describe / trigger / instances / delete",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/workflows"],
      ["GET", "/client/v4/accounts/{account}/workflows/{name}"],
      ["PUT", "/client/v4/accounts/{account}/workflows/{name}"],
      ["DELETE", "/client/v4/accounts/{account}/workflows/{name}"],
      ["GET", "/client/v4/accounts/{account}/workflows/{name}/instances"],
      ["POST", "/client/v4/accounts/{account}/workflows/{name}/instances"],
      ["GET", "/client/v4/accounts/{account}/workflows/{name}/instances/{id}"],
      ["PATCH", "/client/v4/accounts/{account}/workflows/{name}/instances/{id}/status"],
      ["POST", "/client/v4/accounts/{account}/workflows/{name}/instances/{id}/events/{event}"],
      ["POST", "/client/v4/accounts/{account}/workflows/{name}/instances/batch/delete"],
    ],
    notes: "Runs Cloudflare's official Workflows engine on Durable Object SQLite.",
  },

  // ---- 10. Containers ----
  {
    area: "Containers",
    command: "wrangler deploy (containers) & wrangler containers list / info / instances / delete / registries",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/containers/me"],
      ["GET", "/client/v4/accounts/{account}/containers/applications"],
      ["POST", "/client/v4/accounts/{account}/containers/applications"],
      ["GET", "/client/v4/accounts/{account}/containers/dash/applications"],
      ["GET", "/client/v4/accounts/{account}/containers/dash/applications/{id}/instances"],
      ["GET", "/client/v4/accounts/{account}/containers/applications/{id}"],
      ["PATCH", "/client/v4/accounts/{account}/containers/applications/{id}"],
      ["DELETE", "/client/v4/accounts/{account}/containers/applications/{id}"],
      ["GET", "/client/v4/accounts/{account}/containers/applications/{id}/status"],
      ["GET", "/client/v4/accounts/{account}/containers/applications/{id}/instances"],
      ["GET", "/client/v4/accounts/{account}/containers/applications/{id}/deployments"],
      ["GET", "/client/v4/accounts/{account}/containers/applications/{id}/rollouts"],
      ["POST", "/client/v4/accounts/{account}/containers/applications/{id}/rollouts"],
      ["GET", "/client/v4/accounts/{account}/containers/applications/{id}/rollouts/{rollout}"],
      ["GET", "/client/v4/accounts/{account}/containers/registries"],
      ["POST", "/client/v4/accounts/{account}/containers/registries/{domain}/credentials"],
      ["GET", "/registry/token"],
    ],
    notes: "Requires operator registry (`SELVEDGE_REGISTRY_HOST`) + Docker/K8s backend and client `CLOUDFLARE_CONTAINER_REGISTRY`. Standalone Cloudchamber deployments/jobs/SSH without Durable Objects are not supported.",
  },
  {
    area: "Containers",
    command: "wrangler containers ssh / standalone Cloudchamber deployments & jobs",
    e2e: false,
    expectedStatus: "unsupported",
    required: [
      ["GET", "/client/v4/accounts/{account}/containers/instances/{id}/ssh"],
      ["POST", "/client/v4/accounts/{account}/containers/deployments/v2"],
    ],
    notes: "Containers in Selvedge are always bound to a Durable Object class (`ctx.container`).",
  },

  // ---- 11. Zero Trust Access & Edge / Observability ----
  {
    area: "Access & Edge APIs",
    command: "Zero Trust Access API (apps, policies, groups, IdPs, service tokens, logs, certs)",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/access/apps"],
      ["POST", "/client/v4/accounts/{account}/access/apps"],
      ["GET", "/client/v4/accounts/{account}/access/policies"],
      ["POST", "/client/v4/accounts/{account}/access/policies"],
      ["GET", "/client/v4/accounts/{account}/access/groups"],
      ["POST", "/client/v4/accounts/{account}/access/groups"],
      ["GET", "/client/v4/accounts/{account}/access/identity_providers"],
      ["POST", "/client/v4/accounts/{account}/access/identity_providers"],
      ["GET", "/client/v4/accounts/{account}/access/service_tokens"],
      ["POST", "/client/v4/accounts/{account}/access/service_tokens"],
      ["GET", "/client/v4/accounts/{account}/access/certs"],
      ["POST", "/client/v4/accounts/{account}/access/keys/rotate"],
      ["GET", "/client/v4/accounts/{account}/access/logs"],
    ],
    notes: "Aligned with Cloudflare Zero Trust Access v2 + `/auth/access/launcher` App Launcher.",
  },
  {
    area: "Access & Edge APIs",
    command: "Cache Purge (`POST /zones/{zone}/purge_cache`) & Logpush (`.../logpush/jobs`)",
    e2e: true,
    required: [
      ["POST", "/client/v4/zones/{zone}/purge_cache"],
      ["GET", "/client/v4/accounts/{account}/logpush/jobs"],
      ["POST", "/client/v4/accounts/{account}/logpush/jobs"],
      ["PUT", "/client/v4/accounts/{account}/logpush/jobs/{id}"],
      ["DELETE", "/client/v4/accounts/{account}/logpush/jobs/{id}"],
    ],
    notes: "Plus Selvedge Edge Rules (`/selvedge/edge-rules`), Alert Webhooks & Rules, and `caches.default` / `caches.open()`.",
  },

  // ---- 12. AI Gateway (RFC 0014) ----
  {
    area: "AI Gateway",
    command: "AI Gateway CRUD, BYOK Provider Keys, Dynamic Routes, Guardrails, Logs, Analytics, Datasets & `env.AI` binding",
    e2e: true,
    required: [
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways"],
      ["POST", "/client/v4/accounts/{account}/ai-gateway/gateways"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}"],
      ["PUT", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}"],
      ["DELETE", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/provider-keys"],
      ["PUT", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/provider-keys"],
      ["DELETE", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/provider-keys/{key_id}"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/routes"],
      ["POST", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/routes"],
      ["PUT", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/routes/{name}"],
      ["DELETE", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/routes/{name}"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/logs"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/logs/{log_id}"],
      ["PATCH", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/logs/{log_id}"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/analytics"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/datasets"],
      ["POST", "/client/v4/accounts/{account}/ai-gateway/gateways/{id}/datasets"],
      ["GET", "/client/v4/accounts/{account}/ai-gateway/credits"],
    ],
    notes: "Cloudflare AI Gateway-compatible data plane (native, `/compat/*`, Universal fallback, WebSockets, `cf-aig-*`, `env.AI` / `env.AI.gateway(id)`) plus Platform Wholesale shared providers & prepaid credits.",
  },

  // ---- 13. Unsupported Cloudflare Products (Explicit Roadmap Gaps) ----
  {
    area: "Unsupported Products",
    command: "wrangler pages (project / deploy / deployment)",
    e2e: false,
    expectedStatus: "unsupported",
    required: [["GET", "/client/v4/accounts/{account}/pages/projects"]],
    notes: "Use Workers with Static Assets (`wrangler deploy` + `assets`) instead; Git-driven Pages builds are planned for Phase 3.",
  },
  {
    area: "Unsupported Products",
    command: "wrangler hyperdrive (create / list / update / delete)",
    e2e: false,
    expectedStatus: "unsupported",
    required: [["GET", "/client/v4/accounts/{account}/hyperdrive/configs"]],
    notes: "External database connection pooling proxy planned for Phase 3.",
  },
  {
    area: "Unsupported Products",
    command: "wrangler vectorize / pipelines / dispatch-namespace / mtls-certificate / secrets-store",
    e2e: false,
    expectedStatus: "unsupported",
    required: [
      ["GET", "/client/v4/accounts/{account}/vectorize/v2/indexes"],
      ["GET", "/client/v4/accounts/{account}/workers/dispatch/namespaces"],
      ["GET", "/client/v4/accounts/{account}/mtls_certificates"],
    ],
    notes: "Not implemented; uploads referencing Vectorize/Hyperdrive/Analytics Engine bindings are rejected cleanly.",
  },
];

function evaluateMatrix(extracted) {
  const results = [];
  const brokenClaims = [];

  for (const item of MATRIX) {
    let hit = 0;
    const missing = [];
    for (const [method, rawPath] of item.required) {
      const norm = normalizePath(rawPath);
      const entry = extracted.routes.get(norm);
      if (entry && entry.methods.has(method)) {
        hit++;
      } else {
        missing.push(`${method} ${rawPath}`);
      }
    }
    const total = item.required.length;
    const status = hit === total ? "supported" : hit > 0 ? "partial" : "unsupported";
    const expected = item.expectedStatus ?? "supported";
    if (expected === "supported" && status !== "supported") {
      brokenClaims.push({ command: item.command, missing });
    }
    results.push({
      ...item,
      hit,
      total,
      status,
      missing,
    });
  }
  return { results, brokenClaims };
}

function statusIcon(status) {
  if (status === "supported") return "Supported";
  if (status === "partial") return "Partial";
  return "Unsupported";
}

function buildMarkdown(extracted, wrangler, evaluation, { forCiSummary = false } = {}) {
  const { results } = evaluation;
  const totalEndpoints = results.reduce((s, r) => s + r.total, 0);
  const supportedEndpoints = results.reduce((s, r) => s + r.hit, 0);

  const coreResults = results.filter((r) => r.area !== "Unsupported Products" && r.expectedStatus !== "unsupported");
  const coreTotal = coreResults.reduce((s, r) => s + r.total, 0);
  const coreHit = coreResults.reduce((s, r) => s + r.hit, 0);
  const corePct = coreTotal ? ((coreHit / coreTotal) * 100).toFixed(1) : "0.0";

  const supportedCmds = results.filter((r) => r.status === "supported").length;
  const unsupportedCmds = results.filter((r) => r.status === "unsupported").length;

  // Group by area
  const areas = new Map();
  for (const r of results) {
    if (!areas.has(r.area)) areas.set(r.area, { hit: 0, total: 0, supported: 0, count: 0, e2e: false });
    const a = areas.get(r.area);
    a.hit += r.hit;
    a.total += r.total;
    a.count++;
    if (r.status === "supported") a.supported++;
    if (r.e2e) a.e2e = true;
  }

  const lines = [];
  if (forCiSummary) {
    lines.push("## Wrangler × Selvedge API Compatibility Report");
  } else {
    lines.push("<!-- AUTO-GENERATED by `node tools/wrangler-compat.mjs --write`. Do not edit by hand. -->");
    lines.push("# Wrangler & Cloudflare API Compatibility Report");
  }
  lines.push("");
  lines.push(
    "This report is generated automatically by [`tools/wrangler-compat.mjs`](../tools/wrangler-compat.mjs) from Selvedge's live Axum control-plane router (`crates/selvedge-server/src/api/*.rs`) and verified in CI on every push and pull request.",
  );
  lines.push("");

  // Summary KPIs
  lines.push("## Summary");
  lines.push("");
  lines.push("| Metric | Value |");
  lines.push("| --- | --- |");
  lines.push(`| Target Wrangler CLI | \`${wrangler.configuredSpec}\`${forCiSummary && wrangler.installedVersion ? ` (tested \`${wrangler.installedVersion}\`)` : ""} |`);
  lines.push(`| Core Wrangler Command Coverage | **${coreHit} / ${coreTotal} endpoints (${corePct}%)** |`);
  lines.push(`| Capability Matrix Groups | **${supportedCmds} supported**, ${unsupportedCmds} unsupported / roadmap |`);
  lines.push(`| Total Audited Control-Plane Routes | ${extracted.rawList.length} Axum route registrations (${supportedEndpoints}/${totalEndpoints} matrix endpoints matched) |`);
  if (forCiSummary && wrangler.cliDetectedCalls) {
    lines.push(
      `| Live Wrangler CLI Binary Scan | ${wrangler.cliDetectedCalls.fetchResultPaths} \`fetchResult\` path templates, ${wrangler.cliDetectedCalls.containersOpenApiOps} Containers OpenAPI ops inspected |`,
    );
  }
  lines.push("");

  // Required client env vars
  lines.push("## Required Wrangler Environment Variables");
  lines.push("");
  lines.push("```bash");
  lines.push("export CLOUDFLARE_API_BASE_URL=https://api.example.com/client/v4");
  lines.push("export CLOUDFLARE_API_TOKEN=<account-api-token>");
  lines.push("export CLOUDFLARE_ACCOUNT_ID=<account-id>");
  lines.push("# Only needed when deploying Containers:");
  lines.push("export CLOUDFLARE_CONTAINER_REGISTRY=registry.example.com");
  lines.push("```");
  lines.push("");

  // Area summary table
  lines.push("## Coverage by Product Area");
  lines.push("");
  lines.push("| Product Area | Endpoint Coverage | Status | E2E Tested |");
  lines.push("| --- | --- | --- | --- |");
  for (const [area, stats] of areas) {
    const pct = stats.total ? Math.round((stats.hit / stats.total) * 100) : 0;
    const st = stats.hit === stats.total ? "Supported" : stats.hit > 0 ? "Partial" : "Not Implemented";
    lines.push(`| **${area}** | ${stats.hit} / ${stats.total} (${pct}%) | ${st} | ${stats.e2e ? "Yes" : "—"} |`);
  }
  lines.push("");

  // Detailed Command Matrix
  lines.push("## Detailed Wrangler Command Matrix");
  lines.push("");
  lines.push("| Area | Wrangler Command / API | Endpoints | Status | E2E | Notes |");
  lines.push("| --- | --- | --- | --- | --- | --- |");
  for (const r of results) {
    lines.push(
      `| ${r.area} | ${r.command} | ${r.hit}/${r.total} | ${statusIcon(r.status)} | ${r.e2e ? "Yes" : "—"} | ${r.notes} |`,
    );
  }
  lines.push("");

  if (!forCiSummary) {
    lines.push("## Regenerating & Verifying Locally");
    lines.push("");
    lines.push("```bash");
    lines.push("# Regenerate docs/wrangler-compatibility.md");
    lines.push("node tools/wrangler-compat.mjs --write");
    lines.push("");
    lines.push("# Verify routes & report freshness (also enforced in CI)");
    lines.push("node tools/wrangler-compat.mjs --check");
    lines.push("```");
    lines.push("");
  }

  return lines.join("\n");
}

function main() {
  const args = process.argv.slice(2);
  const doWrite = args.includes("--write");
  const doCheck = args.includes("--check");
  const doGhSummary = args.includes("--github-summary");
  const mdIdx = args.indexOf("--md");
  const jsonIdx = args.indexOf("--json");
  const mdOut = mdIdx !== -1 ? args[mdIdx + 1] : null;
  const jsonOut = jsonIdx !== -1 ? args[jsonIdx + 1] : null;

  const extracted = extractSelvedgeRoutes();
  const wrangler = detectWranglerInfo();
  const evaluation = evaluateMatrix(extracted);

  const docMd = buildMarkdown(extracted, wrangler, evaluation, { forCiSummary: false });
  const ciMd = buildMarkdown(extracted, wrangler, evaluation, { forCiSummary: true });

  if (doWrite) {
    fs.writeFileSync(REPORT_DOC, docMd, "utf8");
    console.log(`wrote ${path.relative(ROOT, REPORT_DOC)}`);
  }

  if (mdOut) {
    fs.mkdirSync(path.dirname(path.resolve(mdOut)), { recursive: true });
    fs.writeFileSync(mdOut, ciMd, "utf8");
    console.log(`wrote ${mdOut}`);
  }

  if (jsonOut) {
    fs.mkdirSync(path.dirname(path.resolve(jsonOut)), { recursive: true });
    const payload = {
      wrangler,
      totalControlPlaneRoutes: extracted.rawList.length,
      summary: {
        supportedGroups: evaluation.results.filter((r) => r.status === "supported").length,
        partialGroups: evaluation.results.filter((r) => r.status === "partial").length,
        unsupportedGroups: evaluation.results.filter((r) => r.status === "unsupported").length,
      },
      matrix: evaluation.results.map(({ area, command, status, hit, total, e2e, missing, notes }) => ({
        area,
        command,
        status,
        hit,
        total,
        e2e,
        missing,
        notes,
      })),
    };
    fs.writeFileSync(jsonOut, JSON.stringify(payload, null, 2) + "\n", "utf8");
    console.log(`wrote ${jsonOut}`);
  }

  if (doGhSummary && process.env.GITHUB_STEP_SUMMARY) {
    fs.appendFileSync(process.env.GITHUB_STEP_SUMMARY, ciMd + "\n", "utf8");
    console.log("appended Wrangler compatibility report to GITHUB_STEP_SUMMARY");
  }

  if (evaluation.brokenClaims.length > 0) {
    console.error("ERROR: Wrangler compatibility matrix claims supported routes that are missing in Rust:");
    for (const b of evaluation.brokenClaims) {
      console.error(`  - ${b.command}: missing ${b.missing.join(", ")}`);
    }
    process.exit(1);
  }

  if (doCheck) {
    if (!fs.existsSync(REPORT_DOC)) {
      console.error(`ERROR: ${path.relative(ROOT, REPORT_DOC)} does not exist; run: node tools/wrangler-compat.mjs --write`);
      process.exit(1);
    }
    const existing = fs.readFileSync(REPORT_DOC, "utf8");
    if (existing !== docMd) {
      console.error(
        `ERROR: ${path.relative(ROOT, REPORT_DOC)} is out of date; run: node tools/wrangler-compat.mjs --write`,
      );
      process.exit(1);
    }
    console.log(
      `wrangler-compat OK: ${evaluation.results.filter((r) => r.status === "supported").length}/${evaluation.results.length} groups supported, report up to date.`,
    );
  } else if (!doWrite && !mdOut && !jsonOut) {
    process.stdout.write(ciMd);
  }
}

main();
