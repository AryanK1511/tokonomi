use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tokonomi_core::{config::SourcesSection, model::Tool};
use tokonomi_integrations::registry::{Registry, builtin};

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SourcesConfig {
    pub registry: Registry,
    folders: BTreeMap<Tool, Vec<PathBuf>>,
}

impl SourcesConfig {
    pub fn dirs(&self, tool: Tool) -> &[PathBuf] {
        self.folders.get(&tool).map_or(&[], Vec::as_slice)
    }
    pub fn disabled(&self, tool: Tool) -> bool {
        self.folders.get(&tool).is_some_and(Vec::is_empty)
    }
    pub fn roots(&self) -> impl Iterator<Item = (Tool, &Path)> {
        self.registry
            .tools()
            .into_iter()
            .flat_map(move |id| self.dirs(id).iter().map(move |p| (id, p.as_path())))
    }
}

impl<const N: usize> From<[(Tool, Vec<PathBuf>); N]> for SourcesConfig {
    fn from(dirs: [(Tool, Vec<PathBuf>); N]) -> Self {
        Self {
            folders: BTreeMap::from(dirs),
            ..Default::default()
        }
    }
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

pub fn default_source_dirs(home: &Path) -> SourcesConfig {
    let mut roots = SourcesConfig::default();
    for tool in roots.registry.tools() {
        if let Some(m) = builtin(tool) {
            roots
                .folders
                .insert(tool, m.defaults.iter().map(|s| home.join(s)).collect());
        }
    }
    roots
}

pub fn resolve_sources(configured: &SourcesSection, home: &Path) -> SourcesConfig {
    let defaults = default_source_dirs(home);
    let registry = configured
        .config_dir
        .as_deref()
        .map(Registry::discover)
        .unwrap_or_default();
    let mut folders = BTreeMap::new();
    for id in registry.tools() {
        if !configured.enabled(id) {
            folders.insert(id, Vec::new());
            continue;
        }
        let selected = configured.folders(id);
        let include_missing =
            selected.is_some() || builtin(id).is_some_and(|m| m.include_in_initial_config());
        let paths = selected
            .unwrap_or_else(|| defaults.dirs(id))
            .iter()
            .flat_map(|dir| expand_star(dir))
            .filter(|path| include_missing || path.is_dir())
            .collect::<Vec<_>>();
        if !paths.is_empty() {
            folders.insert(id, paths);
        }
    }
    SourcesConfig { registry, folders }
}

fn expand_star(path: &Path) -> Vec<PathBuf> {
    let mut prefix = PathBuf::new();
    let mut components = path.components();
    while let Some(component) = components.next() {
        if component.as_os_str() != "*" {
            prefix.push(component);
            continue;
        }
        let rest = components.as_path();
        let Ok(entries) = std::fs::read_dir(&prefix) else {
            return Vec::new();
        };
        let mut names: Vec<_> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .map(|e| e.file_name())
            .collect();
        names.sort();
        return names
            .into_iter()
            .flat_map(|name| expand_star(&prefix.join(name).join(rest)))
            .collect();
    }
    vec![prefix]
}
