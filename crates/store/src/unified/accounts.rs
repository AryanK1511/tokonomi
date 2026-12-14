use crate::{StoreError, TokonomiStore};
use rusqlite::{OptionalExtension, params};
use tokonomi_core::accounts::{AccountConnection, ConnectionStatus, Measurement};

#[derive(Debug)]
pub struct StoredConnection {
    pub account_id: String,
    pub provider: String,
    pub scope_id: Option<String>,
    pub credential_id: Option<String>,
    pub details: AccountConnection,
}

impl TokonomiStore {
    pub fn connection_record(&self, account: &str) -> Result<Option<StoredConnection>, StoreError> {
        let row = self
            .conn
            .query_row(
                "SELECT provider, scope_id, credential_id, status,
                    last_attempt_us, last_success_us, measurements
             FROM account_connections WHERE account_id = ?1",
                [account],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get::<_, String>(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get::<_, String>(6)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            provider,
            scope_id,
            credential_id,
            status,
            last_attempt_us,
            last_success_us,
            measurements,
        )) = row
        else {
            return Ok(None);
        };
        Ok(Some(StoredConnection {
            account_id: account.into(),
            provider,
            scope_id,
            credential_id,
            details: AccountConnection {
                status: serde_json::from_value(serde_json::Value::String(status))?,
                last_attempt_us,
                last_success_us,
                measurements: serde_json::from_str(&measurements)?,
            },
        }))
    }

    pub fn authorized_accounts(&self) -> Result<Vec<String>, StoreError> {
        let mut query = self.conn.prepare(
            "SELECT account_id FROM account_connections
             WHERE credential_id IS NOT NULL ORDER BY account_id",
        )?;
        Ok(query
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub fn authorize_account(
        &mut self,
        id: &str,
        provider: &str,
        scope: Option<&str>,
        key: &str,
    ) -> Result<Option<String>, StoreError> {
        let tx = self
            .conn
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let previous: Option<Option<String>> = tx
            .query_row(
                "SELECT credential_id FROM account_connections WHERE account_id=?1",
                [id],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT INTO account_connections (account_id, provider, scope_id, credential_id, status)
             VALUES (?1, ?2, ?3, ?4, 'authorized')
             ON CONFLICT(account_id) DO UPDATE SET
                last_success_us = CASE WHEN provider = ?2 AND scope_id IS ?3 THEN last_success_us END,
                measurements = CASE WHEN provider = ?2 AND scope_id IS ?3 THEN measurements ELSE '[]' END,
                provider = ?2, scope_id = ?3, credential_id = ?4, status = 'authorized',
                last_attempt_us = NULL",
            params![id, provider, scope, key],
        )?;
        tx.commit()?;
        Ok(previous.flatten())
    }

    pub fn revoke_account(&mut self, id: &str, key: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "UPDATE account_connections SET credential_id = NULL, status = 'disconnected'
             WHERE account_id = ?1 AND credential_id = ?2",
            params![id, key],
        )?;
        Ok(())
    }

    // Claim a poll before accessing the vault so two Agents cannot poll one account twice.
    pub fn claim_poll(&mut self, id: &str, key: &str, now_us: i64) -> Result<bool, StoreError> {
        const HOUR_US: i64 = 3_600_000_000;
        let claimed = self.conn.execute(
            "UPDATE account_connections SET last_attempt_us = ?3
             WHERE account_id = ?1 AND credential_id = ?2
             AND (last_attempt_us IS NULL OR last_attempt_us <= ?4)",
            params![id, key, now_us, now_us.saturating_sub(HOUR_US)],
        )?;
        Ok(claimed == 1)
    }

    pub fn finish_poll(
        &mut self,
        id: &str,
        key: &str,
        now_us: i64,
        data: Option<&[Measurement]>,
    ) -> Result<(), StoreError> {
        let Some(items) = data else {
            self.conn.execute(
                "UPDATE account_connections SET status = 'error'
                 WHERE account_id = ?1 AND credential_id = ?2 AND last_attempt_us = ?3",
                params![id, key, now_us],
            )?;
            return Ok(());
        };
        let tx = self.conn.transaction()?;
        let encoded = serde_json::to_string(items)?;
        if tx.execute(
            "UPDATE account_connections SET status = 'connected', last_success_us = ?3, measurements = ?4
             WHERE account_id = ?1 AND credential_id = ?2 AND last_attempt_us = ?3",
            params![id, key, now_us, encoded],
        )? == 1
        {
            tx.execute(
                "INSERT INTO account_observations (account_id, provider, scope_id, at_us, measurements)
                 SELECT account_id, provider, scope_id, last_success_us, measurements
                 FROM account_connections WHERE account_id = ?1",
                [id],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn account_observation(
        &self,
        account: &str,
        provider: &str,
        scope: Option<&str>,
        start_us: i64,
        end_us: i64,
    ) -> Result<Option<AccountConnection>, StoreError> {
        let row = self.conn.query_row(
            "SELECT at_us, measurements FROM account_observations
             WHERE account_id = ?1 AND provider = ?2 AND scope_id IS ?3 AND at_us >= ?4 AND at_us < ?5
             ORDER BY at_us DESC, rowid DESC LIMIT 1",
            params![account, provider, scope, start_us, end_us],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
        ).optional()?;
        row.map(|(us, measurements)| {
            Ok(AccountConnection {
                status: ConnectionStatus::Connected,
                last_attempt_us: Some(us),
                last_success_us: Some(us),
                measurements: serde_json::from_str(&measurements)?,
            })
        })
        .transpose()
    }
}
