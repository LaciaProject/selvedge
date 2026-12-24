//! The worker model: what the `/client/v4` upload API accepts, what is stored,
//! and what an agent receives to render a workerd configuration.

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ids::{AccountId, NamespaceId, VersionId};

/// The kind of a module, mapped from the multipart part's content type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleKind {
    EsModule,
    CommonJs,
    Text,
    Data,
    Wasm,
    Json,
    Python,
}

impl ModuleKind {
    /// Maps a Cloudflare upload content type to a module kind. `Ok(None)` means the
    /// part is accepted but not a module (source maps).
    pub fn from_content_type(content_type: &str) -> Result<Option<Self>, String> {
        let essence = content_type.split(';').next().unwrap_or_default().trim().to_ascii_lowercase();
        Ok(Some(match essence.as_str() {
            "application/javascript+module" | "text/javascript+module" => Self::EsModule,
            "application/javascript" | "text/javascript" | "application/node" => Self::CommonJs,
            "text/plain" => Self::Text,
            "application/octet-stream" => Self::Data,
            "application/wasm" => Self::Wasm,
            "application/json" => Self::Json,
            "text/x-python" => Self::Python,
            "application/source-map" => return Ok(None),
            other => return Err(format!("unsupported module content type `{other}`")),
        }))
    }
}

/// A module of a script version. Its bytes live in the blob store under `sha256`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Module {
    pub name: String,
    pub kind: ModuleKind,
    pub sha256: String,
}

/// A binding, in the shape Cloudflare's upload metadata uses.
///
/// `secret_text` is stored without its text: secrets live encrypted in their own
/// table and are filled in only when an agent fetches a bundle.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Binding {
    PlainText {
        name: String,
        text: String,
    },
    SecretText {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        text: Option<String>,
    },
    Json {
        name: String,
        json: Value,
    },
    KvNamespace {
        name: String,
        namespace_id: NamespaceId,
    },
    Service {
        name: String,
        service: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        entrypoint: Option<String>,
    },
    DurableObjectNamespace {
        name: String,
        class_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script_name: Option<String>,
    },
    D1 {
        name: String,
        id: String,
    },
    Queue {
        name: String,
        queue_name: String,
    },
    R2Bucket {
        name: String,
        bucket_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jurisdiction: Option<String>,
    },
    /// The script's own static assets (`env.ASSETS.fetch`).
    Assets {
        name: String,
    },
    /// A Workflow, by its account-wide name. `class_name` (in `script_name`, or
    /// this script) is the `WorkflowEntrypoint` that runs its instances.
    Workflow {
        name: String,
        workflow_name: String,
        class_name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        script_name: Option<String>,
    },
    /// Dynamic Worker Loader (`env.LOADER.get(id, loaderFn)`).
    WorkerLoader {
        name: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        id: Option<String>,
    },
    /// Selvedge AI / AI Gateway binding (`env.AI`, RFC 0014).
    Ai {
        name: String,
    },
}

/// Binding types Selvedge knows about but does not implement yet. An upload that
/// uses one is rejected instead of silently missing the binding.
const NOT_YET: &[&str] = &[
    "analytics_engine",
    "browser",
    "hyperdrive",
    "vectorize",
    "mtls_certificate",
    "dispatch_namespace",
    "version_metadata",
    "send_email",
    "pipelines",
    "secrets_store_secret",
    "images",
];

impl Binding {
    pub fn name(&self) -> &str {
        match self {
            Self::PlainText { name, .. }
            | Self::SecretText { name, .. }
            | Self::Json { name, .. }
            | Self::KvNamespace { name, .. }
            | Self::Service { name, .. }
            | Self::DurableObjectNamespace { name, .. }
            | Self::R2Bucket { name, .. }
            | Self::D1 { name, .. }
            | Self::Queue { name, .. }
            | Self::Assets { name }
            | Self::Workflow { name, .. }
            | Self::WorkerLoader { name, .. }
            | Self::Ai { name } => name,
        }
    }

    /// Parses one binding from upload metadata with an error that names the
    /// unsupported type, rather than serde's generic one.
    pub fn parse(value: &Value) -> Result<Self, String> {
        let ty = value
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| "binding is missing `type`".to_owned())?;
        if NOT_YET.contains(&ty) {
            return Err(format!("binding type `{ty}` is not supported by Selvedge yet"));
        }
        serde_json::from_value(value.clone()).map_err(|e| format!("invalid `{ty}` binding: {e}"))
    }
}

fn default_true() -> bool {
    true
}

/// Per-script `observability.logs` configuration (Cloudflare Workers Observability, RFC 0013).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LogsObservabilityConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_true")]
    pub invocation_logs: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sampling_rate: Option<f64>,
    #[serde(default = "default_true")]
    pub persist: bool,
    /// Always capture invocations with `has_exception == true` or `status >= 500`
    /// even when `head_sampling_rate < 1.0` (100M+ scale error-biased sampling).
    #[serde(default = "default_true")]
    pub always_sample_errors: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub destinations: Vec<String>,
}

impl Default for LogsObservabilityConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            invocation_logs: true,
            head_sampling_rate: None,
            persist: true,
            always_sample_errors: true,
            destinations: Vec::new(),
        }
    }
}

/// Per-script `observability.traces` configuration (Cloudflare Workers Observability, RFC 0013).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct TracesObservabilityConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sampling_rate: Option<f64>,
    #[serde(default = "default_true")]
    pub persist: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub destinations: Vec<String>,
}

impl Default for TracesObservabilityConfig {
    fn default() -> Self {
        Self { enabled: false, head_sampling_rate: None, persist: true, destinations: Vec::new() }
    }
}

/// Per-script `observability.issues` configuration (automatic exception grouping).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IssuesObservabilityConfig {
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl Default for IssuesObservabilityConfig {
    fn default() -> Self {
        Self { enabled: true }
    }
}

/// Cloudflare-compatible `observability` configuration attached to a script version (RFC 0013).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ObservabilityConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sampling_rate: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub logs: Option<LogsObservabilityConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traces: Option<TracesObservabilityConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub issues: Option<IssuesObservabilityConfig>,
}

impl ObservabilityConfig {
    /// Validates sampling rates and destination slugs.
    pub fn validate(&self) -> Result<(), String> {
        let check_rate = |label: &str, rate: Option<f64>| -> Result<(), String> {
            if let Some(r) = rate {
                if !r.is_finite() || !(0.0..=1.0).contains(&r) {
                    return Err(format!("{label} must be between 0.0 and 1.0"));
                }
            }
            Ok(())
        };
        check_rate("observability.head_sampling_rate", self.head_sampling_rate)?;
        if let Some(l) = &self.logs {
            check_rate("observability.logs.head_sampling_rate", l.head_sampling_rate)?;
            if l.destinations.len() > 16 {
                return Err("observability.logs.destinations may contain at most 16 items".into());
            }
        }
        if let Some(t) = &self.traces {
            check_rate("observability.traces.head_sampling_rate", t.head_sampling_rate)?;
            if t.destinations.len() > 16 {
                return Err("observability.traces.destinations may contain at most 16 items".into());
            }
        }
        Ok(())
    }

    /// Cloudflare rule: top-level `observability.enabled = true` enables logs
    /// unless `logs.enabled` was explicitly set to `false`.
    pub fn logs_enabled(&self) -> bool {
        match &self.logs {
            Some(l) => l.enabled,
            None => self.enabled,
        }
    }

    pub fn logs_invocation_logs(&self) -> bool {
        self.logs.as_ref().is_none_or(|l| l.invocation_logs)
    }

    pub fn logs_sample_rate(&self) -> f64 {
        self.logs
            .as_ref()
            .and_then(|l| l.head_sampling_rate)
            .or(self.head_sampling_rate)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0)
    }

    pub fn logs_persist(&self) -> bool {
        self.logs.as_ref().is_none_or(|l| l.persist)
    }

    pub fn logs_always_sample_errors(&self) -> bool {
        self.logs.as_ref().is_none_or(|l| l.always_sample_errors)
    }

    pub fn logs_destinations(&self) -> &[String] {
        self.logs.as_ref().map_or(&[], |l| l.destinations.as_slice())
    }

    /// Cloudflare rule: traces must be explicitly enabled via `traces.enabled = true`.
    pub fn traces_enabled(&self) -> bool {
        self.traces.as_ref().is_some_and(|t| t.enabled)
    }

    pub fn traces_sample_rate(&self) -> f64 {
        self.traces
            .as_ref()
            .and_then(|t| t.head_sampling_rate)
            .or(self.head_sampling_rate)
            .unwrap_or(1.0)
            .clamp(0.0, 1.0)
    }

    pub fn traces_persist(&self) -> bool {
        self.traces.as_ref().is_none_or(|t| t.persist)
    }

    pub fn traces_destinations(&self) -> &[String] {
        self.traces.as_ref().map_or(&[], |t| t.destinations.as_slice())
    }

    pub fn issues_enabled(&self) -> bool {
        self.issues.as_ref().is_none_or(|i| i.enabled)
    }
}

/// The `metadata` part of a script upload. Unknown fields are ignored.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct ScriptMetadata {
    pub main_module: Option<String>,
    pub body_part: Option<String>,
    pub compatibility_date: Option<String>,
    #[serde(default)]
    pub compatibility_flags: Vec<String>,
    #[serde(default)]
    pub bindings: Vec<Value>,
    #[serde(default)]
    pub keep_bindings: Vec<String>,
    /// Static assets: the upload session's completion token and their config.
    pub assets: Option<MetadataAssets>,
    /// Keep the current version's assets.
    #[serde(default)]
    pub keep_assets: bool,
    /// Durable Object migrations (`new_classes`, `new_sqlite_classes`,
    /// `renamed_classes`, `deleted_classes`), either a single step object,
    /// `{ "steps": [...] }`, or an array of steps.
    #[serde(default)]
    pub migrations: Option<Value>,
    /// Named exports declared by the script (e.g. `WorkerEntrypoint` and
    /// unbound `DurableObject` classes reachable via `ctx.exports`).
    #[serde(default)]
    pub exports: std::collections::BTreeMap<String, Value>,
    /// Optional container declarations carrying `class_name`.
    #[serde(default)]
    pub containers: Vec<Value>,
    /// Optional Cloudflare Workers Observability settings (RFC 0013).
    #[serde(default)]
    pub observability: Option<ObservabilityConfig>,
}

/// Returns whether `name` is a valid JavaScript class identifier for a Durable Object.
pub fn valid_class_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else { return false };
    (first.is_ascii_alphabetic() || first == '_' || first == '$')
        && name.len() <= 128
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
}

impl ScriptMetadata {
    /// Computes the set of Durable Object class names hosted by this script
    /// from the previously deployed classes plus this upload's `migrations`,
    /// `exports` (`type: "durable-object"` / `"durable_object"`), and
    /// `containers` metadata.
    pub fn resolve_do_classes(&self, previous: &[String]) -> Result<Vec<String>, String> {
        let mut classes: std::collections::BTreeSet<String> = previous.iter().cloned().collect();
        if let Some(m) = &self.migrations {
            apply_migration_value(&mut classes, m)?;
        }
        for (class_name, spec) in &self.exports {
            let is_do = spec
                .get("type")
                .and_then(Value::as_str)
                .is_some_and(|t| matches!(t, "durable-object" | "durable_object"));
            if is_do {
                if !valid_class_name(class_name) {
                    return Err(format!("invalid Durable Object class name `{class_name}` in exports"));
                }
                classes.insert(class_name.clone());
            }
        }
        for c in &self.containers {
            if let Some(class_name) = c.get("class_name").and_then(Value::as_str) {
                if !valid_class_name(class_name) {
                    return Err(format!("invalid Durable Object class name `{class_name}` in containers"));
                }
                classes.insert(class_name.to_owned());
            }
        }
        Ok(classes.into_iter().collect())
    }
}

fn apply_migration_value(
    classes: &mut std::collections::BTreeSet<String>,
    value: &Value,
) -> Result<(), String> {
    match value {
        Value::Null => Ok(()),
        Value::Array(steps) => {
            for step in steps {
                apply_migration_step(classes, step)?;
            }
            Ok(())
        }
        Value::Object(obj) => {
            if let Some(steps) = obj.get("steps").and_then(Value::as_array) {
                for step in steps {
                    apply_migration_step(classes, step)?;
                }
                Ok(())
            } else {
                apply_migration_step(classes, value)
            }
        }
        _ => Err("`migrations` must be an object or array".to_owned()),
    }
}

fn apply_migration_step(
    classes: &mut std::collections::BTreeSet<String>,
    step: &Value,
) -> Result<(), String> {
    let Some(obj) = step.as_object() else {
        return Err("each migration step must be an object".to_owned());
    };
    for key in ["new_classes", "new_sqlite_classes"] {
        if let Some(list) = obj.get(key).and_then(Value::as_array) {
            for item in list {
                let Some(name) = item.as_str() else {
                    return Err(format!("`{key}` entries must be strings"));
                };
                if !valid_class_name(name) {
                    return Err(format!("invalid Durable Object class name `{name}` in `{key}`"));
                }
                classes.insert(name.to_owned());
            }
        }
    }
    if let Some(list) = obj.get("renamed_classes").and_then(Value::as_array) {
        for item in list {
            let from = item.get("from").and_then(Value::as_str);
            let to = item.get("to").and_then(Value::as_str);
            let (Some(from), Some(to)) = (from, to) else {
                return Err("`renamed_classes` entries must have `from` and `to`".to_owned());
            };
            if !valid_class_name(to) {
                return Err(format!("invalid Durable Object class name `{to}` in `renamed_classes`"));
            }
            classes.remove(from);
            classes.insert(to.to_owned());
        }
    }
    if let Some(list) = obj.get("deleted_classes").and_then(Value::as_array) {
        for item in list {
            if let Some(name) = item.as_str() {
                classes.remove(name);
            }
        }
    }
    Ok(())
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct MetadataAssets {
    pub jwt: Option<String>,
    #[serde(default)]
    pub config: crate::assets::UploadConfig,
}

/// Everything an agent needs to run one account: every script's active version.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AccountBundle {
    pub account_id: AccountId,
    /// Increases whenever anything in the bundle changes.
    pub generation: i64,
    pub scripts: Vec<BundleScript>,
    /// Every D1 database of the account, so the REST API can reach one even
    /// when no script binds it.
    #[serde(default)]
    pub d1_databases: Vec<String>,
    /// Workflows registered for the account (`PUT /workflows/:name`).
    #[serde(default)]
    pub workflows: Vec<WorkflowDef>,
    /// Durable Object classes with a container application.
    #[serde(default)]
    pub containers: Vec<crate::containers::ContainerDef>,
}

/// A Workflow: the `WorkflowEntrypoint` class that runs it, and its script.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkflowDef {
    pub name: String,
    pub script_name: String,
    pub class_name: String,
}

/// Workflow names: as Cloudflare allows, and usable in a binding name.
pub fn valid_workflow_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BundleScript {
    pub name: String,
    pub version_id: VersionId,
    pub main_module: String,
    pub compatibility_date: String,
    pub compatibility_flags: Vec<String>,
    /// Empty for a Worker that only serves static assets.
    pub modules: Vec<Module>,
    pub bindings: Vec<Binding>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<crate::assets::ScriptAssets>,
    /// A gradual deployment's other version and the share of requests it
    /// gets (0-100). This script is the version with the larger share.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub canary: Option<Box<Canary>>,
    /// Durable Object classes hosted by this script (including unbound classes
    /// declared via `exports`, `migrations`, or `containers` metadata).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub do_classes: Vec<String>,
    /// Whether this script declares `exports` (enables `ctx.exports` in workerd).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub has_exports: bool,
    /// Workers Observability configuration (logs, traces, sampling, OTLP destinations).
    #[serde(default)]
    pub observability: ObservabilityConfig,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Canary {
    pub percentage: f64,
    pub script: BundleScript,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_bindings() {
        let b = Binding::parse(&json!({"type": "plain_text", "name": "A", "text": "x"})).unwrap();
        assert_eq!(b.name(), "A");
        let kv = Binding::parse(&json!({
            "type": "kv_namespace", "name": "KV", "namespace_id": "0123456789abcdef0123456789abcdef"
        }))
        .unwrap();
        assert!(matches!(kv, Binding::KvNamespace { .. }));
        let r2 = Binding::parse(&json!({"type": "r2_bucket", "name": "B", "bucket_name": "files"})).unwrap();
        assert!(matches!(r2, Binding::R2Bucket { .. }));
        let d1 = Binding::parse(&json!({"type": "d1", "name": "DB", "id": "x"})).unwrap();
        assert!(matches!(d1, Binding::D1 { .. }));
        let q = Binding::parse(&json!({"type": "queue", "name": "Q", "queue_name": "jobs"})).unwrap();
        assert!(matches!(q, Binding::Queue { .. }));
        let wl = Binding::parse(&json!({"type": "worker_loader", "name": "LOADER"})).unwrap();
        assert_eq!(wl, Binding::WorkerLoader { name: "LOADER".into(), id: None });
        let wl_id =
            Binding::parse(&json!({"type": "worker_loader", "name": "LOADER", "id": "shared"})).unwrap();
        assert_eq!(wl_id, Binding::WorkerLoader { name: "LOADER".into(), id: Some("shared".into()) });
        let ai = Binding::parse(&json!({"type": "ai", "name": "AI"})).unwrap();
        assert_eq!(ai, Binding::Ai { name: "AI".into() });
        let err = Binding::parse(&json!({"type": "vectorize", "name": "V", "index_name": "x"})).unwrap_err();
        assert!(err.contains("not supported"));
        let err =
            Binding::parse(&json!({"type": "kv_namespace", "name": "KV", "namespace_id": "x"})).unwrap_err();
        assert!(err.contains("invalid"));
    }

    #[test]
    fn secret_text_without_text_round_trips() {
        let b = Binding::SecretText { name: "S".into(), text: None };
        let v = serde_json::to_value(&b).unwrap();
        assert_eq!(v, json!({"type": "secret_text", "name": "S"}));
    }

    #[test]
    fn module_kinds() {
        assert_eq!(
            ModuleKind::from_content_type("application/javascript+module").unwrap(),
            Some(ModuleKind::EsModule)
        );
        assert_eq!(ModuleKind::from_content_type("application/source-map").unwrap(), None);
        assert!(ModuleKind::from_content_type("image/png").is_err());
    }

    #[test]
    fn resolves_unbound_do_classes_from_migrations_exports_and_containers() {
        let meta: ScriptMetadata = serde_json::from_value(json!({
            "main_module": "worker.js",
            "migrations": {
                "steps": [
                    { "new_sqlite_classes": ["OldDO", "TempDO"] },
                    { "renamed_classes": [{ "from": "OldDO", "to": "RenamedDO" }], "deleted_classes": ["TempDO"] }
                ]
            },
            "exports": {
                "WorkspaceProxy": { "type": "worker" },
                "WorkspaceContainerBasicDO": { "type": "durable-object", "storage": "sqlite", "container": "basic" },
                "PluginBuilderDO": { "type": "durable_object", "storage": "sqlite" }
            },
            "containers": [
                { "name": "extra", "class_name": "ContainerOnlyDO" }
            ]
        }))
        .unwrap();
        let classes = meta.resolve_do_classes(&["PrevDO".into()]).unwrap();
        assert_eq!(
            classes,
            vec!["ContainerOnlyDO", "PluginBuilderDO", "PrevDO", "RenamedDO", "WorkspaceContainerBasicDO"]
        );
    }
}
