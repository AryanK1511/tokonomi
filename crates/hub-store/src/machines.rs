use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::schema::{join_tokens, machines};
use crate::{HubStore, HubStoreError};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Queryable)]
pub struct MachineInfo {
    pub machine_id: String,
    pub hostname: String,
    pub created_at_us: i64,
    pub revoked_at_us: Option<i64>,
}

#[derive(Queryable)]
pub struct MachineCredential {
    pub machine_id: String,
    pub secret_hash: Option<Vec<u8>>,
    pub revoked_at_us: Option<i64>,
}

pub struct Enrollment<'a> {
    pub token_hash: &'a [u8],
    pub new_machine_id: String,
    pub secret_hash: &'a [u8],
    pub hostname: Option<&'a str>,
    pub os: Option<&'a str>,
    pub arch: Option<&'a str>,
    pub agent_version: Option<&'a str>,
    pub now_us: i64,
}

impl std::fmt::Debug for MachineCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MachineCredential")
            .field("machine_id", &self.machine_id)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for Enrollment<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Enrollment")
            .field("hostname", &self.hostname)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum EnrollmentOutcome {
    Created(String),
    InvalidToken,
    InvalidHostname,
}

impl HubStore {
    pub fn update_local_machine_seen(
        &self,
        machine_id: &str,
        hostname: &str,
        os: &str,
        arch: &str,
        agent_version: &str,
        now_us: i64,
    ) -> Result<(), HubStoreError> {
        self.connection()?.immediate_transaction(|conn| {
            diesel::update(machines::table.find(machine_id))
                .set(machines::hostname.eq(hostname))
                .execute(conn)?;
            Self::record_machine_seen_on(
                conn,
                machine_id,
                now_us,
                Some(os),
                Some(arch),
                Some(agent_version),
            )?;
            Ok(())
        })
    }

    pub fn create_join_token(
        &self,
        token_hash: &[u8],
        machine_id: Option<&str>,
        now_us: i64,
        expires_at_us: i64,
    ) -> Result<(), HubStoreError> {
        let mut conn = self.connection()?;
        if let Some(id) = machine_id {
            let exists: i64 = machines::table.find(id).count().get_result(&mut *conn)?;
            if exists == 0 {
                return Err(HubStoreError::MachineNotFound(id.to_owned()));
            }
        }
        diesel::insert_into(join_tokens::table)
            .values((
                join_tokens::token_hash.eq(token_hash),
                join_tokens::machine_id.eq(machine_id),
                join_tokens::created_at_us.eq(now_us),
                join_tokens::expires_at_us.eq(expires_at_us),
            ))
            .execute(&mut *conn)?;
        Ok(())
    }

    pub fn list_machines(&self) -> Result<Vec<MachineInfo>, HubStoreError> {
        Ok(machines::table
            .select((
                machines::machine_id,
                machines::hostname,
                machines::created_at_us,
                machines::revoked_at_us,
            ))
            .order(machines::created_at_us.asc())
            .load(&mut *self.connection()?)?)
    }

    pub fn revoke_machine(&self, machine_id: &str, now_us: i64) -> Result<(), HubStoreError> {
        let mut conn = self.connection()?;
        let updated = diesel::update(
            machines::table
                .find(machine_id)
                .filter(machines::revoked_at_us.is_null()),
        )
        .set(machines::revoked_at_us.eq(Some(now_us)))
        .execute(&mut *conn)?;
        if updated == 0 {
            let exists: i64 = machines::table
                .find(machine_id)
                .count()
                .get_result(&mut *conn)?;
            if exists == 0 {
                return Err(HubStoreError::MachineNotFound(machine_id.to_owned()));
            }
        }
        Ok(())
    }

    pub fn machine_credential(
        &self,
        hash: &[u8],
    ) -> Result<Option<MachineCredential>, HubStoreError> {
        Ok(machines::table
            .filter(machines::secret_hash.eq(hash))
            .select((
                machines::machine_id,
                machines::secret_hash,
                machines::revoked_at_us,
            ))
            .first(&mut *self.connection()?)
            .optional()?)
    }

    pub fn enroll_machine(
        &self,
        enrollment: Enrollment<'_>,
        before_commit: impl FnOnce(&str, &str) -> std::io::Result<()>,
    ) -> Result<EnrollmentOutcome, HubStoreError> {
        let Enrollment {
            token_hash,
            new_machine_id,
            secret_hash,
            hostname,
            os,
            arch,
            agent_version,
            now_us,
        } = enrollment;
        self.connection()?.immediate_transaction(|conn| {
            let target = join_tokens::table
                .find(token_hash)
                .filter(join_tokens::consumed_at_us.is_null())
                .filter(join_tokens::expires_at_us.gt(now_us))
                .select(join_tokens::machine_id)
                .first::<Option<String>>(conn)
                .optional()?;
            let Some(target) = target else {
                return Ok(EnrollmentOutcome::InvalidToken);
            };
            let Some(hostname) = hostname else {
                return Ok(EnrollmentOutcome::InvalidHostname);
            };
            let consumed = diesel::update(
                join_tokens::table
                    .find(token_hash)
                    .filter(join_tokens::consumed_at_us.is_null()),
            )
            .set(join_tokens::consumed_at_us.eq(Some(now_us)))
            .execute(conn)?;
            if consumed != 1 {
                return Ok(EnrollmentOutcome::InvalidToken);
            }
            let machine_id = match target {
                Some(id) => {
                    diesel::update(machines::table.find(&id))
                        .set((
                            machines::hostname.eq(hostname),
                            machines::secret_hash.eq(secret_hash),
                            machines::revoked_at_us.eq(None::<i64>),
                        ))
                        .execute(conn)?;
                    id
                }
                None => {
                    diesel::insert_into(machines::table)
                        .values((
                            machines::machine_id.eq(&new_machine_id),
                            machines::hostname.eq(hostname),
                            machines::secret_hash.eq(secret_hash),
                            machines::created_at_us.eq(now_us),
                        ))
                        .execute(conn)?;
                    new_machine_id
                }
            };
            Self::record_machine_seen_on(conn, &machine_id, now_us, os, arch, agent_version)?;
            before_commit(&machine_id, hostname)?;
            Ok(EnrollmentOutcome::Created(machine_id))
        })
    }
}
