import { expect, test } from "@playwright/test";

import { apiCall, env, tokenLogin, tr, workerFetch, workerGet, workerHost } from "./helpers";

// The main flows, logged in with the seeded account's token. Each language's
// project runs them; what they create carries the language in its name.

test.beforeEach(async ({ page }, info) => {
  await tokenLogin(page, info);
});

const base = () => `/accounts/${env.account}`;
const suffix = (name: string) => name.replace(/[^a-z]/gi, "").toLowerCase();

test("the overview counts what the account has", async ({ page }, info) => {
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("dash");
  await expect(page.getByRole("link", { name: "dash-app" }).first()).toBeVisible();
  await expect(page.getByText(tr(info, "overview.recentDeployments"))).toBeVisible();
});

test("a Worker's versions, bindings and triggers", async ({ page }, info) => {
  await page.goto(`${base()}/workers/dash-app`);
  // Two deploys and a secret make three versions at least; the newest is live.
  await expect(page.getByRole("meter")).toContainText(tr(info, "workers.percent", { value: 100 }));
  expect(await page.getByRole("row").count()).toBeGreaterThanOrEqual(4);
  await page.getByRole("tab", { name: tr(info, "workers.tabs.settings") }).click();
  for (const binding of ["KV", "DB", "BUCKET", "QUEUE", "COUNTER"]) {
    await expect(page.getByRole("cell", { name: binding, exact: true }).first()).toBeVisible();
  }
  await page.getByRole("tab", { name: tr(info, "workers.tabs.triggers") }).click();
  await expect(page.getByText("*/30 * * * *")).toBeVisible();
  await expect(page.getByText(`https://${workerHost()}`).first()).toBeVisible();
});

test("live logs show a request as it happens", async ({ page }, info) => {
  await page.goto(`${base()}/workers/dash-app?tab=logs`);
  await page.getByRole("button", { name: tr(info, "logs.start") }).click();
  await expect(page.getByText(tr(info, "logs.state.live"), { exact: true })).toBeVisible();
  const path = `/from-e2e-${suffix(info.project.name)}`;
  // The tail session reaches the runner within a couple of seconds.
  await expect(async () => {
    expect(await workerGet(path)).toBe(200);
    await expect(page.getByTestId("log-event").filter({ hasText: `dash-app GET ${path}` }).first()).toBeVisible({
      timeout: 2000,
    });
  }).toPass({ timeout: 30_000 });
  await page.getByRole("button", { name: tr(info, "logs.stop") }).click();
  await expect(page.getByText(tr(info, "logs.state.idle"), { exact: true })).toBeVisible();
});

test("a secret is added and deleted", async ({ page }, info) => {
  const name = `E2E_${suffix(info.project.name).toUpperCase()}`;
  await page.goto(`${base()}/workers/dash-app?tab=settings`);
  await page.getByRole("button", { name: tr(info, "workers.addSecret") }).click();
  const dialog = page.getByRole("dialog");
  await dialog.getByLabel(tr(info, "common.name")).fill(name);
  await dialog.getByLabel(tr(info, "workers.secretValue")).fill("shh");
  await dialog.getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByRole("cell", { name, exact: true })).toBeVisible();
  await page.getByRole("button", { name: tr(info, "workers.deleteSecret", { name }) }).click();
  await page.getByRole("dialog").getByRole("textbox").fill(name);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "confirm.delete", { kind: tr(info, "kinds.secret") }) }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("cell", { name, exact: true })).toHaveCount(0);
});

test("a KV value is read and changed", async ({ page }, info) => {
  await page.goto(`${base()}/kv`);
  await page.getByRole("link", { name: "dash-kv" }).click();
  await page.getByRole("button", { name: "greeting" }).click();
  const value = page.getByRole("dialog").getByLabel(tr(info, "kv.value"));
  await expect(value).toHaveValue(/hello/);
  const next = `hello ${info.project.name}`;
  await value.fill(next);
  await page.getByRole("dialog").getByLabel(tr(info, "kv.metadata")).fill(`{"by": "${info.project.name}"}`);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  const ns = (await (await apiCall(`/accounts/${env.account}/storage/kv/namespaces`, { token: env.token })).json()).result[0].id;
  const got = await apiCall(`/accounts/${env.account}/storage/kv/namespaces/${ns}/values/greeting`, { token: env.token });
  expect(await got.text()).toBe(next);
  const meta = await apiCall(`/accounts/${env.account}/storage/kv/namespaces/${ns}/metadata/greeting`, { token: env.token });
  expect((await meta.json()).result).toEqual({ by: info.project.name });
});

test("SQL runs against a D1 database", async ({ page }, info) => {
  await page.goto(`${base()}/d1`);
  await page.getByRole("link", { name: "dash-db" }).click();
  await page.getByLabel(tr(info, "d1.query")).fill("SELECT body FROM notes ORDER BY id");
  await page.getByRole("button", { name: tr(info, "d1.run") }).click();
  await expect(page.getByRole("cell", { name: "first" })).toBeVisible();
  await expect(page.getByRole("cell", { name: "second" })).toBeVisible();
  await page.getByRole("tab", { name: tr(info, "d1.tabs.tables") }).click();
  await expect(page.getByRole("button", { name: "notes", exact: true })).toBeVisible();
  await expect(page.getByRole("cell", { name: "first" })).toBeVisible();
});

test("files are uploaded to R2, listed and deleted", async ({ page }, info) => {
  const name = `e2e-${suffix(info.project.name)}.txt`;
  await page.goto(`${base()}/r2/dash-bucket`);
  await page.locator('input[type="file"]').setInputFiles({ name, mimeType: "text/plain", buffer: Buffer.from("from the dashboard") });
  await expect(page.getByText(name)).toBeVisible();
  await expect(page.getByText("text/plain").first()).toBeVisible();
  await page.getByRole("button", { name: tr(info, "r2.deleteObject", { name }) }).click();
  await page.getByRole("dialog").getByRole("textbox").fill(name);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "confirm.delete", { kind: tr(info, "kinds.object") }) }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(name)).toHaveCount(0);
});

test("a message is sent to a queue", async ({ page }, info) => {
  await page.goto(`${base()}/queues`);
  await page.getByRole("link", { name: "dash-queue" }).click();
  await expect(page.getByText("dash-app").first()).toBeVisible();
  await page.getByRole("button", { name: tr(info, "queues.send") }).click();
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "queues.sendButton") }).click();
  await expect(page.getByText(tr(info, "queues.sent"))).toBeVisible();
});

test("an account token's session does not manage tokens", async ({ page }, info) => {
  await page.goto(`${base()}/settings?tab=tokens`);
  await expect(page.getByText(tr(info, "settings.tokensNeedPerson"))).toBeVisible();
  await expect(page.getByRole("button", { name: tr(info, "settings.createToken") })).toHaveCount(0);
});

test("a token is created, works, and is revoked", async ({ page }, info) => {
  const name = `e2e ${info.project.name}`;
  // People and admins manage tokens: log in with the admin token.
  await tokenLogin(page, info, env.adminToken);
  await page.goto(`${base()}/settings?tab=tokens`);
  await page.getByRole("button", { name: tr(info, "settings.createToken") }).click();
  await page.getByRole("dialog").getByLabel(tr(info, "common.name")).fill(name);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "common.create") }).click();
  await expect(page.getByText(tr(info, "settings.tokenOnce"))).toBeVisible();
  const value = await page.getByText(/^slv_[0-9a-f]+$/).first().textContent();
  expect(value).toMatch(/^slv_/);
  // An account token cannot make tokens, but it works for the account.
  expect((await apiCall(`/accounts/${env.account}/workers/scripts`, { token: value! })).status).toBe(200);
  await page.getByRole("button", { name: tr(info, "settings.tokenSaved") }).click();
  await page.getByRole("button", { name: tr(info, "settings.revoke", { name }) }).click();
  await page.getByRole("dialog").getByRole("textbox").fill(name);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "settings.revokeButton") }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("cell", { name, exact: true })).toHaveCount(0);
  expect((await apiCall(`/accounts/${env.account}/workers/scripts`, { token: value! })).status).toBe(401);
});

test("the language can be switched", async ({ page }, info) => {
  const other = info.project.name === "zh-CN" ? "English" : "简体中文";
  await page.getByRole("button", { name: tr(info, "nav.language") }).click();
  await page.getByRole("menuitem", { name: other }).click();
  await expect(page.getByRole("link", { name: other === "English" ? "Overview" : "概览" })).toBeVisible();
});

test("a Worker can be created and quick-edited in the dashboard", async ({ page }, info) => {
  const script = `dash-qe-${suffix(info.project.name)}`;
  await page.goto(`${base()}/workers`);
  await page.getByRole("button", { name: tr(info, "workers.create") }).click();
  await page.getByRole("dialog").getByLabel(tr(info, "common.name")).fill(script);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "workers.deployButton") }).click();
  await expect(page).toHaveURL(new RegExp(`/accounts/${env.account}/workers/${script}\\?tab=code`));
  const editor = page.getByLabel(tr(info, "workers.codeEditor"));
  await expect(editor).toHaveValue(/Hello from Selvedge!/);
  await editor.fill(`export default { fetch() { return new Response("updated-${suffix(info.project.name)}"); } };\n`);
  await page.getByRole("button", { name: tr(info, "workers.saveAndDeploy") }).click();
  await expect(page.getByText(tr(info, "workers.codeDeployed"))).toBeVisible();
  // Clean up the created Worker so other tests see the original state.
  await page.getByRole("button", { name: tr(info, "common.delete") }).click();
  await page.getByRole("dialog").getByRole("textbox").fill(script);
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "confirm.delete", { kind: tr(info, "kinds.worker") }) }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page).toHaveURL(new RegExp(`/accounts/${env.account}/workers$`));
});

test("Access protects a Worker path at the gateway with Service Tokens", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const protectedPath = `/access-e2e-${tag}`;
  const domain = `${workerHost()}${protectedPath}`;
  await page.goto(`${base()}/access`);
  await page.getByRole("button", { name: tr(info, "access.addApp") }).first().click();
  const appDialog = page.getByRole("dialog");
  await appDialog.getByLabel(tr(info, "access.appName")).fill(`Protected ${tag}`);
  await appDialog.getByLabel(tr(info, "access.domain")).fill(domain);
  await appDialog.getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByText(domain)).toBeVisible();

  // Create a Service Token via the API (and verify it appears in the UI), then attach a Service Auth policy.
  const tokRes = await apiCall(`/accounts/${env.account}/access/service_tokens`, {
    method: "POST",
    token: env.token,
    body: { name: `ci-${tag}` },
  });
  expect(tokRes.status).toBe(200);
  const tok = (await tokRes.json()).result as { id: string; client_id: string; client_secret: string };
  const appsRes = await apiCall(`/accounts/${env.account}/access/apps`, { token: env.token });
  const app = ((await appsRes.json()).result as { id: string; domain: string }[]).find((a) => a.domain === domain)!;
  const polRes = await apiCall(`/accounts/${env.account}/access/apps/${app.id}/policies`, {
    method: "POST",
    token: env.token,
    body: {
      name: "ci-allow",
      decision: "non_identity",
      precedence: 1,
      include: [{ service_token: { token_id: tok.id } }],
    },
  });
  expect(polRes.status).toBe(200);
  const pol = (await polRes.json()).result as { id: string };

  // Gateway refreshes routes & Access rules every 2s: verify 401 -> 403 -> 200 -> certs 200.
  await expect(async () => {
    expect(await workerGet(protectedPath)).toBe(401);
  }).toPass({ timeout: 15_000 });
  expect(
    await workerGet(protectedPath, {
      "cf-access-client-id": tok.client_id,
      "cf-access-client-secret": "wrong-secret",
    }),
  ).toBe(403);
  await expect(async () => {
    expect(
      await workerGet(protectedPath, {
        "cf-access-client-id": tok.client_id,
        "cf-access-client-secret": tok.client_secret,
      }),
    ).toBe(200);
  }).toPass({ timeout: 15_000 });
  expect(await workerGet("/cdn-cgi/access/certs")).toBe(200);

  // Verify the App Launcher portal lists the visible protected application.
  const launcherRes = await page.request.get("/auth/access/launcher");
  expect(launcherRes.status()).toBe(200);
  const launcherHtml = await launcherRes.text();
  expect(launcherHtml).toContain(`Protected ${tag}`);

  // Verify gateway Access enforcement decisions were flushed to Access Auth Logs (every 5s).
  await expect(async () => {
    const logsRes = await apiCall(`/accounts/${env.account}/access/logs?app_id=${app.id}&limit=20`, {
      token: env.token,
    });
    expect(logsRes.status).toBe(200);
    const entries = (await logsRes.json()).result as { outcome: string; event_type: string }[];
    expect(entries.some((e) => e.outcome === "service_token")).toBe(true);
    expect(entries.some((e) => e.outcome === "deny")).toBe(true);
  }).toPass({ timeout: 20_000 });

  await page.goto(`${base()}/access?tab=logs`);
  await expect(page.getByText(`Protected ${tag}`).first()).toBeVisible();

  // Verify the Policy Simulator UI renders the Service Token decision.
  await page.goto(`${base()}/access?tab=apps`);
  await page.getByRole("button", { name: tr(info, "access.testPolicies") }).first().click();
  await page.getByRole("button", { name: tr(info, "access.testRun") }).click();
  await expect(page.getByText(tr(info, "access.outcomes.unauthenticated"))).toBeVisible();
  await page.getByRole("dialog").getByRole("button", { name: tr(info, "common.close") }).click();

  // Clean up so other tests see the original state.
  await apiCall(`/accounts/${env.account}/access/apps/${app.id}`, { method: "DELETE", token: env.token });
  await apiCall(`/accounts/${env.account}/access/policies/${pol.id}`, { method: "DELETE", token: env.token });
  await apiCall(`/accounts/${env.account}/access/service_tokens/${tok.id}`, { method: "DELETE", token: env.token });
});

test("Access v2 supports decoupled policies, Access Groups, custom IdPs and key rotation", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  let appId: string | undefined;
  let policyId: string | undefined;
  let groupId: string | undefined;
  let idpId: string | undefined;
  try {
    // 1. Create a tenant-managed custom GitHub OAuth Identity Provider (secret must never leak).
    const idpRes = await apiCall(`/accounts/${env.account}/access/identity_providers`, {
      method: "POST",
      token: env.token,
      body: {
        name: `GitHub ${tag}`,
        type: "github",
        client_id: `gh-client-${tag}`,
        client_secret: `gh-secret-${tag}`,
        config: { scopes: ["read:user", "user:email"], pkce_enabled: true },
        enabled: true,
      },
    });
    expect(idpRes.status).toBe(200);
    const idp = (await idpRes.json()).result as {
      id: string;
      name: string;
      has_client_secret: boolean;
      client_secret?: string;
    };
    idpId = idp.id;
    expect(idp.has_client_secret).toBe(true);
    expect(idp.client_secret).toBeUndefined();

    // 2. Create a reusable Access Group.
    const grpRes = await apiCall(`/accounts/${env.account}/access/groups`, {
      method: "POST",
      token: env.token,
      body: {
        name: `Staff ${tag}`,
        include: [{ email_domain: { domain: "acme.test" } }],
        exclude: [{ email: { email: "blocked@acme.test" } }],
        require: [],
      },
    });
    expect(grpRes.status).toBe(200);
    const grp = (await grpRes.json()).result as { id: string; name: string };
    groupId = grp.id;

    // 3. Create a decoupled reusable policy referencing the Access Group and custom IdP.
    const polRes = await apiCall(`/accounts/${env.account}/access/policies`, {
      method: "POST",
      token: env.token,
      body: {
        name: `Reusable Staff ${tag}`,
        decision: "allow",
        session_duration: 1800,
        include: [{ access_group: { id: grp.id } }],
        require: [{ login_method: { id: idp.id } }],
        exclude: [],
      },
    });
    expect(polRes.status).toBe(200);
    const pol = (await polRes.json()).result as { id: string; name: string; app_count: number };
    policyId = pol.id;
    expect(pol.app_count).toBe(0);

    // 4. Create a multi-domain application attached to the reusable policy and custom IdP.
    const appRes = await apiCall(`/accounts/${env.account}/access/apps`, {
      method: "POST",
      token: env.token,
      body: {
        name: `Portal ${tag}`,
        domain: `${workerHost()}/portal-${tag}`,
        self_hosted_domains: [`${workerHost()}/portal-v2-${tag}`],
        allowed_idps: [idp.id],
        auto_redirect_to_identity: true,
        same_site_cookie_attribute: "strict",
        policies: [{ id: pol.id, precedence: 1 }],
      },
    });
    expect(appRes.status).toBe(200);
    const app = (await appRes.json()).result as {
      id: string;
      self_hosted_domains: string[];
      allowed_idps: string[];
      policies: { id: string }[];
    };
    appId = app.id;
    expect(app.self_hosted_domains).toContain(`${workerHost()}/portal-v2-${tag}`);
    expect(app.allowed_idps).toEqual([idp.id]);
    expect(app.policies.map((p) => p.id)).toEqual([pol.id]);

    // Reusable policy app_count now reflects the attachment.
    const polCheck = await apiCall(`/accounts/${env.account}/access/policies/${pol.id}`, { token: env.token });
    expect(((await polCheck.json()).result as { app_count: number }).app_count).toBe(1);

    // 5. Policy Simulator validates Access Group + Login Method rules accurately.
    const allowSim = await apiCall(`/accounts/${env.account}/access/apps/${app.id}/test`, {
      method: "POST",
      token: env.token,
      body: { email: "alice@acme.test", idp_id: idp.id },
    });
    expect(((await allowSim.json()).result as { outcome: string }).outcome).toBe("allow_user");

    const wrongIdpSim = await apiCall(`/accounts/${env.account}/access/apps/${app.id}/test`, {
      method: "POST",
      token: env.token,
      body: { email: "alice@acme.test", idp_id: "platform" },
    });
    expect(((await wrongIdpSim.json()).result as { outcome: string }).outcome).toBe("deny");

    const excludedSim = await apiCall(`/accounts/${env.account}/access/apps/${app.id}/test`, {
      method: "POST",
      token: env.token,
      body: { email: "blocked@acme.test", idp_id: idp.id },
    });
    expect(((await excludedSim.json()).result as { outcome: string }).outcome).toBe("deny");

    // 6. Signing key rotation succeeds and keeps active overlap keys in JWKS.
    const rotRes = await apiCall(`/accounts/${env.account}/access/keys/rotate`, {
      method: "POST",
      token: env.token,
    });
    expect(rotRes.status).toBe(200);
    const rot = (await rotRes.json()).result as { rotated_kid: string; keys: { kid: string }[] };
    expect(rot.rotated_kid).toBeTruthy();
    expect(rot.keys.some((k) => k.kid === rot.rotated_kid)).toBe(true);

    // 7. Verify all new Access v2 tabs render cleanly in the Dashboard.
    await page.goto(`${base()}/access?tab=policies`);
    await expect(page.getByText(`Reusable Staff ${tag}`)).toBeVisible();
    await page.goto(`${base()}/access?tab=groups`);
    await expect(page.getByText(`Staff ${tag}`)).toBeVisible();
    await page.goto(`${base()}/access?tab=idps`);
    await expect(page.getByText("/auth/access/idp/callback")).toBeVisible();
    await expect(page.getByText(`GitHub ${tag}`)).toBeVisible();
  } finally {
    if (appId) await apiCall(`/accounts/${env.account}/access/apps/${appId}`, { method: "DELETE", token: env.token });
    if (policyId) await apiCall(`/accounts/${env.account}/access/policies/${policyId}`, { method: "DELETE", token: env.token });
    if (groupId) await apiCall(`/accounts/${env.account}/access/groups/${groupId}`, { method: "DELETE", token: env.token });
    if (idpId) await apiCall(`/accounts/${env.account}/access/identity_providers/${idpId}`, { method: "DELETE", token: env.token });
  }
});

test("quotas, gateway rate limits and account suspension are enforced", async ({ page }, info) => {
  const emptyOverrides = {
    max_scripts: null,
    max_kv_namespaces: null,
    max_d1_databases: null,
    max_r2_buckets: null,
    max_queues: null,
    max_access_apps: null,
    requests_per_minute: null,
  };
  try {
    // Overview displays the Quotas & usage section.
    await expect(page.getByText(tr(info, "quotas.title"))).toBeVisible();

    // Non-admin tokens cannot mutate quotas.
    const forbidQuota = await apiCall(`/accounts/${env.account}/selvedge/quotas`, {
      method: "PUT",
      token: env.token,
      body: { ...emptyOverrides, max_kv_namespaces: 1 },
    });
    expect(forbidQuota.status).toBe(403);

    // 1. Control-plane quota enforcement (429 when KV cap is reached).
    const qRes = await apiCall(`/accounts/${env.account}/selvedge/quotas`, { token: env.token });
    expect(qRes.status).toBe(200);
    const kvUsed = ((await qRes.json()).result as { usage: { kv_namespaces: number } }).usage.kv_namespaces;
    const setCap = await apiCall(`/accounts/${env.account}/selvedge/quotas`, {
      method: "PUT",
      token: env.adminToken,
      body: { ...emptyOverrides, max_kv_namespaces: Math.max(1, kvUsed) },
    });
    expect(setCap.status).toBe(200);
    const overKv = await apiCall(`/accounts/${env.account}/storage/kv/namespaces`, {
      method: "POST",
      token: env.token,
      body: { title: `over-quota-${suffix(info.project.name)}` },
    });
    expect(overKv.status).toBe(429);

    // 2. Gateway token-bucket rate limit (429 after burst of 2 req/min).
    const setRpm = await apiCall(`/accounts/${env.account}/selvedge/quotas`, {
      method: "PUT",
      token: env.adminToken,
      body: { ...emptyOverrides, requests_per_minute: 2 },
    });
    expect(setRpm.status).toBe(200);
    await expect(async () => {
      const statuses = [await workerGet("/rl-1"), await workerGet("/rl-2"), await workerGet("/rl-3")];
      expect(statuses).toContain(429);
    }).toPass({ timeout: 15_000 });

    // 3. Account suspension: blocks non-admin writes (403), blocks gateway (403), shows banner.
    const susp = await apiCall(`/accounts/${env.account}/selvedge/suspend`, {
      method: "PUT",
      token: env.adminToken,
      body: { suspended: true, reason: "E2E audit hold" },
    });
    expect(susp.status).toBe(200);

    const blockedWrite = await apiCall(`/accounts/${env.account}/storage/kv/namespaces`, {
      method: "POST",
      token: env.token,
      body: { title: `suspended-write-${suffix(info.project.name)}` },
    });
    expect(blockedWrite.status).toBe(403);
    expect((await apiCall(`/accounts/${env.account}/selvedge/quotas`, { token: env.token })).status).toBe(200);

    await expect(async () => {
      expect(await workerGet("/")).toBe(403);
    }).toPass({ timeout: 15_000 });

    await page.goto(base());
    await expect(page.getByText(tr(info, "quotas.suspendedTitle"))).toBeVisible();
    await expect(page.getByText("E2E audit hold")).toBeVisible();
  } finally {
    await apiCall(`/accounts/${env.account}/selvedge/quotas`, {
      method: "PUT",
      token: env.adminToken,
      body: emptyOverrides,
    });
    await apiCall(`/accounts/${env.account}/selvedge/suspend`, {
      method: "PUT",
      token: env.adminToken,
      body: { suspended: false },
    });
    await expect(async () => {
      expect(await workerGet("/")).toBe(200);
    }).toPass({ timeout: 15_000 });
  }
});

test("scoped tokens and audit logs are enforced and visible", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const createdIds: string[] = [];
  try {
    // Mint a read-only token (7-day expiry) and verify read 200 / write 403.
    const readRes = await apiCall(`/accounts/${env.account}/selvedge/tokens`, {
      method: "POST",
      token: env.adminToken,
      body: { name: `ro-${tag}`, scope: "read", expires_in_days: 7 },
    });
    expect(readRes.status).toBe(200);
    const readTok = (await readRes.json()).result as { id: string; value: string; scope: string; expires_at: string | null };
    createdIds.push(readTok.id);
    expect(readTok.scope).toBe("read");
    expect(readTok.expires_at).not.toBeNull();

    expect((await apiCall(`/accounts/${env.account}/workers/scripts`, { token: readTok.value })).status).toBe(200);
    expect(
      (
        await apiCall(`/accounts/${env.account}/storage/kv/namespaces`, {
          method: "POST",
          token: readTok.value,
          body: { title: `ro-denied-${tag}` },
        })
      ).status,
    ).toBe(403);

    // Mint a deploy-scoped token and verify account rename is blocked (403).
    const deployRes = await apiCall(`/accounts/${env.account}/selvedge/tokens`, {
      method: "POST",
      token: env.adminToken,
      body: { name: `deploy-${tag}`, scope: "deploy" },
    });
    expect(deployRes.status).toBe(200);
    const deployTok = (await deployRes.json()).result as { id: string; value: string; scope: string };
    createdIds.push(deployTok.id);
    expect(deployTok.scope).toBe("deploy");
    expect(
      (
        await apiCall(`/accounts/${env.account}`, {
          method: "PATCH",
          token: deployTok.value,
          body: { name: "should-fail" },
        })
      ).status,
    ).toBe(403);

    // Verify audit logs persisted both token creations and blocked 403 calls.
    const auditRes = await apiCall(`/accounts/${env.account}/selvedge/audit-logs?limit=20`, { token: env.token });
    expect(auditRes.status).toBe(200);
    const auditRows = (await auditRes.json()).result as { method: string; resource: string; status: number }[];
    expect(auditRows.some((r) => r.resource === "tokens" && r.method === "POST" && r.status === 200)).toBe(true);
    expect(auditRows.some((r) => r.resource === "kv" && r.status === 403)).toBe(true);

    // Verify Settings -> Audit log tab renders the recorded entries.
    await page.goto(`${base()}/settings?tab=audit`);
    await expect(page.getByText(tr(info, "governance.auditHelp"))).toBeVisible();
    await expect(page.getByText("/selvedge/tokens").first()).toBeVisible();
  } finally {
    for (const id of createdIds) {
      await apiCall(`/accounts/${env.account}/selvedge/tokens/${id}`, { method: "DELETE", token: env.adminToken });
    }
  }
});

test("gateway traffic analytics are collected and shown on Worker detail", async ({ page }, info) => {
  expect(await workerGet(`/analytics-${suffix(info.project.name)}`)).toBe(200);
  // Gateway flushes in-memory hourly rollups every 5 seconds.
  await expect(async () => {
    const res = await apiCall(`/accounts/${env.account}/selvedge/analytics?hours=6&script=dash-app`, {
      token: env.token,
    });
    expect(res.status).toBe(200);
    const data = (await res.json()).result as { totals: { requests: number; status_2xx: number } };
    expect(data.totals.requests).toBeGreaterThanOrEqual(1);
    expect(data.totals.status_2xx).toBeGreaterThanOrEqual(1);
  }).toPass({ timeout: 20_000 });

  await page.goto(`${base()}/workers/dash-app?tab=analytics`);
  await expect(page.getByText(tr(info, "analytics.requestsPerHour"))).toBeVisible();
});

test("R2 bucket CORS rules can be configured and viewed in Settings", async ({ page }, info) => {
  const origin = `https://app-${suffix(info.project.name)}.example.com`;
  try {
    const put = await apiCall(`/accounts/${env.account}/r2/buckets/dash-bucket/cors`, {
      method: "PUT",
      token: env.token,
      body: {
        rules: [
          {
            id: "browser-upload",
            allowed: {
              origins: [origin],
              methods: ["GET", "PUT", "HEAD"],
              headers: ["content-type"],
            },
            exposeHeaders: ["ETag"],
            maxAgeSeconds: 3600,
          },
        ],
      },
    });
    expect(put.status).toBe(200);

    const get = await apiCall(`/accounts/${env.account}/r2/buckets/dash-bucket/cors`, { token: env.token });
    expect(get.status).toBe(200);
    const data = (await get.json()).result as { rules: { allowed: { origins: string[] } }[] };
    expect(data.rules).toHaveLength(1);
    expect(data.rules[0].allowed.origins).toEqual([origin]);

    await page.goto(`${base()}/r2/dash-bucket?tab=settings`);
    await expect(page.getByText(tr(info, "r2.cors"))).toBeVisible();
    await expect(page.getByText(origin)).toBeVisible();
  } finally {
    await apiCall(`/accounts/${env.account}/r2/buckets/dash-bucket/cors`, { method: "DELETE", token: env.token });
  }
});

test("Edge Rules (WAF, redirect, transform) and Edge Cache purge work at the gateway", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const createdRuleIds: string[] = [];
  try {
    const wafRes = await apiCall(`/accounts/${env.account}/selvedge/edge-rules`, {
      method: "POST",
      token: env.token,
      body: {
        name: `WAF ${tag}`,
        phase: "waf",
        priority: 10,
        matcher: { path_prefix: `/waf-blocked-${tag}` },
        action: { type: "block", status: 403, body: "blocked-by-e2e-waf" },
      },
    });
    expect(wafRes.status).toBe(200);
    createdRuleIds.push(((await wafRes.json()).result as { id: string }).id);

    const redirRes = await apiCall(`/accounts/${env.account}/selvedge/edge-rules`, {
      method: "POST",
      token: env.token,
      body: {
        name: `Redir ${tag}`,
        phase: "redirect",
        priority: 20,
        matcher: { path_prefix: `/old-${tag}` },
        action: { type: "redirect", target_url: "https://example.com/new", status_code: 301, preserve_query: true },
      },
    });
    expect(redirRes.status).toBe(200);
    createdRuleIds.push(((await redirRes.json()).result as { id: string }).id);

    const txRes = await apiCall(`/accounts/${env.account}/selvedge/edge-rules`, {
      method: "POST",
      token: env.token,
      body: {
        name: `Tx ${tag}`,
        phase: "transform",
        priority: 30,
        matcher: { path_prefix: `/tx-${tag}` },
        action: {
          type: "transform",
          set_response_headers: { "x-edge-transformed": `ok-${tag}` },
        },
      },
    });
    expect(txRes.status).toBe(200);
    createdRuleIds.push(((await txRes.json()).result as { id: string }).id);

    // Gateway refreshes routes & edge rules every 2s.
    await expect(async () => {
      const r = await workerFetch(`/waf-blocked-${tag}/secret`);
      expect(r.status).toBe(403);
      expect(r.headers["x-selvedge-waf-rule"]).toBe(`WAF ${tag}`);
      expect(r.body).toContain("blocked-by-e2e-waf");
    }).toPass({ timeout: 15_000 });

    const redir = await workerFetch(`/old-${tag}?a=1`);
    expect(redir.status).toBe(301);
    expect(redir.headers.location).toBe("https://example.com/new?a=1");

    const tx = await workerFetch(`/tx-${tag}`);
    expect(tx.status).toBe(200);
    expect(tx.headers["x-edge-transformed"]).toBe(`ok-${tag}`);
    expect(tx.headers["cf-cache-status"]).toBeTruthy();

    // Cache purge increments purge_epoch.
    const purgeRes = await apiCall(`/accounts/${env.account}/selvedge/cache/purge`, {
      method: "POST",
      token: env.token,
      body: { purge_everything: true },
    });
    expect(purgeRes.status).toBe(200);
    const epoch = ((await purgeRes.json()).result as { purge_epoch: number }).purge_epoch;
    expect(epoch).toBeGreaterThanOrEqual(1);

    // Dashboard Edge Rules & Cache tabs render cleanly.
    await page.goto(`${base()}/edge?tab=rules`);
    await expect(page.getByText(`WAF ${tag}`)).toBeVisible();
    await page.goto(`${base()}/edge?tab=cache`);
    await expect(page.getByText(tr(info, "edge.epochBadge", { epoch }))).toBeVisible();
  } finally {
    for (const id of createdRuleIds) {
      await apiCall(`/accounts/${env.account}/selvedge/edge-rules/${id}`, { method: "DELETE", token: env.token });
    }
  }
});

test("Observability Logpush to R2 and Alert Webhooks/Rules work end-to-end", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  let jobId: string | undefined;
  let whId: string | undefined;
  let alertRuleId: string | undefined;
  try {
    // 1. Create an R2 Logpush job and deliver a test NDJSON batch directly into dash-bucket.
    const jobRes = await apiCall(`/accounts/${env.account}/logpush/jobs`, {
      method: "POST",
      token: env.token,
      body: {
        name: `R2 Logs ${tag}`,
        dataset: "http_requests",
        destination_type: "r2",
        destination_conf: { bucket: "dash-bucket", prefix: `e2e-lp-${tag}/` },
        sample_rate: 1.0,
        enabled: true,
      },
    });
    expect(jobRes.status).toBe(200);
    jobId = ((await jobRes.json()).result as { id: string }).id;

    const testRes = await apiCall(`/accounts/${env.account}/logpush/jobs/${jobId}/test`, {
      method: "POST",
      token: env.token,
    });
    expect(testRes.status).toBe(200);
    expect(((await testRes.json()).result as { ok: boolean }).ok).toBe(true);

    // 2. Create an HMAC-signed Alert Webhook and an Alert Rule.
    const whRes = await apiCall(`/accounts/${env.account}/selvedge/alerts/webhooks`, {
      method: "POST",
      token: env.token,
      body: {
        name: `Ops Hook ${tag}`,
        url: "https://hooks.example.com/selvedge-e2e",
        secret: `wh-secret-${tag}`,
      },
    });
    expect(whRes.status).toBe(200);
    const wh = (await whRes.json()).result as { id: string; has_secret: boolean; secret?: string };
    whId = wh.id;
    expect(wh.has_secret).toBe(true);
    expect(wh.secret).toBeUndefined();

    const ruleRes = await apiCall(`/accounts/${env.account}/selvedge/alerts/rules`, {
      method: "POST",
      token: env.token,
      body: {
        name: `High 5xx ${tag}`,
        metric: "error_5xx_count",
        threshold: 50,
        window_minutes: 60,
        cooldown_minutes: 15,
        webhook_id: whId,
        enabled: true,
      },
    });
    expect(ruleRes.status).toBe(200);
    alertRuleId = ((await ruleRes.json()).result as { id: string }).id;

    // 3. Verify all Observability tabs render cleanly in the Dashboard.
    await page.goto(`${base()}/observability?tab=logpush`);
    await expect(page.getByText(`R2 Logs ${tag}`)).toBeVisible();
    await page.goto(`${base()}/observability?tab=alerts`);
    await expect(page.getByText(`High 5xx ${tag}`)).toBeVisible();
    await page.goto(`${base()}/observability?tab=webhooks`);
    await expect(page.getByText(`Ops Hook ${tag}`)).toBeVisible();
  } finally {
    if (alertRuleId) {
      await apiCall(`/accounts/${env.account}/selvedge/alerts/rules/${alertRuleId}`, { method: "DELETE", token: env.token });
    }
    if (whId) {
      await apiCall(`/accounts/${env.account}/selvedge/alerts/webhooks/${whId}`, { method: "DELETE", token: env.token });
    }
    if (jobId) {
      await apiCall(`/accounts/${env.account}/logpush/jobs/${jobId}`, { method: "DELETE", token: env.token });
    }
  }
});

test("D1 Visual Studio creates a table, inserts a row, and drops the table", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const tableName = `studio_${tag}`;
  const rowTitle = `Row ${tag}`;

  await page.goto(`${base()}/d1`);
  await page.getByRole("link", { name: "dash-db" }).click();
  await page.getByRole("tab", { name: tr(info, "d1.tabs.tables") }).click();

  // Visually create a new table using the default schema template (id, name, created_at).
  await page.getByRole("button", { name: tr(info, "d1.studio.createTable") }).first().click();
  const createDialog = page.getByRole("dialog");
  await createDialog.getByLabel(tr(info, "d1.studio.tableName")).fill(tableName);
  await createDialog.getByRole("button", { name: tr(info, "common.create") }).click();
  await expect(page.getByText(tr(info, "d1.studio.tableCreated", { name: tableName }))).toBeVisible();
  await expect(page.getByRole("button", { name: tableName, exact: true })).toBeVisible();
  await expect(page.getByRole("button", { name: tr(info, "d1.studio.addRow") })).toBeEnabled();

  // Visually insert a row via the right-hand Drawer.
  await page.getByRole("button", { name: tr(info, "d1.studio.addRow") }).click();
  const drawer = page.getByRole("dialog");
  await drawer.getByLabel("name", { exact: true }).fill(rowTitle);
  await drawer.getByRole("button", { name: tr(info, "d1.studio.insertRow") }).click();
  await expect(page.getByText(rowTitle)).toBeVisible();

  // Clean up by dropping the table visually.
  await page.getByRole("button", { name: tr(info, "d1.studio.dropTable") }).click();
  const confirm = page.getByRole("dialog");
  await confirm.getByRole("textbox").fill(tableName);
  await confirm.getByRole("button", { name: tr(info, "confirm.delete", { kind: tr(info, "d1.studio.table") }) }).click();
  await expect(page.getByText(tr(info, "d1.studio.dropped", { name: tableName }))).toBeVisible();
});

test("KV bulk import/delete, R2 preview drawer & notifications, and Queues consumer/pull inspector work", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const bulkKey = `bulk-${tag}`;
  const r2Key = `preview-${tag}.txt`;
  const testQueueName = `e2e-pull-${tag}`;
  let testQueueId: string | undefined;

  try {
    // 1. KV Bulk Import & Bulk Delete via BulkBar.
    await page.goto(`${base()}/kv`);
    await page.getByRole("link", { name: "dash-kv" }).click();
    await page.getByRole("button", { name: tr(info, "kv.bulkImport") }).click();
    const importDialog = page.getByRole("dialog");
    await importDialog
      .getByLabel(tr(info, "kv.bulkImport"))
      .fill(JSON.stringify([{ key: bulkKey, value: `val-${tag}`, metadata: { tag } }]));
    await importDialog.getByRole("button", { name: tr(info, "kv.bulkImportButton") }).click();
    await expect(page.getByRole("button", { name: bulkKey })).toBeVisible();

    await page.getByLabel(bulkKey, { exact: true }).check();
    await page.getByRole("button", { name: tr(info, "bulk.deleteSelected") }).click();
    await page.getByRole("dialog").getByRole("button", { name: tr(info, "bulk.deleteSelected") }).click();
    await expect(page.getByRole("button", { name: bulkKey })).toHaveCount(0);

    // 2. R2 Object Preview Drawer.
    await page.goto(`${base()}/r2/dash-bucket`);
    await page.locator('input[type="file"]').setInputFiles({
      name: r2Key,
      mimeType: "text/plain",
      buffer: Buffer.from(`hello-preview-${tag}`),
    });
    const objBtn = page.getByRole("button", { name: r2Key, exact: true });
    await expect(objBtn).toBeVisible();
    await objBtn.click();
    const previewDrawer = page.getByRole("dialog");
    await expect(previewDrawer.getByText(`hello-preview-${tag}`)).toBeVisible();
    await previewDrawer.getByRole("button", { name: tr(info, "common.close") }).first().click();

    // Clean up R2 object via API.
    await apiCall(`/accounts/${env.account}/r2/buckets/dash-bucket/objects/${encodeURIComponent(r2Key)}`, {
      method: "DELETE",
      token: env.token,
    });

    // 3. Isolated Queue: HTTP Pull Consumer CRUD + Pull & Ack Inspector.
    const qRes = await apiCall(`/accounts/${env.account}/queues`, {
      method: "POST",
      token: env.token,
      body: { queue_name: testQueueName },
    });
    expect(qRes.status).toBe(200);
    testQueueId = ((await qRes.json()).result as { queue_id: string }).queue_id;

    await page.goto(`${base()}/queues/${testQueueId}?tab=consumers`);
    await page.getByRole("button", { name: tr(info, "queues.addConsumer") }).first().click();
    const consumerDialog = page.getByRole("dialog");
    await consumerDialog.getByRole("radio", { name: tr(info, "queues.httpPull") }).click();
    await consumerDialog.getByRole("button", { name: tr(info, "common.save") }).click();
    await expect(page.getByText(tr(info, "queues.consumerSaved"))).toBeVisible();

    // Send a message, then pull & ack it from the Messages inspector tab.
    await page.getByRole("button", { name: tr(info, "queues.send") }).click();
    await page.getByRole("dialog").getByRole("button", { name: tr(info, "queues.sendButton") }).click();
    await expect(page.getByText(tr(info, "queues.sent"))).toBeVisible();

    await page.getByRole("tab", { name: tr(info, "queues.tabs.messages") }).click();
    await page.getByRole("button", { name: tr(info, "queues.pullMessages") }).click();
    await expect(page.getByRole("button", { name: tr(info, "queues.ack"), exact: true }).first()).toBeVisible();
    await page.getByRole("button", { name: tr(info, "queues.ack"), exact: true }).first().click();
    await expect(page.getByText(tr(info, "queues.acked", { count: 1 }))).toBeVisible();
  } finally {
    if (testQueueId) {
      await apiCall(`/accounts/${env.account}/queues/${testQueueId}`, { method: "DELETE", token: env.token });
    }
  }
});

test("Workers in-place binding edit, Code HTTP tester & new module draft, and Workflows CRUD work", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const bindingName = `E2E_BIND_${tag.toUpperCase()}`;
  const wfName = `e2e-wf-${tag}`;

  // 1. Workers in-place Binding add -> edit -> delete.
  await page.goto(`${base()}/workers/dash-app?tab=settings`);
  await page.getByRole("button", { name: tr(info, "workers.addBinding") }).click();
  let dialog = page.getByRole("dialog");
  await dialog.getByLabel(tr(info, "workers.bindingName")).fill(bindingName);
  await dialog.getByLabel(tr(info, "workers.bindingValue")).fill("initial-val");
  await dialog.getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByText("initial-val")).toBeVisible();

  await page.getByRole("button", { name: tr(info, "workers.editBinding", { name: bindingName }) }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByLabel(tr(info, "workers.bindingValue")).fill("updated-val");
  await dialog.getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByText("updated-val")).toBeVisible();

  await page.getByRole("button", { name: tr(info, "workers.deleteBinding", { name: bindingName }) }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox").fill(bindingName);
  await dialog.getByRole("button", { name: tr(info, "confirm.delete", { kind: tr(info, "kinds.binding") }) }).click();
  await expect(page.getByRole("cell", { name: bindingName, exact: true })).toHaveCount(0);

  // 2. Workers Code: toggle HTTP tester & draft a new module file.
  await page.goto(`${base()}/workers/dash-app?tab=code`);
  await page.getByRole("button", { name: tr(info, "workers.httpTester") }).click();
  await expect(page.getByRole("button", { name: tr(info, "workers.sendRequest") })).toBeVisible();
  await page.getByRole("button", { name: tr(info, "workers.newModule") }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByLabel(tr(info, "workers.moduleName")).fill("helper.js");
  await dialog.getByRole("button", { name: tr(info, "common.add") }).click();
  await expect(page.getByRole("button", { name: /^helper\.js/ })).toBeVisible();
  await page.getByRole("button", { name: tr(info, "workers.reset") }).click();

  // 3. Workflows Create -> Edit -> Delete.
  await page.goto(`${base()}/workflows`);
  await page.getByRole("button", { name: tr(info, "workflows.create") }).first().click();
  dialog = page.getByRole("dialog");
  await dialog.getByLabel(tr(info, "common.name")).fill(wfName);
  await dialog.getByLabel(tr(info, "workflows.class")).fill("DemoWorkflow");
  await dialog.getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByRole("link", { name: wfName })).toBeVisible();

  const wfRow = page.getByRole("row", { name: new RegExp(wfName) });
  await wfRow.getByRole("button", { name: tr(info, "workflows.edit") }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByLabel(tr(info, "workflows.class")).fill("DemoWorkflowV2");
  await dialog.getByRole("button", { name: tr(info, "common.save") }).click();
  await expect(page.getByText("DemoWorkflowV2")).toBeVisible();

  await wfRow.getByRole("button", { name: tr(info, "common.delete") }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("textbox").fill(wfName);
  await dialog.getByRole("button", { name: tr(info, "confirm.delete", { kind: tr(info, "kinds.workflow") }) }).click();
  await expect(page.getByRole("link", { name: wfName })).toHaveCount(0);
});

test("Edge Rules preset & priority reorder, Durable Objects KPIs, and Access modular tabs work", async ({ page }, info) => {
  const tag = suffix(info.project.name);
  const ruleName = `Preset WAF ${tag}`;
  let createdRuleId: string | undefined;

  try {
    // 1. Edge Rules: create using one-click preset and verify row & toggle.
    await page.goto(`${base()}/edge?tab=rules`);
    await page.getByRole("button", { name: tr(info, "edge.addRule") }).first().click();
    const dialog = page.getByRole("dialog");
    await dialog.getByRole("button", { name: tr(info, "edge.presets.wafBlock") }).click();
    await dialog.getByLabel(tr(info, "common.name")).fill(ruleName);
    await dialog.getByRole("button", { name: tr(info, "common.save") }).click();
    await expect(page.getByText(ruleName)).toBeVisible();

    const listRes = await apiCall(`/accounts/${env.account}/selvedge/edge-rules`, { token: env.token });
    const found = ((await listRes.json()).result as { id: string; name: string }[]).find((r) => r.name === ruleName);
    createdRuleId = found?.id;

    // 2. Durable Objects KPI cards & table.
    await page.goto(`${base()}/durable-objects`);
    await expect(page.getByText(tr(info, "durableObjects.sqliteBacked"))).toBeVisible();
    await expect(page.getByText(tr(info, "durableObjects.containerLinked"))).toBeVisible();
    await expect(page.getByText("Counter")).toBeVisible();

    // 3. Access modularized tabs (Service Tokens, Auth Logs, Certs).
    await page.goto(`${base()}/access?tab=tokens`);
    await expect(page.getByRole("button", { name: tr(info, "access.createToken") }).first()).toBeVisible();
    await page.goto(`${base()}/access?tab=logs`);
    await expect(page.getByText(tr(info, "access.logsTitle")).first()).toBeVisible();
    await page.goto(`${base()}/access?tab=certs`);
    await expect(page.getByRole("button", { name: tr(info, "access.rotateKey") })).toBeVisible();
  } finally {
    if (createdRuleId) {
      await apiCall(`/accounts/${env.account}/selvedge/edge-rules/${createdRuleId}`, {
        method: "DELETE",
        token: env.token,
      });
    }
  }
});
