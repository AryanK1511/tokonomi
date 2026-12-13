use jiff::Timestamp;
use rusqlite::{Connection, OptionalExtension, params};

use super::connection::TokonomiStore;
use crate::error::StoreError;

const MACHINE_ID_PREFIX: &str = "m_";
const MACHINE_ID_BYTES: usize = 16;
const DEFAULT_LOCAL_HOSTNAME: &str = "localhost";

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalMachineRecord {
    pub machine_id: String,
    pub hostname: String,
    pub is_local: bool,
    pub has_secret: bool,
    pub os: Option<String>,
    pub arch: Option<String>,
    pub agent_version: Option<String>,
    pub last_seen_at_us: Option<i64>,
    pub created_at_us: i64,
    pub revoked_at_us: Option<i64>,
}

fn now_us() -> i64 {
    Timestamp::now().as_microsecond()
}

fn new_machine_id() -> Result<String, StoreError> {
    let mut buf = [0u8; MACHINE_ID_BYTES];
    getrandom::fill(&mut buf).map_err(|e| StoreError::Other(e.to_string()))?;
    let hex: String = buf.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{MACHINE_ID_PREFIX}{hex}"))
}

pub(super) fn ensure_local_machine(conn: &Connection) -> Result<String, StoreError> {
    let existing: Option<String> = conn
        .query_row(
            "SELECT machine_id FROM machines WHERE is_local = 1",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = existing {
        return Ok(id);
    }
    let id = new_machine_id()?;
    conn.execute(
        "INSERT INTO machines (machine_id, hostname, secret_hash, is_local, created_at_us)
         VALUES (?1, ?2, NULL, 1, ?3)",
        params![id, DEFAULT_LOCAL_HOSTNAME, now_us()],
    )?;
    Ok(id)
}

impl TokonomiStore {
    pub fn local_machine_id(&self) -> Result<String, StoreError> {
        Ok(self.local_machine_id.clone())
    }

    pub fn local_machine_record(&self) -> Result<LocalMachineRecord, StoreError> {
        Ok(self.conn.query_row(
            "SELECT machine_id, hostname, is_local, secret_hash IS NOT NULL, os, arch,
                agent_version, last_seen_at_us, created_at_us, revoked_at_us
             FROM machines WHERE machine_id = ?1",
            [&self.local_machine_id],
            |r| {
                Ok(LocalMachineRecord {
                    machine_id: r.get(0)?,
                    hostname: r.get(1)?,
                    is_local: r.get(2)?,
                    has_secret: r.get(3)?,
                    os: r.get(4)?,
                    arch: r.get(5)?,
                    agent_version: r.get(6)?,
                    last_seen_at_us: r.get(7)?,
                    created_at_us: r.get(8)?,
                    revoked_at_us: r.get(9)?,
                })
            },
        )?)
    }

    pub fn update_local_machine_seen(
        &mut self,
        hostname: &str,
        os: &str,
        arch: &str,
        agent_version: &str,
        now_us: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE machines SET hostname = ?2, os = ?3, arch = ?4, agent_version = ?5,
                last_seen_at_us = ?6
             WHERE machine_id = ?1",
            params![
                self.local_machine_id,
                hostname,
                os,
                arch,
                agent_version,
                now_us
            ],
        )?;
        Ok(())
    }

    pub fn create_remote_machine(
        &mut self,
        machine_id: &str,
        hostname: &str,
        secret_hash: &[u8],
        created_at_us: i64,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO machines (machine_id, hostname, secret_hash, is_local, created_at_us)
             VALUES (?1, ?2, ?3, 0, ?4)",
            params![machine_id, hostname, secret_hash, created_at_us],
        )?;
        Ok(())
    }
}
