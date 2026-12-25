// Shapes of the API answers the dashboard reads. They follow Cloudflare's API,
// plus Selvedge's /selvedge/ extensions.

export type AccountRole = "owner" | "developer" | "viewer";
export type TokenScope = "full" | "deploy" | "read" | "ai_gateway" | "custom";
export type AccessLevel = "none" | "read" | "write";

export type TokenPermissions = {
  workers: AccessLevel;
  kv: AccessLevel;
  d1: AccessLevel;
  r2: AccessLevel;
  queues: AccessLevel;
  containers: AccessLevel;
  edge: AccessLevel;
  access: AccessLevel;
  observability: AccessLevel;
  ai_gateway: AccessLevel;
  account: AccessLevel;
  ai_gateway_run: boolean;
  ai_gateway_ids: string[];
};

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
  max_log_events_per_day?: number | null;
};

export type EffectiveQuotas = {
  max_scripts: number | null;
  max_kv_namespaces: number | null;
  max_d1_databases: number | null;
  max_r2_buckets: number | null;
  max_queues: number | null;
  max_access_apps: number | null;
  requests_per_minute: number | null;
  max_log_events_per_day?: number | null;
};

export type DefaultQuotas = {
  max_scripts: number;
  max_kv_namespaces: number;
  max_d1_databases: number;
  max_r2_buckets: number;
  max_queues: number;
  max_access_apps: number;
  requests_per_minute: number;
  max_log_events_per_day?: number;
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

export type LogsObservabilityConfig = {
  enabled: boolean;
  invocation_logs?: boolean;
  head_sampling_rate?: number | null;
  persist?: boolean;
  always_sample_errors?: boolean;
  destinations?: string[];
};

export type TracesObservabilityConfig = {
  enabled: boolean;
  head_sampling_rate?: number | null;
  persist?: boolean;
  destinations?: string[];
};

export type IssuesObservabilityConfig = {
  enabled: boolean;
};

export type ObservabilityConfig = {
  enabled: boolean;
  head_sampling_rate?: number | null;
  logs?: LogsObservabilityConfig | null;
  traces?: TracesObservabilityConfig | null;
  issues?: IssuesObservabilityConfig | null;
};

export type ScriptSettings = { bindings: Binding[]; observability?: ObservabilityConfig };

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

export type R2LifecycleRule = {
  id: string;
  enabled: boolean;
  conditions?: {
    prefix?: string;
  };
  deleteObjectsTransition?: {
    condition: {
      type: "Age" | "Date";
      maxAge?: number;
      date?: string;
    };
  };
  abortMultipartUploadsTransition?: {
    condition: {
      type: "Age";
      maxAge: number;
    };
  };
};

export type Consumer = {
  consumer_id: string;
  script_name?: string;
  type: string;
  settings: {
    batch_size?: number;
    max_retries?: number;
    max_wait_time_ms?: number;
    retry_delay?: number;
    visibility_timeout_ms?: number;
  };
  dead_letter_queue?: string | null;
};
export type PulledQueueMessage = {
  id: string;
  timestamp_ms: number;
  body: unknown;
  attempts: number;
  lease_id: string;
  metadata?: Record<string, unknown>;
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
  permissions?: TokenPermissions;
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
  permissions?: TokenPermissions;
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
  managed_resource_id?: string | null;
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

export type AccountOwnedDomains = {
  workers_dev_suffix?: string | null;
  worker_hosts: string[];
  zones: string[];
  custom_domains: string[];
  r2_dev_hosts: string[];
  ai_gateways: { id: string; domain: string }[];
};

export type AccessUserSummary = {
  email: string;
  name: string | null;
  idp_name: string | null;
  active_sessions: number;
  total_sessions: number;
  device_count: number;
  last_seen_at: string;
  last_ip: string | null;
  last_country: string | null;
  apps_accessed: string[];
};

export type AccessSession = {
  id: string;
  account_id: string;
  app_id: string;
  app_name: string;
  app_domain: string;
  user_email: string;
  user_name: string | null;
  user_sub: string;
  idp_id: string | null;
  idp_name: string | null;
  client_ip: string | null;
  country: string | null;
  user_agent: string | null;
  device_os: string;
  device_browser: string;
  device_type: string;
  created_at: string;
  last_seen_at: string;
  expires_at: string;
  revoked_at: string | null;
  revoked_by: string | null;
  active: boolean;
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
  crv?: string;
  alg: string;
  use: string;
  kid: string;
  x?: string;
  n?: string;
  e?: string;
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

export type EdgeRulePhase = "waf" | "rate_limit" | "redirect" | "transform";

export type EdgeHeaderMatch = {
  name: string;
  value: string;
  contains?: boolean;
};

export type EdgeRuleMatch = {
  hosts?: string[];
  path_prefix?: string | null;
  methods?: string[];
  countries?: string[];
  ip_cidrs?: string[];
  user_agent_contains?: string[];
  header_match?: EdgeHeaderMatch | null;
};

export type EdgeRuleAction =
  | { type: "block"; status?: number; body?: string | null }
  | { type: "allow" }
  | { type: "rate_limit"; requests_per_minute: number; key_by?: string }
  | { type: "redirect"; target_url: string; status_code?: number; preserve_query?: boolean }
  | {
      type: "transform";
      set_request_headers?: Record<string, string>;
      remove_request_headers?: string[];
      set_response_headers?: Record<string, string>;
      remove_response_headers?: string[];
    };

export type EdgeRule = {
  id: string;
  account_id: string;
  name: string;
  phase: EdgeRulePhase;
  priority: number;
  enabled: boolean;
  matcher: EdgeRuleMatch;
  action: EdgeRuleAction;
  created_at: string;
  updated_at: string;
};

export type EdgeCachePurgeState = {
  purge_epoch: number;
  prefix_entries: { epoch: number; host?: string | null; prefix: string }[];
  last_purged_at: string | null;
};

export type LogpushJob = {
  id: string;
  account_id: string;
  name: string;
  dataset: "http_requests" | "access_events" | "workers_trace_events";
  destination_type: "http" | "r2";
  destination_conf: Record<string, unknown>;
  has_secret: boolean;
  sample_rate: number;
  enabled: boolean;
  total_pushed: number;
  last_pushed_at: string | null;
  last_error: string | null;
  created_at: string;
  updated_at: string;
};

export type WorkerInvocationLog = {
  id: string;
  account_id: string;
  script_name: string;
  version_id: string | null;
  trace_id: string | null;
  span_id: string | null;
  event_type: string;
  outcome: string;
  method: string | null;
  host: string | null;
  path: string | null;
  status: number | null;
  duration_ms: number;
  cold_start: boolean;
  has_exception: boolean;
  max_log_level: string | null;
  request_meta: Record<string, unknown>;
  logs_json: { level?: string; message?: unknown[]; timestamp?: number }[];
  exceptions_json: { name?: string; message?: string; stack?: string; timestamp?: number }[];
  truncated: boolean;
  occurred_at: string;
  occurred_at_ms: number;
};

export type TelemetryCalculationBucket = {
  group: string;
  count: number;
  errors: number;
  avg_duration_ms: number;
  p50_duration_ms: number;
  p95_duration_ms: number;
  p99_duration_ms: number;
};

export type TelemetryQueryResult = {
  view: string;
  invocations: WorkerInvocationLog[];
  calculations: TelemetryCalculationBucket[];
  total: number;
};

export type WorkerTraceSpan = {
  trace_id: string;
  span_id: string;
  parent_span_id: string | null;
  account_id: string;
  script_name: string;
  service_name: string;
  operation: string;
  status_code: string;
  start_time_us: number;
  duration_us: number;
  attributes: Record<string, unknown>;
  occurred_at: string;
};

export type TraceSummary = {
  trace_id: string;
  script_name: string;
  root_service: string;
  root_operation: string;
  status_code: string;
  span_count: number;
  start_time_us: number;
  total_duration_us: number;
  occurred_at: string;
};

export type TraceDetail = {
  trace_id: string;
  spans: WorkerTraceSpan[];
  invocations: WorkerInvocationLog[];
};

export type WorkerIssue = {
  id: string;
  account_id: string;
  script_name: string;
  fingerprint: string;
  exception_name: string;
  message_sample: string;
  stack_sample: string | null;
  status: "open" | "resolved" | "ignored";
  occurrences: number;
  first_seen_at: string;
  last_seen_at: string;
  last_invocation_id: string | null;
};

export type ObservabilityDestination = {
  id: string;
  account_id: string;
  slug: string;
  kind: string;
  signals: string[];
  endpoint: string;
  protocol: string;
  has_headers: boolean;
  header_names: string[];
  enabled: boolean;
  delivered_count: number;
  failed_count: number;
  last_error: string | null;
  last_success_at: string | null;
  created_at: string;
  updated_at: string;
};

export type SavedObservabilityQuery = {
  id: string;
  account_id: string;
  name: string;
  query_json: Record<string, unknown>;
  created_by: string | null;
  created_at: string;
};

export type AiGateway = {
  id: string;
  account_id: string;
  auth_required: boolean;
  byok_only: boolean;
  collect_logs: boolean;
  log_retention_days: number;
  cache_enabled: boolean;
  cache_ttl_secs: number;
  rate_limit_rpm: number;
  rate_limit_tpm: number;
  rate_limit_technique: string;
  guardrails_json: Record<string, unknown>;
  otlp_destinations: string[];
  access_mode?: "disabled" | "optional" | "required";
  access_app_id?: string | null;
  created_at: string;
  updated_at: string;
};

export type AiPolicyIdentityRule = {
  type: "everyone" | "email" | "email_domain" | "group" | "api_token" | "service_token" | "metadata";
  value: string;
};

export type AiGatewayPolicy = {
  id: string;
  account_id: string;
  gateway_id: string;
  name: string;
  priority: number;
  action: "allow" | "deny";
  enabled: boolean;
  identities: AiPolicyIdentityRule[];
  models: string[];
  spend_limit_micros: number | null;
  spend_window: "hourly" | "daily" | "weekly" | "monthly";
  spend_scope: "per_identity" | "shared";
  current_spent_micros: number;
  created_at: string;
  updated_at: string;
};

export type ApiKeySlotSummary = {
  id: string;
  label: string;
  masked: string;
  enabled: boolean;
};

export type AiProviderKey = {
  id: string;
  account_id: string;
  gateway_id: string;
  provider: string;
  alias: string;
  display_name?: string | null;
  api_protocol: string;
  models: string[];
  api_keys?: ApiKeySlotSummary[];
  key_count?: number;
  base_url: string | null;
  extra_headers: Record<string, string>;
  enabled: boolean;
  created_at: string;
  updated_at: string;
};

export type AiPlatformProvider = {
  id: string;
  provider: string;
  display_name: string;
  api_protocol: string;
  models: string[];
  api_keys?: ApiKeySlotSummary[];
  key_count?: number;
  base_url: string;
  allow_private_network: boolean;
  has_secret: boolean;
  extra_headers: Record<string, string>;
  default_allowed: boolean;
  allowed_accounts: string[];
  enabled: boolean;
  created_at: string;
  updated_at: string;
};

export type AiAccountCredits = {
  account_id: string;
  billing_mode: "unlimited" | "prepaid" | "monthly_budget";
  balance_micros: number;
  monthly_limit_micros: number;
  month_spent_micros: number;
  month_bucket: string;
  updated_at: string;
};

export type AiCreditLedgerEntry = {
  id: string;
  account_id: string;
  entry_type: string;
  delta_micros: number;
  balance_after: number;
  reference_id: string | null;
  note: string | null;
  created_by: string | null;
  created_at: string;
};

export type AiModelPrice = {
  id: string;
  account_id: string | null;
  provider: string;
  model: string;
  input_per_1m_micros: number;
  output_per_1m_micros: number;
  cache_read_per_1m_micros: number;
  cache_write_per_1m_micros: number;
  updated_at: string;
};

export type AiDynamicRoute = {
  id: string;
  account_id: string;
  gateway_id: string;
  name: string;
  version: number;
  graph_json: Record<string, unknown>;
  enabled: boolean;
  created_at: string;
  updated_at: string;
};

export type AiGatewayLog = {
  id: string;
  account_id: string;
  gateway_id: string;
  trace_id: string | null;
  provider: string;
  model: string | null;
  route_name: string | null;
  credential_tier: string;
  step: number;
  cached: boolean;
  status: number;
  ttft_ms: number | null;
  duration_ms: number;
  input_tokens: number;
  output_tokens: number;
  cache_read_tokens: number;
  cache_write_tokens: number;
  usage_estimated: boolean;
  cost_micros: number;
  metadata_json: Record<string, unknown>;
  cf_user_id: string | null;
  score: number | null;
  guardrail_status: string | null;
  guardrail_detail: Record<string, unknown> | null;
  request_preview: string | null;
  response_preview: string | null;
  occurred_at: string;
  occurred_at_ms: number;
};

export type AiAnalyticsBreakdown = {
  key: string;
  requests: number;
  errors: number;
  input_tokens: number;
  output_tokens: number;
  cost_micros: number;
};

export type AiAnalyticsReport = {
  hours: number;
  total_requests: number;
  total_errors: number;
  cached_requests: number;
  total_input_tokens: number;
  total_output_tokens: number;
  total_cost_micros: number;
  avg_ttft_ms: number;
  avg_duration_ms: number;
  by_model: AiAnalyticsBreakdown[];
  by_provider: AiAnalyticsBreakdown[];
  by_tier: AiAnalyticsBreakdown[];
  by_user: AiAnalyticsBreakdown[];
};

export type AiWholesaleUsageByModel = {
  provider: string;
  model: string;
  requests: number;
  errors: number;
  input_tokens: number;
  output_tokens: number;
  cost_micros: number;
};

export type PlatformModelPriceSummary = {
  model: string;
  input_per_1m_micros: number;
  output_per_1m_micros: number;
  cache_read_per_1m_micros: number;
  cache_write_per_1m_micros: number;
};

export type PlatformProviderSummary = {
  provider: string;
  display_name: string;
  api_protocol?: string;
  models?: string[];
  model_prices?: PlatformModelPriceSummary[];
  has_byok_override?: boolean;
  is_custom?: boolean;
};

export type AiAccountCreditsOverview = {
  ai_gateway_host?: string | null;
  credits: AiAccountCredits;
  ledger: AiCreditLedgerEntry[];
  platform_providers: PlatformProviderSummary[];
  byok_providers?: string[];
  usage_by_model?: AiWholesaleUsageByModel[];
  usage_hours?: number;
};

export type AiDataset = {
  id: string;
  account_id: string;
  gateway_id: string;
  name: string;
  filter_json: Record<string, unknown>;
  created_at: string;
};

export type AlertWebhook = {
  id: string;
  account_id: string;
  name: string;
  url: string;
  has_secret: boolean;
  created_at: string;
  updated_at: string;
};

export type AlertRule = {
  id: string;
  account_id: string;
  name: string;
  metric: "error_5xx_count" | "error_5xx_rate" | "rate_limited_count" | "access_denied_count" | "avg_latency_ms";
  threshold: number;
  window_minutes: number;
  cooldown_minutes: number;
  script_name: string | null;
  webhook_id: string;
  enabled: boolean;
  last_triggered_at: string | null;
  created_at: string;
  updated_at: string;
};

export type AlertDelivery = {
  id: string;
  account_id: string;
  rule_id: string | null;
  rule_name: string;
  webhook_id: string | null;
  webhook_name: string;
  metric: string;
  observed_value: number;
  threshold: number;
  status_code: number | null;
  ok: boolean;
  error: string | null;
  created_at: string;
};
