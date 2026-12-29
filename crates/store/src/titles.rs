use crate::{
    LocalTraceChunkRecord, StoreError, TokonomiStore,
    hub::parse_tool,
    traces::{ChunkRow, row_to_chunk},
};
use diesel::{
    prelude::*,
    sql_types::{BigInt, Bool, Nullable, Text},
};
use std::collections::BTreeMap;
use tokonomi_core::{model::Tool, num::to_i64, trace::TraceTitle};

type Titles = BTreeMap<(String, Tool, String), String>;

#[derive(QueryableByName)]
struct TitleRow {
    #[diesel(sql_type = Text)]
    machine_id: String,
    #[diesel(sql_type = Text)]
    tool: String,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    title: String,
}

pub struct PendingTitle {
    pub chunk: LocalTraceChunkRecord,
    pub revision: i64,
    pub title: Option<String>,
    pub custom: bool,
}
impl std::fmt::Debug for PendingTitle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PendingTitle").finish_non_exhaustive()
    }
}

#[derive(Debug)]
pub enum TitleResult {
    Applied,
    Missing,
    Conflict,
}

// A later explicit change (including a removal) supersedes earlier names in the source.
const CURRENT: &str = "SELECT t.machine_id,t.tool,c.session_id,t.title FROM trace_titles t
    JOIN trace_chunks c USING(machine_id,tool,source_hash,seq)
    WHERE t.title IS NOT NULL AND NOT EXISTS (
        SELECT 1 FROM trace_titles n JOIN trace_chunks b USING(machine_id,tool,source_hash,seq)
        WHERE n.machine_id=t.machine_id AND n.tool=t.tool AND n.source_hash=t.source_hash
        AND b.session_id=c.session_id AND n.seq>t.seq AND (n.revision>0 OR n.title IS NOT NULL))";

impl TokonomiStore {
    pub fn trace_titles(&self) -> Result<Titles, StoreError> {
        let rows = diesel::sql_query(format!(
            "{CURRENT} ORDER BY t.custom,c.captured_at_us,c.seq,t.source_hash"
        ))
        .load::<TitleRow>(&mut *self.conn()?)?;
        let mut titles = Titles::new();
        for r in rows {
            titles.insert((r.machine_id, parse_tool(&r.tool)?, r.session_id), r.title);
        }
        Ok(titles)
    }

    pub fn session_title(
        &self,
        machine: &str,
        tool: Tool,
        session: &str,
    ) -> Result<Option<String>, StoreError> {
        let row = diesel::sql_query(format!(
            "{CURRENT} AND c.machine_id=? AND c.tool=? AND c.session_id=?
             ORDER BY t.custom DESC,c.captured_at_us DESC,c.seq DESC,t.source_hash DESC LIMIT 1"
        ))
        .bind::<Text, _>(machine)
        .bind::<Text, _>(tool.as_str())
        .bind::<Text, _>(session)
        .get_result::<TitleRow>(&mut *self.conn()?)
        .optional()?;
        Ok(row.map(|row| row.title))
    }

    pub fn title_candidates(
        &self,
        tool: Tool,
        source: &str,
        latest: bool,
    ) -> Result<Vec<LocalTraceChunkRecord>, StoreError> {
        // Codex titles live in a mutable sidecar. Claude title events are immutable.
        let sql = if latest {
            "SELECT * FROM trace_chunks WHERE machine_id=? AND tool=? AND source_hash=? ORDER BY seq DESC LIMIT 1"
        } else {
            "SELECT c.* FROM trace_chunks c LEFT JOIN trace_titles t USING(machine_id,tool,source_hash,seq)
             WHERE c.machine_id=? AND c.tool=? AND c.source_hash=? AND t.seq IS NULL ORDER BY c.seq"
        };
        diesel::sql_query(sql)
            .bind::<Text, _>(&self.local_machine_id)
            .bind::<Text, _>(tool.as_str())
            .bind::<Text, _>(source)
            .load::<ChunkRow>(&mut *self.conn()?)?
            .into_iter()
            .map(row_to_chunk)
            .collect()
    }

    pub fn chunk_title(
        &self,
        chunk: &LocalTraceChunkRecord,
    ) -> Result<Option<TraceTitle>, StoreError> {
        let mut conn = self.conn()?;
        read_title(
            &mut conn,
            &chunk.machine_id,
            chunk.tool,
            &chunk.source_hash,
            to_i64(chunk.seq),
        )
    }

    pub fn acknowledge_trace(
        &self,
        chunk: &LocalTraceChunkRecord,
        now: i64,
    ) -> Result<(), StoreError> {
        let seq = to_i64(chunk.seq);
        diesel::sql_query("UPDATE trace_chunks SET synced_at_us=? WHERE machine_id=? AND tool=? AND source_hash=? AND seq=? AND sha256=?")
            .bind::<BigInt, _>(now)
            .bind::<Text, _>(&self.local_machine_id)
            .bind::<Text, _>(chunk.tool.as_str())
            .bind::<Text, _>(&chunk.source_hash)
            .bind::<BigInt, _>(seq)
            .bind::<Text, _>(&chunk.sha256)
                    .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn record_title(
        &self,
        machine: &str,
        tool: Tool,
        source: &str,
        seq: u64,
        title: Option<&TraceTitle>,
    ) -> Result<(), StoreError> {
        self.save_title(machine, tool, source, seq, title, None)
    }

    pub fn record_claude_title(
        &self,
        chunk: &LocalTraceChunkRecord,
        title: Option<&TraceTitle>,
        generated: Option<&str>,
    ) -> Result<(), StoreError> {
        self.save_title(
            &self.local_machine_id,
            chunk.tool,
            &chunk.source_hash,
            chunk.seq,
            title,
            generated,
        )
    }

    pub fn previous_title(
        &self,
        chunk: &LocalTraceChunkRecord,
    ) -> Result<(Option<String>, Option<String>), StoreError> {
        #[derive(QueryableByName)]
        struct Prior {
            #[diesel(sql_type = Nullable<Text>)]
            manual: Option<String>,
            #[diesel(sql_type = Nullable<Text>)]
            generated: Option<String>,
        }
        Ok(diesel::sql_query("SELECT CASE WHEN custom THEN title END AS manual,
            CASE WHEN custom THEN generated ELSE title END AS generated FROM trace_titles
            JOIN trace_chunks USING(machine_id,tool,source_hash,seq)
            WHERE machine_id=? AND tool=? AND source_hash=? AND session_id=? AND seq<? AND revision>0
            ORDER BY seq DESC LIMIT 1")
            .bind::<Text, _>(&self.local_machine_id)
            .bind::<Text, _>(chunk.tool.as_str())
            .bind::<Text, _>(&chunk.source_hash)
            .bind::<Text, _>(&chunk.session_id)
            .bind::<BigInt, _>(to_i64(chunk.seq))
            .get_result::<Prior>(&mut *self.conn()?)
            .optional()?
            .map(|r| (r.manual, r.generated))
            .unwrap_or_default())
    }

    fn save_title(
        &self,
        machine: &str,
        tool: Tool,
        source: &str,
        seq: u64,
        title: Option<&TraceTitle>,
        generated: Option<&str>,
    ) -> Result<(), StoreError> {
        let local = machine == self.local_machine_id;
        diesel::sql_query("INSERT INTO trace_titles (machine_id,tool,source_hash,seq,title,custom,generated,revision,pending)
            SELECT machine_id,tool,source_hash,seq,?5,?6,?7,?8,?8 FROM trace_chunks
            WHERE machine_id=?1 AND tool=?2 AND source_hash=?3 AND seq=?4
            ON CONFLICT DO UPDATE SET title=excluded.title,custom=excluded.custom,generated=excluded.generated,
              revision=revision+?8,pending=?8
            WHERE (?8 OR revision=0) AND (title IS NOT excluded.title OR custom != excluded.custom OR generated IS NOT excluded.generated)")
            .bind::<Text, _>(machine)
            .bind::<Text, _>(tool.as_str())
            .bind::<Text, _>(source)
            .bind::<BigInt, _>(to_i64(seq))
            .bind::<Nullable<Text>, _>(title.map(|t| t.text.as_str()))
            .bind::<Bool, _>(title.is_some_and(|t| t.custom))
            .bind::<Nullable<Text>, _>(generated)
            .bind::<Bool, _>(local)
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn mark_title_scanned(&self, chunk: &LocalTraceChunkRecord) -> Result<(), StoreError> {
        diesel::sql_query("INSERT OR IGNORE INTO trace_titles(machine_id,tool,source_hash,seq,custom)
            SELECT machine_id,tool,source_hash,seq,0 FROM trace_chunks WHERE machine_id=? AND tool=? AND source_hash=? AND seq=? AND sha256=?")
            .bind::<Text, _>(&self.local_machine_id)
            .bind::<Text, _>(chunk.tool.as_str())
            .bind::<Text, _>(&chunk.source_hash)
            .bind::<BigInt, _>(to_i64(chunk.seq))
            .bind::<Text, _>(&chunk.sha256)
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn pending_titles(&self) -> Result<Vec<PendingTitle>, StoreError> {
        #[derive(QueryableByName)]
        struct Row {
            #[diesel(embed)]
            chunk: ChunkRow,
            #[diesel(sql_type = BigInt)]
            revision: i64,
            #[diesel(sql_type = Nullable<Text>)]
            title: Option<String>,
            #[diesel(sql_type = Bool)]
            custom: bool,
        }
        diesel::sql_query("SELECT c.*,t.revision,t.title,t.custom FROM trace_titles t
            JOIN trace_chunks c USING(machine_id,tool,source_hash,seq)
            WHERE t.machine_id=? AND t.pending=1 AND c.synced_at_us IS NOT NULL ORDER BY t.source_hash,t.seq DESC")
            .bind::<Text, _>(&self.local_machine_id)
            .load::<Row>(&mut *self.conn()?)?
            .into_iter()
            .map(|r| Ok(PendingTitle {
                chunk: row_to_chunk(r.chunk)?,
                revision: r.revision,
                title: r.title,
                custom: r.custom,
            }))
            .collect()
    }

    pub fn acknowledge_title(&self, update: &PendingTitle) -> Result<(), StoreError> {
        let c = &update.chunk;
        diesel::sql_query("UPDATE trace_titles SET pending=0 WHERE machine_id=? AND tool=? AND source_hash=? AND seq=? AND revision=?
            AND EXISTS(SELECT 1 FROM trace_chunks c WHERE c.machine_id=trace_titles.machine_id AND c.tool=trace_titles.tool
            AND c.source_hash=trace_titles.source_hash AND c.seq=trace_titles.seq AND c.sha256=?)")
            .bind::<Text, _>(&self.local_machine_id)
            .bind::<Text, _>(c.tool.as_str())
            .bind::<Text, _>(&c.source_hash)
            .bind::<BigInt, _>(to_i64(c.seq))
            .bind::<BigInt, _>(update.revision)
            .bind::<Text, _>(&c.sha256)
            .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn apply_title(
        &self,
        machine: &str,
        update: &tokonomi_core::trace::TitleUpdate,
    ) -> Result<TitleResult, StoreError> {
        use crate::schema::trace_chunks as tc;
        self.conn()?.immediate_transaction(|conn| {
            let key = (
                machine,
                update.tool.as_str(),
                &update.source_hash,
                update.seq,
            );
            let Some((session, sha)) = tc::table
                .find(key)
                .select((tc::session_id, tc::sha256))
                .first::<(String, String)>(conn)
                .optional()?
            else {
                return Ok(TitleResult::Missing);
            };
            if session != update.session_id || sha != update.sha256 {
                return Ok(TitleResult::Conflict);
            }
            #[derive(QueryableByName)]
            struct Saved {
                #[diesel(sql_type = BigInt)]
                revision: i64,
                #[diesel(sql_type = Nullable<Text>)]
                title: Option<String>,
                #[diesel(sql_type = Bool)]
                custom: bool,
            }
            let saved = diesel::sql_query(
                "SELECT revision,title,custom FROM trace_titles
                 WHERE machine_id=? AND tool=? AND source_hash=? AND seq=?",
            )
            .bind::<Text, _>(machine)
            .bind::<Text, _>(update.tool.as_str())
            .bind::<Text, _>(&update.source_hash)
            .bind::<BigInt, _>(update.seq)
            .get_result::<Saved>(conn)
            .optional()?;
            if let Some(saved) = saved
                && saved.revision >= update.revision
            {
                return Ok(
                    if saved.revision == update.revision
                        && saved.title == update.title
                        && saved.custom == update.custom
                    {
                        TitleResult::Applied
                    } else {
                        TitleResult::Conflict
                    },
                );
            }
            diesel::sql_query(
                "INSERT INTO trace_titles(machine_id,tool,source_hash,seq,title,custom,revision)
                 VALUES(?,?,?,?,?,?,?) ON CONFLICT DO UPDATE SET
                 title=excluded.title,custom=excluded.custom,revision=excluded.revision",
            )
            .bind::<Text, _>(machine)
            .bind::<Text, _>(update.tool.as_str())
            .bind::<Text, _>(&update.source_hash)
            .bind::<BigInt, _>(update.seq)
            .bind::<Nullable<Text>, _>(update.title.as_deref())
            .bind::<Bool, _>(update.custom)
            .bind::<BigInt, _>(update.revision)
            .execute(conn)?;
            Ok(TitleResult::Applied)
        })
    }
}

fn read_title(
    conn: &mut SqliteConnection,
    machine: &str,
    tool: Tool,
    source: &str,
    seq: i64,
) -> Result<Option<TraceTitle>, StoreError> {
    #[derive(QueryableByName)]
    struct Row {
        #[diesel(sql_type = Text)]
        title: String,
        #[diesel(sql_type = Bool)]
        custom: bool,
    }
    Ok(diesel::sql_query("SELECT title,custom FROM trace_titles WHERE machine_id=? AND tool=? AND source_hash=? AND seq=? AND title IS NOT NULL")
            .bind::<Text, _>(machine)
            .bind::<Text, _>(tool.as_str())
            .bind::<Text, _>(source)
            .bind::<BigInt, _>(seq)
        .get_result::<Row>(conn).optional()?.map(|r| TraceTitle { text: r.title, custom: r.custom }))
}
