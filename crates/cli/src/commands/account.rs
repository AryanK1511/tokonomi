//! Local authorization and independent account polling. Behavior in spec/agent.md.

use std::io::{self, IsTerminal, Read};
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use crate::cli::CliError;
use crate::config::{default_config_path, default_db_path, load_config};
use tokonomi_agent::{
    accounts::{SystemVault, connect, connection_target, disconnect, poll_due},
    auth::CurlAccountTransport,
};
use tokonomi_store::TokonomiStore;

fn credential() -> Result<String, CliError> {
    let stdin = io::stdin();
    let error = |_: io::Error| CliError::Args("could not read credential from stdin".into());
    if stdin.is_terminal() {
        return rpassword::prompt_password("Provider key: ").map_err(error);
    }
    let mut key = String::new();
    stdin
        .lock()
        .take(8195)
        .read_to_string(&mut key)
        .map_err(error)?;
    if key.ends_with('\n') {
        key.pop();
        if key.ends_with('\r') {
            key.pop();
        }
    }
    Ok(key)
}

pub(crate) fn run(args: &[String]) -> Result<String, CliError> {
    let usage = || {
        CliError::Args("usage: tokonomi account connect|disconnect <account> [--config <path>] (credential on stdin only)".into())
    };
    let [action, id, options @ ..] = args else {
        return Err(usage());
    };
    if !matches!(action.as_str(), "connect" | "disconnect")
        || id.parse::<tokonomi_core::model::Tool>().is_err()
    {
        return Err(usage());
    }
    let path = match options {
        [] => default_config_path(),
        [flag, value] if flag == "--config" => PathBuf::from(value),
        _ => return Err(usage()),
    };
    let doc = load_config(Some(&path), &path)?;
    let mut db = TokonomiStore::open(&doc.db_path.clone().unwrap_or_else(default_db_path))?;
    if action == "disconnect" {
        disconnect(&mut db, &SystemVault, id).map_err(CliError::Args)?;
        return Ok(format!("Disconnected {id} on this machine.\n"));
    }
    let (_, provider) = connection_target(&doc, id).map_err(CliError::Args)?;
    if io::stdin().is_terminal() {
        eprintln!(
            "Authorize {} for {} on this machine. {}",
            provider.name, id, provider.access
        );
    }
    connect(&mut db, &SystemVault, &doc, id, &credential()?).map_err(CliError::Args)?;
    Ok(format!(
        "Authorized {id} on this machine. Run the Hub with local collection or the Agent to refresh account data.\n"
    ))
}

pub(super) struct AccountWorker {
    stop: Sender<()>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Drop for AccountWorker {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

pub(super) fn worker(config: PathBuf, path: PathBuf, pinned_db: bool) -> Option<AccountWorker> {
    let (stop, rx) = mpsc::channel();
    let result = std::thread::Builder::new()
        .name("account-refresh".into())
        .spawn(move || {
            let mut store = None;
            loop {
                if store.is_none() {
                    store = TokonomiStore::open(&path).ok();
                }
                if let Some(db) = store.as_mut()
                    && db.authorized_accounts().is_ok_and(|ids| !ids.is_empty())
                    && let Ok(doc) = load_config(Some(&config), &config)
                    // The Hub pins its active database until restart, including any --db override.
                    && (pinned_db || doc.db_path.clone().unwrap_or_else(default_db_path) == path)
                    && let Err(e) = poll_due(
                        db,
                        &SystemVault,
                        &CurlAccountTransport,
                        &doc,
                        jiff::Timestamp::now(),
                    )
                {
                    eprintln!("warning: {e}");
                }
                if !matches!(
                    rx.recv_timeout(Duration::from_secs(60)),
                    Err(RecvTimeoutError::Timeout)
                ) {
                    break;
                }
            }
        });
    match result {
        Ok(handle) => Some(AccountWorker {
            stop,
            handle: Some(handle),
        }),
        Err(err) => {
            eprintln!("warning: account polling unavailable: {err}");
            None
        }
    }
}
