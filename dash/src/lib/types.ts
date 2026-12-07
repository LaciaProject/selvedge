// Shapes of the API answers the dashboard reads. They follow Cloudflare's API,
// plus Selvedge's /selvedge/ extensions.

export type AccountRole = "owner" | "developer" | "viewer";
export type TokenScope = "full" | "deploy" | "read";

export type Account = {
  id: string;
  name: string;
  subdomain?: string | null;
  suspended?: boolean;
  suspended_reason?: string | null;
  suspended_at?: string | null;
  role?: AccountRole | null;
};

export type AccountUsage = {
  scripts: number;
  kv_namespaces: number;
  d1_databases: number;
  r2_buckets: number;
  queues: number;
  access_apps: number;
  workflows: number;
  containers: number;
};

export type QuotaOverrides = {
  max_scripts: number | null;
  max_kv_namespaces: number | null;
  max_d1_databases: number | null;
  max_r2_buckets: number | null;
  max_queues: number | null;
  max_access_apps: number | null;
  requests_per_minute: number | null;
};

export type EffectiveQuotas = {
  max_scripts: number | null;
  max_kv_namespaces: number | null;
  max_d1_databases: number | null;
  max_r2_buckets: number | null;
  max_queues: number | null;
  max_access_apps: number | null;
  requests_per_minute: number | null;
};

export type DefaultQuotas = {
  max_scripts: number;
  max_kv_namespaces: number;
  max_d1_databases: number;
  max_r2_buckets: number;
  max_queues: number;
  max_access_apps: number;
  requests_per_minute: number;
};

export type AccountQuotas = {
  usage: AccountUsage;
  effective: EffectiveQuotas;
  overrides: QuotaOverrides;
  defaults: DefaultQuotas;
  suspended: boolean;
  suspended_reason: string | null;
  suspended_at: string | null;
};

export type User = {
  id: string;
  email: string | null;
  name: string | null;
  admin: boolean;
  created_on: string;
  last_login_on: string;
};

export type Me = {
  user: User | null;
  groups?: string[];
  token: { name: string; scope?: TokenScope | null } | null;
  admin: boolean;
  accounts: Account[];
};

export type AuthConfig = {
  oidc: { name: string } | null;
  token_login: boolean;
  auto_create_account?: boolean;
  workers_dev_zone: string | null;
  dash_url?: string | null;
};

export type Script = {
  id: string;
  created_on: string;
  modified_on: string;
  has_assets: boolean;
  handlers: string[];
};

export type Binding = { name: string; type: string } & Record<string, unknown>;

export type ScriptSettings = { bindings: Binding[] };

export type Version = {
  id: string;
  number: number;
  metadata: { created_on: string; source: string; author_email: string };
  annotations?: Record<string, string>;
  resources: {
    bindings: Binding[];
    script_runtime: { compatibility_date: string; compatibility_flags: string[] };
  };
};

export type Deployment = {
  id: string;
  created_on: string;
  source: string;
  strategy: string;
  annotations?: Record<string, string>;
  versions: { version_id: string; percentage: number }[];
};

export type Schedule = { cron: string; created_on: string; modified_on: string };

export type Route = { id: string; pattern: string; script?: string | null; zone_id?: string; zone_name?: string };

export type Domain = { id: string; hostname: string; service: string; zone_id: string; zone_name: string; environment?: string };

export type Zone = { id: string; name: string; account: { id: string; name?: string }; status?: string };

export type KvNamespace = { id: string; title: string };
export type KvKey = { name: string; expiration?: number; metadata?: unknown };

export type D1Database = { uuid: string; name: string; created_at: string; file_size: number; num_tables: number };
export type D1Result = {
  results?: Record<string, unknown>[];
  success: boolean;
  meta?: { duration?: number; rows_read?: number; rows_written?: number; changes?: number; last_row_id?: number };
};
export type D1Raw = { results: { columns: string[]; rows: unknown[][] }; success: boolean; meta?: D1Result["meta"] };

export type Bucket = { name: string; creation_date: string; location?: string; storage_class?: string };
export type R2Object = {
  key: string;
  size: number;
  etag: string;
  last_modified: string;
  storage_class?: string;
  http_metadata?: Record<string, string>;
  custom_metadata?: Record<string, string>;
};
export type R2ListInfo = { cursor: string | null; is_truncated: boolean; delimited?: string[] };
export type R2DevUrl = { domain: string; enabled: boolean };
export type R2CustomDomain = { domain: string; enabled: boolean; zoneId: string; zoneName: string };
export type R2CorsRule = {
  id?: string;
  allowed: {
    origins: string[];
    methods: string[];
    headers?: string[];
  };
  exposeHeaders?: string[];
  maxAgeSeconds?: number;
};
export type R2NotificationQueue = {
  queueId: string;
  queueName: string;
  rules: { ruleId: string; prefix?: string; suffix?: string; actions: string[]; description?: string; createdAt?: string }[];
};

export type Consumer = {
  consumer_id: string;
  script_name?: string;
  type: string;
  settings: { batch_size?: number; max_retries?: number; max_wait_time_ms?: number; retry_delay?: number };
  dead_letter_queue?: string | null;
};
export type Queue = {
  queue_id: string;
  queue_name: string;
  created_on: string;
  modified_on: string;
  consumers: Consumer[];
  settings: { delivery_delay?: number; delivery_paused?: boolean; message_retention_period?: number };
  message_backlog_count?: number;
};

export type Workflow = {
  id: string;
  name: string;
  script_name: string;
  class_name: string;
  created_on: string;
  modified_on: string;
};
export type WorkflowInstance = { id: string; status: string; created_on: string; modified_on?: string };

export type ContainerApp = {
  id: string;
  name: string;
  instances: number;
  max_instances?: number;
  created_at: string;
  configuration?: { image?: string; instance_type?: string };
  durable_objects?: { namespace_id: string };
};

export type DoNamespace = { id: string; name: string; script: string; class: string; use_sqlite: boolean };

export type Member = { id: string; role: AccountRole; user: User | null; email: string | null; created_on: string };
export type Token = {
  id: string;
  name: string;
  scope: TokenScope;
  expires_at: string | null;
  last_used_at: string | null;
  created_on: string;
  created_by: User | null;
  creator_is_member: boolean | null;
};
export type NewToken = {
  id: string;
  name: string;
  scope: TokenScope;
  expires_at: string | null;
  value: string;
  s3: { access_key_id: string; secret_access_key: string };
};

export type AuditEntry = {
  id: string;
  account_id: string | null;
  actor_type: string;
  actor_id: string;
  actor_label: string | null;
  method: string;
  path: string;
  resource: string;
  status: number;
  client_ip: string | null;
  created_on: string;
};

export type TailSession = { id: string; url: string; expires_at: string };

export type WorkersTlsStatus = {
  enabled: boolean;
  status: "disabled" | "idle" | "pending" | "ready" | "failed";
  host: string | null;
  message: string | null;
  updated_on: string | null;
};

export type AccessRule =
  | { everyone: Record<string, never> }
  | { email: { email: string } }
  | { email_domain: { domain: string } }
  | { group: { name: string } }
  | { access_group: { id: string } }
  | { login_method: { id: string } }
  | { ip: { ip: string } }
  | { country: { country_code: string } }
  | { service_token: { token_id: string } }
  | { any_valid_service_token: Record<string, never> };

export type AccessDecision = "allow" | "deny" | "bypass" | "non_identity";

export type AccessGroup = {
  id: string;
  account_id: string;
  name: string;
  include: AccessRule[];
  exclude: AccessRule[];
  require: AccessRule[];
  created_at: string;
  updated_at: string;
};

export type AccessIdpType = "oidc" | "oauth2" | "github" | "google";

export type AccessIdpConfig = {
  issuer_url?: string | null;
  authorization_url?: string | null;
  token_url?: string | null;
  userinfo_url?: string | null;
  scopes?: string[];
  groups_claim?: string | null;
  email_claim?: string | null;
  pkce_enabled?: boolean;
  trust_unverified_email?: boolean;
};

export type AccessIdentityProvider = {
  id: string;
  account_id: string;
  name: string;
  type: AccessIdpType;
  client_id: string;
  has_client_secret: boolean;
  config: AccessIdpConfig;
  enabled: boolean;
  created_at: string;
  updated_at: string;
};

export type AccessPolicy = {
  id: string;
  account_id: string;
  app_id?: string | null;
  name: string;
  decision: AccessDecision;
  precedence: number;
  session_duration?: number | null;
  include: AccessRule[];
  exclude: AccessRule[];
  require: AccessRule[];
  app_count?: number;
  created_at: string;
  updated_at: string;
};

export type AccessApp = {
  id: string;
  account_id: string;
  name: string;
  type?: string;
  domain: string;
  self_hosted_domains?: string[];
  aud: string;
  session_duration: number;
  enabled: boolean;
  allowed_idps?: string[];
  auto_redirect_to_identity?: boolean;
  http_only_cookie_attribute?: boolean;
  same_site_cookie_attribute?: "lax" | "strict" | "none";
  app_launcher_visible?: boolean;
  policies: AccessPolicy[];
  created_at: string;
  updated_at: string;
};

export type AccessServiceToken = {
  id: string;
  account_id: string;
  name: string;
  client_id: string;
  expires_at: string | null;
  last_seen_at: string | null;
  created_at: string;
};

export type NewAccessServiceToken = AccessServiceToken & {
  client_secret: string;
};

export type AccessJwk = {
  kty: string;
  crv: string;
  alg: string;
  use: string;
  kid: string;
  x: string;
};

export type AccessEvalOutcome =
  | { outcome: "bypass"; policy_id: string; policy_name: string }
  | { outcome: "allow_user"; policy_id: string; policy_name: string }
  | { outcome: "allow_service_token"; policy_id: string; policy_name: string }
  | { outcome: "deny"; policy_id: string | null; policy_name: string | null; reason: string }
  | { outcome: "unauthenticated" };

export type AccessAuthLog = {
  id: string;
  account_id: string;
  app_id: string | null;
  app_name: string;
  domain: string;
  event_type: string;
  outcome: string;
  user_email: string | null;
  idp_id: string | null;
  service_token_id: string | null;
  policy_name: string | null;
  client_ip: string | null;
  country: string | null;
  created_at: string;
};

export type AnalyticsTotals = {
  requests: number;
  status_2xx: number;
  status_3xx: number;
  status_4xx: number;
  status_5xx: number;
  rate_limited: number;
  access_denied: number;
  avg_duration_ms: number;
  max_duration_ms: number;
};

export type AnalyticsBucket = AnalyticsTotals & {
  bucket: string;
};

export type AnalyticsScriptSummary = AnalyticsTotals & {
  script: string;
};

export type AnalyticsReport = {
  hours: number;
  totals: AnalyticsTotals;
  series: AnalyticsBucket[];
  by_script: AnalyticsScriptSummary[];
};
