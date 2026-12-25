//! `selvedge`: one binary for every Selvedge role.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use clap::{Args, Parser, Subcommand};
use selvedge_server::agent::{AgentCluster, AgentConfig};
use selvedge_server::api::ApiState;
use selvedge_server::gateway::{GatewayConfig, Runners};
use selvedge_store::{Blobs, Db, SecretBox};

#[derive(Parser)]
#[command(
    name = "selvedge",
    version,
    about = "A highly available, Workers-compatible platform for Kubernetes"
)]
struct Cli {
    /// Log as JSON lines.
    #[arg(long, env = "SELVEDGE_LOG_JSON", global = true)]
    log_json: bool,
    /// Serve Prometheus metrics (`GET /metrics`, plain HTTP) on this address.
    #[arg(long, env = "SELVEDGE_METRICS_LISTEN", global = true)]
    metrics_listen: Option<SocketAddr>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Serve the /client/v4 API and internal endpoints.
    Api(Box<ApiArgs>),
    /// Serve the binding data service (KV).
    Data(DataArgs),
    /// Run workers: one workerd process per account.
    Agent(Box<AgentArgs>),
    /// Route requests by hostname to runners.
    Gateway(GatewayArgs),
    /// Start and stop container instances for runners (RFC 0002).
    Containers(Box<ContainersArgs>),
    /// Run every role in one process (the minimal profile).
    All(Box<AllArgs>),
    /// Apply database migrations and exit.
    Migrate(DbArgs),
    /// Administrative commands.
    #[command(subcommand)]
    Admin(AdminCommand),
}

#[derive(Args, Clone)]
struct DbArgs {
    /// PostgreSQL URL.
    #[arg(long, env = "SELVEDGE_DATABASE_URL")]
    database_url: String,
    #[arg(long, env = "SELVEDGE_DATABASE_POOL", default_value_t = 16)]
    database_pool: usize,
}

#[derive(Args, Clone)]
struct InternalArgs {
    /// Shared secret between platform components.
    #[arg(long, env = "SELVEDGE_INTERNAL_TOKEN", hide_env_values = true)]
    internal_token: String,
}

#[derive(Args, Clone)]
struct ApiArgs {
    #[command(flatten)]
    db: DbArgs,
    #[command(flatten)]
    internal: InternalArgs,
    #[arg(long, env = "SELVEDGE_API_LISTEN", default_value = "0.0.0.0:8787")]
    listen: SocketAddr,
    /// The internal endpoints for agents and gateways, with mTLS. With mTLS
    /// on, the public listener does not serve them.
    #[arg(long, env = "SELVEDGE_API_INTERNAL_LISTEN")]
    internal_listen: Option<SocketAddr>,
    /// Where module bytes live: s3://bucket/prefix, file:///dir or memory://.
    #[arg(long, env = "SELVEDGE_BLOB_URL")]
    blob_url: String,
    /// 64 hex characters; encrypts secrets at rest.
    #[arg(long, env = "SELVEDGE_MASTER_KEY", hide_env_values = true)]
    master_key: String,
    /// A platform admin token to create if missing.
    #[arg(long, env = "SELVEDGE_ADMIN_TOKEN", hide_env_values = true)]
    admin_token: Option<String>,
    /// Zone for <script>.<subdomain>.<zone> hostnames.
    #[arg(long, env = "SELVEDGE_WORKERS_DEV_ZONE")]
    workers_dev_zone: Option<String>,
    /// Zone for public bucket URLs, pub-<id>.<zone> (like r2.dev); the data
    /// service's R2 S3 listener serves them.
    #[arg(long, env = "SELVEDGE_R2_DEV_ZONE")]
    r2_dev_zone: Option<String>,
    /// Dedicated AI Gateway hostname (e.g. `ai.example.com`, RFC 0014).
    #[arg(long, env = "SELVEDGE_AI_GATEWAY_HOST")]
    ai_gateway_host: Option<String>,
    /// The gateway, for API requests into account processes (D1 queries).
    #[arg(long, env = "SELVEDGE_GATEWAY_URL")]
    gateway_url: Option<String>,
    #[command(flatten)]
    registry: RegistryArgs,
    #[command(flatten)]
    dash: DashArgs,
    #[command(flatten)]
    workers_ingress: WorkersIngressArgs,
    #[command(flatten)]
    quotas: DefaultQuotaArgs,
    #[command(flatten)]
    drain: DrainArgs,
}

/// Platform-wide default per-account quotas (`0` means unlimited, RFC 0006).
#[derive(Args, Clone)]
struct DefaultQuotaArgs {
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_SCRIPTS", default_value_t = 0)]
    default_max_scripts: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_KV_NAMESPACES", default_value_t = 0)]
    default_max_kv_namespaces: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_D1_DATABASES", default_value_t = 0)]
    default_max_d1_databases: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_R2_BUCKETS", default_value_t = 0)]
    default_max_r2_buckets: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_QUEUES", default_value_t = 0)]
    default_max_queues: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_ACCESS_APPS", default_value_t = 0)]
    default_max_access_apps: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_REQUESTS_PER_MINUTE", default_value_t = 0)]
    default_requests_per_minute: u32,
    #[arg(long, env = "SELVEDGE_DEFAULT_MAX_LOG_EVENTS_PER_DAY", default_value_t = 0)]
    default_max_log_events_per_day: u32,
    /// Days to retain persisted Workers Logs & Trace Spans (dropped via O(1) partition DROP).
    #[arg(long, env = "SELVEDGE_OBSERVABILITY_RETENTION_DAYS", default_value_t = 7)]
    observability_retention_days: i32,
}

/// Automatic Kubernetes Ingress and TLS for per-account `workers.dev` wildcard
/// domains (RFC 0004). Opt-in; runs in the `api` process.
#[derive(Args, Clone)]
struct WorkersIngressArgs {
    /// Automatically reconcile a Kubernetes Ingress for each account's
    /// `*.<subdomain>.<workersDevZone>` once it publishes a `workers.dev` Worker.
    #[arg(
        long,
        env = "SELVEDGE_WORKERS_INGRESS_ENABLED",
        default_value_t = false,
        action = clap::ArgAction::Set
    )]
    workers_ingress_enabled: bool,
    /// Kubernetes IngressClass name for generated Ingresses.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_CLASS")]
    workers_ingress_class: Option<String>,
    /// cert-manager ClusterIssuer or Issuer name attached via annotation.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_ISSUER_NAME")]
    workers_ingress_issuer_name: Option<String>,
    /// `ClusterIssuer` or `Issuer`.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_ISSUER_KIND", default_value = "ClusterIssuer")]
    workers_ingress_issuer_kind: String,
    /// Prefix for generated Ingress and TLS Secret names (`<prefix>-<account>`).
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_PREFIX", default_value = "slv-acct")]
    workers_ingress_prefix: String,
    /// Helm release / instance name stamped on managed Ingress labels.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_INSTANCE", default_value = "selvedge")]
    workers_ingress_instance: String,
    /// Kubernetes Service name for the Selvedge gateway backend.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_GATEWAY_SERVICE", default_value = "selvedge-gateway")]
    workers_ingress_gateway_service: String,
    /// Kubernetes Service port for the Selvedge gateway backend.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_GATEWAY_PORT", default_value_t = 80)]
    workers_ingress_gateway_port: u16,
    /// Extra Ingress annotations as a JSON object (`{"k":"v"}`).
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_ANNOTATIONS")]
    workers_ingress_annotations: Option<String>,
    /// Extra Ingress labels as a JSON object (`{"k":"v"}`).
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_LABELS")]
    workers_ingress_labels: Option<String>,
    /// Periodic reconciliation interval in seconds.
    #[arg(long, env = "SELVEDGE_WORKERS_INGRESS_INTERVAL", default_value_t = 30)]
    workers_ingress_interval: u64,
}

/// The web dashboard (RFC 0003): its own listener, for its own domain.
#[derive(Args, Clone)]
struct DashArgs {
    /// Serve the dashboard here. It takes only session cookies, never Bearer
    /// tokens; put it behind its own domain.
    #[arg(long, env = "SELVEDGE_DASH_LISTEN")]
    dash_listen: Option<SocketAddr>,
    /// The dashboard's public URL, e.g. https://dash.example.com. Requests
    /// must come from its origin; the OpenID Connect provider redirects to
    /// <url>/auth/callback.
    #[arg(long, env = "SELVEDGE_DASH_URL")]
    dash_url: Option<String>,
    /// The built dashboard (dash/dist).
    #[arg(long, env = "SELVEDGE_DASH_DIR")]
    dash_dir: Option<PathBuf>,
    /// Allow logging in with an API token.
    #[arg(long, env = "SELVEDGE_DASH_TOKEN_LOGIN", default_value_t = true, action = clap::ArgAction::Set)]
    dash_token_login: bool,
    /// Automatically create a personal account on first OIDC login when a
    /// non-admin user has no accounts yet.
    #[arg(
        long,
        env = "SELVEDGE_DASH_AUTO_CREATE_ACCOUNT",
        default_value_t = true,
        action = clap::ArgAction::Set
    )]
    dash_auto_create_account: bool,
    /// End a session after this many idle seconds.
    #[arg(long, env = "SELVEDGE_DASH_SESSION_IDLE", default_value_t = 8 * 3600)]
    dash_session_idle: u64,
    /// End a session this many seconds after login, idle or not.
    #[arg(long, env = "SELVEDGE_DASH_SESSION_MAX", default_value_t = 24 * 3600)]
    dash_session_max: u64,
    /// The OpenID Connect issuer, e.g. https://id.example.com/realms/main.
    #[arg(long, env = "SELVEDGE_OIDC_ISSUER")]
    oidc_issuer: Option<String>,
    #[arg(long, env = "SELVEDGE_OIDC_CLIENT_ID")]
    oidc_client_id: Option<String>,
    /// Empty for a public client.
    #[arg(long, env = "SELVEDGE_OIDC_CLIENT_SECRET", hide_env_values = true)]
    oidc_client_secret: Option<String>,
    /// The provider's name on the login button.
    #[arg(long, env = "SELVEDGE_OIDC_NAME", default_value = "SSO")]
    oidc_name: String,
    #[arg(long, env = "SELVEDGE_OIDC_SCOPES", value_delimiter = ',', default_value = "openid,email,profile")]
    oidc_scopes: Vec<String>,
    /// The claim with the user's groups; a dotted path reaches into objects
    /// (realm_access.roles).
    #[arg(long, env = "SELVEDGE_OIDC_GROUPS_CLAIM", default_value = "groups")]
    oidc_groups_claim: String,
    /// Members of these groups are platform admins.
    #[arg(long, env = "SELVEDGE_OIDC_ADMIN_GROUPS", value_delimiter = ',')]
    oidc_admin_groups: Vec<String>,
    /// People with these verified emails are platform admins.
    #[arg(long, env = "SELVEDGE_OIDC_ADMIN_EMAILS", value_delimiter = ',')]
    oidc_admin_emails: Vec<String>,
    /// Trust the provider's `email` claim even when `email_verified` is omitted
    /// or false (for internal providers that do not emit `email_verified`).
    #[arg(
        long,
        env = "SELVEDGE_OIDC_TRUST_UNVERIFIED_EMAIL",
        default_value_t = false,
        action = clap::ArgAction::Set
    )]
    oidc_trust_unverified_email: bool,
}

/// The dashboard's router, if its listener is configured.
fn dash_router(a: &DashArgs, state: &Arc<ApiState>) -> Result<Option<(SocketAddr, axum::Router)>> {
    let Some(listen) = a.dash_listen else { return Ok(None) };
    let url = a.dash_url.as_deref().context("--dash-listen needs --dash-url, the dashboard's public URL")?;
    let url = url::Url::parse(url).with_context(|| format!("parsing --dash-url {url}"))?;
    let nonempty = |v: &[String]| v.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
    let oidc = match a.oidc_issuer.as_deref().filter(|i| !i.is_empty()) {
        None => None,
        Some(issuer) => Some(selvedge_server::dash::OidcConfig {
            issuer: issuer.to_owned(),
            client_id: a
                .oidc_client_id
                .clone()
                .filter(|c| !c.is_empty())
                .context("--oidc-issuer needs --oidc-client-id")?,
            client_secret: a.oidc_client_secret.clone().filter(|s| !s.is_empty()),
            name: a.oidc_name.clone(),
            scopes: nonempty(&a.oidc_scopes),
            groups_claim: a.oidc_groups_claim.clone(),
            admin_groups: nonempty(&a.oidc_admin_groups),
            admin_emails: nonempty(&a.oidc_admin_emails),
            trust_unverified_email: a.oidc_trust_unverified_email,
        }),
    };
    if oidc.is_none() && !a.dash_token_login {
        anyhow::bail!("the dashboard needs --oidc-issuer or token login: nobody could log in");
    }
    let dash = selvedge_server::dash::Dash::new(
        selvedge_server::dash::DashConfig {
            url,
            static_dir: a.dash_dir.clone(),
            token_login: a.dash_token_login,
            auto_create_account: a.dash_auto_create_account,
            session_idle: Duration::from_secs(a.dash_session_idle),
            session_max: Duration::from_secs(a.dash_session_max),
            oidc,
        },
        state.clone(),
    )?;
    Ok(Some((listen, selvedge_server::dash::router(dash))))
}

#[derive(Args, Clone)]
struct DrainArgs {
    /// Seconds to keep accepting connections after SIGTERM before closing
    /// the listener: a Service sends new connections to a stopping pod until
    /// its endpoints update. Not used by `all`.
    #[arg(long, env = "SELVEDGE_DRAIN_DELAY", default_value_t = 5)]
    drain_delay: u64,
}

/// Containers in the API: the image registry it is the token service of.
#[derive(Args, Clone)]
struct RegistryArgs {
    /// The container image registry's host (and port), as image names carry
    /// it. Enables the containers API; images live under <host>/<account id>/.
    #[arg(long, env = "SELVEDGE_REGISTRY_HOST")]
    registry_host: Option<String>,
    /// Where the API reaches the registry, to delete a deleted application's
    /// images. Default: https://<registry host>.
    #[arg(long, env = "SELVEDGE_REGISTRY_URL")]
    registry_url: Option<String>,
    /// PEM file with the ECDSA P-256 key that signs registry tokens.
    #[arg(long, env = "SELVEDGE_REGISTRY_TOKEN_KEY")]
    registry_token_key: Option<PathBuf>,
    /// PEM file with that key's certificate; the registry trusts it
    /// (`auth.token.rootcertbundle`).
    #[arg(long, env = "SELVEDGE_REGISTRY_TOKEN_CERT")]
    registry_token_cert: Option<PathBuf>,
    /// `auth.token.issuer` in the registry's configuration.
    #[arg(long, env = "SELVEDGE_REGISTRY_TOKEN_ISSUER", default_value = "selvedge")]
    registry_token_issuer: String,
    /// `auth.token.service` in the registry's configuration.
    #[arg(long, env = "SELVEDGE_REGISTRY_TOKEN_SERVICE", default_value = "selvedge-registry")]
    registry_token_service: String,
    /// The most vCPUs one container instance may ask for.
    #[arg(long, env = "SELVEDGE_CONTAINER_MAX_VCPU", default_value_t = 4.0)]
    container_max_vcpu: f64,
    /// The most memory one container instance may ask for, in MiB.
    #[arg(long, env = "SELVEDGE_CONTAINER_MAX_MEMORY_MIB", default_value_t = 12288)]
    container_max_memory_mib: u64,
    /// The most disk one container instance may ask for, in MB.
    #[arg(long, env = "SELVEDGE_CONTAINER_MAX_DISK_MB", default_value_t = 20000)]
    container_max_disk_mb: u64,
    /// The containers controller, for reading live container instance state.
    #[arg(long, env = "SELVEDGE_CONTAINERS_URL")]
    containers_url: Option<String>,
}

#[derive(Args, Clone)]
struct ContainersArgs {
    #[command(flatten)]
    db: DbArgs,
    #[command(flatten)]
    internal: InternalArgs,
    #[arg(long, env = "SELVEDGE_CONTAINERS_LISTEN", default_value = "0.0.0.0:8792")]
    listen: SocketAddr,
    #[command(flatten)]
    instances: InstanceArgs,
    /// Where instances run: `kubernetes` (pods in this pod's namespace) or
    /// `docker` (a local daemon; one node, no sandbox).
    #[arg(long, env = "SELVEDGE_CONTAINERS_BACKEND", default_value = "kubernetes")]
    backend: String,
    #[arg(long, env = "SELVEDGE_CONTAINERS_DOCKER_SOCKET", default_value = "/var/run/docker.sock")]
    docker_socket: PathBuf,
    /// The RuntimeClass instances run in: the sandbox between tenants'
    /// containers and the node. Empty uses the cluster's default runtime,
    /// which shares the node's kernel: only for images you trust.
    #[arg(long, env = "SELVEDGE_CONTAINERS_RUNTIME_CLASS", default_value = "kata-qemu")]
    runtime_class: String,
    /// An image with `sh` and `curl`, for an instance's setup step.
    #[arg(long, env = "SELVEDGE_CONTAINERS_SETUP_IMAGE", default_value = "curlimages/curl:8.11.1")]
    setup_image: String,
    /// JSON merged into every instance's pod spec (nodeSelector,
    /// tolerations, priorityClassName, ...). What Selvedge sets wins.
    #[arg(long, env = "SELVEDGE_CONTAINERS_POD_TEMPLATE")]
    pod_template: Option<String>,
    /// Labels a pod must carry to be accepted as a runner, `k=v,k=v`.
    #[arg(
        long,
        env = "SELVEDGE_CONTAINERS_RUNNER_SELECTOR",
        default_value = "app.kubernetes.io/component=runner"
    )]
    runner_selector: String,
}

/// What both ways of running the controller share.
#[derive(Args, Clone)]
struct InstanceArgs {
    /// The container image registry's host, as for the API.
    #[arg(
        id = "containers_registry_host",
        long = "containers-registry-host",
        env = "SELVEDGE_REGISTRY_HOST"
    )]
    registry_host: Option<String>,
    /// The egress sidecar every instance runs (cloudflare/proxy-everything).
    #[arg(
        long = "containers-sidecar-image",
        env = "SELVEDGE_CONTAINERS_SIDECAR_IMAGE",
        default_value = "cloudflare/proxy-everything:main@sha256:0e2e951e947d3ec57f29afdb873dde0530fdf3f719bdca2a6a4d65b8e7fe0a41"
    )]
    sidecar_image: String,
    /// Resolvers for containers' DNS queries.
    #[arg(
        long = "containers-dns",
        env = "SELVEDGE_CONTAINERS_DNS",
        value_delimiter = ',',
        default_value = "1.1.1.1,8.8.8.8"
    )]
    dns: Vec<String>,
    /// Names this installation's instances (the Helm release).
    #[arg(long = "containers-instance", env = "SELVEDGE_INSTANCE", default_value = "selvedge")]
    instance: String,
    /// Most container instances an account may run at once.
    #[arg(
        long = "containers-account-instances",
        env = "SELVEDGE_CONTAINERS_ACCOUNT_INSTANCES",
        default_value_t = 20
    )]
    account_instances: usize,
    /// Most container instances in the installation (0: no limit).
    #[arg(
        long = "containers-total-instances",
        env = "SELVEDGE_CONTAINERS_TOTAL_INSTANCES",
        default_value_t = 0
    )]
    total_instances: usize,
}

/// Containers in the agent.
#[derive(Args, Clone)]
struct AgentContainerArgs {
    /// The containers controller. Enables Durable Objects' containers.
    #[arg(long, env = "SELVEDGE_CONTAINERS_URL")]
    containers_url: Option<String>,
    /// Where the agent takes containers' outbound connections; instances
    /// must reach this port on the runner.
    #[arg(long, env = "SELVEDGE_CONTAINER_EGRESS_LISTEN", default_value = "0.0.0.0:8791")]
    container_egress_listen: SocketAddr,
    /// This runner's name: its pod's name on Kubernetes.
    #[arg(long, env = "SELVEDGE_RUNNER_NAME")]
    runner_name: Option<String>,
    /// Seconds a container instance may take to start.
    #[arg(long, env = "SELVEDGE_CONTAINER_START_TIMEOUT", default_value_t = 300)]
    container_start_timeout: u64,
}

#[derive(Args, Clone)]
struct DataArgs {
    #[command(flatten)]
    db: DbArgs,
    #[command(flatten)]
    internal: InternalArgs,
    #[arg(long, env = "SELVEDGE_DATA_LISTEN", default_value = "0.0.0.0:8788")]
    listen: SocketAddr,
    /// Where R2 object bytes live (the same store as the API's blobs).
    #[arg(long, env = "SELVEDGE_BLOB_URL")]
    blob_url: String,
    /// The gateway, for delivering Cron Triggers.
    #[arg(long, env = "SELVEDGE_GATEWAY_URL")]
    gateway_url: Option<String>,
    /// Serve R2's S3-compatible API here (path-style), e.g. 0.0.0.0:8790.
    /// Public buckets are served here too.
    #[arg(long, env = "SELVEDGE_R2_S3_LISTEN")]
    r2_s3_listen: Option<SocketAddr>,
    /// Zone for public bucket URLs, pub-<id>.<zone>, as the API names them.
    #[arg(long, env = "SELVEDGE_R2_DEV_ZONE")]
    r2_dev_zone: Option<String>,
    /// The R2 S3 endpoint's domain, for virtual-hosted requests
    /// (<bucket>.<domain>); path-style requests work either way.
    #[arg(long, env = "SELVEDGE_R2_S3_DOMAIN")]
    r2_s3_domain: Option<String>,
    #[command(flatten)]
    drain: DrainArgs,
}

#[derive(Args, Clone)]
struct AgentArgs {
    #[command(flatten)]
    internal: InternalArgs,
    #[arg(long, env = "SELVEDGE_AGENT_LISTEN", default_value = "0.0.0.0:8789")]
    listen: SocketAddr,
    #[arg(long, env = "SELVEDGE_API_URL", default_value = "http://127.0.0.1:8787")]
    api_url: String,
    /// Optional direct gateway URL for `env.AI` bindings (RFC 0014; defaults to API mTLS relay).
    #[arg(long, env = "SELVEDGE_AI_GATEWAY_URL")]
    ai_gateway_url: Option<String>,
    /// Dedicated AI Gateway hostname (e.g. `ai.example.com`). Automatically
    /// allowlisted for tenant `fetch()` outbound calls.
    #[arg(long, env = "SELVEDGE_AI_GATEWAY_HOST")]
    ai_gateway_host: Option<String>,
    /// Comma-separated or repeatable domain patterns (`llm.corp.internal`,
    /// `*.corp.internal`) allowed for tenant `fetch()` even if they resolve to
    /// private/local IPs.
    #[arg(long = "outbound-allow-domain", env = "SELVEDGE_OUTBOUND_ALLOW_DOMAINS", value_delimiter = ',')]
    outbound_allow_domains: Vec<String>,
    /// The data service, host:port.
    #[arg(long, env = "SELVEDGE_DATA_ADDR", default_value = "127.0.0.1:8788")]
    data_addr: String,
    /// The official workerd binary.
    #[arg(long, env = "SELVEDGE_WORKERD", default_value = "workerd")]
    workerd: PathBuf,
    #[arg(long, env = "SELVEDGE_STATE_DIR", default_value = "/var/lib/selvedge")]
    state_dir: PathBuf,
    /// Keep short: Unix socket paths must fit in 107 bytes.
    #[arg(long, env = "SELVEDGE_RUN_DIR", default_value = "/run/selvedge")]
    run_dir: PathBuf,
    /// Stop an account's process after this many idle seconds.
    #[arg(long, env = "SELVEDGE_IDLE_TIMEOUT", default_value_t = 600)]
    idle_timeout: u64,
    /// Bucket for Durable Objects (workerd cluster mode): s3://bucket/prefix.
    #[arg(long, env = "SELVEDGE_DO_BUCKET")]
    do_bucket: Option<String>,
    /// key=value bucket options (aws_endpoint=..., aws_region=...). Repeatable.
    #[arg(long = "do-bucket-option", env = "SELVEDGE_DO_BUCKET_OPTIONS", value_delimiter = ',')]
    do_bucket_options: Vec<String>,
    /// IP workerd binds its cluster port on; peers must reach it (the pod IP).
    #[arg(long, env = "SELVEDGE_CLUSTER_HOST", default_value = "127.0.0.1")]
    cluster_host: String,
    /// Secret shared by all agents; per-account cluster keys derive from it.
    #[arg(long, env = "SELVEDGE_CLUSTER_SECRET", hide_env_values = true)]
    cluster_secret: Option<String>,
    /// Allow Durable Objects without a bucket. Only safe with a single runner.
    #[arg(long, env = "SELVEDGE_ALLOW_LOCAL_DURABLE_OBJECTS")]
    allow_local_durable_objects: bool,
    /// Seconds to keep serving, unhealthy, after SIGTERM before draining.
    #[arg(long, env = "SELVEDGE_DRAIN_DELAY", default_value_t = 5)]
    drain_delay: u64,
    /// Run each account's workerd as its own Linux user, with UIDs from this
    /// range (`first-last`, e.g. 10000-59999). Needs root with CAP_SETUID,
    /// CAP_SETGID, CAP_CHOWN, CAP_DAC_OVERRIDE, CAP_FOWNER, CAP_KILL and CAP_SYS_NICE.
    #[arg(long, env = "SELVEDGE_ACCOUNT_UIDS")]
    account_uids: Option<String>,
    /// Process isolation mode: `worker` (hybrid per-worker processes, default)
    /// or `account` (legacy single process per account).
    #[arg(long, env = "SELVEDGE_ISOLATION_MODE", default_value = "worker")]
    isolation_mode: selvedge_server::agent::IsolationMode,
    /// Memory limit per supervised process, in MiB (0: no CPU, memory or
    /// process limits).
    #[arg(long, env = "SELVEDGE_ACCOUNT_MEMORY_MB", default_value_t = 1024)]
    account_memory_mb: u64,
    /// CPUs an account process may use.
    #[arg(long, env = "SELVEDGE_ACCOUNT_CPUS", default_value_t = 1.0)]
    account_cpus: f64,
    /// Processes and threads per account process.
    #[arg(long, env = "SELVEDGE_ACCOUNT_PIDS", default_value_t = 1024)]
    account_pids: u64,
    /// Local disk for cached static assets, in MiB.
    #[arg(long, env = "SELVEDGE_ASSET_CACHE_MB", default_value_t = 1024)]
    asset_cache_mb: u64,
    /// Kill an account process that has not answered a health probe for this
    /// many seconds, e.g. one stuck in an endless loop (0: never).
    #[arg(long, env = "SELVEDGE_HANG_TIMEOUT", default_value_t = 30)]
    hang_timeout: u64,
    #[command(flatten)]
    containers: AgentContainerArgs,
}

#[derive(Args, Clone)]
struct GatewayArgs {
    #[command(flatten)]
    internal: InternalArgs,
    #[arg(long, env = "SELVEDGE_GATEWAY_LISTEN", default_value = "0.0.0.0:8080")]
    listen: SocketAddr,
    /// For the API and data service's requests into account processes, with
    /// mTLS. With mTLS on, the public listener does not route those.
    #[arg(long, env = "SELVEDGE_GATEWAY_INTERNAL_LISTEN")]
    internal_listen: Option<SocketAddr>,
    #[arg(long, env = "SELVEDGE_API_URL", default_value = "http://127.0.0.1:8787")]
    api_url: String,
    /// Runner agents, host:port, comma separated.
    #[arg(long, env = "SELVEDGE_RUNNERS", value_delimiter = ',')]
    runners: Vec<String>,
    /// A DNS name resolving to every runner (headless Service), with --runner-port.
    #[arg(long, env = "SELVEDGE_RUNNER_DNS")]
    runner_dns: Option<String>,
    #[arg(long, env = "SELVEDGE_RUNNER_PORT", default_value_t = 8789)]
    runner_port: u16,
    /// How many runners serve each worker/account by default.
    #[arg(long, env = "SELVEDGE_REPLICAS", default_value_t = 2)]
    replicas: usize,
    /// Bounded-load scale-out threshold: when every runner in the active set
    /// has at least this many in-flight requests for a worker, overflow to
    /// additional ranked runners (0 disables dynamic scale-out).
    #[arg(long, env = "SELVEDGE_SCALE_INFLIGHT_THRESHOLD", default_value_t = 16)]
    scale_inflight_threshold: usize,
    /// Trust X-Forwarded-For/-Proto from the load balancer in front.
    #[arg(long, env = "SELVEDGE_TRUST_FORWARDED")]
    trust_forwarded: bool,
    /// Fill a request.cf field from a header the load balancer sets, e.g.
    /// country=x-geo-country. Repeatable; needs --trust-forwarded.
    #[arg(long = "cf-header", env = "SELVEDGE_CF_HEADERS", value_delimiter = ',')]
    cf_headers: Vec<String>,
    /// request.cf.colo: a name for this site.
    #[arg(long, env = "SELVEDGE_COLO")]
    colo: Option<String>,
    /// Optional MaxMind `.mmdb` databases (City/Country/ASN) for built-in GeoIP enrichment.
    #[arg(long = "geoip-db", env = "SELVEDGE_GEOIP_DB", value_delimiter = ',')]
    geoip_dbs: Vec<PathBuf>,
    /// In-memory HTTP edge cache budget in MiB (`0` disables gateway edge caching).
    #[arg(long, env = "SELVEDGE_EDGE_CACHE_MB", default_value_t = 64)]
    edge_cache_mb: usize,
    /// Seconds to keep serving, unhealthy, after SIGTERM before draining.
    #[arg(long, env = "SELVEDGE_DRAIN_DELAY", default_value_t = 5)]
    drain_delay: u64,
    /// Dedicated AI Gateway hostname (e.g. `ai.example.com`, RFC 0014).
    #[arg(long, env = "SELVEDGE_AI_GATEWAY_HOST")]
    ai_gateway_host: Option<String>,
    /// Idle read timeout in seconds between SSE chunks for upstream LLMs (RFC 0014).
    #[arg(long, env = "SELVEDGE_AI_GATEWAY_IDLE_READ_TIMEOUT", default_value_t = 120)]
    ai_gateway_idle_read_timeout: u64,
}

#[derive(Args, Clone)]
struct AllArgs {
    #[command(flatten)]
    api: ApiArgs,
    #[arg(long, env = "SELVEDGE_DATA_LISTEN", default_value = "127.0.0.1:8788")]
    data_listen: SocketAddr,
    #[arg(long, env = "SELVEDGE_AGENT_LISTEN", default_value = "127.0.0.1:8789")]
    agent_listen: SocketAddr,
    /// Serve R2's S3-compatible API here (path-style).
    #[arg(long, env = "SELVEDGE_R2_S3_LISTEN")]
    r2_s3_listen: Option<SocketAddr>,
    #[arg(long, env = "SELVEDGE_GATEWAY_LISTEN", default_value = "0.0.0.0:8080")]
    gateway_listen: SocketAddr,
    /// Idle read timeout in seconds between SSE chunks for upstream LLMs (RFC 0014).
    #[arg(long, env = "SELVEDGE_AI_GATEWAY_IDLE_READ_TIMEOUT", default_value_t = 120)]
    ai_gateway_idle_read_timeout: u64,
    /// Comma-separated or repeatable domain patterns (`llm.corp.internal`,
    /// `*.corp.internal`) allowed for tenant `fetch()` even if they resolve to
    /// private/local IPs.
    #[arg(long = "outbound-allow-domain", env = "SELVEDGE_OUTBOUND_ALLOW_DOMAINS", value_delimiter = ',')]
    outbound_allow_domains: Vec<String>,
    /// Trust X-Forwarded-For/-Proto from a reverse proxy (e.g. Caddy / Nginx) in front.
    #[arg(long, env = "SELVEDGE_TRUST_FORWARDED")]
    trust_forwarded: bool,
    /// Optional MaxMind `.mmdb` databases (City/Country/ASN) for built-in GeoIP enrichment.
    #[arg(long = "geoip-db", env = "SELVEDGE_GEOIP_DB", value_delimiter = ',')]
    geoip_dbs: Vec<PathBuf>,
    /// In-memory HTTP edge cache budget in MiB (`0` disables gateway edge caching).
    #[arg(long, env = "SELVEDGE_EDGE_CACHE_MB", default_value_t = 64)]
    edge_cache_mb: usize,
    /// request.cf.colo: a name for this site.
    #[arg(long, env = "SELVEDGE_COLO")]
    colo: Option<String>,
    #[arg(long, env = "SELVEDGE_WORKERD", default_value = "workerd")]
    workerd: PathBuf,
    #[arg(long, env = "SELVEDGE_STATE_DIR", default_value = "/var/lib/selvedge")]
    state_dir: PathBuf,
    #[arg(long, env = "SELVEDGE_RUN_DIR", default_value = "/run/selvedge")]
    run_dir: PathBuf,
    #[arg(long, env = "SELVEDGE_DO_BUCKET")]
    do_bucket: Option<String>,
    #[arg(long = "do-bucket-option", env = "SELVEDGE_DO_BUCKET_OPTIONS", value_delimiter = ',')]
    do_bucket_options: Vec<String>,
    #[arg(long, env = "SELVEDGE_CLUSTER_SECRET", hide_env_values = true)]
    cluster_secret: Option<String>,
    /// Run each account's workerd as its own Linux user (see `agent --help`).
    #[arg(long, env = "SELVEDGE_ACCOUNT_UIDS")]
    account_uids: Option<String>,
    /// Process isolation mode: `worker` (default) or `account` (legacy).
    #[arg(long, env = "SELVEDGE_ISOLATION_MODE", default_value = "worker")]
    isolation_mode: selvedge_server::agent::IsolationMode,
    /// Memory limit per supervised process, in MiB (0: no limits).
    #[arg(long, env = "SELVEDGE_ACCOUNT_MEMORY_MB", default_value_t = 1024)]
    account_memory_mb: u64,
    /// CPUs an account process may use.
    #[arg(long, env = "SELVEDGE_ACCOUNT_CPUS", default_value_t = 1.0)]
    account_cpus: f64,
    /// Kill a hung account process after this many seconds (see `agent --help`).
    #[arg(long, env = "SELVEDGE_HANG_TIMEOUT", default_value_t = 30)]
    hang_timeout: u64,
    /// Run Durable Objects' containers on this Docker daemon. Containers
    /// share the host's kernel: only for images you trust. Needs
    /// --registry-host.
    #[arg(long, env = "SELVEDGE_CONTAINERS_DOCKER_SOCKET")]
    containers_docker_socket: Option<PathBuf>,
    #[arg(long, env = "SELVEDGE_CONTAINERS_LISTEN", default_value = "127.0.0.1:8792")]
    containers_listen: SocketAddr,
    /// Where containers' outbound connections arrive: an address the Docker
    /// bridge reaches.
    #[arg(long, env = "SELVEDGE_CONTAINER_EGRESS_LISTEN", default_value = "0.0.0.0:8791")]
    container_egress_listen: SocketAddr,
    #[command(flatten)]
    instances: InstanceArgs,
}

#[derive(Subcommand)]
enum AdminCommand {
    /// Create an account and print its id and an account API token.
    CreateAccount {
        #[command(flatten)]
        db: DbArgs,
        name: String,
    },
}

fn init_logging(json: bool) {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt().with_env_filter(filter);
    if json {
        builder.json().init();
    } else {
        builder.init();
    }
}

async fn shutdown_signal() {
    let ctrl_c = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .expect("SIGTERM handler");
        tokio::select! {
            _ = ctrl_c => {}
            _ = term.recv() => {}
        }
    }
    #[cfg(not(unix))]
    let _ = ctrl_c.await;
    tracing::info!("shutting down");
}

/// The shutdown signal, then `delay` more of accepting connections: until
/// the Service's endpoints drop this pod, connections still arrive, and a
/// closed listener refuses them.
async fn shutdown_after(delay: Duration) {
    shutdown_signal().await;
    if !delay.is_zero() {
        tracing::info!(?delay, "still accepting connections before closing the listener");
        tokio::time::sleep(delay).await;
    }
}

async fn open_db(args: &DbArgs) -> Result<Db> {
    let db = Db::connect(&args.database_url, args.database_pool).await?;
    db.migrate().await?;
    Ok(db)
}

fn blob_options() -> Vec<(String, String)> {
    // object_store reads AWS_* itself; nothing extra by default.
    vec![]
}

async fn api_state(args: &ApiArgs) -> Result<Arc<ApiState>> {
    let db = open_db(&args.db).await?;
    if let Some(t) = &args.admin_token {
        db.ensure_admin_token(t).await?;
    }
    let workers_ingress = start_workers_ingress(&db, args)?;
    Ok(Arc::new(ApiState {
        tails: selvedge_server::tail::Hub::start(db.clone()),
        db,
        blobs: Blobs::open(&args.blob_url, &blob_options())?,
        secrets: SecretBox::from_hex(&args.master_key)?,
        internal_token: args.internal.internal_token.clone(),
        workers_dev_zone: args.workers_dev_zone.clone(),
        r2_dev_zone: args.r2_dev_zone.clone(),
        ai_gateway_host: args
            .ai_gateway_host
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(str::to_owned),
        gateway_url: args.gateway_url.as_ref().map(|u| u.trim_end_matches('/').to_owned()),
        containers: containers_config(&args.registry, &args.internal.internal_token)?,
        workers_ingress,
        default_quotas: selvedge_store::quotas::DefaultQuotas {
            max_scripts: args.quotas.default_max_scripts,
            max_kv_namespaces: args.quotas.default_max_kv_namespaces,
            max_d1_databases: args.quotas.default_max_d1_databases,
            max_r2_buckets: args.quotas.default_max_r2_buckets,
            max_queues: args.quotas.default_max_queues,
            max_access_apps: args.quotas.default_max_access_apps,
            requests_per_minute: args.quotas.default_requests_per_minute,
            max_log_events_per_day: args.quotas.default_max_log_events_per_day,
        },
        observability_quota: Arc::new(selvedge_server::workers_obs::DailyLogQuotaTracker::default()),
        dash_url: args.dash.dash_url.as_ref().map(|u| u.trim_end_matches('/').to_owned()),
        http: selvedge_server::tls::reqwest(
            reqwest::Client::builder(),
            &[selvedge_server::tls::Role::Gateway],
        )
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(60))
        .build()?,
    }))
}

fn parse_string_map(raw: Option<&str>, flag: &str) -> Result<std::collections::BTreeMap<String, String>> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None => Ok(std::collections::BTreeMap::new()),
        Some(s) => serde_json::from_str(s).with_context(|| format!("parsing {flag} as a JSON string map")),
    }
}

fn start_workers_ingress(
    db: &Db,
    args: &ApiArgs,
) -> Result<Option<Arc<selvedge_server::ingress::WorkersIngressController>>> {
    let a = &args.workers_ingress;
    if !a.workers_ingress_enabled {
        return Ok(None);
    }
    let zone = args
        .workers_dev_zone
        .clone()
        .filter(|z| !z.trim().is_empty())
        .context("--workers-ingress-enabled requires --workers-dev-zone")?;
    let issuer_kind = selvedge_server::ingress::IssuerKind::parse(&a.workers_ingress_issuer_kind)?;
    let cfg = selvedge_server::ingress::WorkersIngressConfig {
        workers_dev_zone: zone,
        gateway_service: a.workers_ingress_gateway_service.clone(),
        gateway_port: a.workers_ingress_gateway_port,
        ingress_class: a.workers_ingress_class.clone().filter(|s| !s.is_empty()),
        issuer_name: a.workers_ingress_issuer_name.clone().filter(|s| !s.is_empty()),
        issuer_kind,
        name_prefix: a.workers_ingress_prefix.clone(),
        instance: a.workers_ingress_instance.clone(),
        annotations: parse_string_map(
            a.workers_ingress_annotations.as_deref(),
            "--workers-ingress-annotations",
        )?,
        labels: parse_string_map(a.workers_ingress_labels.as_deref(), "--workers-ingress-labels")?,
        reconcile_interval: Duration::from_secs(a.workers_ingress_interval.max(5)),
    };
    let client = Arc::new(selvedge_server::ingress::KubeIngressClient::in_cluster()?);
    tracing::info!(
        zone = %cfg.workers_dev_zone,
        gateway = %cfg.gateway_service,
        issuer = cfg.issuer_name.as_deref().unwrap_or(""),
        "starting per-account workers Ingress reconciler"
    );
    Ok(Some(selvedge_server::ingress::WorkersIngressController::start(db.clone(), cfg, client)))
}

/// The API's part in containers, if a registry is configured.
fn containers_config(
    a: &RegistryArgs,
    internal_token: &str,
) -> Result<Option<selvedge_server::api::containers::ContainersConfig>> {
    use selvedge_server::registry::{Credentials, TokenSigner};
    let Some(host) = a.registry_host.clone().filter(|h| !h.is_empty()) else { return Ok(None) };
    let signer = match (&a.registry_token_key, &a.registry_token_cert) {
        (Some(key), Some(cert)) => Some(TokenSigner::load(
            &std::fs::read_to_string(key).with_context(|| format!("reading {}", key.display()))?,
            &std::fs::read_to_string(cert).with_context(|| format!("reading {}", cert.display()))?,
            a.registry_token_issuer.clone(),
            a.registry_token_service.clone(),
        )?),
        (None, None) => {
            tracing::warn!(
                "--registry-host is set without --registry-token-key and --registry-token-cert: \
                 the registry cannot authenticate pushes and pulls through this API"
            );
            None
        }
        _ => anyhow::bail!("--registry-token-key and --registry-token-cert go together"),
    };
    let controller_http =
        selvedge_server::tls::reqwest(reqwest::Client::builder(), &[selvedge_server::tls::Role::Containers])
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(5))
            .build()?;
    Ok(Some(selvedge_server::api::containers::ContainersConfig {
        registry_url: a
            .registry_url
            .clone()
            .filter(|u| !u.is_empty())
            .unwrap_or_else(|| format!("https://{host}")),
        registry_host: host,
        signer,
        credentials: Credentials::new(internal_token),
        max_instance: selvedge_core::containers::Resources {
            vcpu: a.container_max_vcpu,
            memory_mib: a.container_max_memory_mib,
            disk_mb: a.container_max_disk_mb,
        },
        controller_url: a
            .containers_url
            .clone()
            .filter(|u| !u.is_empty())
            .map(|u| u.trim_end_matches('/').to_owned()),
        controller_http,
    }))
}

/// The containers controller over `backend`.
fn containers_controller(
    db: Db,
    backend: Arc<dyn selvedge_server::containers::Backend>,
    a: &InstanceArgs,
    internal_token: &str,
) -> Result<Arc<selvedge_server::containers::Controller>> {
    let registry_host = a
        .registry_host
        .clone()
        .filter(|h| !h.is_empty())
        .context("containers need the image registry's host (--registry-host, SELVEDGE_REGISTRY_HOST)")?;
    Ok(selvedge_server::containers::Controller::new(
        db,
        backend,
        selvedge_server::containers::Settings {
            registry_host,
            account_instances: a.account_instances,
            total_instances: a.total_instances,
        },
        internal_token.to_owned(),
    ))
}

async fn serve_axum(
    listen: SocketAddr,
    app: axum::Router,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    let listener =
        tokio::net::TcpListener::bind(listen).await.with_context(|| format!("binding {listen}"))?;
    tracing::info!(addr = %listen, "listening");
    // Small responses must not wait for an ACK (Nagle); axum leaves it on.
    let listener = axum::serve::ListenerExt::tap_io(listener, |s: &mut tokio::net::TcpStream| {
        let _ = s.set_nodelay(true);
    });
    axum::serve(listener, app).with_graceful_shutdown(shutdown).await?;
    Ok(())
}

/// Serves an internal-only listener: with mTLS, every client needs a
/// platform certificate of one of `clients`.
async fn serve_axum_internal(
    listen: SocketAddr,
    clients: &'static [selvedge_server::tls::Role],
    app: axum::Router,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> Result<()> {
    if selvedge_server::tls::get().is_none() {
        // Callers' addresses are recorded all the same: the containers
        // controller checks a runner's against its pod's.
        let listener =
            tokio::net::TcpListener::bind(listen).await.with_context(|| format!("binding {listen}"))?;
        tracing::info!(addr = %listen, "listening");
        let listener = axum::serve::ListenerExt::tap_io(listener, |s: &mut tokio::net::TcpStream| {
            let _ = s.set_nodelay(true);
        });
        axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
            .with_graceful_shutdown(shutdown)
            .await?;
        return Ok(());
    }
    let listener =
        tokio::net::TcpListener::bind(listen).await.with_context(|| format!("binding {listen}"))?;
    tracing::info!(addr = %listen, "listening (mTLS)");
    let app = app
        .layer(axum::middleware::from_fn(selvedge_server::tls::health_gate))
        .into_make_service_with_connect_info::<selvedge_server::tls::Peer>();
    axum::serve(selvedge_server::tls::Listener::new(listener, clients)?, app)
        .with_graceful_shutdown(shutdown)
        .await?;
    Ok(())
}

/// With mTLS, the API's public listener refuses the internal endpoints.
async fn refuse_internal(
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    if req.uri().path().starts_with("/internal/") {
        return axum::response::IntoResponse::into_response((axum::http::StatusCode::NOT_FOUND, "not found"));
    }
    next.run(req).await
}

fn agent_config(a: &AgentArgs) -> Result<AgentConfig> {
    let cluster = match (&a.do_bucket, &a.cluster_secret) {
        (Some(bucket), Some(secret)) => Some(AgentCluster {
            bucket: bucket.clone(),
            bucket_options: a.do_bucket_options.clone(),
            bind_host: a.cluster_host.clone(),
            secret: secret.clone(),
        }),
        (Some(_), None) => anyhow::bail!("--do-bucket needs --cluster-secret"),
        _ => None,
    };
    Ok(AgentConfig {
        listen: a.listen,
        api_url: a.api_url.trim_end_matches('/').to_owned(),
        ai_gateway_url: a.ai_gateway_url.as_ref().map(|u| u.trim_end_matches('/').to_owned()),
        ai_gateway_host: a
            .ai_gateway_host
            .as_deref()
            .map(str::trim)
            .filter(|h| !h.is_empty())
            .map(str::to_owned),
        outbound_allow_domains: a.outbound_allow_domains.clone(),
        data_addr: a.data_addr.clone(),
        internal_token: a.internal.internal_token.clone(),
        workerd: a.workerd.clone(),
        state_dir: a.state_dir.clone(),
        run_dir: a.run_dir.clone(),
        idle_timeout: Duration::from_secs(a.idle_timeout),
        cluster,
        allow_local_durable_objects: a.allow_local_durable_objects,
        drain_delay: Duration::from_secs(a.drain_delay),
        asset_cache_bytes: a.asset_cache_mb << 20,
        account_uids: a.account_uids.as_deref().map(selvedge_server::agent::uids::parse_range).transpose()?,
        isolation_mode: a.isolation_mode,
        limits: (a.account_memory_mb > 0).then_some(selvedge_server::agent::limits::Limits {
            memory_bytes: a.account_memory_mb << 20,
            cpus: a.account_cpus,
            pids: a.account_pids,
        }),
        hang_timeout: (a.hang_timeout > 0).then(|| Duration::from_secs(a.hang_timeout)),
        containers: a.containers.containers_url.as_ref().filter(|u| !u.is_empty()).map(|url| {
            selvedge_server::agent::dockershim::ContainersConfig {
                controller_url: url.trim_end_matches('/').to_owned(),
                egress_listen: a.containers.container_egress_listen,
                interceptor_image: "selvedge/container-egress".to_owned(),
                runner: a
                    .containers
                    .runner_name
                    .clone()
                    .or_else(|| std::env::var("HOSTNAME").ok())
                    .filter(|n| !n.is_empty())
                    .unwrap_or_else(|| "runner".to_owned()),
                start_timeout: Duration::from_secs(a.containers.container_start_timeout),
            }
        }),
    })
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    init_logging(cli.log_json);
    selvedge_server::tls::init_from_env()?;
    if matches!(cli.command, Command::All(_)) && selvedge_server::tls::get().is_some() {
        anyhow::bail!(
            "`selvedge all` runs every component in one process; mTLS (SELVEDGE_TLS_*) is for separate ones"
        );
    }
    if let Some(addr) = cli.metrics_listen {
        tokio::spawn(async move {
            if let Err(e) = selvedge_server::metrics::serve(addr).await {
                tracing::error!(error = %format!("{e:#}"), "metrics listener failed");
            }
        });
    }
    match cli.command {
        Command::Migrate(db) => {
            open_db(&db).await?;
            tracing::info!("migrations applied");
        }
        Command::Admin(AdminCommand::CreateAccount { db, name }) => {
            let db = open_db(&db).await?;
            let account = db.create_account(&name).await?;
            let (token_id, token) = db.create_token(Some(&account.id), "initial", None).await?;
            println!(
                "account_id={}\napi_token={token}\nr2_access_key_id={token_id}\nr2_secret_access_key={}",
                account.id,
                selvedge_core::sha256_hex(token.as_bytes())
            );
        }
        Command::Api(args) => {
            let drain = Duration::from_secs(args.drain.drain_delay);
            let state = api_state(&args).await?;
            tokio::spawn(maintain_observability_partitions(
                state.db.clone(),
                args.quotas.observability_retention_days,
            ));
            tokio::spawn(selvedge_server::observability::run_alert_evaluator(
                state.db.clone(),
                state.secrets.clone(),
                state.http.clone(),
            ));
            if let Some((addr, dash)) = dash_router(&args.dash, &state)? {
                tokio::spawn(async move {
                    if let Err(e) = serve_axum(addr, dash, shutdown_after(drain)).await {
                        tracing::error!(error = %format!("{e:#}"), "dashboard listener failed");
                    }
                });
            }
            let router = selvedge_server::api::router(state);
            if selvedge_server::tls::get().is_some() {
                let addr = args
                    .internal_listen
                    .context("mTLS needs --internal-listen for the API's internal endpoints")?;
                let internal = router.clone();
                tokio::spawn(async move {
                    if let Err(e) = serve_axum_internal(
                        addr,
                        selvedge_server::tls::API_INTERNAL_CLIENTS,
                        internal,
                        shutdown_after(drain),
                    )
                    .await
                    {
                        tracing::error!(error = %format!("{e:#}"), "API internal listener failed");
                    }
                });
                // The public listener: everything but the internal endpoints.
                let public = router.layer(axum::middleware::from_fn(refuse_internal));
                serve_axum(args.listen, public, shutdown_after(drain)).await?;
            } else {
                serve_axum(args.listen, router, shutdown_after(drain)).await?;
            }
        }
        Command::Data(args) => {
            let drain = Duration::from_secs(args.drain.drain_delay);
            let db = open_db(&args.db).await?;
            let blobs = Blobs::open(&args.blob_url, &blob_options())?;
            let r2_s3 = args.r2_s3_listen.map(|addr| {
                (
                    addr,
                    Arc::new(selvedge_server::r2s3::S3State {
                        db: db.clone(),
                        blobs: blobs.clone(),
                        r2_dev_zone: args.r2_dev_zone.clone(),
                        domain: args.r2_s3_domain.clone().filter(|d| !d.is_empty()),
                    }),
                )
            });
            let state = selvedge_server::data::DataState::new(
                db.clone(),
                blobs.clone(),
                args.internal.internal_token.clone(),
            );
            tokio::spawn(purge_expired(db.clone()));
            tokio::spawn(collect_garbage(db.clone(), blobs));
            match &args.gateway_url {
                Some(url) => {
                    let d = selvedge_server::dispatch::Dispatcher::new(
                        db.clone(),
                        url.clone(),
                        args.internal.internal_token.clone(),
                    );
                    tokio::spawn(d.run_cron());
                    let q = selvedge_server::queues::QueueDispatcher::new(
                        db,
                        url.clone(),
                        args.internal.internal_token.clone(),
                    );
                    tokio::spawn(q.run());
                }
                None => tracing::warn!(
                    "SELVEDGE_GATEWAY_URL is not set: Cron Triggers and queue consumers will not run"
                ),
            }
            if let Some((addr, s3)) = r2_s3 {
                tokio::spawn(async move {
                    if let Err(e) =
                        serve_axum(addr, selvedge_server::r2s3::router(s3), shutdown_after(drain)).await
                    {
                        tracing::error!(error = %format!("{e:#}"), "R2 S3 API listener failed");
                    }
                });
            }
            serve_axum_internal(
                args.listen,
                selvedge_server::tls::DATA_CLIENTS,
                selvedge_server::data::router(state),
                shutdown_after(drain),
            )
            .await?;
        }
        Command::Agent(args) => {
            selvedge_server::agent::run(agent_config(&args)?, shutdown_signal()).await?;
        }
        Command::Gateway(args) => {
            let runners = match args.runner_dns {
                Some(host) => Runners::Dns { host, port: args.runner_port },
                None => Runners::Static(args.runners),
            };
            selvedge_server::gateway::run(
                GatewayConfig {
                    listen: args.listen,
                    internal_listen: args.internal_listen,
                    api_url: args.api_url.trim_end_matches('/').to_owned(),
                    internal_token: args.internal.internal_token,
                    runners,
                    replicas: args.replicas,
                    scale_inflight_threshold: args.scale_inflight_threshold,
                    trust_forwarded: args.trust_forwarded,
                    cf_headers: {
                        let h = selvedge_server::gateway::parse_cf_headers(&args.cf_headers)?;
                        anyhow::ensure!(
                            h.is_empty() || args.trust_forwarded,
                            "--cf-header reads headers the load balancer sets, so it needs --trust-forwarded"
                        );
                        h
                    },
                    colo: args.colo.filter(|c| !c.is_empty()),
                    geoip_dbs: args.geoip_dbs.into_iter().filter(|p| !p.as_os_str().is_empty()).collect(),
                    edge_cache_mb: args.edge_cache_mb,
                    drain_delay: std::time::Duration::from_secs(args.drain_delay),
                    ai_gateway_host: args.ai_gateway_host.filter(|h| !h.trim().is_empty()),
                    ai_gateway_idle_read_timeout: std::time::Duration::from_secs(
                        args.ai_gateway_idle_read_timeout.max(5),
                    ),
                },
                shutdown_signal(),
            )
            .await?;
        }
        Command::Containers(args) => {
            use selvedge_server::containers::{docker, kube, spec};
            let db = open_db(&args.db).await?;
            let i = &args.instances;
            let backend: Arc<dyn selvedge_server::containers::Backend> = match args.backend.as_str() {
                "kubernetes" => {
                    let template = match &args.pod_template {
                        Some(t) if !t.trim().is_empty() => {
                            serde_json::from_str(t).context("--pod-template is not JSON")?
                        }
                        _ => serde_json::Value::Null,
                    };
                    let mut selector: Vec<(String, String)> = args
                        .runner_selector
                        .split(',')
                        .filter_map(|kv| kv.split_once('='))
                        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
                        .collect();
                    selector.push(("app.kubernetes.io/instance".to_owned(), i.instance.clone()));
                    if args.runtime_class.is_empty() {
                        tracing::warn!(
                            "no RuntimeClass for container instances: they share their node's kernel. \
                             Run only images you trust, or set --runtime-class (e.g. kata-qemu)"
                        );
                    }
                    Arc::new(kube::KubeBackend::in_cluster(
                        spec::PodSettings {
                            runtime_class: args.runtime_class.clone(),
                            sidecar_image: i.sidecar_image.clone(),
                            setup_image: args.setup_image.clone(),
                            dns: i.dns.clone(),
                            template,
                            instance: i.instance.clone(),
                        },
                        selector,
                    )?)
                }
                "docker" => Arc::new(docker::DockerBackend::new(docker::DockerSettings {
                    socket: args.docker_socket.clone(),
                    sidecar_image: i.sidecar_image.clone(),
                    dns: i.dns.clone(),
                    instance: i.instance.clone(),
                })),
                other => anyhow::bail!("unknown --backend `{other}` (kubernetes or docker)"),
            };
            let controller = containers_controller(db, backend, i, &args.internal.internal_token)?;
            tokio::spawn(controller.clone().run());
            serve_axum_internal(
                args.listen,
                selvedge_server::tls::CONTAINERS_CLIENTS,
                selvedge_server::containers::router(controller),
                shutdown_signal(),
            )
            .await?;
        }
        Command::All(args) => run_all(*args).await?,
    }
    Ok(())
}

async fn maintain_observability_partitions(db: Db, retention_days: i32) {
    loop {
        match db.maintain_observability_partitions(retention_days).await {
            Ok((0, 0)) => {}
            Ok((logs, spans)) => tracing::info!(
                dropped_log_partitions = logs,
                dropped_span_partitions = spans,
                retention_days,
                "dropped expired observability daily partitions"
            ),
            Err(e) => tracing::warn!(error = %e, "maintaining observability partitions failed"),
        }
        match db.maintain_ai_gateway_partitions(retention_days).await {
            Ok(0) => {}
            Ok(dropped) => tracing::info!(
                dropped_ai_log_partitions = dropped,
                retention_days,
                "dropped expired AI Gateway daily partitions"
            ),
            Err(e) => tracing::warn!(error = %e, "maintaining AI Gateway partitions failed"),
        }
        tokio::time::sleep(Duration::from_secs(3600)).await;
    }
}

async fn purge_expired(db: Db) {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        match db.kv_purge_expired().await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(n, "purged expired KV entries"),
            Err(e) => tracing::warn!(error = %e, "purging expired KV entries failed"),
        }
        match db.purge_retained_messages().await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(n, "dropped queue messages past their retention period"),
            Err(e) => tracing::warn!(error = %e, "dropping old queue messages failed"),
        }
        match db.purge_old_audit_logs(90).await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(n, "purged old audit logs"),
            Err(e) => tracing::warn!(error = %e, "purging old audit logs failed"),
        }
        match db.purge_old_analytics(30).await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(n, "purged old analytics buckets"),
            Err(e) => tracing::warn!(error = %e, "purging old analytics buckets failed"),
        }
    }
}

/// Deletes object store blobs that nothing references any more, ten minutes
/// after they were released, so reads already streaming them can finish.
async fn collect_garbage(db: Db, blobs: Blobs) {
    // Tests shorten these; operators have no reason to.
    let interval = std::env::var("SELVEDGE_GC_INTERVAL_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(60);
    loop {
        tokio::time::sleep(Duration::from_secs(interval)).await;
        match selvedge_server::r2::collect_garbage(&db, &blobs, 600).await {
            Ok(0) => {}
            Ok(n) => tracing::debug!(n, "deleted unreferenced blobs"),
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "deleting unreferenced blobs failed"),
        }
        // Static asset files no version uses, a day after their last use.
        let grace =
            std::env::var("SELVEDGE_ASSET_GC_GRACE_SECS").ok().and_then(|v| v.parse().ok()).unwrap_or(86_400);
        match db.collect_asset_files(grace, 1000).await {
            Ok(paths) => {
                for p in &paths {
                    if let Err(e) = blobs.delete(p).await {
                        tracing::warn!(error = %format!("{e:#}"), path = %p, "deleting an asset blob failed");
                    }
                }
                if !paths.is_empty() {
                    tracing::info!(n = paths.len(), "deleted unused static asset files");
                }
            }
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "collecting static asset files failed"),
        }
        // R2 lifecycle rules: expired objects and stale multipart uploads.
        match selvedge_server::r2lifecycle::apply(&db).await {
            Ok((0, 0)) => {}
            Ok((deleted, aborted)) => tracing::info!(deleted, aborted, "applied R2 lifecycle rules"),
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "applying R2 lifecycle rules failed"),
        }
        // D1 import and export files whose URLs expired unused.
        match db.take_expired_d1_transfers().await {
            Ok(paths) => {
                for p in &paths {
                    if let Err(e) = blobs.delete(p).await {
                        tracing::warn!(error = %format!("{e:#}"), path = %p, "deleting a D1 transfer file failed");
                    }
                }
            }
            Err(e) => tracing::warn!(error = %format!("{e:#}"), "collecting D1 transfer files failed"),
        }
    }
}

/// Every role in one process, for a single node.
async fn run_all(mut args: AllArgs) -> Result<()> {
    if args.api.gateway_url.is_none() {
        args.api.gateway_url = Some(format!("http://{}", loopback(args.gateway_listen)));
    }
    if args.api.registry.containers_url.is_none() && args.containers_docker_socket.is_some() {
        args.api.registry.containers_url = Some(format!("http://{}", loopback(args.containers_listen)));
    }
    let state = api_state(&args.api).await?;
    let token = args.api.internal.internal_token.clone();
    let (tx, _) = tokio::sync::broadcast::channel::<()>(1);
    let stop = |tx: &tokio::sync::broadcast::Sender<()>| {
        let mut rx = tx.subscribe();
        async move {
            let _ = rx.recv().await;
        }
    };
    let api_url = format!("http://{}", loopback(args.api.listen));
    let data = selvedge_server::data::DataState::new(state.db.clone(), state.blobs.clone(), token.clone());
    let s3_state = Arc::new(selvedge_server::r2s3::S3State {
        db: state.db.clone(),
        blobs: state.blobs.clone(),
        r2_dev_zone: args.api.r2_dev_zone.clone(),
        domain: std::env::var("SELVEDGE_R2_S3_DOMAIN").ok().filter(|d| !d.is_empty()),
    });
    tokio::spawn(purge_expired(state.db.clone()));
    tokio::spawn(maintain_observability_partitions(
        state.db.clone(),
        args.api.quotas.observability_retention_days,
    ));
    tokio::spawn(collect_garbage(state.db.clone(), state.blobs.clone()));
    tokio::spawn(selvedge_server::observability::run_alert_evaluator(
        state.db.clone(),
        state.secrets.clone(),
        state.http.clone(),
    ));
    let dispatcher = selvedge_server::dispatch::Dispatcher::new(
        state.db.clone(),
        args.api.gateway_url.clone().expect("set above"),
        token.clone(),
    );
    tokio::spawn(dispatcher.run_cron());
    let queues = selvedge_server::queues::QueueDispatcher::new(
        state.db.clone(),
        args.api.gateway_url.clone().expect("set above"),
        token.clone(),
    );
    tokio::spawn(queues.run());
    let mut tasks = tokio::task::JoinSet::new();
    tasks.spawn(serve_axum(args.api.listen, selvedge_server::api::router(state.clone()), stop(&tx)));
    if let Some((addr, dash)) = dash_router(&args.api.dash, &state)? {
        tasks.spawn(serve_axum(addr, dash, stop(&tx)));
    }
    tasks.spawn(serve_axum(args.data_listen, selvedge_server::data::router(data), stop(&tx)));
    if let Some(addr) = args.r2_s3_listen {
        tasks.spawn(serve_axum(addr, selvedge_server::r2s3::router(s3_state), stop(&tx)));
    }
    let (containers_tx, _) = tokio::sync::broadcast::channel::<()>(1);
    // Containers on the local Docker daemon, if asked for.
    let containers_url = match &args.containers_docker_socket {
        Some(socket) => {
            use selvedge_server::containers::docker;
            let mut instances = args.instances.clone();
            instances.registry_host = instances.registry_host.or(args.api.registry.registry_host.clone());
            let backend = Arc::new(docker::DockerBackend::new(docker::DockerSettings {
                socket: socket.clone(),
                sidecar_image: instances.sidecar_image.clone(),
                dns: instances.dns.clone(),
                instance: instances.instance.clone(),
            }));
            let controller = containers_controller(state.db.clone(), backend, &instances, &token)?;
            tokio::spawn(controller.clone().run());
            // Stopped last: the agent removes its containers as it drains.
            let serving = tokio::spawn(serve_axum(
                args.containers_listen,
                selvedge_server::containers::router(controller),
                stop(&containers_tx),
            ));
            Some((format!("http://{}", loopback(args.containers_listen)), serving))
        }
        None => None,
    };
    let (containers_url, containers_task) = match containers_url {
        Some((url, task)) => (Some(url), Some(task)),
        None => (None, None),
    };
    let agent = agent_config(&AgentArgs {
        internal: args.api.internal.clone(),
        listen: args.agent_listen,
        api_url: api_url.clone(),
        ai_gateway_url: Some(format!("http://{}", loopback(args.gateway_listen))),
        ai_gateway_host: args.api.ai_gateway_host.clone(),
        outbound_allow_domains: args.outbound_allow_domains,
        data_addr: loopback(args.data_listen).to_string(),
        workerd: args.workerd,
        state_dir: args.state_dir,
        run_dir: args.run_dir,
        idle_timeout: 600,
        do_bucket: args.do_bucket,
        do_bucket_options: args.do_bucket_options,
        cluster_host: "127.0.0.1".into(),
        cluster_secret: args.cluster_secret,
        allow_local_durable_objects: true,
        drain_delay: 0,
        asset_cache_mb: 1024,
        account_uids: args.account_uids,
        isolation_mode: args.isolation_mode,
        account_memory_mb: args.account_memory_mb,
        account_cpus: args.account_cpus,
        account_pids: 1024,
        hang_timeout: args.hang_timeout,
        containers: AgentContainerArgs {
            containers_url,
            container_egress_listen: args.container_egress_listen,
            runner_name: None,
            container_start_timeout: 300,
        },
    })?;
    tasks.spawn(selvedge_server::agent::run(agent, stop(&tx)));
    tasks.spawn(selvedge_server::gateway::run(
        GatewayConfig {
            listen: args.gateway_listen,
            internal_listen: None,
            api_url,
            internal_token: token,
            runners: Runners::Static(vec![loopback(args.agent_listen).to_string()]),
            replicas: 1,
            scale_inflight_threshold: 0,
            trust_forwarded: args.trust_forwarded,
            cf_headers: vec![],
            colo: args.colo.filter(|c| !c.is_empty()),
            geoip_dbs: args.geoip_dbs.into_iter().filter(|p| !p.as_os_str().is_empty()).collect(),
            edge_cache_mb: args.edge_cache_mb,
            // One process: nothing in front of it to move away first.
            drain_delay: std::time::Duration::ZERO,
            ai_gateway_host: args
                .api
                .ai_gateway_host
                .as_deref()
                .map(str::trim)
                .filter(|h| !h.is_empty())
                .map(str::to_owned),
            ai_gateway_idle_read_timeout: std::time::Duration::from_secs(
                args.ai_gateway_idle_read_timeout.max(5),
            ),
        },
        stop(&tx),
    ));
    tokio::select! {
        () = shutdown_signal() => {}
        Some(r) = tasks.join_next() => {
            r??;
            anyhow::bail!("a role exited unexpectedly");
        }
    }
    let _ = tx.send(());
    while let Some(r) = tasks.join_next().await {
        r??;
    }
    let _ = containers_tx.send(());
    if let Some(task) = containers_task {
        task.await??;
    }
    Ok(())
}

/// A wildcard listen address, as a loopback address to connect to.
fn loopback(addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() { SocketAddr::from(([127, 0, 0, 1], addr.port())) } else { addr }
}
