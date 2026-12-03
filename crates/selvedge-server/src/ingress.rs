//! Automatic Kubernetes Ingress and TLS provisioning for per-account
//! `workers.dev` wildcard domains (RFC 0004).
//!
//! When enabled, a background reconciler in the `api` process ensures every
//! account with at least one `workers.dev`-enabled Worker has a Kubernetes
//! `networking.k8s.io/v1` `Ingress` for `*.<subdomain>.<workersDevZone>`
//! pointing at the Selvedge gateway, annotated for `cert-manager` (or any
//! annotation-driven TLS controller). Stale Ingresses are updated on subdomain
//! change and removed when accounts or their `workers.dev` Workers are deleted.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use selvedge_core::AccountId;
use selvedge_store::Db;
use selvedge_store::workers_tls::ActiveWorkersSubdomain;
use serde_json::{Map, Value, json};
use tokio::sync::Notify;

const SERVICE_ACCOUNT: &str = "/var/run/secrets/kubernetes.io/serviceaccount";

const MANAGED_BY_KEY: &str = "app.kubernetes.io/managed-by";
const COMPONENT_KEY: &str = "app.kubernetes.io/component";
const INSTANCE_KEY: &str = "app.kubernetes.io/instance";
const ACCOUNT_LABEL_KEY: &str = "selvedge.dev/account";
const SUBDOMAIN_LABEL_KEY: &str = "selvedge.dev/subdomain";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IssuerKind {
    ClusterIssuer,
    Issuer,
}

impl IssuerKind {
    pub fn parse(s: &str) -> Result<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "clusterissuer" | "cluster-issuer" | "cluster_issuer" => Ok(Self::ClusterIssuer),
            "issuer" => Ok(Self::Issuer),
            other => bail!("unsupported cert-manager issuer kind `{other}`; use ClusterIssuer or Issuer"),
        }
    }

    pub fn annotation_key(self) -> &'static str {
        match self {
            Self::ClusterIssuer => "cert-manager.io/cluster-issuer",
            Self::Issuer => "cert-manager.io/issuer",
        }
    }
}

#[derive(Debug, Clone)]
pub struct WorkersIngressConfig {
    pub workers_dev_zone: String,
    pub gateway_service: String,
    pub gateway_port: u16,
    pub ingress_class: Option<String>,
    pub issuer_name: Option<String>,
    pub issuer_kind: IssuerKind,
    pub name_prefix: String,
    pub instance: String,
    pub annotations: BTreeMap<String, String>,
    pub labels: BTreeMap<String, String>,
    pub reconcile_interval: Duration,
}

impl WorkersIngressConfig {
    pub fn label_selector(&self) -> String {
        format!("{MANAGED_BY_KEY}=selvedge,{COMPONENT_KEY}=workers-ingress,{INSTANCE_KEY}={}", self.instance)
    }
}

/// Sanitize a DNS-1123 prefix so `{prefix}-{32hex}-tls` always stays <= 63 chars.
pub fn sanitize_prefix(raw: &str) -> String {
    let mut out = String::new();
    for ch in raw.chars() {
        let c = ch.to_ascii_lowercase();
        if c.is_ascii_alphanumeric() || c == '-' {
            out.push(c);
        } else if !out.ends_with('-') {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    let capped: String = trimmed.chars().take(24).collect();
    let capped = capped.trim_end_matches('-');
    if capped.is_empty() { "slv-acct".to_owned() } else { capped.to_owned() }
}

pub fn ingress_name(prefix: &str, account: &AccountId) -> String {
    format!("{}-{account}", sanitize_prefix(prefix))
}

pub fn secret_name(prefix: &str, account: &AccountId) -> String {
    format!("{}-{account}-tls", sanitize_prefix(prefix))
}

pub fn wildcard_host(subdomain: &str, zone: &str) -> String {
    format!("*.{}.{}", subdomain.trim().trim_matches('.'), zone.trim().trim_matches('.'))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TlsState {
    Ready,
    Pending,
    Failed,
}

impl TlsState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ready => "ready",
            Self::Pending => "pending",
            Self::Failed => "failed",
        }
    }
}

/// Builds the desired `networking.k8s.io/v1` Ingress manifest for an account.
pub fn build_ingress(cfg: &WorkersIngressConfig, account: &AccountId, subdomain: &str) -> Value {
    let name = ingress_name(&cfg.name_prefix, account);
    let tls_secret = secret_name(&cfg.name_prefix, account);
    let host = wildcard_host(subdomain, &cfg.workers_dev_zone);

    let mut labels = Map::new();
    for (k, v) in &cfg.labels {
        labels.insert(k.clone(), Value::String(v.clone()));
    }
    labels.insert(MANAGED_BY_KEY.into(), Value::String("selvedge".into()));
    labels.insert(COMPONENT_KEY.into(), Value::String("workers-ingress".into()));
    labels.insert(INSTANCE_KEY.into(), Value::String(cfg.instance.clone()));
    labels.insert(ACCOUNT_LABEL_KEY.into(), Value::String(account.to_string()));
    labels.insert(SUBDOMAIN_LABEL_KEY.into(), Value::String(subdomain.to_owned()));

    let mut annotations = Map::new();
    for (k, v) in &cfg.annotations {
        annotations.insert(k.clone(), Value::String(v.clone()));
    }
    if let Some(issuer) = cfg.issuer_name.as_deref().filter(|s| !s.is_empty()) {
        annotations.insert(cfg.issuer_kind.annotation_key().into(), Value::String(issuer.to_owned()));
    }

    let mut spec = json!({
        "tls": [{
            "hosts": [host],
            "secretName": tls_secret,
        }],
        "rules": [{
            "host": host,
            "http": {
                "paths": [{
                    "path": "/",
                    "pathType": "Prefix",
                    "backend": {
                        "service": {
                            "name": cfg.gateway_service,
                            "port": { "number": cfg.gateway_port },
                        },
                    },
                }],
            },
        }],
    });
    if let Some(class) = cfg.ingress_class.as_deref().filter(|s| !s.is_empty()) {
        spec["ingressClassName"] = Value::String(class.to_owned());
    }

    json!({
        "apiVersion": "networking.k8s.io/v1",
        "kind": "Ingress",
        "metadata": {
            "name": name,
            "labels": labels,
            "annotations": annotations,
        },
        "spec": spec,
    })
}

/// Whether an existing Ingress matches the desired spec, managed labels and
/// configured annotations closely enough to skip an update.
pub fn ingress_matches(existing: &Value, desired: &Value) -> bool {
    if existing.pointer("/spec/tls") != desired.pointer("/spec/tls") {
        return false;
    }
    if existing.pointer("/spec/rules") != desired.pointer("/spec/rules") {
        return false;
    }
    if existing.pointer("/spec/ingressClassName") != desired.pointer("/spec/ingressClassName") {
        return false;
    }
    if let Some(want_labels) = desired.pointer("/metadata/labels").and_then(Value::as_object) {
        let got = existing.pointer("/metadata/labels").and_then(Value::as_object);
        for (k, v) in want_labels {
            if got.and_then(|m| m.get(k)) != Some(v) {
                return false;
            }
        }
    }
    if let Some(want_ann) = desired.pointer("/metadata/annotations").and_then(Value::as_object) {
        let got = existing.pointer("/metadata/annotations").and_then(Value::as_object);
        for (k, v) in want_ann {
            if got.and_then(|m| m.get(k)) != Some(v) {
                return false;
            }
        }
    }
    true
}

/// Evaluates a `cert-manager.io/v1` `Certificate` object for `expected_host`.
pub fn evaluate_certificate(cert: &Value, expected_host: &str) -> (TlsState, Option<String>) {
    let dns_names: Vec<&str> = cert
        .pointer("/spec/dnsNames")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !dns_names.is_empty() && !dns_names.iter().any(|h| h.eq_ignore_ascii_case(expected_host)) {
        return (TlsState::Pending, Some(format!("Waiting for certificate to include {expected_host}")));
    }

    let conditions = cert.pointer("/status/conditions").and_then(Value::as_array);
    let find_cond = |ty: &str| {
        conditions.into_iter().flatten().find(|c| c.get("type").and_then(Value::as_str) == Some(ty))
    };
    let fmt_detail = |c: &Value| -> Option<String> {
        let reason = c.get("reason").and_then(Value::as_str).unwrap_or("");
        let msg = c.get("message").and_then(Value::as_str).unwrap_or("");
        match (reason.is_empty(), msg.is_empty()) {
            (true, true) => None,
            (false, true) => Some(reason.to_owned()),
            (true, false) => Some(msg.to_owned()),
            (false, false) => Some(format!("{reason}: {msg}")),
        }
    };

    if let Some(ready) = find_cond("Ready") {
        let status = ready.get("status").and_then(Value::as_str).unwrap_or("");
        if status == "True" {
            return (TlsState::Ready, None);
        }
        let reason = ready.get("reason").and_then(Value::as_str).unwrap_or("");
        let failed_attempts =
            cert.pointer("/status/failedIssuanceAttempts").and_then(Value::as_u64).unwrap_or(0);
        if failed_attempts > 0
            || matches!(reason, "Failed" | "Invalid" | "IssuerNotFound" | "IncorrectIssuer" | "RequestError")
        {
            return (TlsState::Failed, fmt_detail(ready));
        }
        if let Some(issuing) = find_cond("Issuing") {
            let is_status = issuing.get("status").and_then(Value::as_str).unwrap_or("");
            let is_reason = issuing.get("reason").and_then(Value::as_str).unwrap_or("");
            if is_reason == "Failed" {
                return (TlsState::Failed, fmt_detail(issuing));
            }
            if is_status == "True" {
                return (TlsState::Pending, fmt_detail(issuing));
            }
        }
        return (TlsState::Pending, fmt_detail(ready));
    }

    if let Some(issuing) = find_cond("Issuing") {
        let reason = issuing.get("reason").and_then(Value::as_str).unwrap_or("");
        if reason == "Failed" {
            return (TlsState::Failed, fmt_detail(issuing));
        }
        return (TlsState::Pending, fmt_detail(issuing));
    }

    (TlsState::Pending, Some("Waiting for certificate status".into()))
}

/// Fallback readiness check when cert-manager's `Certificate` CRD is unavailable.
pub fn evaluate_secret(secret: &Value) -> (TlsState, Option<String>) {
    let has = |key: &str| {
        secret.pointer(&format!("/data/{key}")).and_then(Value::as_str).is_some_and(|v| !v.is_empty())
    };
    if has("tls.crt") && has("tls.key") {
        (TlsState::Ready, None)
    } else {
        (TlsState::Pending, Some("Waiting for TLS secret to be populated".into()))
    }
}

#[async_trait]
pub trait IngressClient: Send + Sync {
    async fn list_managed(&self, label_selector: &str) -> Result<Vec<Value>>;
    async fn create_ingress(&self, ingress: &Value) -> Result<()>;
    async fn patch_ingress(&self, name: &str, ingress: &Value) -> Result<()>;
    async fn delete_ingress(&self, name: &str) -> Result<()>;
    async fn get_certificate(&self, name: &str) -> Result<Option<Value>>;
    async fn get_secret(&self, name: &str) -> Result<Option<Value>>;
}

/// Talks directly to the Kubernetes API server using the pod's ServiceAccount.
pub struct KubeIngressClient {
    http: reqwest::Client,
    server: String,
    namespace: String,
    token: PathBuf,
}

impl KubeIngressClient {
    pub fn in_cluster() -> Result<Self> {
        let dir = PathBuf::from(SERVICE_ACCOUNT);
        let host = std::env::var("KUBERNETES_SERVICE_HOST")
            .context("not running in a Kubernetes pod (KUBERNETES_SERVICE_HOST is not set)")?;
        let port = std::env::var("KUBERNETES_SERVICE_PORT").unwrap_or_else(|_| "443".into());
        let host = if host.contains(':') { format!("[{host}]") } else { host };
        let ca = std::fs::read(dir.join("ca.crt")).context("reading the service account's CA")?;
        let namespace = std::fs::read_to_string(dir.join("namespace"))
            .context("reading the service account's namespace")?
            .trim()
            .to_owned();
        let http = reqwest::Client::builder()
            .tls_built_in_root_certs(false)
            .add_root_certificate(reqwest::Certificate::from_pem(&ca)?)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(20))
            .build()?;
        Ok(Self { http, server: format!("https://{host}:{port}"), namespace, token: dir.join("token") })
    }

    async fn call(&self, method: reqwest::Method, path: &str, body: Option<&Value>) -> Result<(u16, Value)> {
        let token =
            tokio::fs::read_to_string(&self.token).await.context("reading the service account token")?;
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.server))
            .bearer_auth(token.trim())
            .header("accept", "application/json");
        if let Some(b) = body {
            let ct = if method == reqwest::Method::PATCH {
                "application/merge-patch+json"
            } else {
                "application/json"
            };
            req = req.header("content-type", ct).body(b.to_string());
        }
        let resp = req.send().await.with_context(|| format!("{method} {path}"))?;
        let status = resp.status().as_u16();
        let value = resp.json().await.unwrap_or(Value::Null);
        Ok((status, value))
    }

    fn ingresses_path(&self) -> String {
        format!("/apis/networking.k8s.io/v1/namespaces/{}/ingresses", self.namespace)
    }
}

fn kube_message(body: &Value) -> String {
    body.get("message").and_then(Value::as_str).unwrap_or("(no message)").to_owned()
}

#[async_trait]
impl IngressClient for KubeIngressClient {
    async fn list_managed(&self, label_selector: &str) -> Result<Vec<Value>> {
        let encoded =
            percent_encoding::utf8_percent_encode(label_selector, percent_encoding::NON_ALPHANUMERIC);
        let path = format!("{}?labelSelector={encoded}", self.ingresses_path());
        match self.call(reqwest::Method::GET, &path, None).await? {
            (200, body) => Ok(body.get("items").and_then(Value::as_array).cloned().unwrap_or_default()),
            (status, body) => bail!("listing ingresses: {status} {}", kube_message(&body)),
        }
    }

    async fn create_ingress(&self, ingress: &Value) -> Result<()> {
        match self.call(reqwest::Method::POST, &self.ingresses_path(), Some(ingress)).await? {
            (200 | 201 | 409, _) => Ok(()),
            (status, body) => bail!("creating ingress: {status} {}", kube_message(&body)),
        }
    }

    async fn patch_ingress(&self, name: &str, ingress: &Value) -> Result<()> {
        let path = format!("{}/{name}", self.ingresses_path());
        match self.call(reqwest::Method::PATCH, &path, Some(ingress)).await? {
            (200, _) => Ok(()),
            (status, body) => bail!("patching ingress {name}: {status} {}", kube_message(&body)),
        }
    }

    async fn delete_ingress(&self, name: &str) -> Result<()> {
        let path = format!("{}/{name}", self.ingresses_path());
        match self.call(reqwest::Method::DELETE, &path, None).await? {
            (200 | 202 | 404, _) => Ok(()),
            (status, body) => bail!("deleting ingress {name}: {status} {}", kube_message(&body)),
        }
    }

    async fn get_certificate(&self, name: &str) -> Result<Option<Value>> {
        let path = format!("/apis/cert-manager.io/v1/namespaces/{}/certificates/{name}", self.namespace);
        match self.call(reqwest::Method::GET, &path, None).await? {
            (200, body) => Ok(Some(body)),
            // 404 when the Certificate does not exist yet or CRD is absent; 403
            // if RBAC intentionally omits cert-manager. Fall back to Secret.
            (403 | 404, _) => Ok(None),
            (status, body) => bail!("reading certificate {name}: {status} {}", kube_message(&body)),
        }
    }

    async fn get_secret(&self, name: &str) -> Result<Option<Value>> {
        let path = format!("/api/v1/namespaces/{}/secrets/{name}", self.namespace);
        match self.call(reqwest::Method::GET, &path, None).await? {
            (200, body) => Ok(Some(body)),
            (403 | 404, _) => Ok(None),
            (status, body) => bail!("reading secret {name}: {status} {}", kube_message(&body)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountTlsUpdate {
    pub account_id: AccountId,
    pub host: String,
    pub state: TlsState,
    pub message: Option<String>,
}

#[derive(Debug, Default)]
pub struct ReconcileReport {
    pub created: usize,
    pub updated: usize,
    pub deleted: usize,
    pub statuses: Vec<AccountTlsUpdate>,
}

/// Runs one declarative reconciliation pass against `client` for `desired`.
pub async fn reconcile_desired(
    client: &dyn IngressClient,
    cfg: &WorkersIngressConfig,
    desired: &[ActiveWorkersSubdomain],
) -> Result<ReconcileReport> {
    let existing_list = client.list_managed(&cfg.label_selector()).await?;
    let mut existing_by_name: HashMap<String, Value> = HashMap::new();
    for ing in existing_list {
        if let Some(name) = ing.pointer("/metadata/name").and_then(Value::as_str) {
            existing_by_name.insert(name.to_owned(), ing);
        }
    }

    let mut report = ReconcileReport::default();
    let mut keep_names = HashSet::new();

    for item in desired {
        let name = ingress_name(&cfg.name_prefix, &item.account_id);
        let tls_secret = secret_name(&cfg.name_prefix, &item.account_id);
        let host = wildcard_host(&item.subdomain, &cfg.workers_dev_zone);
        let manifest = build_ingress(cfg, &item.account_id, &item.subdomain);
        keep_names.insert(name.clone());

        match existing_by_name.get(&name) {
            None => {
                client.create_ingress(&manifest).await?;
                report.created += 1;
            }
            Some(cur) if !ingress_matches(cur, &manifest) => {
                client.patch_ingress(&name, &manifest).await?;
                report.updated += 1;
            }
            Some(_) => {}
        }

        let (state, message) = match client.get_certificate(&tls_secret).await {
            Ok(Some(cert)) => evaluate_certificate(&cert, &host),
            Ok(None) => match client.get_secret(&tls_secret).await {
                Ok(Some(secret)) => evaluate_secret(&secret),
                Ok(None) => (TlsState::Pending, Some("Waiting for certificate issuance".into())),
                Err(e) => (TlsState::Pending, Some(format!("Checking TLS secret: {e}"))),
            },
            Err(e) => (TlsState::Pending, Some(format!("Checking Certificate: {e}"))),
        };
        report.statuses.push(AccountTlsUpdate { account_id: item.account_id.clone(), host, state, message });
    }

    for name in existing_by_name.keys() {
        if !keep_names.contains(name) {
            client.delete_ingress(name).await?;
            report.deleted += 1;
        }
    }

    Ok(report)
}

/// Handle shared with API handlers to wake the reconciler immediately on
/// Worker deploy, subdomain changes, or account deletion.
pub struct WorkersIngressController {
    wake: Notify,
}

impl WorkersIngressController {
    pub fn start(db: Db, cfg: WorkersIngressConfig, client: Arc<dyn IngressClient>) -> Arc<Self> {
        let ctrl = Arc::new(Self { wake: Notify::new() });
        let run = ctrl.clone();
        tokio::spawn(async move {
            let mut interval = tokio::time::interval(cfg.reconcile_interval);
            interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    _ = interval.tick() => {}
                    _ = run.wake.notified() => {
                        // Brief coalesce window for rapid deploy/subdomain bursts.
                        tokio::time::sleep(Duration::from_millis(200)).await;
                    }
                }
                if let Err(e) = reconcile_db(&db, client.as_ref(), &cfg).await {
                    tracing::warn!(error = %format!("{e:#}"), "workers ingress reconcile failed");
                }
            }
        });
        ctrl
    }

    /// Requests an immediate reconciliation pass (non-blocking).
    pub fn trigger(&self) {
        self.wake.notify_one();
    }
}

async fn reconcile_db(db: &Db, client: &dyn IngressClient, cfg: &WorkersIngressConfig) -> Result<()> {
    let outcome = db
        .with_workers_ingress_lock(|| async {
            let desired = db.active_workers_subdomains().await?;
            let report = reconcile_desired(client, cfg, &desired).await?;
            let active_ids: Vec<String> = desired.iter().map(|d| d.account_id.to_string()).collect();
            for st in &report.statuses {
                db.upsert_workers_tls(&st.account_id, &st.host, st.state.as_str(), st.message.as_deref())
                    .await?;
            }
            db.prune_workers_tls(&active_ids).await?;
            Ok(report)
        })
        .await?;
    if let Some(r) = outcome {
        if r.created > 0 || r.updated > 0 || r.deleted > 0 {
            tracing::info!(
                created = r.created,
                updated = r.updated,
                deleted = r.deleted,
                accounts = r.statuses.len(),
                "reconciled per-account workers Ingresses"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct MemoryIngressClient {
        ingresses: Mutex<HashMap<String, Value>>,
        certificates: Mutex<HashMap<String, Value>>,
        secrets: Mutex<HashMap<String, Value>>,
    }

    #[async_trait]
    impl IngressClient for MemoryIngressClient {
        async fn list_managed(&self, _selector: &str) -> Result<Vec<Value>> {
            Ok(self.ingresses.lock().unwrap().values().cloned().collect())
        }
        async fn create_ingress(&self, ingress: &Value) -> Result<()> {
            let name = ingress.pointer("/metadata/name").and_then(Value::as_str).unwrap().to_owned();
            self.ingresses.lock().unwrap().insert(name, ingress.clone());
            Ok(())
        }
        async fn patch_ingress(&self, name: &str, ingress: &Value) -> Result<()> {
            self.ingresses.lock().unwrap().insert(name.to_owned(), ingress.clone());
            Ok(())
        }
        async fn delete_ingress(&self, name: &str) -> Result<()> {
            self.ingresses.lock().unwrap().remove(name);
            Ok(())
        }
        async fn get_certificate(&self, name: &str) -> Result<Option<Value>> {
            Ok(self.certificates.lock().unwrap().get(name).cloned())
        }
        async fn get_secret(&self, name: &str) -> Result<Option<Value>> {
            Ok(self.secrets.lock().unwrap().get(name).cloned())
        }
    }

    fn test_cfg() -> WorkersIngressConfig {
        WorkersIngressConfig {
            workers_dev_zone: "workers.example.com".into(),
            gateway_service: "slv-gateway".into(),
            gateway_port: 80,
            ingress_class: Some("nginx".into()),
            issuer_name: Some("letsencrypt-dns01".into()),
            issuer_kind: IssuerKind::ClusterIssuer,
            name_prefix: "slv-acct".into(),
            instance: "slv".into(),
            annotations: BTreeMap::from([("nginx.ingress.kubernetes.io/proxy-body-size".into(), "0".into())]),
            labels: BTreeMap::from([("team".into(), "platform".into())]),
            reconcile_interval: Duration::from_secs(30),
        }
    }

    #[test]
    fn naming_stays_within_dns_1123_limits() {
        let acct: AccountId = "0123456789abcdef0123456789abcdef".parse().unwrap();
        let long_prefix = "very-long-release-name-for-selvedge-production";
        assert!(ingress_name(long_prefix, &acct).len() <= 63);
        assert!(secret_name(long_prefix, &acct).len() <= 63);
        assert_eq!(sanitize_prefix("My_Release!"), "my-release");
        assert_eq!(sanitize_prefix("---"), "slv-acct");
    }

    #[test]
    fn certificate_and_secret_evaluation() {
        let host = "*.alice.workers.example.com";
        let ready = json!({
            "spec": { "dnsNames": [host] },
            "status": { "conditions": [{ "type": "Ready", "status": "True", "reason": "Ready" }] }
        });
        assert_eq!(evaluate_certificate(&ready, host), (TlsState::Ready, None));

        let stale = json!({
            "spec": { "dnsNames": ["*.old.workers.example.com"] },
            "status": { "conditions": [{ "type": "Ready", "status": "True" }] }
        });
        assert_eq!(evaluate_certificate(&stale, host).0, TlsState::Pending);

        let failed = json!({
            "spec": { "dnsNames": [host] },
            "status": {
                "failedIssuanceAttempts": 2,
                "conditions": [{ "type": "Ready", "status": "False", "reason": "Issuing", "message": "DNS-01 failed" }]
            }
        });
        let (st, msg) = evaluate_certificate(&failed, host);
        assert_eq!(st, TlsState::Failed);
        assert!(msg.unwrap().contains("DNS-01 failed"));

        let empty_secret = json!({ "data": {} });
        assert_eq!(evaluate_secret(&empty_secret).0, TlsState::Pending);
        let good_secret = json!({ "data": { "tls.crt": "Y3J0", "tls.key": "a2V5" } });
        assert_eq!(evaluate_secret(&good_secret), (TlsState::Ready, None));
    }

    #[tokio::test]
    async fn reconcile_create_update_and_delete_lifecycle() {
        let cfg = test_cfg();
        let client = MemoryIngressClient::default();
        let acct: AccountId = "0123456789abcdef0123456789abcdef".parse().unwrap();

        // 1. First Worker published -> creates Ingress, status pending.
        let r1 = reconcile_desired(
            &client,
            &cfg,
            &[ActiveWorkersSubdomain { account_id: acct.clone(), subdomain: "alice".into() }],
        )
        .await
        .unwrap();
        assert_eq!((r1.created, r1.updated, r1.deleted), (1, 0, 0));
        assert_eq!(r1.statuses[0].host, "*.alice.workers.example.com");
        assert_eq!(r1.statuses[0].state, TlsState::Pending);

        // 2. Certificate becomes Ready -> idempotent pass (no create/update), status ready.
        client.certificates.lock().unwrap().insert(
            secret_name(&cfg.name_prefix, &acct),
            json!({
                "spec": { "dnsNames": ["*.alice.workers.example.com"] },
                "status": { "conditions": [{ "type": "Ready", "status": "True" }] }
            }),
        );
        let r2 = reconcile_desired(
            &client,
            &cfg,
            &[ActiveWorkersSubdomain { account_id: acct.clone(), subdomain: "alice".into() }],
        )
        .await
        .unwrap();
        assert_eq!((r2.created, r2.updated, r2.deleted), (0, 0, 0));
        assert_eq!(r2.statuses[0].state, TlsState::Ready);

        // 3. Account changes subdomain -> patches Ingress, old cert does not cover new host -> pending.
        let r3 = reconcile_desired(
            &client,
            &cfg,
            &[ActiveWorkersSubdomain { account_id: acct.clone(), subdomain: "alice-v2".into() }],
        )
        .await
        .unwrap();
        assert_eq!((r3.created, r3.updated, r3.deleted), (0, 1, 0));
        assert_eq!(r3.statuses[0].host, "*.alice-v2.workers.example.com");
        assert_eq!(r3.statuses[0].state, TlsState::Pending);

        // 4. Account deleted or all Workers disable workers.dev -> deletes stale Ingress.
        let r4 = reconcile_desired(&client, &cfg, &[]).await.unwrap();
        assert_eq!((r4.created, r4.updated, r4.deleted), (0, 0, 1));
        assert!(client.ingresses.lock().unwrap().is_empty());
    }
}
