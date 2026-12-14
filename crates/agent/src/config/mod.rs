//! Resolves local source roots and reloads configuration. Behavior in spec/config.md.

pub mod live;
mod roots;

pub use roots::{SourcesConfig, default_source_dirs, home_dir, resolve_sources};
pub use tokonomi_core::config::WatcherSection as WatcherConfig;
