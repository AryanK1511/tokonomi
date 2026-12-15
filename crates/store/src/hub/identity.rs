use diesel::prelude::*;

use super::HubStore;
use crate::StoreError;
use crate::schema::{browser_sessions as sessions, hub_owner as owner, setup_code as code};

#[derive(Clone, Queryable, Selectable, AsChangeset, Insertable)]
#[diesel(table_name = owner)]
pub struct Owner {
    pub user_id: String,
    pub name: String,
    pub email: String,
    pub password_hash: String,
}

#[derive(Queryable, Selectable, Insertable)]
#[diesel(table_name = sessions)]
pub struct BrowserSession {
    pub id: String,
    pub user_id: String,
    pub digest: Vec<u8>,
    pub browser: String,
    pub os: String,
    pub last_active_at_us: i64,
    pub expires_at_us: i64,
}

impl std::fmt::Debug for Owner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Owner")
            .field("user_id", &self.user_id)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for BrowserSession {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("BrowserSession")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Claim {
    Available,
    Invalid,
    Taken,
}

fn claim_state(db: &mut SqliteConnection, digest: &[u8], now: i64) -> Result<Claim, StoreError> {
    if owner::table
        .select(owner::singleton)
        .first::<i32>(db)
        .optional()?
        .is_some()
    {
        return Ok(Claim::Taken);
    }
    let valid = code::table
        .filter(code::digest.eq(digest))
        .filter(code::expires_at_us.gt(now))
        .select(code::singleton)
        .first::<i32>(db)
        .optional()?;
    Ok(if valid.is_some() {
        Claim::Available
    } else {
        Claim::Invalid
    })
}

impl HubStore {
    pub fn owner(&self) -> Result<Option<Owner>, StoreError> {
        Ok(owner::table
            .select(Owner::as_select())
            .first(&mut *self.connection()?)
            .optional()?)
    }

    pub fn replace_setup_code(&self, digest: &[u8], expires: i64) -> Result<bool, StoreError> {
        self.connection()?.immediate_transaction(|db| {
            if owner::table.count().get_result::<i64>(db)? != 0 {
                return Ok(false);
            }
            diesel::replace_into(code::table)
                .values((
                    code::singleton.eq(1),
                    code::digest.eq(digest),
                    code::expires_at_us.eq(expires),
                ))
                .execute(db)?;
            Ok(true)
        })
    }

    pub fn check_setup_code(&self, digest: &[u8], now: i64) -> Result<Claim, StoreError> {
        claim_state(&mut *self.connection()?, digest, now)
    }

    pub fn claim_owner(
        &self,
        digest: &[u8],
        account: &Owner,
        session: &BrowserSession,
    ) -> Result<Claim, StoreError> {
        self.connection()?.immediate_transaction(|db| {
            let state = claim_state(db, digest, session.last_active_at_us)?;
            if state == Claim::Available {
                diesel::insert_into(owner::table)
                    .values(account)
                    .execute(db)?;
                diesel::insert_into(sessions::table)
                    .values(session)
                    .execute(db)?;
                diesel::delete(code::table).execute(db)?;
            }
            Ok(state)
        })
    }

    // Password verification runs outside the transaction. Reject a stale snapshot
    // if another request or the host CLI changed the account in the meantime.
    pub fn save_owner(&self, before: &Owner, after: &Owner) -> Result<bool, StoreError> {
        self.connection()?.immediate_transaction(|db| {
            let current = owner::table
                .filter(owner::user_id.eq(&before.user_id))
                .filter(owner::name.eq(&before.name))
                .filter(owner::email.eq(&before.email))
                .filter(owner::password_hash.eq(&before.password_hash));
            if diesel::update(current).set(after).execute(db)? == 0 {
                return Ok(false);
            }
            if before.password_hash != after.password_hash {
                diesel::delete(sessions::table).execute(db)?;
            }
            Ok(true)
        })
    }

    pub fn sign_in(&self, account: &Owner, session: &BrowserSession) -> Result<bool, StoreError> {
        self.connection()?.immediate_transaction(|db| {
            let matches = owner::table
                .filter(owner::email.eq(&account.email))
                .filter(owner::password_hash.eq(&account.password_hash))
                .count()
                .get_result::<i64>(db)?;
            if matches == 0 {
                return Ok(false);
            }
            diesel::delete(
                sessions::table.filter(sessions::expires_at_us.le(session.last_active_at_us)),
            )
            .execute(db)?;
            diesel::insert_into(sessions::table)
                .values(session)
                .execute(db)?;
            Ok(true)
        })
    }

    pub fn touch_browser(
        &self,
        digest: &[u8],
        now: i64,
        renew_after: i64,
        expires: i64,
    ) -> Result<Option<(String, bool)>, StoreError> {
        self.connection()?.immediate_transaction(|db| {
            let Some((id, expiry)) = sessions::table
                .filter(sessions::digest.eq(digest))
                .filter(sessions::expires_at_us.gt(now))
                .select((sessions::id, sessions::expires_at_us))
                .first::<(String, i64)>(db)
                .optional()?
            else {
                return Ok(None);
            };
            let renew = expiry < renew_after;
            diesel::update(sessions::table.find(&id))
                .set((
                    sessions::last_active_at_us.eq(now),
                    sessions::expires_at_us.eq(if renew { expires } else { expiry }),
                ))
                .execute(db)?;
            Ok(Some((id, renew)))
        })
    }

    pub fn browser_active(&self, id: &str, now: i64) -> Result<bool, StoreError> {
        Ok(sessions::table
            .find(id)
            .filter(sessions::expires_at_us.gt(now))
            .count()
            .get_result::<i64>(&mut *self.connection()?)?
            != 0)
    }

    pub fn browsers(&self, now: i64) -> Result<Vec<BrowserSession>, StoreError> {
        Ok(sessions::table
            .filter(sessions::expires_at_us.gt(now))
            .order(sessions::last_active_at_us.desc())
            .select(BrowserSession::as_select())
            .load(&mut *self.connection()?)?)
    }

    pub fn revoke_browser(&self, id: &str, now: i64) -> Result<bool, StoreError> {
        Ok(diesel::delete(
            sessions::table
                .find(id)
                .filter(sessions::expires_at_us.gt(now)),
        )
        .execute(&mut *self.connection()?)?
            != 0)
    }

    pub fn revoke_other_browsers(&self, id: &str) -> Result<(), StoreError> {
        diesel::delete(sessions::table.filter(sessions::id.ne(id)))
            .execute(&mut *self.connection()?)?;
        Ok(())
    }
}
