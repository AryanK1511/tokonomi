//! Read-only catalog for the macOS companion, independent of the installed CLI version.
use std::path::PathBuf;
use tokonomi_integrations::registry::Registry;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args_os().skip(1).map(PathBuf::from);
    let config = args.next().ok_or("missing config directory")?;
    let database = args.next().ok_or("missing database path")?;
    let registry = Registry::discover(&config);
    let mut names = tokonomi_store::peek_tool_names(&database)?;
    // As in the Hub, the local registry wins over machine inventory and history.
    for id in registry.tools() {
        if let Some(item) = registry.inventory(id, false) {
            names.insert(id, item.name);
        }
    }
    serde_json::to_writer(std::io::stdout(), &names)?;
    Ok(())
}
