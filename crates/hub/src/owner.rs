use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};

use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier, password_hash::SaltString};
use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokonomi_core::ids::random_base64url;
use tokonomi_store::hub::{Claim, Owner};
use ts_rs::TS;

use crate::{HubError, HubState, auth::digest, browser, store_err};

#[derive(Default)]
pub(crate) struct LoginLimits {
    ips: HashMap<IpAddr, Window>,
    emails: HashMap<Vec<u8>, Window>,
}

#[derive(Default)]
struct Window {
    until: i64,
    attempts: u32,
}

impl Window {
    fn allow(&mut self, now: i64, seconds: i64, limit: u32) -> bool {
        if self.until <= now {
            self.until = now + seconds * 1_000_000;
            self.attempts = 0;
        }
        if self.attempts >= limit {
            return false;
        }
        self.attempts += 1;
        true
    }
}

impl LoginLimits {
    fn allow(&mut self, ip: IpAddr, email: &str, now: i64) -> bool {
        self.ips.retain(|_, w| w.until > now);
        self.emails.retain(|_, w| w.until > now);
        self.ips.entry(ip).or_default().allow(now, 300, 1000)
            && self
                .emails
                .entry(digest(email))
                .or_default()
                .allow(now, 60, 5)
    }
}

fn valid_password(value: &str) -> bool {
    (8..=64).contains(&value.encode_utf16().count())
        && value.bytes().any(|b| b.is_ascii_uppercase())
        && value.bytes().any(|b| b.is_ascii_digit())
}

fn hash(value: &str) -> Result<String, HubError> {
    let salt = SaltString::encode_b64(random_base64url(16).map_err(store_err)?.as_bytes())
        .map_err(store_err)?;
    Argon2::default()
        .hash_password(value.as_bytes(), &salt)
        .map(|h| h.to_string())
        .map_err(store_err)
}

fn verify(encoded: &str, password: &str) -> bool {
    PasswordHash::new(encoded).is_ok_and(|h| {
        Argon2::default()
            .verify_password(password.as_bytes(), &h)
            .is_ok()
    })
}

// Bound simultaneous Argon2 allocations and keep them off the HTTP worker threads.
async fn password_work<T: Send + 'static>(
    work: impl FnOnce() -> T + Send + 'static,
) -> Result<T, HubError> {
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);
    let permit = SLOTS.acquire().await.map_err(store_err)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        work()
    })
    .await
    .map_err(store_err)
}

impl HubState {
    pub fn has_owner(&self) -> Result<bool, HubError> {
        Ok(self.store.owner()?.is_some())
    }

    pub fn issue_setup_code(&self) -> Result<String, HubError> {
        let code = random_base64url(32).map_err(store_err)?;
        if !self
            .store
            .replace_setup_code(&digest(&code), self.clock.now_us() + 900_000_000)?
        {
            return Err(store_err("Hub Owner already exists"));
        }
        Ok(code)
    }

    pub fn reset_password(&self, password: &str) -> Result<(), HubError> {
        let old = self
            .store
            .owner()?
            .ok_or_else(|| store_err("Set up the Hub Owner first"))?;
        if !valid_password(password) {
            return Err(store_err(
                "Use 8–64 characters, including an uppercase letter and a digit",
            ));
        }
        let mut new = old.clone();
        new.password_hash = hash(password)?;
        if !self.store.save_owner(&old, &new)? {
            return Err(store_err("Account changed. Retry the reset."));
        }
        Ok(())
    }
}

#[derive(Serialize, TS)]
#[ts(export)]
pub(crate) struct OwnerAccount {
    user_id: String,
    name: String,
    email: String,
}

impl From<Owner> for OwnerAccount {
    fn from(owner: Owner) -> Self {
        Self {
            user_id: owner.user_id,
            name: owner.name,
            email: owner.email,
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Setup {
    setup_code: String,
    name: String,
    email: String,
    password: String,
}

fn valid_profile(name: &str, email: &str) -> bool {
    !name.is_empty()
        && !email.chars().any(char::is_whitespace)
        && email
            .split_once('@')
            .is_some_and(|(a, b)| !a.is_empty() && !b.is_empty() && !b.contains('@'))
}

fn claim_error(claim: Claim) -> Option<Response> {
    match claim {
        Claim::Available => None,
        Claim::Taken => Some(StatusCode::CONFLICT.into_response()),
        Claim::Invalid => Some(StatusCode::UNAUTHORIZED.into_response()),
    }
}

pub(crate) async fn setup(
    State(state): State<HubState>,
    headers: HeaderMap,
    Json(input): Json<Setup>,
) -> Result<Response, HubError> {
    let code = digest(&input.setup_code);
    if let Some(error) = claim_error(state.store.check_setup_code(&code, state.clock.now_us())?) {
        return Ok(error);
    }
    let name = input.name.trim().to_owned();
    let email = input.email.trim().to_owned();
    if !valid_profile(&name, &email) || !valid_password(&input.password) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let owner = Owner {
        user_id: random_base64url(16).map_err(store_err)?,
        name,
        email,
        password_hash: password_work(move || hash(&input.password)).await??,
    };
    let (session, token) = browser::new_session(&state, &owner.user_id, &headers)?;
    if let Some(error) = claim_error(state.store.claim_owner(&code, &owner, &session)?) {
        return Ok(error);
    }
    browser::signed_in(
        &state,
        &token,
        (StatusCode::CREATED, Json(OwnerAccount::from(owner))),
    )
}

#[derive(Deserialize)]
pub(crate) struct Login {
    email: String,
    password: String,
}

pub(crate) async fn login(
    State(state): State<HubState>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<Login>,
) -> Result<Response, HubError> {
    let email = input.email.trim().to_lowercase();
    if !state
        .login_limits
        .lock()
        .map_err(store_err)?
        .allow(addr.ip(), &email, state.clock.now_us())
    {
        return Ok(StatusCode::TOO_MANY_REQUESTS.into_response());
    }
    let Some(owner) = state.store.owner()? else {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    };
    let encoded = owner.password_hash.clone();
    if !password_work(move || verify(&encoded, &input.password)).await?
        || owner.email.to_lowercase() != email
    {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    let (session, token) = browser::new_session(&state, &owner.user_id, &headers)?;
    if !state.store.sign_in(&owner, &session)? {
        return Ok(StatusCode::UNAUTHORIZED.into_response());
    }
    browser::signed_in(&state, &token, Json(OwnerAccount::from(owner)))
}

pub(crate) async fn account(State(state): State<HubState>) -> Result<Json<OwnerAccount>, HubError> {
    let owner = state
        .store
        .owner()?
        .ok_or_else(|| store_err("Missing owner"))?;
    Ok(Json(owner.into()))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Edit {
    name: Option<String>,
    email: Option<String>,
    password: Option<String>,
    current_password: Option<String>,
}

pub(crate) async fn update(
    State(state): State<HubState>,
    Json(edit): Json<Edit>,
) -> Result<Response, HubError> {
    let old = state
        .store
        .owner()?
        .ok_or_else(|| store_err("Missing owner"))?;
    if edit.email.is_some() || edit.password.is_some() {
        let encoded = old.password_hash.clone();
        let Some(current) = edit.current_password else {
            return Ok(StatusCode::FORBIDDEN.into_response());
        };
        if !password_work(move || verify(&encoded, &current)).await? {
            return Ok(StatusCode::FORBIDDEN.into_response());
        }
    }
    let mut new = old.clone();
    if let Some(name) = edit.name {
        new.name = name.trim().to_owned();
    }
    if let Some(email) = edit.email {
        new.email = email.trim().to_owned();
    }
    if !valid_profile(&new.name, &new.email) {
        return Ok(StatusCode::BAD_REQUEST.into_response());
    }
    let reset = edit.password.is_some();
    if let Some(password) = edit.password {
        if !valid_password(&password) {
            return Ok(StatusCode::BAD_REQUEST.into_response());
        }
        new.password_hash = password_work(move || hash(&password)).await??;
    }
    if !state.store.save_owner(&old, &new)? {
        return Ok(StatusCode::CONFLICT.into_response());
    }
    let reply = Json(OwnerAccount::from(new));
    if reset {
        browser::signed_in(&state, "", reply)
    } else {
        Ok(reply.into_response())
    }
}
