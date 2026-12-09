//! Containers (RFC 0002): the `/containers` API `wrangler deploy` uses to
//! push an image and attach it to a Durable Object class, and the registry's
//! token service.
//!
//! An application is stored as the client sent it and answered the same way,
//! so `wrangler` sees no difference on the next deploy. Rollouts apply at
//! once: changing an application bumps the account's generation, runners
//! start a new process for the account, and its containers start again with
//! the new image as their Durable Objects are next used.

use axum::Router;
use axum::extract::{Path, Query, State as AxState};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use base64::Engine;
use selvedge_core::containers::{Resources, do_namespace_id, resources_of, split_image};
use selvedge_core::{AccountId, Binding};
use selvedge_store::{ContainerApp, ContainerAppFields};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Caller, JsonBody, State, account_access};
use crate::error::{ApiError, ApiResult, ok};
use crate::registry::{Credentials, Permissions, TokenSigner, USERNAME};

/// What the API needs to serve containers.
pub struct ContainersConfig {
    /// The registry's host (and port), as image references name it. Images
    /// must live under `<host>/<account id>/`.
    pub registry_host: String,
    /// Where the API reaches the registry itself, to delete a deleted
    /// application's images (`https://<host>` unless set).
    pub registry_url: String,
    /// Signs registry tokens; without it, credentials cannot be used.
    pub signer: Option<TokenSigner>,
    pub credentials: Credentials,
    /// The most one instance may ask for.
    pub max_instance: Resources,
    /// The containers controller's base URL, for reading live instance state.
    pub controller_url: Option<String>,
    /// HTTP client configured with mTLS for [`crate::tls::Role::Containers`].
    pub controller_http: reqwest::Client,
}

/// `max_instances` when an application does not say.
const DEFAULT_MAX_INSTANCES: i64 = 20;
/// The longest a credential may be asked for, in minutes.
const MAX_CREDENTIAL_MINUTES: u64 = 24 * 60;

pub fn routes() -> Router<State> {
    let base = "/client/v4/accounts/{account}/containers";
    Router::new()
        .route(&format!("{base}/me"), get(me))
        .route(&format!("{base}/applications"), get(list).post(create))
        .route(&format!("{base}/dash/applications"), get(list_dash_applications))
        .route(&format!("{base}/dash/applications/{{id}}/instances"), get(list_dash_instances))
        .route(&format!("{base}/applications/{{id}}"), get(describe).patch(modify).delete(remove))
        .route(&format!("{base}/applications/{{id}}/status"), get(app_status))
        .route(&format!("{base}/applications/{{id}}/instances"), get(app_instances))
        .route(&format!("{base}/applications/{{id}}/deployments"), get(app_deployments))
        .route(&format!("{base}/applications/{{id}}/rollouts"), get(rollouts).post(rollout))
        .route(&format!("{base}/applications/{{id}}/rollouts/{{rollout}}"), get(describe_rollout))
        .route(&format!("{base}/registries"), get(list_registries))
        .route(&format!("{base}/registries/{{domain}}/credentials"), post(credentials))
        .route("/registry/token", get(registry_token))
}

fn config(state: &State) -> ApiResult<&ContainersConfig> {
    state.containers.as_ref().ok_or_else(|| {
        ApiError::new(
            http::StatusCode::BAD_REQUEST,
            10300,
            "Containers are not enabled on this Selvedge installation (the API has no registry configured)",
        )
    })
}

fn not_found() -> ApiError {
    ApiError::new(http::StatusCode::NOT_FOUND, 10301, "Application not found")
}

/// Every Durable Object namespace of the account: `(id, script, class)`,
/// from the classes its scripts' current versions bind or export/migrate
/// (including unbound Durable Object classes hosting containers).
pub(super) async fn do_namespaces(
    state: &State,
    account: &AccountId,
) -> ApiResult<Vec<(String, String, String)>> {
    let mut out = std::collections::BTreeSet::new();
    for script in state.db.scripts(account).await? {
        for b in state.db.current_bindings(account, &script.id).await?.unwrap_or_default() {
            if let Binding::DurableObjectNamespace { class_name, script_name, .. } = b {
                let host = script_name.unwrap_or_else(|| script.id.clone());
                out.insert((do_namespace_id(account.as_str(), &host, &class_name), host, class_name));
            }
        }
        let (do_classes, _) = state.db.current_do_classes_and_exports(account, &script.id).await?;
        for class_name in do_classes {
            out.insert((
                do_namespace_id(account.as_str(), &script.id, &class_name),
                script.id.clone(),
                class_name,
            ));
        }
    }
    Ok(out.into_iter().collect())
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct InstanceCounts {
    healthy: usize,
    failed: usize,
    starting: usize,
    scheduling: usize,
    stopping: usize,
}

impl InstanceCounts {
    /// Non-exited, non-failed, non-stopping instances, reported as `instances`
    /// on application endpoints.
    fn live(self) -> usize {
        self.healthy + self.starting + self.scheduling
    }
}

#[derive(Deserialize)]
struct ControllerInstancesResponse {
    #[serde(default)]
    instances: Vec<crate::containers::Instance>,
}

async fn fetch_instances(
    state: &State,
    account: &AccountId,
    application: Option<&str>,
) -> Vec<crate::containers::Instance> {
    let Some(cfg) = state.containers.as_ref() else { return Vec::new() };
    let Some(base) = cfg.controller_url.as_deref().map(|u| u.trim_end_matches('/')).filter(|u| !u.is_empty())
    else {
        return Vec::new();
    };
    let mut query: Vec<(&str, &str)> = vec![("account", account.as_str())];
    if let Some(app) = application {
        query.push(("application", app));
    }
    let url = format!("{base}/internal/v1/containers");
    match cfg.controller_http.get(&url).bearer_auth(&state.internal_token).query(&query).send().await {
        Ok(resp) if resp.status().is_success() => match resp.json::<ControllerInstancesResponse>().await {
            Ok(body) => body.instances,
            Err(e) => {
                tracing::warn!(%url, error = %e, "decoding container instances from controller failed");
                Vec::new()
            }
        },
        Ok(resp) => {
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            tracing::warn!(
                %url,
                %status,
                %body,
                "containers controller returned an error while listing instances"
            );
            Vec::new()
        }
        Err(e) => {
            tracing::warn!(%url, error = %e, "querying containers controller for instances failed");
            Vec::new()
        }
    }
}

fn matches_app(inst: &crate::containers::Instance, app: &ContainerApp) -> bool {
    inst.application == app.id || inst.application == crate::containers::spec::label_value(&app.id)
}

fn is_visible_instance(inst: &crate::containers::Instance) -> bool {
    !matches!(inst.phase, crate::containers::Phase::Exited | crate::containers::Phase::Gone)
}

fn count_instances(instances: &[crate::containers::Instance], app: &ContainerApp) -> InstanceCounts {
    let mut counts = InstanceCounts::default();
    for i in instances.iter().filter(|i| matches_app(i, app)) {
        match i.phase {
            crate::containers::Phase::Running => {
                if i.terminating {
                    counts.stopping += 1;
                } else {
                    counts.healthy += 1;
                }
            }
            crate::containers::Phase::Pending => {
                if i.terminating {
                    counts.stopping += 1;
                } else if i.message.as_deref().is_some_and(|m| m.starts_with("not scheduled:")) {
                    counts.scheduling += 1;
                } else {
                    counts.starting += 1;
                }
            }
            crate::containers::Phase::Failed => {
                if !i.terminating {
                    counts.failed += 1;
                }
            }
            crate::containers::Phase::Exited | crate::containers::Phase::Gone => {}
        }
    }
    counts
}

fn instance_status(inst: &crate::containers::Instance) -> &'static str {
    if inst.terminating {
        return "stopping";
    }
    match inst.phase {
        crate::containers::Phase::Running => "running",
        crate::containers::Phase::Pending => {
            if inst.message.as_deref().is_some_and(|m| m.starts_with("not scheduled:")) {
                "scheduling"
            } else {
                "starting"
            }
        }
        crate::containers::Phase::Failed => "failed",
        crate::containers::Phase::Exited | crate::containers::Phase::Gone => "stopped",
    }
}

fn placement_status(inst: &crate::containers::Instance) -> &'static str {
    if inst.terminating {
        return "stopping";
    }
    match inst.phase {
        crate::containers::Phase::Running => "running",
        crate::containers::Phase::Pending => "placed",
        crate::containers::Phase::Failed => "failed",
        crate::containers::Phase::Exited | crate::containers::Phase::Gone => "stopped",
    }
}

fn created_at_of(inst: &crate::containers::Instance) -> String {
    if let Some(ts) = inst.created_at.as_deref().filter(|s| !s.is_empty()) {
        return ts.to_owned();
    }
    let ts = crate::registry::now().saturating_sub(inst.age_secs) as i64;
    chrono::DateTime::from_timestamp(ts, 0).map(|t| t.to_rfc3339()).unwrap_or_default()
}

fn durable_object_id_of(container_name: Option<&str>) -> Option<String> {
    let rest = container_name?.strip_prefix("workerd-")?;
    let object_id = rest.rsplit_once('-')?.1;
    (!object_id.is_empty() && object_id.bytes().all(|b| b.is_ascii_alphanumeric()))
        .then(|| object_id.to_owned())
}

fn instance_json(inst: &crate::containers::Instance, app: &ContainerApp) -> Value {
    let status = instance_status(inst);
    let placement = placement_status(inst);
    let created_at = created_at_of(inst);
    let location = (!inst.runner.is_empty()).then_some(inst.runner.as_str());
    let durable_object_id = durable_object_id_of(inst.container_name.as_deref());
    let mut v = json!({
        "id": inst.id,
        "name": inst.id,
        "status": status,
        "app_version": app.version,
        "created_at": created_at,
        "location": location,
        "durable_object_id": durable_object_id,
        "current_placement": {
            "id": inst.id,
            "status": {
                "container_status": placement,
                "health": placement,
            },
        },
    });
    if let Some(ip) = inst.ip {
        v["ip"] = json!(ip.to_string());
    }
    if let Some(message) = &inst.message {
        v["message"] = json!(message);
    }
    v
}

fn app_json(a: &ContainerApp, counts: InstanceCounts) -> Value {
    let mut v = a.spec.clone();
    v["id"] = json!(a.id);
    v["account_id"] = json!(a.account_id);
    v["name"] = json!(a.name);
    v["created_at"] = json!(a.created_at);
    v["version"] = json!(a.version);
    v["instances"] = json!(counts.live());
    v["max_instances"] = json!(a.max_instances);
    v["durable_objects"] = json!({ "namespace_id": a.namespace_id });
    v["configuration"]["image"] = json!(a.image);
    v
}

fn dash_app_json(a: &ContainerApp, counts: InstanceCounts) -> Value {
    let mut v = app_json(a, counts);
    v["image"] = json!(a.image);
    v["updated_at"] = json!(a.created_at);
    v["health"] = json!({
        "instances": {
            "active": counts.healthy,
            "healthy": counts.healthy,
            "failed": counts.failed,
            "starting": counts.starting,
            "scheduling": counts.scheduling,
        }
    });
    v
}

/// `patch` merged into `base`: objects merge key by key, anything else
/// replaces; `null` leaves the value as it was.
fn merge(base: &mut Value, patch: &Value) {
    match (base, patch) {
        (_, Value::Null) => {}
        (Value::Object(b), Value::Object(p)) => {
            for (k, v) in p {
                merge(b.entry(k.clone()).or_insert(Value::Null), v);
            }
        }
        (b, p) => *b = p.clone(),
    }
}

/// Checks an application and extracts what Selvedge acts on. `class` is the
/// Durable Object class it belongs to: `(namespace id, script, class)`.
fn fields(
    cfg: &ContainersConfig,
    account: &AccountId,
    name: &str,
    class: (String, String, String),
    spec: Value,
) -> ApiResult<ContainerAppFields> {
    let bad = |m: String| ApiError::new(http::StatusCode::BAD_REQUEST, 10302, m);
    if name.is_empty() || name.len() > 64 {
        return Err(bad("application names are 1-64 characters".into()));
    }
    let configuration = spec.get("configuration").cloned().unwrap_or(Value::Null);
    let image = configuration
        .get("image")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("`configuration.image` is required".into()))?
        .to_owned();
    // Only the installation's own registry, and only the account's part of
    // it: nodes pull with credentials limited to that prefix.
    let own = split_image(&image).is_some_and(|(host, repo, _)| {
        host == cfg.registry_host && repo.strip_prefix(account.as_str()).is_some_and(|r| r.starts_with('/'))
    });
    if !own {
        return Err(bad(format!(
            "image `{image}` is not in this account's registry namespace; push it to {}/{account}/<name> \
             (set CLOUDFLARE_CONTAINER_REGISTRY={} for wrangler)",
            cfg.registry_host, cfg.registry_host
        )));
    }
    let resources = resources_of(&configuration).map_err(bad)?;
    let max = &cfg.max_instance;
    if resources.vcpu > max.vcpu || resources.memory_mib > max.memory_mib || resources.disk_mb > max.disk_mb {
        return Err(bad(format!(
            "the instance asks for {} vCPU, {} MiB of memory and {} MB of disk; the limits are {}, {} and {}",
            resources.vcpu, resources.memory_mib, resources.disk_mb, max.vcpu, max.memory_mib, max.disk_mb
        )));
    }
    let max_instances = match spec.get("max_instances") {
        None | Some(Value::Null) => DEFAULT_MAX_INSTANCES,
        Some(v) => v
            .as_i64()
            .filter(|n| (0..=100_000).contains(n))
            .ok_or_else(|| bad("`max_instances` must be a number from 0 to 100000".into()))?,
    };
    let (namespace_id, script_name, class_name) = class;
    Ok(ContainerAppFields {
        name: name.to_owned(),
        namespace_id,
        script_name,
        class_name,
        image,
        max_instances: max_instances as i32,
        resources,
        spec,
    })
}

/// The account as the containers API describes it: `wrangler` checks an
/// image and an instance against these limits before it pushes.
async fn me(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let max = config(&state)?.max_instance;
    Ok(ok(json!({
        "external_account_id": id.as_str(),
        "legacy_identity": id.as_str(),
        "limits": {
            "account_id": id.as_str(),
            "vcpu_per_deployment": max.vcpu,
            "memory_mib_per_deployment": max.memory_mib,
            "memory_per_deployment": format!("{}MiB", max.memory_mib),
            "disk_mb_per_deployment": max.disk_mb,
            "disk_per_deployment": format!("{}MB", max.disk_mb),
            "total_vcpu": max.vcpu * 100.0,
            "total_memory_mib": max.memory_mib * 100,
            "node_group": "selvedge",
            "ipv4s": 0,
            "network_modes": ["private"],
            "total_ipv4s": 0,
        },
        "locations": [],
        "defaults": { "vcpus": 0.0625, "memory_mib": 256, "memory": "256MiB", "disk_mb": 2000 },
    })))
}

#[derive(Deserialize)]
struct ListQuery {
    name: Option<String>,
    image: Option<String>,
}

async fn list(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    Query(q): Query<ListQuery>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let stored = state.db.container_apps(&id).await?;
    let instances = if stored.is_empty() { Vec::new() } else { fetch_instances(&state, &id, None).await };
    let apps: Vec<Value> = stored
        .iter()
        .filter(|a| q.name.as_ref().is_none_or(|n| *n == a.name))
        .filter(|a| q.image.as_ref().is_none_or(|i| *i == a.image))
        .map(|a| app_json(a, count_instances(&instances, a)))
        .collect();
    Ok(ok(json!(apps)))
}

async fn create(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
    JsonBody(spec): JsonBody<Value>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let cfg = config(&state)?;
    let bad = |m: &str| ApiError::new(http::StatusCode::BAD_REQUEST, 10302, m);
    if !spec.is_object() {
        return Err(bad("the application must be a JSON object"));
    }
    let name = spec.get("name").and_then(Value::as_str).unwrap_or_default().to_owned();
    // Containers without a Durable Object (Cloudchamber deployments) are not
    // supported: an instance exists only as some object's container.
    let namespace = spec
        .pointer("/durable_objects/namespace_id")
        .and_then(Value::as_str)
        .ok_or_else(|| bad("`durable_objects.namespace_id` is required: an application belongs to a Durable Object class"))?;
    let class = do_namespaces(&state, &id).await?.into_iter().find(|(ns, _, _)| ns == namespace).ok_or_else(
        || bad("the Durable Object namespace was not found; deploy the Worker that binds the class first"),
    )?;
    let f = fields(cfg, &id, &name, class, spec)?;
    let app = state.db.create_container_app(&id, &f).await?.ok_or_else(|| {
        ApiError::new(
            http::StatusCode::CONFLICT,
            10303,
            "an application with this name, or for this Durable Object class, already exists",
        )
    })?;
    Ok(ok(app_json(&app, InstanceCounts::default())))
}

async fn describe(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let instances = fetch_instances(&state, &id, Some(&app.id)).await;
    Ok(ok(app_json(&app, count_instances(&instances, &app))))
}

/// Applies `patch` to the stored application under `at` (the whole
/// application, or its `configuration`).
async fn apply(
    state: &State,
    account: &AccountId,
    app: &str,
    at: Option<&str>,
    patch: &Value,
) -> ApiResult<ContainerApp> {
    let cfg = config(state)?;
    let current = state.db.container_app(account, app).await?.ok_or_else(not_found)?;
    let mut spec = current.spec.clone();
    match at {
        Some(key) => merge(&mut spec[key], patch),
        None => merge(&mut spec, patch),
    }
    let class = (current.namespace_id.clone(), current.script_name.clone(), current.class_name.clone());
    let f = fields(cfg, account, &current.name, class, spec)?;
    state.db.update_container_app(account, app, &f).await?.ok_or_else(not_found)
}

async fn modify(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
    JsonBody(mut patch): JsonBody<Value>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    // What an application is and belongs to does not change.
    if let Some(o) = patch.as_object_mut() {
        for k in ["name", "durable_objects", "id", "account_id"] {
            o.remove(k);
        }
    }
    let updated = apply(&state, &id, &app, None, &patch).await?;
    let instances = fetch_instances(&state, &id, Some(&updated.id)).await;
    Ok(ok(app_json(&updated, count_instances(&instances, &updated))))
}

async fn remove(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let cfg = config(&state)?;
    let Some(existing) = state.db.container_app(&id, &app).await? else { return Err(not_found()) };
    if !state.db.delete_container_app(&id, &app).await? {
        return Err(not_found());
    }
    // Its images go too, unless another application uses the repository.
    let repository = split_image(&existing.image)
        .filter(|(host, _, _)| *host == cfg.registry_host)
        .map(|(_, repo, _)| repo.to_owned());
    if let (Some(repository), Some(_)) = (repository, &cfg.signer) {
        let shared = state.db.container_apps(&id).await?.iter().any(|a| {
            split_image(&a.image).is_some_and(|(h, r, _)| h == cfg.registry_host && r == repository)
        });
        if !shared {
            let state = state.clone();
            tokio::spawn(async move {
                let Some(cfg) = state.containers.as_ref() else { return };
                let Some(signer) = cfg.signer.as_ref() else { return };
                match crate::registry::delete_repository(
                    &state.http,
                    &cfg.registry_url,
                    signer,
                    &id,
                    &repository,
                )
                .await
                {
                    Ok(n) => {
                        tracing::info!(account = %id, %repository, manifests = n, "deleted a removed application's images")
                    }
                    Err(e) => {
                        tracing::warn!(account = %id, %repository, error = %format!("{e:#}"), "deleting a removed application's images failed")
                    }
                }
            });
        }
    }
    Ok(ok(Value::Null))
}

/// A rollout: its target configuration becomes the application's, at once.
async fn rollout(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
    JsonBody(req): JsonBody<Value>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let target = req.get("target_configuration").cloned().unwrap_or(Value::Null);
    let updated = apply(&state, &id, &app, Some("configuration"), &target).await?;
    let (rollout_id, created) = state.db.record_container_rollout(&updated.id, &req).await?;
    Ok(ok(json!({
        "id": rollout_id,
        "created_at": created,
        "last_updated_at": created,
        "description": req.get("description").cloned().unwrap_or(json!("")),
        "status": "completed",
        "kind": req.get("kind").cloned().unwrap_or(json!("full_auto")),
        "strategy": req.get("strategy").cloned().unwrap_or(json!("rolling")),
        "current_version": updated.version,
        "target_version": updated.version,
        "target_configuration": updated.spec["configuration"],
        "health": { "instances": { "healthy": 0, "failed": 0, "starting": 0, "scheduling": 0 } },
        "steps": [],
        "progress": { "total_steps": 0, "current_step": 0, "updated_instances": 0, "total_instances": 0 },
    })))
}

/// An application's rollouts, newest first. Each one is applied at once,
/// so each is `completed`.
async fn rollouts(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let list = state.db.container_rollouts(&app.id).await?;
    Ok(ok(json!(
        list.iter()
            .map(|(rollout, created, req)| json!({
                "id": rollout,
                "created_at": created,
                "last_updated_at": created,
                "description": req.get("description").cloned().unwrap_or(json!("")),
                "status": "completed",
                "kind": req.get("kind").cloned().unwrap_or(json!("full_auto")),
                "strategy": req.get("strategy").cloned().unwrap_or(json!("rolling")),
                "target_configuration": req.get("target_configuration").cloned().unwrap_or(Value::Null),
            }))
            .collect::<Vec<_>>()
    )))
}

async fn describe_rollout(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app, rollout_id)): Path<(String, String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let list = state.db.container_rollouts(&app.id).await?;
    let (rid, created, req) = list
        .into_iter()
        .find(|(r, _, _)| *r == rollout_id)
        .ok_or_else(|| ApiError::not_found("Rollout not found"))?;
    let instances = fetch_instances(&state, &id, Some(&app.id)).await;
    let counts = count_instances(&instances, &app);
    Ok(ok(json!({
        "id": rid,
        "created_at": created,
        "last_updated_at": created,
        "description": req.get("description").cloned().unwrap_or(json!("")),
        "status": "completed",
        "kind": req.get("kind").cloned().unwrap_or(json!("full_auto")),
        "strategy": req.get("strategy").cloned().unwrap_or(json!("rolling")),
        "current_version": app.version,
        "target_version": app.version,
        "target_configuration": req.get("target_configuration").cloned().unwrap_or_else(|| app.spec["configuration"].clone()),
        "health": {
            "instances": {
                "healthy": counts.healthy,
                "failed": counts.failed,
                "starting": counts.starting,
                "scheduling": counts.scheduling,
            }
        },
        "steps": [],
        "progress": {
            "total_steps": 0,
            "current_step": 0,
            "updated_instances": counts.healthy,
            "total_instances": counts.live(),
        },
    })))
}

async fn app_status(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let instances = fetch_instances(&state, &id, Some(&app.id)).await;
    let counts = count_instances(&instances, &app);
    Ok(ok(json!({
        "id": app.id,
        "name": app.name,
        "version": app.version,
        "instances": {
            "healthy": counts.healthy,
            "failed": counts.failed,
            "starting": counts.starting,
            "scheduling": counts.scheduling,
            "max": app.max_instances,
        },
    })))
}

async fn app_instances(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let instances: Vec<Value> = fetch_instances(&state, &id, Some(&app.id))
        .await
        .iter()
        .filter(|i| matches_app(i, &app) && is_visible_instance(i))
        .map(|i| instance_json(i, &app))
        .collect();
    Ok(ok(json!(instances)))
}

async fn list_dash_applications(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let stored = state.db.container_apps(&id).await?;
    let instances = if stored.is_empty() { Vec::new() } else { fetch_instances(&state, &id, None).await };
    let apps: Vec<Value> = stored.iter().map(|a| dash_app_json(a, count_instances(&instances, a))).collect();
    Ok(axum::Json(json!({
        "success": true,
        "errors": [],
        "messages": [],
        "result": apps,
        "result_info": { "next_page_token": Value::Null },
    }))
    .into_response())
}

async fn list_dash_instances(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let visible: Vec<crate::containers::Instance> = fetch_instances(&state, &id, Some(&app.id))
        .await
        .into_iter()
        .filter(|i| matches_app(i, &app) && is_visible_instance(i))
        .collect();
    let instances: Vec<Value> = visible.iter().map(|i| instance_json(i, &app)).collect();
    // Only emit `durable_objects` when every visible instance carries a DO id;
    // wrangler's `buildInstanceRows` maps exclusively over `durable_objects` when non-empty.
    let do_entries: Option<Vec<Value>> = visible
        .iter()
        .map(|i| {
            durable_object_id_of(i.container_name.as_deref()).map(|do_id| {
                json!({
                    "id": do_id,
                    "deployment_id": i.id,
                    "assigned_at": created_at_of(i),
                })
            })
        })
        .collect();
    let durable_objects = do_entries.unwrap_or_default();
    Ok(axum::Json(json!({
        "success": true,
        "errors": [],
        "messages": [],
        "result": { "instances": instances, "durable_objects": durable_objects },
        "result_info": { "next_page_token": Value::Null },
    }))
    .into_response())
}

async fn app_deployments(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, app)): Path<(String, String)>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let app = state.db.container_app(&id, &app).await?.ok_or_else(not_found)?;
    let instances: Vec<Value> = fetch_instances(&state, &id, Some(&app.id))
        .await
        .iter()
        .filter(|i| matches_app(i, &app) && is_visible_instance(i))
        .map(|i| instance_json(i, &app))
        .collect();
    Ok(ok(json!(instances)))
}

async fn list_registries(
    AxState(state): AxState<State>,
    caller: Caller,
    Path(account): Path<String>,
) -> ApiResult<Response> {
    let _ = account_access(&state, &caller, &account).await?;
    let list = match &state.containers {
        Some(cfg) => vec![json!({ "domain": cfg.registry_host, "public_key": Value::Null })],
        None => Vec::new(),
    };
    Ok(ok(json!(list)))
}

#[derive(Deserialize)]
struct CredentialsRequest {
    #[serde(default)]
    expiration_minutes: Option<u64>,
    #[serde(default)]
    permissions: Vec<String>,
}

/// A short-lived registry password for the account (`docker login`).
async fn credentials(
    AxState(state): AxState<State>,
    caller: Caller,
    Path((account, domain)): Path<(String, String)>,
    JsonBody(req): JsonBody<CredentialsRequest>,
) -> ApiResult<Response> {
    let id = account_access(&state, &caller, &account).await?;
    let cfg = config(&state)?;
    if domain != cfg.registry_host {
        return Err(ApiError::new(
            http::StatusCode::NOT_FOUND,
            10304,
            format!(
                "this installation's registry is {}, not {domain} (set CLOUDFLARE_CONTAINER_REGISTRY for wrangler)",
                cfg.registry_host
            ),
        ));
    }
    let permissions = Permissions {
        pull: req.permissions.iter().any(|p| p == "pull"),
        push: req.permissions.iter().any(|p| p == "push"),
    };
    let minutes = req.expiration_minutes.unwrap_or(15).clamp(1, MAX_CREDENTIAL_MINUTES);
    let password = cfg.credentials.issue(&id, permissions, crate::registry::now() + minutes * 60);
    Ok(ok(json!({
        "account_id": id.as_str(),
        "registry_host": cfg.registry_host,
        "username": USERNAME,
        "password": password,
    })))
}

/// The registry's token service (Docker's token authentication): Basic
/// credentials in, a signed token for the scopes they cover out. Without
/// valid credentials the answer is 401, which makes `docker login` fail.
async fn registry_token(AxState(state): AxState<State>, headers: HeaderMap, uri: http::Uri) -> Response {
    let unauthorized = || {
        (
            http::StatusCode::UNAUTHORIZED,
            [("www-authenticate", "Basic realm=\"selvedge registry\"")],
            axum::Json(
                json!({ "errors": [{ "code": "UNAUTHORIZED", "message": "authentication required" }] }),
            ),
        )
            .into_response()
    };
    let Some(cfg) = state.containers.as_ref() else { return unauthorized() };
    let Some(signer) = cfg.signer.as_ref() else { return unauthorized() };
    let password = headers
        .get(http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Basic "))
        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b.trim()).ok())
        .and_then(|b| String::from_utf8(b).ok())
        .and_then(|pair| pair.split_once(':').map(|(_, p)| p.to_owned()));
    let now = crate::registry::now();
    let Some((account, permissions)) = password.and_then(|p| cfg.credentials.verify(&p, now)) else {
        return unauthorized();
    };
    // `scope` repeats, once per repository.
    let scopes: Vec<String> = url::form_urlencoded::parse(uri.query().unwrap_or_default().as_bytes())
        .filter(|(k, _)| k == "scope")
        .map(|(_, v)| v.into_owned())
        .collect();
    let token = signer.token(&account, permissions, &scopes, now);
    axum::Json(json!({
        "token": token,
        "access_token": token,
        "expires_in": TokenSigner::ttl(),
        "issued_at": chrono::DateTime::from_timestamp(now as i64, 0).map(|t| t.to_rfc3339()),
    }))
    .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ContainersConfig {
        ContainersConfig {
            registry_host: "registry.test".into(),
            registry_url: "https://registry.test".into(),
            signer: None,
            credentials: Credentials::new("t"),
            max_instance: Resources { vcpu: 1.0, memory_mib: 1024, disk_mb: 4000 },
            controller_url: None,
            controller_http: reqwest::Client::new(),
        }
    }

    fn account() -> AccountId {
        "0123456789abcdef0123456789abcdef".parse().unwrap()
    }

    fn class() -> (String, String, String) {
        ("ns".into(), "script".into(), "Box".into())
    }

    #[test]
    fn images_must_be_the_accounts_own() {
        let ok =
            json!({ "configuration": { "image": format!("registry.test/{}/app@sha256:00", account()) } });
        let f = fields(&cfg(), &account(), "app", class(), ok).unwrap();
        assert_eq!(f.max_instances, 20);
        assert_eq!(f.resources.memory_mib, 256);
        for image in [
            "docker.io/library/nginx:latest".to_owned(),
            "registry.test/ffffffffffffffffffffffffffffffff/app:1".to_owned(),
            format!("registry.test/{}x/app:1", account()),
            format!("other.test/{}/app:1", account()),
            "nginx".to_owned(),
        ] {
            let spec = json!({ "configuration": { "image": image } });
            assert!(fields(&cfg(), &account(), "app", class(), spec).is_err(), "{image}");
        }
    }

    #[test]
    fn instances_are_limited() {
        let image = format!("registry.test/{}/app:1", account());
        let spec = json!({ "configuration": { "image": image, "instance_type": "standard-4" } });
        assert!(fields(&cfg(), &account(), "app", class(), spec).is_err());
        let spec =
            json!({ "configuration": { "image": image, "instance_type": "basic" }, "max_instances": 3 });
        assert_eq!(fields(&cfg(), &account(), "app", class(), spec).unwrap().max_instances, 3);
    }

    #[test]
    fn merging() {
        let mut v = json!({ "configuration": { "image": "a", "instance_type": "lite" }, "max_instances": 1 });
        merge(&mut v, &json!({ "configuration": { "image": "b" }, "max_instances": null, "x": [1] }));
        assert_eq!(
            v,
            json!({ "configuration": { "image": "b", "instance_type": "lite" }, "max_instances": 1, "x": [1] })
        );
    }

    fn sample_app() -> ContainerApp {
        ContainerApp {
            id: "79cc49f1-8567-4064-8897-fda2c56e69f9".into(),
            account_id: account().to_string(),
            name: "dsh-node".into(),
            namespace_id: "ns".into(),
            script_name: "dsh-node".into(),
            class_name: "Node".into(),
            image: format!("registry.test/{}/dsh-node:1", account()),
            max_instances: 1,
            resources: Resources { vcpu: 0.5, memory_mib: 4096, disk_mb: 8000 },
            version: 1,
            spec: json!({
                "configuration": {
                    "image": format!("registry.test/{}/dsh-node:1", account()),
                    "instance_type": "standard-1",
                }
            }),
            created_at: "2026-12-08T07:00:00Z".into(),
        }
    }

    fn sample_instance(phase: crate::containers::Phase, terminating: bool) -> crate::containers::Instance {
        crate::containers::Instance {
            id: "slvc-0123456789abcdef0123456789abcdef".into(),
            account: account().to_string(),
            application: "79cc49f1-8567-4064-8897-fda2c56e69f9".into(),
            session: "sess-1".into(),
            runner: "selvedge-runner-0".into(),
            phase,
            ip: Some("10.42.0.18".parse().unwrap()),
            exit_code: None,
            message: None,
            terminating,
            age_secs: 42,
            created_at: Some("2026-12-08T07:49:30Z".into()),
            container_name: Some("workerd-sess-1-do_node-abcdef0123456789".into()),
        }
    }

    #[test]
    fn instance_counts_and_json_reflect_ready_and_reclaimed_lifecycle() {
        let app = sample_app();

        // 1) Ready pod -> 1 / 1 healthy & live, visible in dash & app instances.
        let running = sample_instance(crate::containers::Phase::Running, false);
        let counts = count_instances(std::slice::from_ref(&running), &app);
        assert_eq!(counts.healthy, 1);
        assert_eq!(counts.live(), 1);
        assert!(is_visible_instance(&running));

        let app_v = app_json(&app, counts);
        assert_eq!(app_v["instances"], 1);
        assert_eq!(app_v["max_instances"], 1);

        let dash_v = dash_app_json(&app, counts);
        assert_eq!(dash_v["health"]["instances"]["active"], 1);
        assert_eq!(dash_v["health"]["instances"]["healthy"], 1);

        let inst_v = instance_json(&running, &app);
        assert_eq!(inst_v["id"], "slvc-0123456789abcdef0123456789abcdef");
        assert_eq!(inst_v["status"], "running");
        assert_eq!(inst_v["location"], "selvedge-runner-0");
        assert_eq!(inst_v["durable_object_id"], "abcdef0123456789");
        assert_eq!(inst_v["created_at"], "2026-12-08T07:49:30Z");
        assert_eq!(inst_v["current_placement"]["status"]["container_status"], "running");

        // 2) Terminating pod -> no longer healthy or live.
        let stopping = sample_instance(crate::containers::Phase::Running, true);
        let counts_stopping = count_instances(std::slice::from_ref(&stopping), &app);
        assert_eq!(counts_stopping.healthy, 0);
        assert_eq!(counts_stopping.stopping, 1);
        assert_eq!(counts_stopping.live(), 0);
        assert_eq!(instance_status(&stopping), "stopping");

        // 3) Reclaimed (exited or deleted) -> 0 / 1 and excluded from visible list.
        let exited = sample_instance(crate::containers::Phase::Exited, false);
        assert!(!is_visible_instance(&exited));
        assert_eq!(count_instances(&[exited], &app).live(), 0);
        assert_eq!(count_instances(&[], &app).healthy, 0);

        // 4) Pending / scheduling / failed breakdown.
        let mut scheduling = sample_instance(crate::containers::Phase::Pending, false);
        scheduling.message = Some("not scheduled: 0/3 nodes available".into());
        let starting = sample_instance(crate::containers::Phase::Pending, false);
        let failed = sample_instance(crate::containers::Phase::Failed, false);
        let mixed = count_instances(&[scheduling, starting, failed], &app);
        assert_eq!((mixed.healthy, mixed.starting, mixed.scheduling, mixed.failed), (0, 1, 1, 1));
    }

    #[test]
    fn extracts_durable_object_id_from_workerd_container_name() {
        assert_eq!(
            durable_object_id_of(Some("workerd-s1-do_node-abcdef0123456789")).as_deref(),
            Some("abcdef0123456789")
        );
        assert_eq!(durable_object_id_of(Some("custom-container")), None);
        assert_eq!(durable_object_id_of(None), None);
    }
}
