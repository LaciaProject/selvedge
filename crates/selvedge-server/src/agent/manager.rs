//! One workerd process per account, started on demand, replaced on deploy and
//! stopped when idle.
//!
//! A deploy starts the new process before stopping the old one, so requests keep
//! flowing. In cluster mode the old process drains on SIGTERM and deregisters,
//! so the new one takes its Durable Objects on their next request. Without
//! cluster mode (single-node Durable Objects) the old process must stop first,
//! because two processes cannot open the same local SQLite files.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use selvedge_core::{AccountBundle, AccountId};
use selvedge_workerd::{ClusterOptions, RenderOptions, WorkerdProcess, render};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use super::AgentConfig;
use super::s3proxy::{Credentials, Retired, S3Proxy};

/// How long a known generation is trusted before a request triggers a check.
/// Deploys normally arrive sooner, through [`Manager::watch`].
const GENERATION_TTL: Duration = Duration::from_secs(30);
/// How often the agent asks which accounts changed.
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
const READY_TIMEOUT: Duration = Duration::from_secs(30);
const DRAIN_GRACE: Duration = Duration::from_secs(30);
/// How long a process over its limits may take to drain before SIGKILL, when
/// it has no Durable Objects to hand off.
const LIMIT_GRACE: Duration = Duration::from_secs(3);
/// workerd's `stopTimeoutMs` in cluster mode: from SIGTERM, it hands each
/// Durable Object to a peer, letting requests in flight finish, then leaves the
/// cluster and exits. Killed sooner, it leaves the objects it has not handed
/// off until the agent gives its lease up.
const STOP_TIMEOUT: Duration = Duration::from_secs(8);
/// How long a cluster-mode process gets past its own stop timeout.
const STOP_MARGIN: Duration = Duration::from_secs(2);
/// How many times a GET to the API is sent, and the first wait between them.
const API_ATTEMPTS: u32 = 4;
const API_RETRY_BACKOFF: Duration = Duration::from_millis(25);
/// How often the agent probes each process's health worker.
const PROBE_INTERVAL: Duration = Duration::from_secs(2);
/// How often the agent checks whether a cluster process is still running.
const EXIT_POLL: Duration = Duration::from_millis(250);

/// A GET to the API, sent up to 4 times, backing off 25, 50 and 100 ms. It is
/// sent again when it fails to connect, times out, or fails on the way out,
/// as when an API pod that is stopping closes the kept connection it went out
/// on: a GET changes nothing. A new connection can reach another API replica
/// while a stopped one is still listed in the Service's endpoints.
async fn get_retrying(
    client: &reqwest::Client,
    url: &str,
    token: &str,
) -> reqwest::Result<reqwest::Response> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match client.get(url).bearer_auth(token).send().await {
            Ok(r) => return Ok(r),
            Err(e) if attempt < API_ATTEMPTS && (e.is_connect() || e.is_timeout() || e.is_request()) => {
                tracing::debug!(%url, attempt, error = %e, "API request failed; retrying");
                tokio::time::sleep(API_RETRY_BACKOFF * (1 << (attempt - 1))).await;
            }
            Err(e) => return Err(e),
        }
    }
}

/// A cluster process's storage key, which ends with it.
struct Storage {
    proxy: Arc<S3Proxy>,
    access_key_id: String,
    account: AccountId,
}

/// A running account process.
pub struct Live {
    pub generation: i64,
    pub sockets: HashMap<String, PathBuf>,
    /// Gradual deployments: script to (canary share 0-100, canary version id).
    pub splits: HashMap<String, (f64, String)>,
    process: Mutex<Option<WorkerdProcess>>,
    render_dir: PathBuf,
    socket_dir: PathBuf,
    do_dir: Option<PathBuf>,
    /// Durable Objects in local files: no other process may start until this
    /// one has stopped.
    local_do: bool,
    /// A workerd cluster member, which hands its objects off when it stops.
    clustered: bool,
    /// The process was found exited on its own (counted in metrics once).
    exited: std::sync::atomic::AtomicBool,
    /// The process's containers: ended with it.
    containers: Option<(Arc<super::dockershim::Shim>, String)>,
    /// The process's storage key, retired once it has exited.
    storage: StdMutex<Option<Storage>>,
}

impl Live {
    /// Whether the process runs. One that exited on its own (a crash, a
    /// kernel OOM kill) is counted once.
    async fn alive(&self) -> bool {
        match self.process.lock().await.as_mut() {
            Some(p) => {
                let alive = p.alive();
                if !alive && !self.exited.swap(true, std::sync::atomic::Ordering::SeqCst) {
                    crate::metrics::AGENT_PROCESS_EXITS.inc(&[]);
                }
                alive
            }
            None => false,
        }
    }

    /// How long to give the process to stop after its limits were crossed.
    fn limit_grace(&self) -> Duration {
        if self.clustered { STOP_TIMEOUT + STOP_MARGIN } else { LIMIT_GRACE }
    }

    async fn pid(&self) -> Option<u32> {
        self.process.lock().await.as_ref().and_then(WorkerdProcess::pid)
    }

    /// Stops the process; `reason` labels the stop in metrics.
    async fn stop(&self, grace: Duration, reason: &'static str) {
        if let Some(p) = self.process.lock().await.take() {
            crate::metrics::AGENT_PROCESSES.add(&[], -1);
            if !self.exited.load(std::sync::atomic::Ordering::SeqCst) {
                crate::metrics::AGENT_PROCESS_STOPS.inc(&[reason]);
            }
            let exited = p.stop(grace).await;
            if let Some(storage) = self.storage.lock().expect("poisoned").take() {
                tokio::spawn(retire(storage, exited));
            }
        }
        // After the process: workerd stops its containers itself as it hands
        // its Durable Objects off; this removes whatever is left.
        if let Some((shim, session)) = &self.containers {
            shim.end_session(session).await;
        }
        let _ = std::fs::remove_dir_all(&self.render_dir);
        let _ = std::fs::remove_dir_all(&self.socket_dir);
        if let Some(d) = &self.do_dir {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

#[derive(Default)]
struct Slot {
    live: Option<Arc<Live>>,
    checked_at: Option<Instant>,
    binding_socket: Option<PathBuf>,
    /// Bumped on each start so render directories never collide.
    starts: u64,
    /// A background generation check is running.
    refreshing: bool,
}

/// Per-account state. `slot` is only ever held briefly; `start` serializes
/// generation checks and process starts, which can take a while.
#[derive(Default)]
struct AccountState {
    slot: Mutex<Slot>,
    start: Mutex<()>,
}

pub struct Manager {
    cfg: Arc<AgentConfig>,
    /// For bundles and blobs.
    http: reqwest::Client,
    /// For generation checks: short timeouts, since a slow API must not hold up
    /// a refresh for long.
    control: reqwest::Client,
    max_date: String,
    accounts: StdMutex<HashMap<AccountId, Arc<AccountState>>>,
    last_used: StdMutex<HashMap<AccountId, Instant>>,
    /// Scripts someone is tailing, from the change feed.
    tails: super::bindings::Tailed,
    uids: Option<super::uids::Uids>,
    /// The agent's S3 proxy for Durable Object storage, and its address.
    s3_proxy: Option<(Arc<S3Proxy>, std::net::SocketAddr)>,
    /// Where account cgroups go, when the cgroup tree is writable.
    cgroup_dir: Option<PathBuf>,
    /// Durable Objects' containers, if this agent runs them.
    shim: Option<Arc<super::dockershim::Shim>>,
    /// Distinguishes this agent's container sessions from other runners'.
    agent_id: String,
}

pub enum Lookup {
    Ready(Arc<Live>),
    /// The account does not exist or has no scripts.
    NotFound,
}

impl Manager {
    pub fn new(
        cfg: Arc<AgentConfig>,
        max_date: String,
        s3_proxy: Option<(Arc<S3Proxy>, std::net::SocketAddr)>,
        cgroup_dir: Option<PathBuf>,
        shim: Option<Arc<super::dockershim::Shim>>,
    ) -> Result<Arc<Self>> {
        let uids = cfg
            .account_uids
            .clone()
            .map(|r| super::uids::Uids::open(r, cfg.state_dir.join("uids.json")))
            .transpose()?;
        Ok(Arc::new(Self {
            uids,
            s3_proxy,
            cgroup_dir,
            shim,
            agent_id: hex::encode(rand::random::<[u8; 4]>()),
            cfg,
            http: crate::tls::reqwest(reqwest::Client::builder(), &[crate::tls::Role::Api])
                .connect_timeout(Duration::from_secs(2))
                .timeout(Duration::from_secs(30))
                .build()
                .expect("HTTP client"),
            control: crate::tls::reqwest(reqwest::Client::builder(), &[crate::tls::Role::Api])
                .connect_timeout(Duration::from_secs(1))
                .timeout(Duration::from_secs(3))
                .build()
                .expect("HTTP client"),
            max_date,
            accounts: StdMutex::new(HashMap::new()),
            last_used: StdMutex::new(HashMap::new()),
            tails: super::bindings::Tailed::default(),
        }))
    }

    fn account(&self, account: &AccountId) -> Arc<AccountState> {
        self.accounts.lock().expect("poisoned").entry(account.clone()).or_default().clone()
    }

    /// The account's process. A running process is returned at once; checking
    /// for a new generation happens in the background, so the request path
    /// never waits on the control plane.
    pub async fn ensure(self: &Arc<Self>, account: &AccountId) -> Result<Lookup> {
        self.last_used.lock().expect("poisoned").insert(account.clone(), Instant::now());
        let state = self.account(account);
        {
            let mut slot = state.slot.lock().await;
            if let Some(live) = slot.live.clone() {
                if live.alive().await {
                    let stale = slot.checked_at.is_none_or(|t| t.elapsed() >= GENERATION_TTL);
                    if stale && !slot.refreshing {
                        slot.refreshing = true;
                        let (me, account) = (self.clone(), account.clone());
                        tokio::spawn(async move {
                            if let Err(e) = me.rebuild(&account).await {
                                tracing::warn!(%account, error = %format!("{e:#}"), "refreshing the account failed");
                            }
                            me.account(&account).slot.lock().await.refreshing = false;
                        });
                    }
                    return Ok(Lookup::Ready(live));
                }
            }
        }
        // No running process: this request has to wait for one.
        self.rebuild(account).await
    }

    /// Follows account changes and refreshes the accounts running here, so a
    /// deploy reaches running processes within about a second plus start time.
    pub async fn watch(self: Arc<Self>) {
        let mut cursor: Option<i64> = None;
        loop {
            tokio::time::sleep(WATCH_INTERVAL).await;
            let url = match cursor {
                Some(c) => format!("{}/internal/v1/generations?after={c}", self.cfg.api_url),
                None => format!("{}/internal/v1/generations", self.cfg.api_url),
            };
            let resp = self.control.get(url).bearer_auth(&self.cfg.internal_token).send().await;
            let body: serde_json::Value = match resp.and_then(|r| r.error_for_status()) {
                Ok(r) => match r.json().await {
                    Ok(v) => v,
                    Err(e) => {
                        tracing::warn!(error = %e, "reading account changes failed");
                        continue;
                    }
                },
                Err(e) => {
                    tracing::debug!(error = %e, "polling account changes failed");
                    continue;
                }
            };
            for change in body["changes"].as_array().into_iter().flatten() {
                let (Some(account), Some(generation)) =
                    (change[0].as_str().and_then(|a| a.parse::<AccountId>().ok()), change[1].as_i64())
                else {
                    continue;
                };
                let running = self.accounts.lock().expect("poisoned").get(&account).cloned();
                let Some(state) = running else { continue };
                let stale = state.slot.lock().await.live.as_ref().is_some_and(|l| l.generation != generation);
                if stale {
                    let (me, account) = (self.clone(), account.clone());
                    tokio::spawn(async move {
                        if let Err(e) = me.rebuild(&account).await {
                            tracing::warn!(%account, error = %format!("{e:#}"), "applying a deploy failed");
                        }
                    });
                }
            }
            if let Some(c) = body["cursor"].as_i64() {
                cursor = Some(c);
            }
            if let Some(list) = body["tails"].as_array() {
                let set = list
                    .iter()
                    .filter_map(|t| {
                        Some((t[0].as_str()?.parse::<AccountId>().ok()?, t[1].as_str()?.to_owned()))
                    })
                    .collect();
                *self.tails.0.write().expect("poisoned") = set;
            }
        }
    }

    /// Checks the account's generation and starts a new process if it changed.
    /// While the control plane is unreachable, a running process keeps serving.
    async fn rebuild(self: &Arc<Self>, account: &AccountId) -> Result<Lookup> {
        let state = self.account(account);
        let _start = state.start.lock().await;
        let current = state.slot.lock().await.live.clone();
        let current = match current {
            Some(live) if live.alive().await => Some(live),
            _ => None,
        };
        match self.rebuild_locked(account, &state, current.clone()).await {
            Ok(lookup) => Ok(lookup),
            Err(e) => match current {
                Some(live) => {
                    tracing::warn!(%account, error = %format!("{e:#}"), "keeping the running generation");
                    state.slot.lock().await.checked_at = Some(Instant::now());
                    Ok(Lookup::Ready(live))
                }
                None => Err(e),
            },
        }
    }

    async fn rebuild_locked(
        self: &Arc<Self>,
        account: &AccountId,
        state: &AccountState,
        current: Option<Arc<Live>>,
    ) -> Result<Lookup> {
        let Some(generation) = self.generation(account).await? else {
            stop_current(state).await;
            return Ok(Lookup::NotFound);
        };
        if let Some(live) = &current {
            if live.generation == generation {
                state.slot.lock().await.checked_at = Some(Instant::now());
                return Ok(Lookup::Ready(live.clone()));
            }
        }

        let starting = Instant::now();
        let bundle = self.bundle(account).await?;
        if bundle.scripts.is_empty() && bundle.d1_databases.is_empty() {
            stop_current(state).await;
            state.slot.lock().await.checked_at = Some(Instant::now());
            return Ok(Lookup::NotFound);
        }

        let uid = self.uids.as_ref().map(|u| u.uid(account)).transpose()?;
        let account_dir = self.cfg.state_dir.join("a").join(account.as_str());
        for dir in [self.account_run_dir(account), account_dir.clone()] {
            std::fs::create_dir_all(&dir)?;
            if let Some(uid) = uid {
                super::uids::own(&dir, uid, 0o700)?;
            }
        }
        let (binding_socket, starts) = {
            let mut slot = state.slot.lock().await;
            if slot.binding_socket.is_none() {
                let p = self.account_run_dir(account).join("b.sock");
                super::bindings::serve(
                    self.cfg.clone(),
                    account.clone(),
                    &p,
                    self.tails.clone(),
                    self.http.clone(),
                    uid,
                )?;
                slot.binding_socket = Some(p);
            }
            slot.starts += 1;
            (slot.binding_socket.clone().expect("set above"), slot.starts)
        };

        let has_do = selvedge_workerd::render::uses_durable_objects(&bundle);
        let cluster = if has_do { self.cluster_options(account) } else { None };
        if has_do && cluster.is_none() && !self.cfg.allow_local_durable_objects {
            bail!(
                "account {account} uses Durable Objects, but this agent has no cluster bucket configured \
                 (set --do-bucket, or --allow-local-durable-objects on a single node)"
            );
        }
        let local_do = has_do && cluster.is_none();
        if local_do {
            // Two processes cannot share local Durable Object files.
            let old = state.slot.lock().await.live.take();
            if let Some(old) = old {
                old.stop(DRAIN_GRACE, "replaced").await;
            }
        }

        let tag = format!("g{}-{starts}", bundle.generation);
        let do_dir =
            if local_do { account_dir.join("do-local") } else { account_dir.join(format!("do-{tag}")) };
        let opts = RenderOptions {
            dir: account_dir.join(&tag),
            socket_dir: self.account_run_dir(account).join(&tag),
            binding_socket,
            max_compatibility_date: self.max_date.clone(),
            do_storage_dir: do_dir.clone(),
            cluster,
            containers: match &self.shim {
                Some(shim) if !bundle.containers.is_empty() => Some(selvedge_workerd::ContainerOptions {
                    socket: self.account_run_dir(account).join(&tag).join("d.sock"),
                    interceptor_image: shim.config().interceptor_image.clone(),
                    // Unique to this process, on this runner.
                    session: format!("{}-{}-{tag}", self.agent_id, &account.as_str()[..12]),
                }),
                _ => None,
            },
        };
        if self.shim.is_none() && !bundle.containers.is_empty() {
            tracing::warn!(%account, "the account has container applications, but this agent does not run containers (--containers-url)");
        }
        self.fetch_blobs(&bundle).await?;
        let blob_dir = self.cfg.state_dir.join("blobs");
        let source = move |sha: &str| -> Result<Vec<u8>> {
            std::fs::read(blob_dir.join(sha)).with_context(|| format!("blob {sha}"))
        };
        let rendered = render(&bundle, &opts, &source)?;
        if let Some(uid) = uid {
            std::fs::create_dir_all(&opts.socket_dir)?;
            super::uids::own(&opts.socket_dir, uid, 0o700)?;
            super::uids::own_tree(&opts.dir, uid)?;
            if do_dir.exists() {
                super::uids::own_tree(&do_dir, uid)?;
            }
        }
        // The process's Docker API socket: the agent's, not a daemon's.
        let containers = match (&self.shim, &opts.containers) {
            (Some(shim), Some(c)) => {
                std::fs::create_dir_all(&opts.socket_dir)?;
                shim.serve(
                    super::dockershim::Session {
                        account: account.clone(),
                        id: c.session.clone(),
                        uid,
                        classes: render::container_classes(&bundle)
                            .into_iter()
                            .map(|(key, def)| {
                                (
                                    key,
                                    super::dockershim::ClassInfo {
                                        script: def.script_name.clone(),
                                        class: def.class_name.clone(),
                                        image: def.image.clone(),
                                    },
                                )
                            })
                            .collect(),
                    },
                    &c.socket,
                )?;
                Some((shim.clone(), c.session.clone()))
            }
            _ => None,
        };
        // A cluster member gets a storage key of its own, so that the agent
        // can give up its lease if it exits without leaving the cluster.
        let storage = match (&opts.cluster, &self.s3_proxy) {
            (Some(_), Some((proxy, _))) => {
                let Credentials { access_key_id, secret_access_key } = proxy.register(account);
                Some((
                    Storage {
                        proxy: proxy.clone(),
                        access_key_id: access_key_id.clone(),
                        account: account.clone(),
                    },
                    secret_access_key,
                ))
            }
            _ => None,
        };
        let label = format!("{account}/{tag}");
        let process = WorkerdProcess::start_as(
            &self.cfg.workerd,
            &rendered,
            &workerd_env(storage.as_ref().map(|(s, secret)| (s.access_key_id.as_str(), secret.as_str()))),
            &label,
            READY_TIMEOUT,
            uid,
        )
        .await;
        let storage = storage.map(|(s, _)| s);
        let process = match process {
            Ok(p) => p,
            Err(e) => {
                if let Some((shim, session)) = &containers {
                    shim.end_session(session).await;
                }
                if let Some(s) = storage {
                    // It may still be exiting: its key goes, its lease stays.
                    tokio::spawn(retire(s, false));
                }
                return Err(e);
            }
        };
        if let (Some(dir), Some(limits), Some(pid)) = (&self.cgroup_dir, &self.cfg.limits, process.pid()) {
            if let Err(e) = super::limits::place(dir, account, pid, limits) {
                tracing::warn!(%account, error = %e, "placing the account process in its cgroup failed");
            }
        }
        tracing::info!(%account, generation = bundle.generation, "account process ready");
        crate::metrics::AGENT_PROCESSES.add(&[], 1);
        crate::metrics::AGENT_PROCESS_STARTS.inc(&[]);
        crate::metrics::AGENT_PROCESS_START_DURATION.observe(&[], starting.elapsed());
        let live = Arc::new(Live {
            generation: bundle.generation,
            sockets: rendered.sockets.iter().cloned().collect(),
            splits: rendered.splits.iter().map(|(s, p, v)| (s.clone(), (*p, v.clone()))).collect(),
            process: Mutex::new(Some(process)),
            render_dir: opts.dir.clone(),
            socket_dir: opts.socket_dir.clone(),
            do_dir: (!local_do).then_some(do_dir),
            local_do,
            clustered: opts.cluster.is_some(),
            exited: std::sync::atomic::AtomicBool::new(false),
            containers,
            storage: StdMutex::new(storage),
        });
        let old = {
            let mut slot = state.slot.lock().await;
            slot.checked_at = Some(Instant::now());
            slot.live.replace(live.clone())
        };
        if let Some(timeout) = self.cfg.hang_timeout {
            tokio::spawn(self.clone().monitor(account.clone(), live.clone(), timeout));
        }
        if live.storage.lock().expect("poisoned").is_some() {
            tokio::spawn(self.clone().watch_exit(account.clone(), live.clone()));
        }
        if let Some(old) = old {
            tokio::spawn(async move { old.stop(DRAIN_GRACE, "replaced").await });
        }
        Ok(Lookup::Ready(live))
    }

    /// Unix socket paths are limited to ~107 bytes, so the run directory uses a
    /// short prefix of the account id.
    fn account_run_dir(&self, account: &AccountId) -> PathBuf {
        self.cfg.run_dir.join(&account.as_str()[..12])
    }

    fn cluster_options(&self, account: &AccountId) -> Option<ClusterOptions> {
        let c = self.cfg.cluster.as_ref()?;
        // Every agent derives the same per-account key from the shared secret.
        let mut h = Sha256::new();
        h.update(b"selvedge cluster key v1\0");
        h.update(c.secret.as_bytes());
        h.update(account.as_str().as_bytes());
        Some(ClusterOptions {
            bucket: format!("{}/{}", c.bucket.trim_end_matches('/'), account),
            // workerd reaches the store only through the agent's proxy.
            bucket_options: c
                .bucket_options
                .iter()
                .filter(|o| !super::UPSTREAM_OPTIONS.contains(&o.split('=').next().unwrap_or_default()))
                .cloned()
                .chain(self.s3_proxy.as_ref().map(|(_, a)| format!("aws_endpoint=http://{a}")))
                .collect(),
            address: format!("{}:0", c.bind_host),
            advertise: None,
            key_hex: hex::encode(h.finalize()),
            stop_timeout_ms: STOP_TIMEOUT.as_millis() as u32,
        })
    }

    async fn get(&self, client: &reqwest::Client, url: &str) -> Result<reqwest::Response> {
        Ok(get_retrying(client, url, &self.cfg.internal_token).await?)
    }

    async fn generation(&self, account: &AccountId) -> Result<Option<i64>> {
        let url = format!("{}/internal/v1/accounts/{account}/generation", self.cfg.api_url);
        let resp = self.get(&self.control, &url).await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let v: serde_json::Value = resp.error_for_status()?.json().await?;
        Ok(v["generation"].as_i64())
    }

    async fn bundle(&self, account: &AccountId) -> Result<AccountBundle> {
        let url = format!("{}/internal/v1/accounts/{account}/bundle", self.cfg.api_url);
        Ok(self.get(&self.http, &url).await?.error_for_status()?.json().await?)
    }

    async fn fetch_blobs(&self, bundle: &AccountBundle) -> Result<()> {
        let dir = self.cfg.state_dir.join("blobs");
        std::fs::create_dir_all(&dir)?;
        let modules = bundle.scripts.iter().flat_map(|s| &s.modules).map(|m| &m.sha256);
        let manifests = bundle.scripts.iter().filter_map(|s| s.assets.as_ref()).map(|a| &a.manifest);
        for sha in modules.chain(manifests) {
            let path = dir.join(sha);
            if path.exists() {
                continue;
            }
            let url = format!("{}/internal/v1/blobs/{sha}", self.cfg.api_url);
            let bytes = self.get(&self.http, &url).await?.error_for_status()?.bytes().await?;
            anyhow::ensure!(selvedge_core::sha256_hex(&bytes) == *sha, "blob {sha} failed its hash check");
            write_atomic(&path, &bytes)?;
        }
        Ok(())
    }

    /// Every running account process: `(account, pid)`.
    pub async fn live_pids(&self) -> Vec<(AccountId, u32)> {
        let states: Vec<_> =
            self.accounts.lock().expect("poisoned").iter().map(|(a, s)| (a.clone(), s.clone())).collect();
        let mut out = Vec::new();
        for (account, state) in states {
            let live = state.slot.lock().await.live.clone();
            if let Some(live) = live
                && let Some(pid) = live.process.lock().await.as_ref().and_then(WorkerdProcess::pid)
            {
                out.push((account, pid));
            }
        }
        out
    }

    /// Restarts an account's process that went over its limits, if `pid` is
    /// still its process: SIGTERM, then SIGKILL after a grace period; the next
    /// request starts a new one. In cluster mode the old process hands its
    /// Durable Objects off meanwhile, and the new one takes each over as it is
    /// released, so starts need not wait. With local Durable Objects they do,
    /// since two processes cannot share the SQLite files.
    pub async fn restart_over_limit(&self, account: &AccountId, pid: u32) {
        let Some(state) = self.accounts.lock().expect("poisoned").get(account).cloned() else { return };
        let start = state.start.lock().await;
        let live = {
            let mut slot = state.slot.lock().await;
            let current = match &slot.live {
                Some(live) => live.pid().await == Some(pid),
                None => false,
            };
            if current { slot.live.take() } else { None }
        };
        let Some(live) = live else { return };
        if !live.local_do {
            drop(start);
        }
        live.stop(live.limit_grace(), "memory").await;
    }

    /// Probes a process's health worker until the process is replaced or
    /// stopped. workerd runs all of a process's Workers on one thread and does
    /// not limit CPU time, so a request stuck in a loop stops every Worker of
    /// the account, and SIGTERM with them. A process that has not answered for
    /// `timeout` is killed; the next request starts a new one.
    async fn monitor(self: Arc<Self>, account: AccountId, live: Arc<Live>, timeout: Duration) {
        let Some(socket) = live.sockets.get(selvedge_workerd::render::HEALTH_SERVICE).cloned() else {
            return;
        };
        let mut answered = Instant::now();
        loop {
            tokio::time::sleep(PROBE_INTERVAL).await;
            if !self.is_current(&account, &live).await || !live.alive().await {
                return;
            }
            // Waits up to the deadline, so a process busy with long but finite
            // work is not mistaken for a hung one.
            let left = timeout.saturating_sub(answered.elapsed());
            if tokio::time::timeout(left, selvedge_workerd::supervisor::probe(&socket)).await == Ok(true) {
                answered = Instant::now();
            } else if answered.elapsed() >= timeout {
                tracing::warn!(%account, generation = live.generation, ?timeout, "account process stopped responding; killing it");
                self.stop_if_current(&account, &live, "hung").await;
                return;
            }
        }
    }

    async fn is_current(&self, account: &AccountId, live: &Arc<Live>) -> bool {
        let state = self.accounts.lock().expect("poisoned").get(account).cloned();
        match state {
            Some(state) => state.slot.lock().await.live.as_ref().is_some_and(|l| Arc::ptr_eq(l, live)),
            None => false,
        }
    }

    /// Notices a cluster process that exited on its own (a crash, a kernel OOM
    /// kill) or was fenced by the S3 proxy (clock skew against the bucket) as
    /// it happens rather than at the account's next request, so that it stops
    /// serving before its lease expires and peers take its Durable Objects over
    /// cleanly without overlap.
    async fn watch_exit(self: Arc<Self>, account: AccountId, live: Arc<Live>) {
        let mut fence_rx = {
            let guard = live.storage.lock().expect("poisoned");
            guard.as_ref().and_then(|s| s.proxy.subscribe_fence(&s.access_key_id))
        };
        loop {
            let fenced = async {
                match fence_rx.as_mut() {
                    Some(rx) => rx.wait_for(|r| r.is_some()).await.ok().and_then(|r| r.clone()),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                reason = fenced => {
                    if let Some(reason) = reason {
                        tracing::warn!(%account, generation = live.generation, %reason, "fencing account process");
                        self.stop_if_current(&account, &live, "clock-skew").await;
                        return;
                    }
                    // Channel closed (process retired elsewhere).
                    fence_rx = None;
                }
                () = tokio::time::sleep(EXIT_POLL) => {
                    if !self.is_current(&account, &live).await {
                        return;
                    }
                    if !live.alive().await {
                        tracing::warn!(%account, generation = live.generation, "account process exited");
                        self.stop_if_current(&account, &live, "exited").await;
                        return;
                    }
                }
            }
        }
    }

    /// Stops a process at once, such as a hung one: it cannot drain, since
    /// draining needs the thread that is stuck. In cluster mode the agent then
    /// gives up its lease, so its Durable Objects move at once. Does nothing
    /// if `live` was replaced meanwhile.
    async fn stop_if_current(&self, account: &AccountId, live: &Arc<Live>, reason: &'static str) {
        let state = self.accounts.lock().expect("poisoned").get(account).cloned();
        let Some(state) = state else { return };
        let _start = state.start.lock().await;
        let taken = {
            let mut slot = state.slot.lock().await;
            if slot.live.as_ref().is_some_and(|l| Arc::ptr_eq(l, live)) { slot.live.take() } else { None }
        };
        if let Some(live) = taken {
            live.stop(Duration::ZERO, reason).await;
        }
    }

    /// Stops processes unused for longer than the idle timeout.
    pub async fn evict_idle(&self) {
        let idle: Vec<AccountId> = self
            .last_used
            .lock()
            .expect("poisoned")
            .iter()
            .filter(|(_, t)| t.elapsed() > self.cfg.idle_timeout)
            .map(|(a, _)| a.clone())
            .collect();
        for account in idle {
            let state = self.account(&account);
            let start = state.start.lock().await;
            let live = {
                let mut slot = state.slot.lock().await;
                // Re-check under the lock: a request may have just used it.
                let mut last_used = self.last_used.lock().expect("poisoned");
                let still_idle = last_used.get(&account).is_some_and(|t| t.elapsed() > self.cfg.idle_timeout);
                if !still_idle {
                    continue;
                }
                last_used.remove(&account);
                slot.live.take()
            };
            let Some(live) = live else { continue };
            tracing::info!(%account, "stopping idle account process");
            // A request arriving meanwhile starts a new process, unless local
            // Durable Object files make it wait for this one to stop.
            if live.local_do {
                live.stop(DRAIN_GRACE, "idle").await;
                drop(start);
            } else {
                drop(start);
                tokio::spawn(async move { live.stop(DRAIN_GRACE, "idle").await });
            }
        }
    }

    /// Stops every process (agent shutdown).
    pub async fn stop_all(&self) {
        let states: Vec<_> = self.accounts.lock().expect("poisoned").values().cloned().collect();
        let mut stops = Vec::new();
        for state in states {
            if let Some(live) = state.slot.lock().await.live.take() {
                stops.push(tokio::spawn(async move { live.stop(DRAIN_GRACE, "shutdown").await }));
            }
        }
        for s in stops {
            let _ = s.await;
        }
    }
}

/// The only variables workerd gets: what it needs to reach the cluster bucket,
/// and a sane PATH/locale. Never the internal token or database URL: the
/// agent's own environment holds platform secrets. For Durable Object storage,
/// only the process's own key, which the agent's S3 proxy accepts.
fn workerd_env(storage: Option<(&str, &str)>) -> Vec<(String, String)> {
    let mut env: Vec<(String, String)> =
        ["TZ"].iter().filter_map(|k| std::env::var(k).ok().map(|v| ((*k).to_owned(), v))).collect();
    env.push(("PATH".into(), "/usr/local/bin:/usr/bin:/bin".into()));
    if let Some((key, secret)) = storage {
        env.push(("AWS_ACCESS_KEY_ID".into(), key.to_owned()));
        env.push(("AWS_SECRET_ACCESS_KEY".into(), secret.to_owned()));
    }
    env
}

/// Retires an ended process's storage key. Once it has `exited`, its cluster
/// lease is given up too, unless it left the cluster itself.
async fn retire(storage: Storage, exited: bool) {
    let Storage { proxy, access_key_id, account } = storage;
    if !exited {
        proxy.revoke(&access_key_id);
        return;
    }
    match proxy.retire(&access_key_id).await {
        Ok(Retired::Expired { node }) => {
            crate::metrics::AGENT_LEASES_GIVEN_UP.inc(&[]);
            tracing::info!(%account, %node, "gave up the cluster lease of an account process that ended without leaving the cluster; peers take its Durable Objects over now");
        }
        Ok(Retired::NoRecord | Retired::AlreadyGone) => {}
        Err(e) => tracing::warn!(
            %account,
            error = %format!("{e:#}"),
            "giving up an ended account process's cluster lease failed; its Durable Objects move when the lease expires"
        ),
    }
}

async fn stop_current(state: &AccountState) {
    let old = state.slot.lock().await.live.take();
    if let Some(old) = old {
        tokio::spawn(async move { old.stop(DRAIN_GRACE, "removed").await });
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::get_retrying;

    /// A server that answers the first request on each connection, then
    /// closes the connection when the next one arrives, unanswered: an API
    /// pod that stops just as a GET goes out on its idle connection.
    async fn hanging_up() -> (String, Arc<AtomicUsize>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let accepted = Arc::new(AtomicUsize::new(0));
        let count = accepted.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                count.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 4096];
                    let mut got = Vec::new();
                    while !got.windows(4).any(|w| w == b"\r\n\r\n") {
                        match s.read(&mut buf).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => got.extend_from_slice(&buf[..n]),
                        }
                    }
                    let _ = s.write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\n\r\nhi").await;
                    let _ = s.read(&mut buf).await;
                });
            }
        });
        (addr, accepted)
    }

    #[tokio::test]
    async fn sends_a_get_again_when_its_kept_connection_closes_unanswered() {
        let (addr, accepted) = hanging_up().await;
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/internal/v1/blobs/x");
        for _ in 0..3 {
            let r = get_retrying(&client, &url, "token").await.expect("sent again on a new connection");
            assert_eq!(r.text().await.unwrap(), "hi");
        }
        assert_eq!(accepted.load(Ordering::SeqCst), 3);
    }
}
