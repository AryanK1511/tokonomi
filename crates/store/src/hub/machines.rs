use diesel::prelude::*;
use serde::{Deserialize, Serialize};

use crate::hub::{HubStore, HubStoreError};
use crate::schema::{join_tokens, machines};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hub::NewMachine;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn open() -> Result<(tempfile::TempDir, HubStore), Box<dyn std::error::Error>> {
        let dir = tempfile::TempDir::new()?;
        let hub = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        Ok((dir, hub))
    }

    fn enrollment<'a>(token: &'a [u8], secret: &'a [u8]) -> Enrollment<'a> {
        Enrollment {
            token_hash: token,
            new_machine_id: "m1".to_owned(),
            secret_hash: secret,
            hostname: Some("host"),
            os: Some("linux"),
            arch: Some("x86_64"),
            agent_version: Some("1.0"),
            now_us: 10,
        }
    }

    #[test]
    fn debug_output_names_type_and_omits_secrets() {
        let credential = MachineCredential {
            machine_id: "m1".to_owned(),
            secret_hash: Some(vec![0xAB; 4]),
            revoked_at_us: None,
        };
        let shown = format!("{credential:?}");
        assert!(shown.contains("MachineCredential") && shown.contains("m1"));
        assert!(!shown.contains("171") && !shown.contains("secret_hash"));

        let enrollment = enrollment(&[7, 7], &[9, 9]);
        let shown = format!("{enrollment:?}");
        assert!(shown.contains("Enrollment") && shown.contains("host"));
        assert!(!shown.contains("token_hash") && !shown.contains("secret_hash"));
    }

    #[test]
    fn update_local_machine_seen_persists_metadata() -> TestResult {
        let (_dir, hub) = open()?;
        hub.create_machine(&NewMachine {
            machine_id: "m1".to_owned(),
            hostname: "old".to_owned(),
            secret_hash: vec![1; 32],
            created_at_us: 1,
        })?;
        hub.update_local_machine_seen("m1", "new", "macos", "arm64", "2.0", 50)?;
        let records = hub.list_machine_records()?;
        let record = &records[0];
        assert_eq!(record.hostname, "new");
        assert_eq!(record.os.as_deref(), Some("macos"));
        assert_eq!(record.arch.as_deref(), Some("arm64"));
        assert_eq!(record.agent_version.as_deref(), Some("2.0"));
        assert_eq!(record.last_seen_at_us, Some(50));
        Ok(())
    }

    #[test]
    fn join_token_for_unknown_machine_is_rejected() -> TestResult {
        let (_dir, hub) = open()?;
        let result = hub.create_join_token(&[1], Some("missing"), 0, 100);
        assert!(matches!(result, Err(HubStoreError::MachineNotFound(id)) if id == "missing"));
        hub.create_join_token(&[2], None, 0, 100)?;
        Ok(())
    }

    #[test]
    fn enroll_list_credential_and_revoke_flow() -> TestResult {
        let (_dir, hub) = open()?;
        let original = hub.list_machines()?;
        hub.create_join_token(&[1], None, 0, 100)?;
        let mut committed = None;
        let outcome = hub.enroll_machine(enrollment(&[1], &[9; 32]), |id, host| {
            committed = Some((id.to_owned(), host.to_owned()));
            Ok(())
        })?;
        assert!(matches!(&outcome, EnrollmentOutcome::Created(id) if id == "m1"));
        assert_eq!(committed, Some(("m1".to_owned(), "host".to_owned())));

        let replay = hub.enroll_machine(enrollment(&[1], &[8; 32]), |_, _| Ok(()))?;
        assert!(matches!(replay, EnrollmentOutcome::InvalidToken));

        let machines = hub.list_machines()?;
        assert_eq!(machines.len(), original.len() + 1);
        assert!(original.iter().all(|m| m.machine_id != "m1"));
        let added = machines
            .iter()
            .find(|m| m.machine_id == "m1")
            .ok_or("missing m1")?;
        assert_eq!(
            added,
            &MachineInfo {
                machine_id: "m1".to_owned(),
                hostname: "host".to_owned(),
                created_at_us: 10,
                revoked_at_us: None,
            }
        );

        let credential = hub
            .machine_credential(&[9; 32])?
            .ok_or("missing credential")?;
        assert_eq!(credential.machine_id, "m1");
        assert_eq!(credential.secret_hash, Some(vec![9; 32]));
        assert!(credential.revoked_at_us.is_none());
        assert!(hub.machine_credential(&[0; 32])?.is_none());

        hub.revoke_machine("m1", 20)?;
        let revoked = hub.list_machines()?;
        assert_eq!(
            revoked
                .iter()
                .find(|m| m.machine_id == "m1")
                .ok_or("missing m1")?
                .revoked_at_us,
            Some(20)
        );
        assert_eq!(
            hub.machine_credential(&[9; 32])?
                .and_then(|c| c.revoked_at_us),
            Some(20)
        );

        hub.revoke_machine("m1", 30)?;
        let again = hub.list_machines()?;
        assert_eq!(
            again
                .iter()
                .find(|m| m.machine_id == "m1")
                .ok_or("missing m1")?
                .revoked_at_us,
            Some(20)
        );

        let unknown = hub.revoke_machine("nope", 40);
        assert!(matches!(unknown, Err(HubStoreError::MachineNotFound(id)) if id == "nope"));
        Ok(())
    }
}
