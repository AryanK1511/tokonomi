use std::path::Path;

use tokonomi_core::config::TokonomiConfig;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum CreateOutcome {
    Created,
    AlreadyExists,
}

pub fn build_initial_config(home: &Path) -> TokonomiConfig {
    let _ = home;
    todo!("R-INIT-9, R-INIT-16..R-INIT-21")
}

pub fn initial_config_json(home: &Path) -> String {
    let _ = home;
    todo!("R-INIT-9")
}

pub fn create_config_no_clobber(path: &Path, contents: &str) -> std::io::Result<CreateOutcome> {
    let _ = (path, contents);
    todo!("R-INIT-10")
}
