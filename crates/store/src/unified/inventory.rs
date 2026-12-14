use super::schema::parse_tool;
use crate::{StoreError, TokonomiStore, table_exists};
use rusqlite::{Connection, OpenFlags, params};
use std::path::Path;
use tokonomi_core::inventory::InventoryItem;
use tokonomi_core::model::Tool;

// A saved source can outlive its reader. Only a previous local registration
// can authorize its dormant config key. A heartbeat may only inform Hub policy.
#[derive(Debug, Default)]
pub struct KnownTools {
    pub local: Vec<Tool>,
    pub fleet: Vec<Tool>,
}

pub fn peek_known_tools(path: &Path) -> Result<KnownTools, StoreError> {
    if !path.is_file() {
        return Ok(KnownTools::default());
    }
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    if !table_exists(&conn, "integration_inventory")? {
        return Ok(KnownTools::default());
    }
    Ok(KnownTools {
        local: known_tools(&conn, true)?,
        fleet: known_tools(&conn, false)?,
    })
}

fn known_tools(conn: &Connection, local: bool) -> Result<Vec<Tool>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT integration_id FROM integration_inventory JOIN machines USING(machine_id)
         WHERE is_local=?1 AND EXISTS (
             SELECT 1 FROM json_each(metadata,'$.capabilities') WHERE value='usage'
         )",
    )?;
    Ok(stmt
        .query_map([local], |row| parse_tool(&row.get::<_, String>(0)?))?
        .collect::<rusqlite::Result<_>>()?)
}

impl TokonomiStore {
    pub fn fleet_tools(&self) -> Result<Vec<Tool>, StoreError> {
        known_tools(&self.conn, false)
    }

    pub fn historical_tools(&self) -> Result<Vec<Tool>, StoreError> {
        Ok(self
            .conn
            .prepare("SELECT tool FROM sessions UNION SELECT tool FROM trace_chunks")?
            .query_map([], |row| parse_tool(&row.get::<_, String>(0)?))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn inventory(
        &self,
        machine: Option<&str>,
    ) -> Result<Vec<(String, InventoryItem)>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT machine_id,metadata FROM integration_inventory
            JOIN machines USING(machine_id) WHERE (?1 IS NULL OR machine_id=?1) AND advertised
            AND revoked_at_us IS NULL ORDER BY machine_id,integration_id",
        )?;
        let rows = stmt.query_map([machine], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        rows.map(|row| {
            let (id, data) = row?;
            Ok((id, serde_json::from_str(&data)?))
        })
        .collect()
    }

    pub fn local_inventory(&self) -> Result<Vec<InventoryItem>, StoreError> {
        Ok(self
            .inventory(Some(&self.local_machine_id))?
            .into_iter()
            .map(|(_, v)| v)
            .collect())
    }

    pub fn set_inventory(
        &mut self,
        machine: &str,
        items: &[InventoryItem],
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        // Retain known IDs so a temporarily absent source does not invalidate a saved allowlist.
        tx.execute(
            "UPDATE integration_inventory SET advertised=0 WHERE machine_id=?1 AND advertised",
            [machine],
        )?;
        for item in items {
            tx.execute(
                "INSERT INTO integration_inventory(machine_id,integration_id,metadata,advertised)
                VALUES(?1,?2,?3,1) ON CONFLICT(machine_id,integration_id)
                DO UPDATE SET metadata=excluded.metadata,advertised=1",
                params![machine, item.id.as_str(), serde_json::to_string(item)?],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
