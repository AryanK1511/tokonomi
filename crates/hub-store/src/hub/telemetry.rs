use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use diesel::sqlite::{Sqlite, SqliteConnection};

use super::HubStore;
use crate::schema::machines;
use crate::{HubStoreError, MachineRecord, NewMachine};

#[derive(Queryable, Selectable)]
#[diesel(table_name = machines)]
#[diesel(check_for_backend(Sqlite))]
struct MachineRow {
    machine_id: String,
    hostname: String,
    os: Option<String>,
    arch: Option<String>,
    agent_version: Option<String>,
    last_seen_at_us: Option<i64>,
    created_at_us: i64,
    revoked_at_us: Option<i64>,
}

fn non_empty_trimmed(value: Option<&str>) -> Option<&str> {
    value.map(str::trim).filter(|s| !s.is_empty())
}

impl HubStore {
    pub fn create_machine(&self, machine: &NewMachine) -> Result<(), HubStoreError> {
        diesel::insert_into(machines::table)
            .values((
                machines::machine_id.eq(&machine.machine_id),
                machines::hostname.eq(&machine.hostname),
                machines::secret_hash.eq(&machine.secret_hash),
                machines::created_at_us.eq(machine.created_at_us),
            ))
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn record_machine_seen(
        &self,
        machine_id: &str,
        now_us: i64,
        os: Option<&str>,
        arch: Option<&str>,
        agent_version: Option<&str>,
    ) -> Result<(), HubStoreError> {
        Self::record_machine_seen_on(
            &mut *self.conn()?,
            machine_id,
            now_us,
            os,
            arch,
            agent_version,
        )?;
        Ok(())
    }

    pub fn record_machine_seen_on(
        conn: &mut SqliteConnection,
        machine_id: &str,
        now_us: i64,
        os: Option<&str>,
        arch: Option<&str>,
        agent_version: Option<&str>,
    ) -> QueryResult<()> {
        diesel::sql_query(
            "UPDATE machines
             SET last_seen_at_us = ?1,
                 os = COALESCE(?2, os),
                 arch = COALESCE(?3, arch),
                 agent_version = COALESCE(?4, agent_version)
             WHERE machine_id = ?5",
        )
        .bind::<BigInt, _>(now_us)
        .bind::<Nullable<Text>, _>(non_empty_trimmed(os))
        .bind::<Nullable<Text>, _>(non_empty_trimmed(arch))
        .bind::<Nullable<Text>, _>(non_empty_trimmed(agent_version))
        .bind::<Text, _>(machine_id)
        .execute(conn)?;
        Ok(())
    }

    pub fn list_machine_records(&self) -> Result<Vec<MachineRecord>, HubStoreError> {
        let rows: Vec<MachineRow> = machines::table
            .order((machines::created_at_us.asc(), machines::machine_id.asc()))
            .select(MachineRow::as_select())
            .load(&mut *self.conn()?)?;
        Ok(rows
            .into_iter()
            .map(|r| MachineRecord {
                machine_id: r.machine_id,
                hostname: r.hostname,
                os: r.os,
                arch: r.arch,
                agent_version: r.agent_version,
                last_seen_at_us: r.last_seen_at_us,
                created_at_us: r.created_at_us,
                revoked_at_us: r.revoked_at_us,
            })
            .collect())
    }
}
