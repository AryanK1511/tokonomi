//! Watches tool logs, resolves projects, captures traces and syncs usage to a Hub.
//! Behavior: spec/agent.md

pub mod auth;
pub mod capture;
pub mod config;
pub mod init;
pub mod lifecycle;
pub mod project;
pub mod service;
pub mod sync;
pub mod watcher;

pub use capture::capturer as trace_capturer;
pub use capture::source as trace_source;
pub use config::live as live_config;
pub use sync::traces as trace_syncer;

pub mod accounts;
pub mod syncer;
