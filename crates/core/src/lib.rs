//! Pure domain logic shared by every crate: usage model, parsers, pricing, config, trace pipeline, redaction and small shared helpers. File I/O lives only in blob.rs and fs.rs.
//! Behavior: spec/collection.md, spec/config.md, spec/store.md

pub mod blob;
pub mod config;
pub mod fs;
pub mod ids;
pub mod model;
pub mod num;
pub mod parsers;
pub mod pricing;
mod protobuf;
pub mod redact;
pub mod trace;
