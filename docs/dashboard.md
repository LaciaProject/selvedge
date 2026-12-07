# Web dashboard

Selvedge has a web dashboard in the style of Cloudflare's, built with Cloudflare's open-source React
components ([Kumo](https://github.com/cloudflare/kumo)). It shows and manages what an account runs:

- Workers: versions, deployments, traffic splits, bindings, secrets, routes, custom domains, Cron
  Triggers and live logs;
- storage: KV keys and values, a D1 SQL console with import and export, and an R2 object browser
  with public access, custom domains, CORS rules, lifecycle rules and event notifications;
- Zero Trust Access: multi-domain applications, reusable policies, Access Groups, custom OAuth/OIDC
  Identity Providers, Service Tokens, Authentication Logs and the `/auth/access/launcher` App Launcher;
- Edge Network & Observability: gateway Edge Rules (WAF, route rate limits, redirects, header transforms),
  HTTP Edge Cache purge & `caches.default`, Logpush (HTTP NDJSON & R2 archive) and HMAC-signed Webhook alerts;
- Queues, Workflows, Durable Objects and Containers;
- an account's members and API tokens.

Platform admins also manage accounts, users and zones. The interface is in English and Simplified
Chinese. Its design is [RFC 0003](rfcs/0003-dashboard.md).

The dashboard has its own domain, such as `https://dash.example.com`. The API process serves it on
a listener of its own. That listener takes only the dashboard's session cookie, and the API's
listener takes only Bearer tokens, as before, so wrangler is unaffected. Both run the same
`/client/v4` handlers, so permissions are checked in one place.

## Turning it on

With the Helm chart, set the dashboard's URL, route that domain to the `<release>-dash` Service
(port 8785), and terminate TLS in front of it:

```yaml
dash:
  url: https://dash.example.com
```

The cookie is `__Host-` prefixed and `Secure` whenever the URL is `https://`; only a local `http://`
URL (`localhost`) goes without. The chart's other `dash.*` values are below; the image carries the
built files at `/usr/share/selvedge/dash`.

Without the chart, `selvedge api` (or `selvedge all`) takes these flags:

| Flag | Environment | Default | |
| --- | --- | --- | --- |
| `--dash-listen` | `SELVEDGE_DASH_LISTEN` | off | Where the dashboard listens |
| `--dash-url` | `SELVEDGE_DASH_URL` | | Its public URL (required with `--dash-listen`) |
| `--dash-dir` | `SELVEDGE_DASH_DIR` | | The built files (`dash/dist`) |
| `--dash-token-login` | `SELVEDGE_DASH_TOKEN_LOGIN` | `true` | Allow logging in with an API token |
| `--dash-auto-create-account` | `SELVEDGE_DASH_AUTO_CREATE_ACCOUNT` | `true` | Auto-provision a personal account on first OIDC login when a user has none |
| `--dash-session-idle` | `SELVEDGE_DASH_SESSION_IDLE` | 28800 | Seconds a session may sit idle |
| `--dash-session-max` | `SELVEDGE_DASH_SESSION_MAX` | 86400 | Seconds a session lasts at most |

## Logging in

**With an API token.** Paste an admin token or an account token. The server checks it and starts
a session; the token itself stays out of the browser. This is for small installations and for when
the provider is down. Turn it off with `dash.tokenLogin: false` once single sign-on works. An
account token's session cannot manage tokens.

**With OpenID Connect.** Any standard provider works: Keycloak, Dex, Authentik, Okta, Microsoft
Entra ID, Google and others. Selvedge uses the authorization code flow with PKCE, as a confidential
client. It reads everything else from the issuer's discovery document, and checks ID tokens' issuer,
audience, `azp`, expiry, issue time, nonce and signature (RS, PS, ES and EdDSA; never `none` or
HMAC).

1. Register a client with the provider. Its redirect URI is `<dash.url>/auth/callback`.
2. Put its secret in a Secret with the key `client-secret`.
3. Configure the chart:

```yaml
dash:
  url: https://dash.example.com
  oidc:
    issuer: https://id.example.com/realms/main   # exactly as the provider names itself
    clientId: selvedge
    existingSecret: selvedge-oidc                 # key: client-secret
    name: Example SSO                             # on the login button
    scopes: [openid, email, profile, groups]      # whatever makes the provider send groups
    groupsClaim: groups                           # or a dotted path: realm_access.roles
    adminGroups: [platform-admins]
    adminEmails: [ops@example.com]
    trustUnverifiedEmail: false                   # set true only for trusted internal IdPs that omit email_verified
```

The flags are `--oidc-issuer`, `--oidc-client-id`, `--oidc-client-secret`, `--oidc-name`,
`--oidc-scopes`, `--oidc-groups-claim`, `--oidc-admin-groups`, `--oidc-admin-emails` and
`--oidc-trust-unverified-email`, or the same names as `SELVEDGE_OIDC_*` variables.

When the ID token lacks the email or the groups, Selvedge asks the userinfo endpoint. A provider
that offers RP-initiated logout (`end_session_endpoint`) is logged out of too; register
`<dash.url>/login` as its post-logout redirect URI.

## Who may do what

People are known by the provider's `(issuer, subject)`, not by email, which can change.

- **Platform admins**: people in `adminGroups`, or with a verified email in `adminEmails`, as of
  their last login. Admin tokens count as admins too. They see every account, and manage accounts,
  members, users and zones.
- **Members** of an account can do everything in it, as an account token can, and make and revoke
  its tokens. Someone becomes a member in one of two ways:
  - Invitation by email: an admin invites an email address, and whoever first logs in with it,
    verified by the provider, becomes the member. From then on the membership follows that person,
    not the email.
  - The provider's group: an admin sets the account's group, and everyone in it is a member. Groups
    are read at each login, so leaving the group takes effect at the next one.
  - Automatic personal account (`dash.autoCreateAccount`, on by default): when a non-admin user logs
    in for the first time with no memberships or matching group, Selvedge creates a personal account
    for them so they can start using the dashboard right away. Only platform admins can create
    additional accounts.

Removing a member takes effect on their next request. Removing a user ends their memberships and
sessions. Tokens a person made keep working until someone revokes them; the token list marks those
whose creator is no longer a member.

## Security

- **Sessions** live in PostgreSQL. The browser holds a random id in an `HttpOnly`, `SameSite=Lax`
  cookie, never a token. Logging out, revoking the token a session started from, or removing the
  user ends it.
- **Cross-site requests:** every API call from the dashboard carries `X-Selvedge-Dash: 1`, which a
  form or tag on another site cannot set. Calls that change something must also come from the
  dashboard's `Origin`. The live-logs WebSocket is checked by its `Origin`.
- **Pages** are served with a CSP that allows only the dashboard's own scripts and connections. No
  CDN is used. The pages cannot be framed. User content (KV values, objects, SQL results, logs) is
  shown as text.
- **Audit:** every change made through the dashboard is logged as `dashboard change`, with the
  method, the path, the status, and the user's id and email.

## API additions

The dashboard uses the `/client/v4` API, plus these Selvedge additions. Scripts with an admin token
can call them too.

| Endpoint | |
| --- | --- |
| `GET/POST /accounts/{id}/selvedge/members`, `PUT/DELETE …/members/{member}` | List members; invite (`{"email", "role"}`), update role (`owner`/`developer`/`viewer`), or remove (admins and account owners) |
| `GET/PUT /accounts/{id}/selvedge/oidc-group` | The account's provider group (`PUT`: admins) |
| `GET/POST /accounts/{id}/selvedge/tokens`, `DELETE …/tokens/{token}` | List, create (with `scope`: `full`/`deploy`/`read` and optional `expires_in_days`) and revoke account tokens |
| `GET /accounts/{id}/selvedge/audit-logs`, `GET /selvedge/audit-logs` | Persisted control-plane audit logs for an account or the whole platform (admins, RFC 0007) |
| `GET /accounts/{id}/selvedge/analytics` | Per-account and per-Worker hourly request volume, status breakdown and latency (`hours`, `script`, RFC 0008) |
| `GET /accounts/{id}/selvedge/workers-tls` | Per-account automatic `workers.dev` wildcard TLS status (`disabled`, `idle`, `pending`, `ready`, `failed`) |
| `GET/PUT /accounts/{id}/selvedge/quotas` | Account resource usage, effective quotas and per-account overrides (`PUT`: admins, RFC 0006) |
| `PUT /accounts/{id}/selvedge/suspend` | Suspend or restore an account (`{"suspended": true, "reason": "..."}`, admins, RFC 0006) |
| `GET/POST /accounts/{id}/access/apps`, `GET/PUT/DELETE …/apps/{app}` | Manage Selvedge Access multi-domain protected applications (`self_hosted_domains`, `allowed_idps`, `auto_redirect_to_identity`, cookie attributes, RFC 0005 / RFC 0009) |
| `GET/POST /accounts/{id}/access/policies`, `GET/PUT/DELETE …/policies/{policy}` | Manage decoupled reusable account-level Access policies (`session_duration`, `app_count`, RFC 0009) |
| `GET/POST/PUT /accounts/{id}/access/apps/{app}/policies`, `PUT/DELETE …/policies/{policy}`, `POST …/test` | Attach, reorder, detach or test ordered Access policies on an application |
| `GET/POST /accounts/{id}/access/groups`, `GET/PUT/DELETE …/groups/{group}` | Manage reusable Access Groups referenceable from policies (`access_group`, RFC 0009) |
| `GET/POST /accounts/{id}/access/identity_providers`, `GET/PUT/DELETE …/identity_providers/{idp}` | Manage tenant-owned OIDC, OAuth 2.0, GitHub and Google OAuth clients with encrypted secrets (RFC 0009) |
| `GET/POST /accounts/{id}/access/service_tokens`, `DELETE …/{token}` | Manage Access Service Tokens (`CF-Access-Client-Id` / `CF-Access-Client-Secret`) |
| `GET/POST /accounts/{id}/selvedge/edge-rules`, `PUT/DELETE …/{rule}` | Manage gateway Edge Rules (`waf`, `rate_limit`, `redirect`, `transform`, RFC 0011) |
| `GET /accounts/{id}/selvedge/cache/status`, `POST …/cache/purge`, `POST /zones/{zone}/purge_cache` | Inspect cache purge epoch and purge account/zone edge cache (full or prefix, RFC 0011) |
| `GET/POST /accounts/{id}/logpush/jobs`, `PUT/DELETE …/{job}`, `POST …/{job}/test` | Manage Logpush jobs pushing `http_requests` / `access_events` NDJSON to HTTP or R2 (RFC 0011) |
| `GET/POST /accounts/{id}/selvedge/alerts/webhooks`, `DELETE …/{wh}`, `POST …/{wh}/test` | Manage reusable HMAC-SHA256 signed alert webhooks (RFC 0011) |
| `GET/POST /accounts/{id}/selvedge/alerts/rules`, `PUT/DELETE …/{rule}`, `GET …/deliveries` | Manage metric threshold alert rules and 30-day delivery history (RFC 0011) |
| `GET /accounts/{id}/access/logs` | Query persisted Access gateway and login authentication logs (`app_id`, `outcome`, `limit`, RFC 0010) |
| `GET /auth/access/launcher` | App Launcher HTML portal listing all visible, enabled Access applications for the signed-in user (RFC 0010) |
| `GET /accounts/{id}/access/certs`, `POST /accounts/{id}/access/keys/rotate` | Public EdDSA (Ed25519) JWKS and zero-downtime signing key rotation |
| `GET/PUT/DELETE /accounts/{id}/r2/buckets/{bucket}/cors` | Manage R2 bucket CORS policy (enforced on S3 presigned uploads and public buckets, RFC 0010) |
| `GET /selvedge/users`, `DELETE /selvedge/users/{user}` | People who have logged in (admins) |
| `DELETE /accounts/{id}` | Delete an account and everything recorded for it (admins) |
| `GET /accounts/{id}/r2/buckets/{bucket}/objects` | List objects, with `prefix`, `delimiter`, `cursor` and `per_page`, as Cloudflare does |

`GET /accounts/{id}/queues/{queue}` also returns `message_backlog_count`.

Deleting an account removes its database records and R2 data. Durable Object storage (D1's too)
stays in the runners' cluster bucket under the account's prefix, which the API cannot reach; the
operator removes it.

## Automatic HTTPS for Workers (Kubernetes)

Because `workers.dev` URLs have two labels beneath `workersDevZone` (`<script>.<subdomain>.<workersDevZone>`), a single wildcard certificate for `*.<workersDevZone>` cannot cover them. On Kubernetes, Selvedge can opt-in manage one `Ingress` per account (`*.<subdomain>.<workersDevZone>`) wired to `cert-manager`, and surface TLS readiness in the dashboard (Overview, Worker header and Triggers). See [RFC 0004](rfcs/0004-workers-ingress-tls.md).

```yaml
workersDevZone: workers.example.com
workersIngress:
  enabled: true
  ingressClassName: nginx
  certManager:
    issuerName: letsencrypt-dns01   # must support DNS-01 for wildcard certificates
    issuerKind: ClusterIssuer       # or Issuer
```

## Application Access Control (Selvedge Access)

Under **Manage Account → Access**, accounts can protect any Worker (`workers.dev` or custom domains, including multiple `self_hosted_domains` and path prefixes) at the gateway without modifying Worker code. Aligned with Cloudflare Access, policies are decoupled reusable account-level resources attached to one or more applications in priority order, and can reference reusable **Access Groups** (`access_group`) and specific **Identity Providers** (`login_method`). Tenants can bring their own OIDC, OAuth 2.0, GitHub or Google OAuth clients (with encrypted secrets and unified callback `<dash.url>/auth/access/idp/callback`), configure per-app `allowed_idps`, `auto_redirect_to_identity` and `CF_Authorization` cookie attributes, and rotate EdDSA signing keys with zero-downtime JWKS overlap. Public keys are served at `/cdn-cgi/access/certs` on protected domains. See [RFC 0005](rfcs/0005-access.md) and [RFC 0009](rfcs/0009-access-v2.md).

## Tenant Quotas, Gateway Rate Limiting and Suspension

Platform operators can configure cluster-wide default quotas under Helm `quotas.*` (`SELVEDGE_DEFAULT_MAX_*` and `SELVEDGE_DEFAULT_REQUESTS_PER_MINUTE`; `0` means unlimited), and platform admins can override quotas or suspend/restore individual accounts in **Admin → Accounts** or via `/selvedge/quotas` and `/selvedge/suspend`. Exceeding a resource cap returns HTTP `429`; suspended accounts return `403` at the gateway and reject non-admin mutating API calls while keeping data intact and read-only visibility in the dashboard. See [RFC 0006](rfcs/0006-quotas-ratelimit.md).

## Audit Logs, Account RBAC and Scoped API Tokens

Every mutating `/client/v4` call made through the dashboard or an API token is persisted to PostgreSQL (retained for 90 days) and browseable under **Settings → Audit log** and **Admin → Audit log**. Account members carry an explicit role (`owner`, `developer`, or `viewer`), and API tokens support least-privilege scopes (`full`, `deploy`, `read`), optional expiration, and last-used tracking. See [RFC 0007](rfcs/0007-governance-rbac-audit.md).

## Traffic and Latency Analytics

Gateway replicas aggregate external Worker traffic in memory per `(account, script, hour)` and flush rollups every 5 seconds to PostgreSQL (retained for 30 days). Account Overview and each Worker's **Analytics** tab show request volume, success rate, 4xx/5xx/429/Access counts, latency metrics and hourly charts with zero hot-path database overhead. See [RFC 0008](rfcs/0008-tenant-analytics.md).

## Grafana

Operators' metrics are a separate thing: see the Grafana dashboard in [metrics.md](metrics.md).

## Development

```sh
cd dash
npm ci
SELVEDGE_DASH=http://localhost:8790 npm run dev  # proxies to a `selvedge all --dash-listen 127.0.0.1:8790`
npm run check     # types, lint, and the two languages' messages
npm test          # unit tests
npm run build && npm run size   # the first screen must stay under 300 KB compressed
```

Every word on screen comes from `src/i18n/en.json` and `src/i18n/zh-CN.json`. The check fails when
a key is missing from either file, and ESLint rejects literal text in JSX. Use Kumo's semantic color
tokens, never raw Tailwind colors or `dark:` variants.

`test/e2e/dash.sh` is the end-to-end test. It starts `selvedge all` and Dex, seeds an account, and
runs the Playwright suite (`dash/e2e`): the main flows in both languages, the security checks, and
single sign-on, with admins by group, members by invitation and by group, and removal.
