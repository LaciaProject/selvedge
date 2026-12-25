//! Supervised `workerd` processes, started on demand, replaced on deploy, and
//! stopped when idle.
//!
//! In `IsolationMode::Worker` (default), independent scripts run in their own
//! dedicated `workerd` process (`ProcessKey::Worker`), giving each Worker its
//! own memory/CPU cgroup or watchdog limit, hang-timeout probe, deploy reload,
//! and idle eviction. Scripts that host or bind Durable Objects, Workflows, or
//! cross-script Service Bindings—along with D1 and Workflows system workers—run
//! in the account's shared cluster process (`ProcessKey::Account`), preserving
//! 100% compatibility with existing S3 Durable Object storage and native JS RPC.
//!
//! In `IsolationMode::Account` (legacy), every script of an account shares one
//! `workerd` process (`ProcessKey::Account`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use selvedge_core::{AccountBundle, AccountId};
use selvedge_workerd::{
    ClusterOptions, IsolationPlan, RenderOptions, WorkerdProcess, isolated_worker_bundle, partition_bundle,
    process_fingerprint, render, render_isolated_worker, render_shared_subset, shared_subset_bundle,
};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use super::limits::ProcessKey;
use super::s3proxy::{Credentials, Retired, S3Proxy};
use super::{AgentConfig, IsolationMode};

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

/// A running workerd process (either an isolated worker or an account's shared
/// cluster process).
pub struct Live {
    generation: AtomicI64,
    fingerprint: String,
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
    exited: AtomicBool,
    /// The process's containers: ended with it.
    containers: Option<(Arc<super::dockershim::Shim>, String)>,
    /// The process's storage key, retired once it has exited.
    storage: StdMutex<Option<Storage>>,
}

impl Live {
    pub fn generation(&self) -> i64 {
        self.generation.load(Ordering::Relaxed)
    }

    fn set_generation(&self, g: i64) {
        self.generation.store(g, Ordering::Relaxed);
    }

    /// Whether the process runs. One that exited on its own (a crash, a
    /// kernel OOM kill) is counted once.
    async fn alive(&self) -> bool {
        match self.process.lock().await.as_mut() {
            Some(p) => {
                let alive = p.alive();
                if !alive && !self.exited.swap(true, Ordering::SeqCst) {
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
            if !self.exited.load(Ordering::SeqCst) {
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
struct ProcessSlot {
    live: Option<Arc<Live>>,
    /// Bumped on each start so render directories never collide.
    starts: u64,
}

/// Per-process state. `slot` is only ever held briefly; `start` serializes
/// starts and stops for this process key alone.
#[derive(Default)]
struct ProcessState {
    slot: Mutex<ProcessSlot>,
    start: Mutex<()>,
}

#[derive(Clone)]
struct AccountMeta {
    generation: i64,
    bundle: Arc<AccountBundle>,
    plan: IsolationPlan,
    checked_at: Instant,
}

#[derive(Default)]
struct AccountMetaSlot {
    meta: Option<AccountMeta>,
    refreshing: bool,
}

/// Account-wide state shared across all processes belonging to one account.
#[derive(Default)]
struct AccountShared {
    binding_socket: Mutex<Option<PathBuf>>,
    meta: Mutex<AccountMetaSlot>,
    fetch: Mutex<()>,
}

pub struct Manager {
    cfg: Arc<AgentConfig>,
    /// For bundles and blobs.
    http: reqwest::Client,
    /// For generation checks: short timeouts, since a slow API must not hold up
    /// a refresh for long.
    control: reqwest::Client,
    max_date: String,
    accounts: StdMutex<HashMap<AccountId, Arc<AccountShared>>>,
    processes: StdMutex<HashMap<ProcessKey, Arc<ProcessState>>>,
    last_used: StdMutex<HashMap<ProcessKey, Instant>>,
    /// Scripts someone is tailing, from the change feed.
    tails: super::bindings::Tailed,
    /// Bounded buffer for Workers Logs & Trace Spans (RFC 0013).
    obs: super::bindings::ObservabilityBuffer,
    uids: Option<super::uids::Uids>,
    /// The agent's S3 proxy for Durable Object storage, and its address.
    s3_proxy: Option<(Arc<S3Proxy>, std::net::SocketAddr)>,
    /// Where process cgroups go, when the cgroup tree is writable.
    cgroup_dir: Option<PathBuf>,
    /// Durable Objects' containers, if this agent runs them.
    shim: Option<Arc<super::dockershim::Shim>>,
    /// Distinguishes this agent's container sessions from other runners'.
    agent_id: String,
}

pub enum Lookup {
    Ready(Arc<Live>),
    /// The account or script does not exist.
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
            processes: StdMutex::new(HashMap::new()),
            last_used: StdMutex::new(HashMap::new()),
            tails: super::bindings::Tailed::default(),
            obs: super::bindings::ObservabilityBuffer::default(),
        }))
    }

    pub fn obs(&self) -> &super::bindings::ObservabilityBuffer {
        &self.obs
    }

    pub fn spawn_obs_flusher(&self) -> tokio::task::JoinHandle<()> {
        self.obs.spawn_flusher(self.cfg.clone(), self.http.clone())
    }

    pub async fn flush_obs(&self) {
        self.obs.flush_once(&self.cfg, &self.http).await;
    }

    fn account_shared(&self, account: &AccountId) -> Arc<AccountShared> {
        self.accounts.lock().expect("poisoned").entry(account.clone()).or_default().clone()
    }

    fn process_state(&self, key: &ProcessKey) -> Arc<ProcessState> {
        self.processes.lock().expect("poisoned").entry(key.clone()).or_default().clone()
    }

    fn account_process_keys(&self, account: &AccountId) -> Vec<ProcessKey> {
        self.processes.lock().expect("poisoned").keys().filter(|k| k.account() == account).cloned().collect()
    }

    fn key_for_script(&self, account: &AccountId, script: &str, plan: &IsolationPlan) -> Option<ProcessKey> {
        match self.cfg.isolation_mode {
            IsolationMode::Account => Some(ProcessKey::Account(account.clone())),
            IsolationMode::Worker => {
                if script.starts_with(selvedge_core::ids::RESERVED_SCRIPT_PREFIX) {
                    plan.needs_shared_process.then(|| ProcessKey::Account(account.clone()))
                } else if plan.is_isolated(script) {
                    Some(ProcessKey::Worker(account.clone(), script.to_owned()))
                } else if plan.shared_scripts.contains(script) {
                    Some(ProcessKey::Account(account.clone()))
                } else {
                    None
                }
            }
        }
    }

    fn touch(&self, key: &ProcessKey) {
        self.last_used.lock().expect("poisoned").insert(key.clone(), Instant::now());
    }

    /// Returns the running process that serves `(account, script)`. A live
    /// process is returned immediately; generation checks run in the
    /// background so the request path never blocks on the control plane.
    pub async fn ensure_script(self: &Arc<Self>, account: &AccountId, script: &str) -> Result<Lookup> {
        let shared = self.account_shared(account);

        // Fast path: use cached plan & running process without touching the API.
        let cached_key = {
            let mut m = shared.meta.lock().await;
            if let Some(meta) = &m.meta {
                let stale = meta.checked_at.elapsed() >= GENERATION_TTL;
                let key = self.key_for_script(account, script, &meta.plan);
                if key.is_some() && stale && !m.refreshing {
                    m.refreshing = true;
                    let (me, acct) = (self.clone(), account.clone());
                    tokio::spawn(async move {
                        if let Err(e) = me.refresh_account(&acct).await {
                            tracing::warn!(account = %acct, error = %format!("{e:#}"), "refreshing account failed");
                        }
                        me.account_shared(&acct).meta.lock().await.refreshing = false;
                    });
                }
                key
            } else {
                None
            }
        };

        if let Some(key) = cached_key {
            self.touch(&key);
            let pstate = self.process_state(&key);
            let live = pstate.slot.lock().await.live.clone();
            if let Some(live) = live
                && live.alive().await
            {
                return Ok(Lookup::Ready(live));
            }
        }

        // Cold path (no running process or script not yet in cached plan):
        // refresh account metadata (retrying from API if script wasn't known).
        let force = {
            let m = shared.meta.lock().await;
            match &m.meta {
                None => true,
                Some(meta) => {
                    meta.checked_at.elapsed() >= GENERATION_TTL
                        || self.key_for_script(account, script, &meta.plan).is_none()
                }
            }
        };
        let meta = match self.load_meta(account, force).await {
            Ok(Some(meta)) => meta,
            Ok(None) => return Ok(Lookup::NotFound),
            Err(e) => {
                // While the control plane is unreachable, keep using cached
                // metadata if we have it.
                match shared.meta.lock().await.meta.clone() {
                    Some(meta) => {
                        tracing::warn!(%account, error = %format!("{e:#}"), "keeping cached account metadata");
                        meta
                    }
                    None => return Err(e),
                }
            }
        };

        let Some(key) = self.key_for_script(account, script, &meta.plan) else {
            return Ok(Lookup::NotFound);
        };
        self.touch(&key);
        self.ensure_process(&key, &meta).await
    }

    /// Resolves the account's `selvedge-d1` Unix socket so isolated worker
    /// processes can forward D1 binding calls over the binding socket.
    pub fn d1_socket(
        self: &Arc<Self>,
        account: AccountId,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Option<PathBuf>> + Send>> {
        let me = self.clone();
        Box::pin(async move {
            match me.ensure_script(&account, selvedge_workerd::render::D1_SERVICE).await {
                Ok(Lookup::Ready(live)) => live.sockets.get(selvedge_workerd::render::D1_SERVICE).cloned(),
                Ok(Lookup::NotFound) => None,
                Err(e) => {
                    tracing::warn!(%account, error = %format!("{e:#}"), "starting D1 process failed");
                    None
                }
            }
        })
    }

    /// Follows account changes and refreshes affected processes running here,
    /// so a deploy reaches running processes within about a second plus start
    /// time. In `worker` isolation mode, unchanged workers of the same account
    /// are NOT restarted.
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
                let shared = self.accounts.lock().expect("poisoned").get(&account).cloned();
                let Some(shared) = shared else { continue };
                let stale =
                    shared.meta.lock().await.meta.as_ref().is_some_and(|m| m.generation != generation)
                        || !self.account_process_keys(&account).is_empty();
                if stale {
                    let (me, account) = (self.clone(), account.clone());
                    tokio::spawn(async move {
                        if let Err(e) = me.refresh_account(&account).await {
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

    async fn load_meta(self: &Arc<Self>, account: &AccountId, force: bool) -> Result<Option<AccountMeta>> {
        let shared = self.account_shared(account);
        let _fetch = shared.fetch.lock().await;
        if !force
            && let Some(meta) = shared.meta.lock().await.meta.clone()
            && meta.checked_at.elapsed() < GENERATION_TTL
        {
            return Ok(Some(meta));
        }

        let Some(generation) = self.generation(account).await? else {
            shared.meta.lock().await.meta = None;
            self.stop_account_processes(account, "removed").await;
            return Ok(None);
        };
        if let Some(existing) = shared.meta.lock().await.meta.as_mut()
            && existing.generation == generation
        {
            existing.checked_at = Instant::now();
            return Ok(Some(existing.clone()));
        }

        let bundle = Arc::new(self.bundle(account).await?);
        if bundle.scripts.is_empty() && bundle.d1_databases.is_empty() {
            shared.meta.lock().await.meta = None;
            self.stop_account_processes(account, "removed").await;
            return Ok(None);
        }
        let plan = partition_bundle(&bundle);
        let meta = AccountMeta { generation: bundle.generation, bundle, plan, checked_at: Instant::now() };
        shared.meta.lock().await.meta = Some(meta.clone());
        Ok(Some(meta))
    }

    /// Reconciles all running processes for `account` against the latest bundle
    /// from the API. Only processes whose content fingerprint changed are
    /// restarted; removed or re-classified processes are stopped cleanly.
    async fn refresh_account(self: &Arc<Self>, account: &AccountId) -> Result<()> {
        let Some(meta) = self.load_meta(account, true).await? else {
            return Ok(());
        };
        let keys = self.account_process_keys(account);
        for key in keys {
            let pstate = self.process_state(&key);
            let live = pstate.slot.lock().await.live.clone();
            let Some(live) = live else { continue };
            if !live.alive().await {
                continue;
            }
            let still_valid = match (&self.cfg.isolation_mode, &key) {
                (IsolationMode::Account, ProcessKey::Account(_)) => true,
                (IsolationMode::Account, ProcessKey::Worker(_, _)) => false,
                (IsolationMode::Worker, ProcessKey::Account(_)) => meta.plan.needs_shared_process,
                (IsolationMode::Worker, ProcessKey::Worker(_, s)) => meta.plan.is_isolated(s),
            };
            if !still_valid {
                stop_current(&pstate, "removed").await;
                continue;
            }
            let Some(fp) = self.fingerprint_for(&key, &meta) else {
                stop_current(&pstate, "removed").await;
                continue;
            };
            if live.fingerprint == fp {
                live.set_generation(meta.generation);
                continue;
            }
            let (me, key, meta) = (self.clone(), key, meta.clone());
            tokio::spawn(async move {
                if let Err(e) = me.ensure_process(&key, &meta).await {
                    tracing::warn!(process = %key, error = %format!("{e:#}"), "rebuilding process failed");
                }
            });
        }
        Ok(())
    }

    fn fingerprint_for(&self, key: &ProcessKey, meta: &AccountMeta) -> Option<String> {
        let sub = match (&self.cfg.isolation_mode, key) {
            (IsolationMode::Account, ProcessKey::Account(_)) => (*meta.bundle).clone(),
            (IsolationMode::Worker, ProcessKey::Account(_)) => {
                if !meta.plan.needs_shared_process {
                    return None;
                }
                shared_subset_bundle(&meta.bundle, &meta.plan)
            }
            (IsolationMode::Worker, ProcessKey::Worker(_, script)) => {
                if !meta.plan.is_isolated(script) {
                    return None;
                }
                isolated_worker_bundle(&meta.bundle, script).ok()?
            }
            (IsolationMode::Account, ProcessKey::Worker(_, _)) => return None,
        };
        Some(process_fingerprint(&sub))
    }

    async fn ensure_process(self: &Arc<Self>, key: &ProcessKey, meta: &AccountMeta) -> Result<Lookup> {
        let pstate = self.process_state(key);
        let _start = pstate.start.lock().await;
        let current = pstate.slot.lock().await.live.clone();
        let current = match current {
            Some(live) if live.alive().await => Some(live),
            _ => None,
        };
        let Some(fp) = self.fingerprint_for(key, meta) else {
            stop_current(&pstate, "removed").await;
            return Ok(Lookup::NotFound);
        };
        if let Some(live) = &current
            && live.fingerprint == fp
        {
            live.set_generation(meta.generation);
            return Ok(Lookup::Ready(live.clone()));
        }

        match self.start_process_locked(key, &pstate, meta, &fp).await {
            Ok(lookup) => Ok(lookup),
            Err(e) => match current {
                Some(live) => {
                    tracing::warn!(process = %key, error = %format!("{e:#}"), "keeping the running generation");
                    Ok(Lookup::Ready(live))
                }
                None => Err(e),
            },
        }
    }

    async fn start_process_locked(
        self: &Arc<Self>,
        key: &ProcessKey,
        pstate: &ProcessState,
        meta: &AccountMeta,
        fingerprint: &str,
    ) -> Result<Lookup> {
        let account = key.account();
        let starting = Instant::now();
        let bundle = &meta.bundle;

        let uid = self.uids.as_ref().map(|u| u.uid(account)).transpose()?;
        let account_dir = self.cfg.state_dir.join("a").join(account.as_str());
        let account_run = self.account_run_dir(account);
        let slot_dir_name = key.slot_dir_name();
        let slot_state_dir = account_dir.join(&slot_dir_name);
        let slot_run_dir = account_run.join(&slot_dir_name);
        for dir in [&account_run, &account_dir, &slot_state_dir, &slot_run_dir] {
            std::fs::create_dir_all(dir)?;
            if let Some(uid) = uid {
                super::uids::own(dir, uid, 0o700)?;
            }
        }

        let binding_socket = self.ensure_binding_socket(account, uid).await?;
        let starts = {
            let mut slot = pstate.slot.lock().await;
            slot.starts += 1;
            slot.starts
        };

        let is_isolated_worker =
            matches!((&self.cfg.isolation_mode, key), (IsolationMode::Worker, ProcessKey::Worker(_, _)));
        let scope_bundle = match (&self.cfg.isolation_mode, key) {
            (IsolationMode::Account, ProcessKey::Account(_)) => (**bundle).clone(),
            (IsolationMode::Worker, ProcessKey::Account(_)) => shared_subset_bundle(bundle, &meta.plan),
            (IsolationMode::Worker, ProcessKey::Worker(_, script)) => isolated_worker_bundle(bundle, script)?,
            (IsolationMode::Account, ProcessKey::Worker(_, _)) => {
                bail!("worker process requested in account isolation mode")
            }
        };

        let has_do = !is_isolated_worker && selvedge_workerd::render::uses_durable_objects(&scope_bundle);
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
            let old = pstate.slot.lock().await.live.take();
            if let Some(old) = old {
                old.stop(DRAIN_GRACE, "replaced").await;
            }
        }

        let tag = format!("g{}-{starts}", bundle.generation);
        let do_dir =
            if local_do { account_dir.join("do-local") } else { slot_state_dir.join(format!("do-{tag}")) };
        let opts = RenderOptions {
            dir: slot_state_dir.join(&tag),
            socket_dir: slot_run_dir.join(&tag),
            binding_socket,
            max_compatibility_date: self.max_date.clone(),
            do_storage_dir: do_dir.clone(),
            cluster,
            containers: match &self.shim {
                Some(shim) if !is_isolated_worker && !scope_bundle.containers.is_empty() => {
                    Some(selvedge_workerd::ContainerOptions {
                        socket: slot_run_dir.join(&tag).join("d.sock"),
                        interceptor_image: shim.config().interceptor_image.clone(),
                        // Unique to this process, on this runner.
                        session: format!("{}-{}-{tag}", self.agent_id, &account.as_str()[..12]),
                    })
                }
                _ => None,
            },
            outbound_allow_domains: self.cfg.effective_outbound_allow_domains(),
        };
        if self.shim.is_none() && !is_isolated_worker && !scope_bundle.containers.is_empty() {
            tracing::warn!(%account, "the account has container applications, but this agent does not run containers (--containers-url)");
        }
        self.fetch_blobs(&scope_bundle).await?;
        let blob_dir = self.cfg.state_dir.join("blobs");
        let source = move |sha: &str| -> Result<Vec<u8>> {
            std::fs::read(blob_dir.join(sha)).with_context(|| format!("blob {sha}"))
        };
        let rendered = match (&self.cfg.isolation_mode, key) {
            (IsolationMode::Account, ProcessKey::Account(_)) => render(bundle, &opts, &source)?,
            (IsolationMode::Worker, ProcessKey::Account(_)) => {
                render_shared_subset(bundle, &meta.plan, &opts, &source)?
            }
            (IsolationMode::Worker, ProcessKey::Worker(_, script)) => {
                render_isolated_worker(bundle, script, &opts, &source)?
            }
            (IsolationMode::Account, ProcessKey::Worker(_, _)) => unreachable!(),
        };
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
                        classes: selvedge_workerd::render::container_classes(&scope_bundle)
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
        let label = format!("{key}/{tag}");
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
            if let Err(e) = super::limits::place(dir, key, pid, limits) {
                tracing::warn!(process = %key, error = %e, "placing workerd process in its cgroup failed");
            }
        }
        tracing::info!(%account, process = %key, generation = bundle.generation, "account process ready");
        crate::metrics::AGENT_PROCESSES.add(&[], 1);
        crate::metrics::AGENT_PROCESS_STARTS.inc(&[]);
        crate::metrics::AGENT_PROCESS_START_DURATION.observe(&[], starting.elapsed());
        let live = Arc::new(Live {
            generation: AtomicI64::new(bundle.generation),
            fingerprint: fingerprint.to_owned(),
            sockets: rendered.sockets.iter().cloned().collect(),
            splits: rendered.splits.iter().map(|(s, p, v)| (s.clone(), (*p, v.clone()))).collect(),
            process: Mutex::new(Some(process)),
            render_dir: opts.dir.clone(),
            socket_dir: opts.socket_dir.clone(),
            do_dir: (!local_do).then_some(do_dir),
            local_do,
            clustered: opts.cluster.is_some(),
            exited: AtomicBool::new(false),
            containers,
            storage: StdMutex::new(storage),
        });
        let old = pstate.slot.lock().await.live.replace(live.clone());
        if let Some(timeout) = self.cfg.hang_timeout {
            tokio::spawn(self.clone().monitor(key.clone(), live.clone(), timeout));
        }
        if live.storage.lock().expect("poisoned").is_some() {
            tokio::spawn(self.clone().watch_exit(key.clone(), live.clone()));
        }
        if let Some(old) = old {
            tokio::spawn(async move { old.stop(DRAIN_GRACE, "replaced").await });
        }
        Ok(Lookup::Ready(live))
    }

    async fn ensure_binding_socket(
        self: &Arc<Self>,
        account: &AccountId,
        uid: Option<u32>,
    ) -> Result<PathBuf> {
        let shared = self.account_shared(account);
        let mut guard = shared.binding_socket.lock().await;
        if let Some(p) = guard.as_ref() {
            return Ok(p.clone());
        }
        let p = self.account_run_dir(account).join("b.sock");
        let weak: Weak<Manager> = Arc::downgrade(self);
        let d1_lookup: super::bindings::D1SocketLookup = Arc::new(move |acct| {
            let weak = weak.clone();
            Box::pin(async move {
                let mgr = weak.upgrade()?;
                mgr.d1_socket(acct).await
            })
        });
        super::bindings::serve(
            self.cfg.clone(),
            account.clone(),
            &p,
            self.tails.clone(),
            self.obs.clone(),
            self.http.clone(),
            uid,
            d1_lookup,
        )?;
        *guard = Some(p.clone());
        Ok(p)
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
        let canary_modules = bundle
            .scripts
            .iter()
            .filter_map(|s| s.canary.as_ref())
            .flat_map(|c| &c.script.modules)
            .map(|m| &m.sha256);
        let manifests = bundle.scripts.iter().filter_map(|s| s.assets.as_ref()).map(|a| &a.manifest);
        for sha in modules.chain(canary_modules).chain(manifests) {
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

    /// Every running process: `(key, pid)`.
    pub async fn live_pids(&self) -> Vec<(ProcessKey, u32)> {
        let states: Vec<_> =
            self.processes.lock().expect("poisoned").iter().map(|(k, s)| (k.clone(), s.clone())).collect();
        let mut out = Vec::new();
        for (key, state) in states {
            let live = state.slot.lock().await.live.clone();
            if let Some(live) = live
                && let Some(pid) = live.process.lock().await.as_ref().and_then(WorkerdProcess::pid)
            {
                out.push((key, pid));
            }
        }
        out
    }

    /// Restarts a process that went over its limits, if `pid` is still its
    /// process: SIGTERM, then SIGKILL after a grace period; the next request
    /// starts a new one.
    pub async fn restart_over_limit(&self, key: &ProcessKey, pid: u32) {
        let Some(state) = self.processes.lock().expect("poisoned").get(key).cloned() else { return };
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
    /// stopped. A hung process is killed independently without affecting other
    /// workers in the same account.
    async fn monitor(self: Arc<Self>, key: ProcessKey, live: Arc<Live>, timeout: Duration) {
        let Some(socket) = live.sockets.get(selvedge_workerd::render::HEALTH_SERVICE).cloned() else {
            return;
        };
        let mut answered = Instant::now();
        loop {
            tokio::time::sleep(PROBE_INTERVAL).await;
            if !self.is_current(&key, &live).await || !live.alive().await {
                return;
            }
            // Waits up to the deadline, so a process busy with long but finite
            // work is not mistaken for a hung one.
            let left = timeout.saturating_sub(answered.elapsed());
            if tokio::time::timeout(left, selvedge_workerd::supervisor::probe(&socket)).await == Ok(true) {
                answered = Instant::now();
            } else if answered.elapsed() >= timeout {
                tracing::warn!(process = %key, generation = live.generation(), ?timeout, "workerd process stopped responding; killing it");
                self.stop_if_current(&key, &live, "hung").await;
                return;
            }
        }
    }

    async fn is_current(&self, key: &ProcessKey, live: &Arc<Live>) -> bool {
        let state = self.processes.lock().expect("poisoned").get(key).cloned();
        match state {
            Some(state) => state.slot.lock().await.live.as_ref().is_some_and(|l| Arc::ptr_eq(l, live)),
            None => false,
        }
    }

    /// Notices a cluster process that exited on its own (a crash, a kernel OOM
    /// kill) or was fenced by the S3 proxy (clock skew against the bucket) as
    /// it happens rather than at the next request.
    async fn watch_exit(self: Arc<Self>, key: ProcessKey, live: Arc<Live>) {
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
                        tracing::warn!(process = %key, generation = live.generation(), %reason, "fencing workerd process");
                        self.stop_if_current(&key, &live, "clock-skew").await;
                        return;
                    }
                    // Channel closed (process retired elsewhere).
                    fence_rx = None;
                }
                () = tokio::time::sleep(EXIT_POLL) => {
                    if !self.is_current(&key, &live).await {
                        return;
                    }
                    if !live.alive().await {
                        tracing::warn!(account = %key.account(), process = %key, generation = live.generation(), "account process exited");
                        self.stop_if_current(&key, &live, "exited").await;
                        return;
                    }
                }
            }
        }
    }

    /// Stops a process at once, such as a hung one: it cannot drain, since
    /// draining needs the thread that is stuck.
    async fn stop_if_current(&self, key: &ProcessKey, live: &Arc<Live>, reason: &'static str) {
        let state = self.processes.lock().expect("poisoned").get(key).cloned();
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

    async fn stop_account_processes(&self, account: &AccountId, reason: &'static str) {
        for key in self.account_process_keys(account) {
            let state = self.process_state(&key);
            stop_current(&state, reason).await;
        }
    }

    /// Stops processes unused for longer than the idle timeout.
    pub async fn evict_idle(&self) {
        let idle: Vec<ProcessKey> = self
            .last_used
            .lock()
            .expect("poisoned")
            .iter()
            .filter(|(_, t)| t.elapsed() > self.cfg.idle_timeout)
            .map(|(k, _)| k.clone())
            .collect();
        for key in idle {
            let state = self.process_state(&key);
            let start = state.start.lock().await;
            let live = {
                let mut slot = state.slot.lock().await;
                // Re-check under the lock: a request may have just used it.
                let mut last_used = self.last_used.lock().expect("poisoned");
                let still_idle = last_used.get(&key).is_some_and(|t| t.elapsed() > self.cfg.idle_timeout);
                if !still_idle {
                    continue;
                }
                last_used.remove(&key);
                slot.live.take()
            };
            let Some(live) = live else { continue };
            tracing::info!(process = %key, "stopping idle workerd process");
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
        let states: Vec<_> = self.processes.lock().expect("poisoned").values().cloned().collect();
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
            tracing::info!(%account, %node, "gave up the cluster lease of a workerd process that ended without leaving the cluster; peers take its Durable Objects over now");
        }
        Ok(Retired::NoRecord | Retired::AlreadyGone) => {}
        Err(e) => tracing::warn!(
            %account,
            error = %format!("{e:#}"),
            "giving up an ended workerd process's cluster lease failed; its Durable Objects move when the lease expires"
        ),
    }
}

async fn stop_current(state: &ProcessState, reason: &'static str) {
    let old = state.slot.lock().await.live.take();
    if let Some(old) = old {
        tokio::spawn(async move { old.stop(DRAIN_GRACE, reason).await });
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
