use std::fmt;

use diesel::prelude::*;

use super::HubStore;
use crate::StoreError;
use crate::schema::query_tokens;

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum QueryTokenScope {
    Analytics,
    AnalyticsTraces,
}

impl QueryTokenScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Analytics => "analytics",
            Self::AnalyticsTraces => "analytics+traces",
        }
    }

    pub fn parse(raw: &str) -> Result<Self, StoreError> {
        match raw {
            "analytics" => Ok(Self::Analytics),
            "analytics+traces" => Ok(Self::AnalyticsTraces),
            other => Err(StoreError::Database(format!(
                "invalid query token scope `{other}`"
            ))),
        }
    }

    pub fn allows_traces(self) -> bool {
        matches!(self, Self::AnalyticsTraces)
    }
}

#[derive(Clone, Eq, PartialEq)]
pub struct QueryTokenRecord {
    pub token_id: String,
    pub label: String,
    pub scope: QueryTokenScope,
    pub token_hash: Vec<u8>,
    pub created_at_us: i64,
    pub last_used_at_us: Option<i64>,
    pub revoked_at_us: Option<i64>,
}

impl fmt::Debug for QueryTokenRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryTokenRecord")
            .field("token_id", &self.token_id)
            .field("label", &self.label)
            .field("scope", &self.scope)
            .field("revoked_at_us", &self.revoked_at_us)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QueryTokenInfo {
    pub token_id: String,
    pub label: String,
    pub scope: QueryTokenScope,
    pub created_at_us: i64,
    pub last_used_at_us: Option<i64>,
    pub revoked_at_us: Option<i64>,
}

#[derive(Queryable, Selectable)]
#[diesel(table_name = query_tokens)]
struct QueryTokenRow {
    token_id: String,
    label: String,
    scope: String,
    token_hash: Vec<u8>,
    created_at_us: i64,
    last_used_at_us: Option<i64>,
    revoked_at_us: Option<i64>,
}

impl TryFrom<QueryTokenRow> for QueryTokenRecord {
    type Error = StoreError;

    fn try_from(row: QueryTokenRow) -> Result<Self, Self::Error> {
        Ok(Self {
            token_id: row.token_id,
            label: row.label,
            scope: QueryTokenScope::parse(&row.scope)?,
            token_hash: row.token_hash,
            created_at_us: row.created_at_us,
            last_used_at_us: row.last_used_at_us,
            revoked_at_us: row.revoked_at_us,
        })
    }
}

impl From<QueryTokenRecord> for QueryTokenInfo {
    fn from(rec: QueryTokenRecord) -> Self {
        Self {
            token_id: rec.token_id,
            label: rec.label,
            scope: rec.scope,
            created_at_us: rec.created_at_us,
            last_used_at_us: rec.last_used_at_us,
            revoked_at_us: rec.revoked_at_us,
        }
    }
}

impl HubStore {
    pub fn create_query_token(
        &self,
        token_id: &str,
        label: &str,
        scope: QueryTokenScope,
        token_hash: &[u8],
        now_us: i64,
    ) -> Result<(), StoreError> {
        diesel::insert_into(query_tokens::table)
            .values((
                query_tokens::token_id.eq(token_id),
                query_tokens::label.eq(label),
                query_tokens::scope.eq(scope.as_str()),
                query_tokens::token_hash.eq(token_hash),
                query_tokens::created_at_us.eq(now_us),
            ))
            .execute(&mut *self.connection()?)?;
        Ok(())
    }

    pub fn lookup_query_token(
        &self,
        token_hash: &[u8],
    ) -> Result<Option<QueryTokenRecord>, StoreError> {
        let row = query_tokens::table
            .filter(query_tokens::token_hash.eq(token_hash))
            .select(QueryTokenRow::as_select())
            .first::<QueryTokenRow>(&mut *self.connection()?)
            .optional()?;
        row.map(QueryTokenRecord::try_from).transpose()
    }

    pub fn touch_query_token(&self, token_id: &str, now_us: i64) -> Result<(), StoreError> {
        diesel::update(query_tokens::table.find(token_id))
            .set(query_tokens::last_used_at_us.eq(Some(now_us)))
            .execute(&mut *self.connection()?)?;
        Ok(())
    }

    pub fn list_query_tokens(&self) -> Result<Vec<QueryTokenInfo>, StoreError> {
        let rows = query_tokens::table
            .order((
                query_tokens::created_at_us.asc(),
                query_tokens::token_id.asc(),
            ))
            .select(QueryTokenRow::as_select())
            .load::<QueryTokenRow>(&mut *self.connection()?)?;
        rows.into_iter()
            .map(|r| QueryTokenRecord::try_from(r).map(QueryTokenInfo::from))
            .collect()
    }

    pub fn revoke_query_token(&self, token_id: &str, now_us: i64) -> Result<bool, StoreError> {
        self.connection()?.immediate_transaction(|db| {
            let existing = query_tokens::table
                .find(token_id)
                .select(query_tokens::revoked_at_us)
                .first::<Option<i64>>(db)
                .optional()?;
            let Some(revoked) = existing else {
                return Ok(false);
            };
            if revoked.is_none() {
                diesel::update(query_tokens::table.find(token_id))
                    .set(query_tokens::revoked_at_us.eq(Some(now_us)))
                    .execute(db)?;
            }
            Ok(true)
        })
    }
}
