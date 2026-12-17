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

impl TokonomiStore {
    pub fn trace_titles(&self) -> Result<Titles, StoreError> {
        let rows = diesel::sql_query(
            "SELECT t.machine_id,t.tool,c.session_id,t.title FROM trace_titles t
            JOIN trace_chunks c USING(machine_id,tool,source_hash,seq)
            WHERE t.title IS NOT NULL ORDER BY t.custom,c.captured_at_us,c.seq,t.source_hash",
        )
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
        let row = diesel::sql_query(
            "SELECT t.machine_id,t.tool,c.session_id,t.title FROM trace_chunks c
             JOIN trace_titles t USING(machine_id,tool,source_hash,seq)
             WHERE c.machine_id=? AND c.tool=? AND c.session_id=? AND t.title IS NOT NULL
             ORDER BY t.custom DESC,c.captured_at_us DESC,c.seq DESC,t.source_hash DESC LIMIT 1",
        )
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
             WHERE c.machine_id=? AND c.tool=? AND c.source_hash=? AND t.seq IS NULL"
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

    // A rename during upload must leave the new title queued.
    pub fn acknowledge_trace(
        &self,
        chunk: &LocalTraceChunkRecord,
        sent: Option<&TraceTitle>,
        now: i64,
    ) -> Result<(), StoreError> {
        let seq = to_i64(chunk.seq);
        self.conn()?.immediate_transaction(|conn| {
            if read_title(conn, &self.local_machine_id, chunk.tool, &chunk.source_hash, seq)?.as_ref() == sent {
                diesel::sql_query("UPDATE trace_chunks SET synced_at_us=? WHERE machine_id=? AND tool=? AND source_hash=? AND seq=? AND sha256=?")
                    .bind::<BigInt, _>(now)
                    .bind::<Text, _>(&self.local_machine_id)
                    .bind::<Text, _>(chunk.tool.as_str())
                    .bind::<Text, _>(&chunk.source_hash)
                    .bind::<BigInt, _>(seq)
                    .bind::<Text, _>(&chunk.sha256)
                    .execute(conn)?;
            }
            Ok(())
        })
    }

    pub fn record_title(
        &self,
        machine: &str,
        tool: Tool,
        source: &str,
        seq: u64,
        title: Option<&TraceTitle>,
    ) -> Result<(), StoreError> {
        let seq = to_i64(seq);
        self.conn()?.immediate_transaction(|conn| {
            let changed = diesel::sql_query("INSERT INTO trace_titles (machine_id,tool,source_hash,seq,title,custom)
                SELECT machine_id,tool,source_hash,seq,?5,?6 FROM trace_chunks
                WHERE machine_id=?1 AND tool=?2 AND source_hash=?3 AND seq=?4
                ON CONFLICT DO UPDATE SET title=excluded.title,custom=excluded.custom
                WHERE excluded.title IS NOT NULL AND (title IS NOT excluded.title OR custom != excluded.custom)")
                .bind::<Text, _>(machine)
                .bind::<Text, _>(tool.as_str())
                .bind::<Text, _>(source)
                .bind::<BigInt, _>(seq)
                .bind::<Nullable<Text>, _>(title.map(|t| t.text.as_str()))
                .bind::<Bool, _>(title.is_some_and(|t| t.custom))
                .execute(conn)?;
            if changed > 0 && title.is_some() && machine == self.local_machine_id {
                diesel::sql_query("UPDATE trace_chunks SET synced_at_us=NULL WHERE machine_id=? AND tool=? AND source_hash=? AND seq=?")
                    .bind::<Text, _>(machine)
                    .bind::<Text, _>(tool.as_str())
                    .bind::<Text, _>(source)
                    .bind::<BigInt, _>(seq)
                    .execute(conn)?;
            }
            Ok(())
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
