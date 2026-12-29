use std::path::Path;

use diesel::prelude::*;
use diesel::sql_types::Bool;
use tokonomi_core::inventory::InventoryItem;
use tokonomi_core::model::Tool;

use crate::connection::read_only;
use crate::hub::parse_tool;
use crate::schema::{integration_inventory as inventory, machines, sessions, trace_chunks};
use crate::{StoreError, TokonomiStore};

// Only a previous local registration can authorize a dormant config key.
// A heartbeat informs Hub policy without granting local access.
#[derive(Debug, Default)]
pub struct KnownTools {
    pub local: Vec<Tool>,
    pub fleet: Vec<Tool>,
}

pub fn peek_known_tools(path: &Path) -> Result<KnownTools, StoreError> {
    let Some(mut conn) = read_only(path)? else {
        return Ok(KnownTools::default());
    };
    Ok(KnownTools {
        local: known_tools(&mut conn, true)?,
        fleet: known_tools(&mut conn, false)?,
    })
}

fn known_tools(conn: &mut SqliteConnection, local: bool) -> Result<Vec<Tool>, StoreError> {
    inventory::table
        .inner_join(machines::table)
        .filter(machines::is_local.eq(local))
        .filter(diesel::dsl::sql::<Bool>(
            "EXISTS (SELECT 1 FROM json_each(metadata,'$.capabilities') WHERE value='usage')",
        ))
        .select(inventory::integration_id)
        .distinct()
        .load::<String>(conn)?
        .into_iter()
        .map(|key| parse_tool(&key))
        .collect()
}

fn historical_tools(conn: &mut SqliteConnection) -> Result<Vec<Tool>, StoreError> {
    sessions::table
        .select(sessions::tool)
        .union(trace_chunks::table.select(trace_chunks::tool))
        .load::<String>(conn)?
        .into_iter()
        .map(|key| parse_tool(&key))
        .collect()
}

fn inventory(
    conn: &mut SqliteConnection,
    machine: Option<&str>,
) -> Result<Vec<(String, InventoryItem)>, StoreError> {
    let mut query = inventory::table
        .inner_join(machines::table)
        .filter(inventory::advertised.eq(true))
        .filter(machines::revoked_at_us.is_null())
        .select((inventory::machine_id, inventory::metadata))
        .order_by((inventory::machine_id, inventory::integration_id))
        .into_boxed();
    if let Some(id) = machine {
        query = query.filter(inventory::machine_id.eq(id));
    }
    query
        .load::<(String, String)>(conn)?
        .into_iter()
        .map(|(id, data)| Ok((id, serde_json::from_str(&data)?)))
        .collect()
}

/// Read the Hub's advertised and historical tool names without opening a writer.
pub fn peek_tool_names(
    path: &Path,
) -> Result<std::collections::BTreeMap<Tool, String>, StoreError> {
    let mut names = std::collections::BTreeMap::new();
    if let Some(mut conn) = read_only(path)? {
        for (_, item) in inventory(&mut conn, None)? {
            names.entry(item.id).or_insert(item.name);
        }
        for id in historical_tools(&mut conn)? {
            names.entry(id).or_insert_with(|| id.as_str().to_owned());
        }
    }
    Ok(names)
}

impl TokonomiStore {
    pub fn fleet_tools(&self) -> Result<Vec<Tool>, StoreError> {
        known_tools(&mut *self.conn()?, false)
    }

    pub fn historical_tools(&self) -> Result<Vec<Tool>, StoreError> {
        historical_tools(&mut *self.conn()?)
    }

    pub fn inventory(
        &self,
        machine: Option<&str>,
    ) -> Result<Vec<(String, InventoryItem)>, StoreError> {
        inventory(&mut *self.conn()?, machine)
    }

    pub fn local_inventory(&self) -> Result<Vec<InventoryItem>, StoreError> {
        Ok(self
            .inventory(Some(&self.local_machine_id))?
            .into_iter()
            .map(|(_, item)| item)
            .collect())
    }

    pub fn set_inventory(&self, machine: &str, items: &[InventoryItem]) -> Result<(), StoreError> {
        self.conn()?.immediate_transaction(|conn| {
            // Keep IDs of absent sources so a saved allowlist remains valid.
            diesel::update(inventory::table.filter(inventory::machine_id.eq(machine)))
                .set(inventory::advertised.eq(false))
                .execute(conn)?;
            for item in items {
                diesel::replace_into(inventory::table)
                    .values((
                        inventory::machine_id.eq(machine),
                        inventory::integration_id.eq(item.id.as_str()),
                        inventory::metadata.eq(serde_json::to_string(item)?),
                        inventory::advertised.eq(true),
                    ))
                    .execute(conn)?;
            }
            Ok(())
        })
    }
}
