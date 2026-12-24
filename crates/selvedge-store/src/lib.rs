//! Selvedge persistence.
//!
//! PostgreSQL holds all metadata and KV data; module bytes are content-addressed
//! blobs in an S3-compatible bucket. Migrations are append-only.

pub mod access;
pub mod ai_gateway;
pub mod analytics;
pub mod assets;
pub mod blobs;
pub mod containers;
pub mod cron;
pub mod d1transfer;
pub mod dash;
pub mod db;
pub mod edge;
pub mod governance;
pub mod observability;
pub mod queues;
pub mod quotas;
pub mod r2;
pub mod r2notify;
pub mod r2public;
pub mod repo;
pub mod secrets;
pub mod tails;
pub mod workers_obs;
pub mod workers_tls;
pub mod workflows;
pub mod zones;

pub use blobs::Blobs;
pub use containers::{ContainerApp, ContainerAppFields};
pub use db::Db;
pub use governance::{
    AccessLevel, AccountRole, AuditEntry, AuditFilter, NewAuditEntry, TokenPermissions, TokenResource,
    TokenScope,
};
pub use repo::{
    Account, D1Info, KvEntry, KvKey, KvNamespace, NewVersion, Principal, Route, ScriptInfo, VerifiedToken,
    VersionInfo,
};
pub use secrets::SecretBox;
