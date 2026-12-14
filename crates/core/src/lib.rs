//! Pure domain logic shared by every crate: usage model, pricing, config, trace pipeline, redaction and small shared helpers. File I/O lives only in blob.rs and fs.rs.
//! Behavior: spec/collection.md, spec/config.md, spec/store.md

pub mod accounts;
pub mod billing;
pub mod blob;
pub mod config;
pub mod fs;
pub mod ids;
pub mod inventory;
pub mod model;
pub mod num;
pub mod pricing;
pub mod protobuf;
pub mod redact;
pub mod trace;
