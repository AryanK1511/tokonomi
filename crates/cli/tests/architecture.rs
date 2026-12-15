use std::collections::BTreeSet;
use std::path::Path;

// Covers: R-ARCH-1
#[test]
fn workspace_has_six_crates_and_the_hub_is_optional() -> Result<(), Box<dyn std::error::Error>> {
    let cli = Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates = cli.parent().ok_or("missing crates directory")?;
    let mut members = BTreeSet::new();
    for entry in std::fs::read_dir(crates)? {
        let entry = entry?;
        if entry.path().join("Cargo.toml").is_file() {
            members.insert(
                entry
                    .file_name()
                    .into_string()
                    .map_err(|_| "invalid path")?,
            );
        }
    }
    assert_eq!(
        members,
        ["agent", "cli", "core", "hub", "integrations", "store"]
            .map(String::from)
            .into()
    );
    let manifest = std::fs::read_to_string(cli.join("Cargo.toml"))?;
    let hub = manifest
        .lines()
        .find(|line| line.starts_with("tokonomi-hub ="))
        .ok_or("hub dependency")?;
    assert!(hub.contains("optional = true"));
    assert!(manifest.contains("hub = [\"dep:tokonomi-hub\"]"));
    Ok(())
}
