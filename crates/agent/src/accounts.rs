//! Machine-local consent and scheduled account observations. Behavior in spec/agent.md.

mod vault;

use jiff::Timestamp;
use tokonomi_core::{billing::BillingAccount, config::TokonomiConfig, ids::random_base64url};
use tokonomi_integrations::{
    account::{PollError, Provider, valid_secret},
    registry::provider,
};
use tokonomi_store::{StoreError, TokonomiStore};

pub use tokonomi_integrations::account::AccountTransport;
pub use vault::SystemVault;

pub trait CredentialStore {
    fn store(&self, key: &str, secret: &str) -> Result<(), String>;
    fn load(&self, key: &str) -> Result<String, String>;
    fn remove(&self, key: &str) -> Result<(), String>;
}

pub fn connection_target<'a>(
    config: &'a TokonomiConfig,
    id: &str,
) -> Result<(&'a BillingAccount, &'static Provider), String> {
    let a = config
        .billing
        .accounts
        .iter()
        .find(|a| a.id == id)
        .ok_or("unknown billing account")?;
    let p = a
        .provider
        .as_deref()
        .and_then(provider)
        .ok_or("no account connection available for this provider")?;
    if !p.accepts_scope(a.scope_id.as_deref()) {
        return Err(if p.scope.is_empty() {
            "this provider does not use scope_id".to_owned()
        } else {
            format!("set a valid {} in scope_id", p.scope)
        });
    }
    Ok((a, p))
}

fn store_error(_: StoreError) -> String {
    "account store unavailable".into()
}

pub fn connect(
    db: &mut TokonomiStore,
    vault: &dyn CredentialStore,
    config: &TokonomiConfig,
    id: &str,
    token: &str,
) -> Result<(), String> {
    let (a, p) = connection_target(config, id)?;
    if !valid_secret(token) {
        return Err("invalid account credential".into());
    }
    let key = random_base64url(24).map_err(|_| "could not create credential reference")?;
    vault
        .store(&key, token)
        .map_err(|_| "could not save the account credential locally")?;
    match db.authorize_account(id, p.id.as_str(), a.scope_id.as_deref(), &key) {
        Ok(Some(old)) => vault
            .remove(&old)
            .map_err(|_| "authorized, but could not delete the previous credential".into()),
        Ok(None) => Ok(()),
        Err(e) => {
            let _ = vault.remove(&key);
            Err(store_error(e))
        }
    }
}

fn revoke(
    db: &mut TokonomiStore,
    vault: &dyn CredentialStore,
    id: &str,
    key: &str,
) -> Result<(), String> {
    db.revoke_account(id, key).map_err(store_error)?;
    vault
        .remove(key)
        .map_err(|_| "disconnected, but could not delete the credential from local storage".into())
}

pub fn disconnect(
    db: &mut TokonomiStore,
    vault: &dyn CredentialStore,
    id: &str,
) -> Result<(), String> {
    let Some(record) = db.connection_record(id).map_err(store_error)? else {
        return Err("unknown account connection".into());
    };
    if let Some(key) = record.credential_id {
        revoke(db, vault, id, &key)?;
    }
    Ok(())
}

fn poll_account(
    db: &mut TokonomiStore,
    vault: &dyn CredentialStore,
    transport: &dyn AccountTransport,
    config: &TokonomiConfig,
    id: &str,
    now: Timestamp,
) -> Result<(), String> {
    let Some(row) = db.connection_record(id).map_err(store_error)? else {
        return Ok(());
    };
    let Some(key) = row.credential_id else {
        return Ok(());
    };
    let Some((account, p)) = connection_target(config, id)
        .ok()
        .filter(|(a, p)| p.id.as_str() == row.provider && a.scope_id == row.scope_id)
    else {
        return revoke(db, vault, id, &key);
    };
    let us = now.as_microsecond();
    if !db.claim_poll(id, &key, us).map_err(store_error)? {
        return Ok(());
    }
    let polled = vault
        .load(&key)
        .map_err(|_| PollError::Unavailable)
        .and_then(|secret| p.poll(transport, account.scope_id.as_deref(), &secret, now));
    match polled {
        Ok(data) => db
            .finish_poll(id, &key, us, Some(&data))
            .map_err(store_error),
        Err(PollError::Expired) => revoke(db, vault, id, &key),
        Err(_) => db.finish_poll(id, &key, us, None).map_err(store_error),
    }
}

pub fn poll_due(
    db: &mut TokonomiStore,
    vault: &dyn CredentialStore,
    transport: &dyn AccountTransport,
    config: &TokonomiConfig,
    now: Timestamp,
) -> Result<(), String> {
    let mut outcome = Ok(());
    for id in db.authorized_accounts().map_err(store_error)? {
        if let Err(error) = poll_account(db, vault, transport, config, &id, now) {
            outcome = Err(error);
        }
    }
    outcome
}

pub fn connection(db: &TokonomiStore, id: &str) -> Result<serde_json::Value, String> {
    let details = db
        .connection_record(id)
        .map_err(store_error)?
        .map(|x| x.details);
    serde_json::to_value(details).map_err(|_| "could not read account status".into())
}
