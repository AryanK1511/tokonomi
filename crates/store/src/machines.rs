use crate::schema::machines;
use diesel::prelude::*;
use jiff::Timestamp;
use tokonomi_core::ids::new_machine_id;

use super::connection::TokonomiStore;
use crate::error::StoreError;

const DEFAULT_LOCAL_HOSTNAME: &str = "localhost";

#[derive(Clone, Debug, Eq, PartialEq, Queryable)]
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

pub(crate) fn read_local_machine_id(
    conn: &mut SqliteConnection,
) -> Result<Option<String>, StoreError> {
    Ok(machines::table
        .filter(machines::is_local.eq(true))
        .select(machines::machine_id)
        .first(conn)
        .optional()?)
}

pub(crate) fn ensure_local_machine(conn: &mut SqliteConnection) -> Result<String, StoreError> {
    if let Some(id) = read_local_machine_id(conn)? {
        return Ok(id);
    }
    let id = new_machine_id().map_err(|e| StoreError::Other(e.to_string()))?;
    diesel::insert_into(machines::table)
        .values((
            machines::machine_id.eq(&id),
            machines::hostname.eq(DEFAULT_LOCAL_HOSTNAME),
            machines::is_local.eq(true),
            machines::created_at_us.eq(Timestamp::now().as_microsecond()),
        ))
        .execute(conn)?;
    Ok(id)
}

impl TokonomiStore {
    pub fn local_machine_id(&self) -> Result<String, StoreError> {
        Ok(self.local_machine_id.clone())
    }

    pub fn local_machine_record(&self) -> Result<LocalMachineRecord, StoreError> {
        use machines::dsl as m;
        Ok(m::machines
            .find(&self.local_machine_id)
            .select((
                m::machine_id,
                m::hostname,
                m::is_local,
                m::secret_hash.is_not_null(),
                m::os,
                m::arch,
                m::agent_version,
                m::last_seen_at_us,
                m::created_at_us,
                m::revoked_at_us,
            ))
            .first(&mut *self.conn()?)?)
    }

    pub fn update_local_machine_seen(
        &mut self,
        hostname: &str,
        os: &str,
        arch: &str,
        agent_version: &str,
        now_us: i64,
    ) -> Result<(), StoreError> {
        diesel::update(machines::table.find(&self.local_machine_id))
            .set((
                machines::hostname.eq(hostname),
                machines::os.eq(os),
                machines::arch.eq(arch),
                machines::agent_version.eq(agent_version),
                machines::last_seen_at_us.eq(now_us),
            ))
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn create_remote_machine(
        &mut self,
        machine_id: &str,
        hostname: &str,
        secret_hash: &[u8],
        created_at_us: i64,
    ) -> Result<(), StoreError> {
        self.insert_remote_machine(machine_id, hostname, secret_hash, created_at_us)
    }

    pub(crate) fn insert_remote_machine(
        &self,
        machine_id: &str,
        hostname: &str,
        secret_hash: &[u8],
        created_at_us: i64,
    ) -> Result<(), StoreError> {
        diesel::insert_into(machines::table)
            .values((
                machines::machine_id.eq(machine_id),
                machines::hostname.eq(hostname),
                machines::secret_hash.eq(secret_hash),
                machines::created_at_us.eq(created_at_us),
            ))
            .execute(&mut *self.conn()?)?;
        Ok(())
    }
}
