use std::cell::RefCell;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use diesel::connection::SimpleConnection;
use diesel::dsl::count_star;
use diesel::migration::{Migration, MigrationSource};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Bool, Nullable, Text};
use diesel::sqlite::{Sqlite, SqliteConnection};
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent, merge_events};

use crate::error::StoreError;
use crate::schema::{source_cursors, trace_cursors, usage_events};
use tokonomi_core::trace::compute_source_hash;

const BUSY_TIMEOUT_MS: u64 = 5_000;

const MIGRATIONS: EmbeddedMigrations = embed_migrations!("migrations");

#[diesel::declare_sql_function]
extern "SQL" {
    // Typed SUM over BIGINT: Diesel's built-in `sum` yields NUMERIC, which SQLite would load as a float.
    #[aggregate]
    #[sql_name = "SUM"]
    fn sum_i64(expr: BigInt) -> Nullable<BigInt>;
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct SourceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub checkpoint_json: Option<String>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct TraceCursor {
    pub source_path: String,
    pub file_id: Option<String>,
    pub byte_offset: u64,
    pub last_row_idx: Option<i64>,
    pub last_meta_idx: Option<i64>,
    pub next_seq: u64,
    pub source_hash: String,
}

#[derive(Copy, Clone, Debug, Default, Eq, PartialEq)]
pub enum SubagentFilter {
    #[default]
    All,
    OnlySubagents,
    ExcludeSubagents,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct QueryFilter {
    pub since: Option<Timestamp>,
    pub until: Option<Timestamp>,
    pub tool: Option<Tool>,
    pub model: Option<String>,
    pub subagents: SubagentFilter,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct GroupedUsage {
    pub tool: Tool,
    pub model: String,
    pub is_subagent: bool,
    pub tokens: TokenCounts,
    pub event_count: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct DailyUsage {
    pub day_utc: String,
    pub tool: Tool,
    pub model: String,
    pub is_subagent: bool,
    pub tokens: TokenCounts,
    pub event_count: u64,
}

#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub struct UpsertOutcome {
    pub inserted: bool,
    pub tokens_increased: bool,
}

pub struct LocalStore {
    // Diesel queries need `&mut` connections; RefCell keeps the existing `&self` read API.
    conn: RefCell<SqliteConnection>,
}

impl fmt::Debug for LocalStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LocalStore").finish_non_exhaustive()
    }
}

#[derive(Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = usage_events, primary_key(event_id), treat_none_as_null = true)]
#[diesel(check_for_backend(Sqlite))]
struct EventRow {
    event_id: String,
    tool: String,
    model: String,
    session_id: String,
    is_subagent: bool,
    subagent_id: Option<String>,
    timestamp_us: i64,
    day_utc: String,
    input_tokens: i64,
    output_tokens: i64,
    thinking_tokens: i64,
    cache_read_tokens: i64,
    cache_write_5m_tokens: i64,
    cache_write_1h_tokens: i64,
    project: Option<String>,
    parent_session_id: Option<String>,
}

#[derive(Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = trace_cursors, primary_key(source_path), treat_none_as_null = true)]
#[diesel(check_for_backend(Sqlite))]
struct TraceCursorRow {
    source_path: String,
    file_id: Option<String>,
    byte_offset: i64,
    last_row_idx: Option<i64>,
    last_meta_idx: Option<i64>,
    next_seq: i64,
    source_hash: String,
}

#[derive(Queryable, Selectable, Insertable, AsChangeset)]
#[diesel(table_name = source_cursors, primary_key(source_path), treat_none_as_null = true)]
#[diesel(check_for_backend(Sqlite))]
struct CursorRow {
    source_path: String,
    file_id: Option<String>,
    byte_offset: i64,
    last_row_idx: Option<i64>,
    checkpoint_json: Option<String>,
}

#[derive(QueryableByName)]
struct PragmaText {
    #[diesel(sql_type = Text)]
    value: String,
}

#[derive(QueryableByName)]
struct PragmaInt {
    #[diesel(sql_type = BigInt)]
    value: i64,
}

type GroupedRow = (
    String,
    String,
    bool,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    i64,
);

type DailyRow = (
    String,
    String,
    String,
    bool,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    Option<i64>,
    i64,
);

type Predicate = Box<dyn BoxableExpression<usage_events::table, Sqlite, SqlType = Bool>>;

fn u64_to_i64(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

fn i64_to_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn sum_to_u64(value: Option<i64>) -> u64 {
    value.map_or(0, i64_to_u64)
}

fn parse_tool(raw: &str) -> Result<Tool, StoreError> {
    Tool::from_str(raw).map_err(|err| StoreError::Other(format!("unknown tool `{raw}`: {err}")))
}

fn event_to_row(event: &UsageEvent) -> EventRow {
    EventRow {
        event_id: event.event_id.clone(),
        tool: event.tool.as_str().to_owned(),
        model: event.model.clone(),
        session_id: event.session_id.clone(),
        is_subagent: event.is_subagent,
        subagent_id: event.subagent_id.clone(),
        timestamp_us: event.timestamp.as_microsecond(),
        day_utc: event.timestamp.strftime("%Y-%m-%d").to_string(),
        input_tokens: u64_to_i64(event.tokens.input_tokens),
        output_tokens: u64_to_i64(event.tokens.output_tokens),
        thinking_tokens: u64_to_i64(event.tokens.thinking_tokens),
        cache_read_tokens: u64_to_i64(event.tokens.cache_read_tokens),
        cache_write_5m_tokens: u64_to_i64(event.tokens.cache_write_5m_tokens),
        cache_write_1h_tokens: u64_to_i64(event.tokens.cache_write_1h_tokens),
        project: event.project.clone(),
        parent_session_id: event.parent_session_id.clone(),
    }
}

fn row_to_event(row: EventRow) -> Result<UsageEvent, StoreError> {
    Ok(UsageEvent {
        tool: parse_tool(&row.tool)?,
        event_id: row.event_id,
        model: row.model,
        session_id: row.session_id,
        is_subagent: row.is_subagent,
        subagent_id: row.subagent_id,
        timestamp: Timestamp::from_microsecond(row.timestamp_us).unwrap_or(Timestamp::UNIX_EPOCH),
        tokens: TokenCounts {
            input_tokens: i64_to_u64(row.input_tokens),
            output_tokens: i64_to_u64(row.output_tokens),
            thinking_tokens: i64_to_u64(row.thinking_tokens),
            cache_read_tokens: i64_to_u64(row.cache_read_tokens),
            cache_write_5m_tokens: i64_to_u64(row.cache_write_5m_tokens),
            cache_write_1h_tokens: i64_to_u64(row.cache_write_1h_tokens),
        },
        project: row.project,
        parent_session_id: row.parent_session_id,
    })
}

fn filter_predicate(filter: &QueryFilter) -> Predicate {
    use usage_events::dsl as ue;

    let mut predicate: Predicate = Box::new(true.into_sql::<Bool>());
    if let Some(since) = filter.since {
        predicate = Box::new(predicate.and(ue::timestamp_us.ge(since.as_microsecond())));
    }
    if let Some(until) = filter.until {
        predicate = Box::new(predicate.and(ue::timestamp_us.le(until.as_microsecond())));
    }
    if let Some(tool) = filter.tool {
        predicate = Box::new(predicate.and(ue::tool.eq(tool.as_str())));
    }
    if let Some(ref model) = filter.model {
        predicate = Box::new(predicate.and(ue::model.eq(model.clone())));
    }
    match filter.subagents {
        SubagentFilter::All => {}
        SubagentFilter::OnlySubagents => {
            predicate = Box::new(predicate.and(ue::is_subagent.eq(true)))
        }
        SubagentFilter::ExcludeSubagents => {
            predicate = Box::new(predicate.and(ue::is_subagent.eq(false)));
        }
    }
    predicate
}

fn migration_error(err: impl fmt::Display) -> StoreError {
    StoreError::Migration(err.to_string())
}

/// Applies pending migrations under the write lock, so concurrent opens migrate exactly once
/// and a failure rolls back every migration from this run.
fn migrate(conn: &mut SqliteConnection) -> Result<(), StoreError> {
    conn.immediate_transaction(|conn| {
        let known: Vec<String> = MigrationSource::<Sqlite>::migrations(&MIGRATIONS)
            .map_err(migration_error)?
            .iter()
            .map(|m| m.name().version().to_string())
            .collect();
        let applied = conn.applied_migrations().map_err(migration_error)?;
        if let Some(unknown) = applied.iter().find(|v| !known.contains(&v.to_string())) {
            if unknown.to_string() == crate::unified::UNIFIED_SCHEMA_VERSION {
                return Err(StoreError::Other(
                    "database is a unified Tokonomi Store; open it with TokonomiStore".to_owned(),
                ));
            }
            return Err(StoreError::NewerSchema(unknown.to_string()));
        }
        conn.run_pending_migrations(MIGRATIONS)
            .map_err(migration_error)?;
        Ok(())
    })
}

impl LocalStore {
    fn init_connection(mut conn: SqliteConnection, enable_wal: bool) -> Result<Self, StoreError> {
        conn.batch_execute(&format!("PRAGMA busy_timeout = {BUSY_TIMEOUT_MS};"))?;
        if enable_wal {
            conn.batch_execute("PRAGMA journal_mode = WAL;")?;
        }
        conn.batch_execute("PRAGMA synchronous = NORMAL;")?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: RefCell::new(conn),
        })
    }

    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let url = path.to_str().ok_or_else(|| {
            StoreError::Other(format!(
                "database path is not valid UTF-8: {}",
                path.display()
            ))
        })?;
        let conn = SqliteConnection::establish(url)?;
        Self::init_connection(conn, true)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = SqliteConnection::establish(":memory:")?;
        Self::init_connection(conn, false)
    }

    fn pragma_text(&self, sql: &str) -> Result<String, StoreError> {
        let row: PragmaText = diesel::sql_query(sql).get_result(&mut *self.conn.borrow_mut())?;
        Ok(row.value)
    }

    fn pragma_int(&self, sql: &str) -> Result<i64, StoreError> {
        let row: PragmaInt = diesel::sql_query(sql).get_result(&mut *self.conn.borrow_mut())?;
        Ok(row.value)
    }

    pub fn journal_mode(&self) -> Result<String, StoreError> {
        self.pragma_text("SELECT journal_mode AS value FROM pragma_journal_mode()")
    }

    pub fn busy_timeout_ms(&self) -> Result<i64, StoreError> {
        self.pragma_int("SELECT timeout AS value FROM pragma_busy_timeout()")
    }

    pub fn synchronous_mode(&self) -> Result<i64, StoreError> {
        self.pragma_int("SELECT synchronous AS value FROM pragma_synchronous()")
    }

    fn upsert_event_in_tx(
        conn: &mut SqliteConnection,
        event: &UsageEvent,
    ) -> Result<UpsertOutcome, StoreError> {
        use usage_events::dsl as ue;

        let existing = ue::usage_events
            .find(&event.event_id)
            .select(EventRow::as_select())
            .first(conn)
            .optional()?;

        let Some(existing) = existing else {
            diesel::insert_into(ue::usage_events)
                .values(&event_to_row(event))
                .execute(conn)?;
            return Ok(UpsertOutcome {
                inserted: true,
                tokens_increased: true,
            });
        };

        let prev = row_to_event(existing)?;
        let merged = merge_events(&prev, event);
        let tokens_increased = merged.tokens != prev.tokens;
        let row = event_to_row(&merged);
        let target = ue::usage_events.find(&merged.event_id);
        if tokens_increased {
            diesel::update(target)
                .set((&row, ue::synced_at.eq(None::<i64>)))
                .execute(conn)?;
        } else {
            diesel::update(target).set(&row).execute(conn)?;
        }
        Ok(UpsertOutcome {
            inserted: false,
            tokens_increased,
        })
    }

    pub fn upsert_event(&mut self, event: &UsageEvent) -> Result<UpsertOutcome, StoreError> {
        self.conn
            .get_mut()
            .immediate_transaction(|conn| Self::upsert_event_in_tx(conn, event))
    }

    pub fn commit_scan_batch(
        &mut self,
        events: &[UsageEvent],
        cursor: &SourceCursor,
    ) -> Result<(), StoreError> {
        let row = CursorRow {
            source_path: cursor.source_path.clone(),
            file_id: cursor.file_id.clone(),
            byte_offset: u64_to_i64(cursor.byte_offset),
            last_row_idx: cursor.last_row_idx,
            checkpoint_json: cursor.checkpoint_json.clone(),
        };
        self.conn.get_mut().immediate_transaction(|conn| {
            for event in events {
                Self::upsert_event_in_tx(conn, event)?;
            }
            diesel::insert_into(source_cursors::table)
                .values(&row)
                .on_conflict(source_cursors::source_path)
                .do_update()
                .set(&row)
                .execute(conn)?;
            Ok(())
        })
    }

    pub fn get_cursor(&self, source_path: &str) -> Result<Option<SourceCursor>, StoreError> {
        let row = source_cursors::table
            .find(source_path)
            .select(CursorRow::as_select())
            .first(&mut *self.conn.borrow_mut())
            .optional()?;
        Ok(row.map(|r| SourceCursor {
            source_path: r.source_path,
            file_id: r.file_id,
            byte_offset: i64_to_u64(r.byte_offset),
            last_row_idx: r.last_row_idx,
            checkpoint_json: r.checkpoint_json,
        }))
    }

    pub fn fetch_unsent_batch(&self, limit: usize) -> Result<Vec<UsageEvent>, StoreError> {
        use usage_events::dsl as ue;

        let rows = ue::usage_events
            .filter(ue::synced_at.is_null())
            .order((ue::timestamp_us.asc(), ue::event_id.asc()))
            .limit(i64::try_from(limit).unwrap_or(i64::MAX))
            .select(EventRow::as_select())
            .load(&mut *self.conn.borrow_mut())?;
        rows.into_iter().map(row_to_event).collect()
    }

    pub fn fetch_unsent_batch_for_tools(
        &self,
        limit: usize,
        tools: &[Tool],
    ) -> Result<Vec<UsageEvent>, StoreError> {
        use usage_events::dsl as ue;

        let rows = ue::usage_events
            .filter(ue::synced_at.is_null())
            .filter(ue::tool.eq_any(tools.iter().map(Tool::as_str)))
            .order((ue::timestamp_us.asc(), ue::event_id.asc()))
            .limit(i64::try_from(limit).unwrap_or(i64::MAX))
            .select(EventRow::as_select())
            .load(&mut *self.conn.borrow_mut())?;
        rows.into_iter().map(row_to_event).collect()
    }

    pub fn mark_synced(
        &mut self,
        event_ids: &[String],
        synced_at: Timestamp,
    ) -> Result<usize, StoreError> {
        use usage_events::dsl as ue;

        if event_ids.is_empty() {
            return Ok(0);
        }
        let synced_secs = synced_at.as_second();
        self.conn.get_mut().immediate_transaction(|conn| {
            let mut total = 0usize;
            for id in event_ids {
                total += diesel::update(ue::usage_events.find(id))
                    .set(ue::synced_at.eq(synced_secs))
                    .execute(conn)?;
            }
            Ok(total)
        })
    }

    pub fn query_grouped(&self, filter: &QueryFilter) -> Result<Vec<GroupedUsage>, StoreError> {
        use usage_events::dsl as ue;

        let rows: Vec<GroupedRow> = ue::usage_events
            .filter(filter_predicate(filter))
            .group_by((ue::tool, ue::model, ue::is_subagent))
            .select((
                ue::tool,
                ue::model,
                ue::is_subagent,
                sum_i64(ue::input_tokens),
                sum_i64(ue::output_tokens),
                sum_i64(ue::thinking_tokens),
                sum_i64(ue::cache_read_tokens),
                sum_i64(ue::cache_write_5m_tokens),
                sum_i64(ue::cache_write_1h_tokens),
                count_star(),
            ))
            .order((ue::tool.asc(), ue::model.asc(), ue::is_subagent.asc()))
            .load(&mut *self.conn.borrow_mut())?;
        rows.into_iter()
            .map(|(tool, model, is_subagent, i, o, t, cr, c5, c1, n)| {
                Ok(GroupedUsage {
                    tool: parse_tool(&tool)?,
                    model,
                    is_subagent,
                    tokens: TokenCounts {
                        input_tokens: sum_to_u64(i),
                        output_tokens: sum_to_u64(o),
                        thinking_tokens: sum_to_u64(t),
                        cache_read_tokens: sum_to_u64(cr),
                        cache_write_5m_tokens: sum_to_u64(c5),
                        cache_write_1h_tokens: sum_to_u64(c1),
                    },
                    event_count: i64_to_u64(n),
                })
            })
            .collect()
    }

    pub fn query_daily(&self, filter: &QueryFilter) -> Result<Vec<DailyUsage>, StoreError> {
        use usage_events::dsl as ue;

        let rows: Vec<DailyRow> = ue::usage_events
            .filter(filter_predicate(filter))
            .group_by((ue::day_utc, ue::tool, ue::model, ue::is_subagent))
            .select((
                ue::day_utc,
                ue::tool,
                ue::model,
                ue::is_subagent,
                sum_i64(ue::input_tokens),
                sum_i64(ue::output_tokens),
                sum_i64(ue::thinking_tokens),
                sum_i64(ue::cache_read_tokens),
                sum_i64(ue::cache_write_5m_tokens),
                sum_i64(ue::cache_write_1h_tokens),
                count_star(),
            ))
            .order((
                ue::day_utc.asc(),
                ue::tool.asc(),
                ue::model.asc(),
                ue::is_subagent.asc(),
            ))
            .load(&mut *self.conn.borrow_mut())?;
        rows.into_iter()
            .map(
                |(day_utc, tool, model, is_subagent, i, o, t, cr, c5, c1, n)| {
                    Ok(DailyUsage {
                        day_utc,
                        tool: parse_tool(&tool)?,
                        model,
                        is_subagent,
                        tokens: TokenCounts {
                            input_tokens: sum_to_u64(i),
                            output_tokens: sum_to_u64(o),
                            thinking_tokens: sum_to_u64(t),
                            cache_read_tokens: sum_to_u64(cr),
                            cache_write_5m_tokens: sum_to_u64(c5),
                            cache_write_1h_tokens: sum_to_u64(c1),
                        },
                        event_count: i64_to_u64(n),
                    })
                },
            )
            .collect()
    }

    pub fn query_events(&self, filter: &QueryFilter) -> Result<Vec<UsageEvent>, StoreError> {
        use usage_events::dsl as ue;

        let rows = ue::usage_events
            .filter(filter_predicate(filter))
            .order((ue::timestamp_us.asc(), ue::event_id.asc()))
            .select(EventRow::as_select())
            .load(&mut *self.conn.borrow_mut())?;
        rows.into_iter().map(row_to_event).collect()
    }

    pub fn count_events(&self) -> Result<u64, StoreError> {
        let count: i64 = usage_events::table
            .count()
            .get_result(&mut *self.conn.borrow_mut())?;
        Ok(i64_to_u64(count))
    }

    pub fn reset_sync_state(&mut self) -> Result<u64, StoreError> {
        let reset = diesel::update(usage_events::table)
            .set(usage_events::synced_at.eq(None::<i64>))
            .execute(self.conn.get_mut())?;
        Ok(u64::try_from(reset).unwrap_or(u64::MAX))
    }

    pub fn get_trace_cursor(&self, source_path: &str) -> Result<Option<TraceCursor>, StoreError> {
        let row = trace_cursors::table
            .find(source_path)
            .select(TraceCursorRow::as_select())
            .first(&mut *self.conn.borrow_mut())
            .optional()?;
        Ok(row.map(|r| TraceCursor {
            source_path: r.source_path,
            file_id: r.file_id,
            byte_offset: i64_to_u64(r.byte_offset),
            last_row_idx: r.last_row_idx,
            last_meta_idx: r.last_meta_idx,
            next_seq: i64_to_u64(r.next_seq),
            source_hash: r.source_hash,
        }))
    }

    pub fn put_trace_cursor(&mut self, cursor: &TraceCursor) -> Result<(), StoreError> {
        let row = TraceCursorRow {
            source_path: cursor.source_path.clone(),
            file_id: cursor.file_id.clone(),
            byte_offset: u64_to_i64(cursor.byte_offset),
            last_row_idx: cursor.last_row_idx,
            last_meta_idx: cursor.last_meta_idx,
            next_seq: u64_to_i64(cursor.next_seq),
            source_hash: cursor.source_hash.clone(),
        };
        diesel::insert_into(trace_cursors::table)
            .values(&row)
            .on_conflict(trace_cursors::source_path)
            .do_update()
            .set(&row)
            .execute(self.conn.get_mut())?;
        Ok(())
    }

    pub fn table_columns(&self, table: &str) -> Result<Vec<String>, StoreError> {
        let rows: Vec<PragmaText> =
            diesel::sql_query("SELECT name AS value FROM pragma_table_info(?)")
                .bind::<Text, _>(table)
                .load(&mut *self.conn.borrow_mut())?;
        Ok(rows.into_iter().map(|r| r.value).collect())
    }
}

pub fn effective_trace_cursor(
    tool: Tool,
    source_path: &str,
    saved: Option<&TraceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
    now_us: i64,
) -> TraceCursor {
    if let Some(prev) = saved {
        let replaced = prev.file_id.as_deref() != current_file_id;
        if !replaced && current_size >= prev.byte_offset {
            return prev.clone();
        }
    }
    TraceCursor {
        source_path: source_path.to_owned(),
        file_id: current_file_id.map(str::to_owned),
        byte_offset: 0,
        last_row_idx: None,
        last_meta_idx: None,
        next_seq: 0,
        source_hash: compute_source_hash(tool, source_path, current_file_id, now_us),
    }
}

pub fn effective_jsonl_cursor(
    source_path: &str,
    saved: Option<&SourceCursor>,
    current_file_id: Option<&str>,
    current_size: u64,
) -> SourceCursor {
    let Some(prev) = saved else {
        return SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        };
    };

    let file_id_changed = match (prev.file_id.as_deref(), current_file_id) {
        (Some(old), Some(cur)) => old != cur,
        _ => false,
    };
    let shrunk = current_size < prev.byte_offset;

    if file_id_changed || shrunk {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id.map(str::to_owned),
            byte_offset: 0,
            last_row_idx: None,
            checkpoint_json: None,
        }
    } else {
        SourceCursor {
            source_path: source_path.to_owned(),
            file_id: current_file_id
                .map(str::to_owned)
                .or_else(|| prev.file_id.clone()),
            byte_offset: prev.byte_offset,
            last_row_idx: prev.last_row_idx,
            checkpoint_json: prev.checkpoint_json.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn synchronous_mode_reads_live_pragma() -> Result<(), StoreError> {
        let store = LocalStore::open_in_memory()?;
        store
            .conn
            .borrow_mut()
            .batch_execute("PRAGMA synchronous = FULL;")?;
        assert_eq!(store.synchronous_mode()?, 2);
        Ok(())
    }

    #[test]
    fn unsent_batch_for_tools_filters_by_tool() -> Result<(), StoreError> {
        let mut store = LocalStore::open_in_memory()?;
        for (id, tool) in [("a", Tool::ClaudeCode), ("b", Tool::Codex)] {
            store.upsert_event(&UsageEvent {
                event_id: id.to_owned(),
                tool,
                model: "m".to_owned(),
                session_id: "s".to_owned(),
                is_subagent: false,
                subagent_id: None,
                timestamp: Timestamp::UNIX_EPOCH,
                tokens: TokenCounts {
                    input_tokens: 1,
                    ..TokenCounts::default()
                },
                project: None,
                parent_session_id: None,
            })?;
        }
        let codex = store.fetch_unsent_batch_for_tools(10, &[Tool::Codex])?;
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].event_id, "b");
        assert!(store.fetch_unsent_batch_for_tools(10, &[])?.is_empty());
        Ok(())
    }

    #[test]
    fn debug_hides_connection() -> Result<(), StoreError> {
        let store = LocalStore::open_in_memory()?;
        assert_eq!(format!("{store:?}"), "LocalStore { .. }");
        Ok(())
    }
}
