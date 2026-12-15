use diesel::prelude::*;
use diesel::sql_types::{BigInt, Nullable, Text};
use std::collections::BTreeSet;
use tokonomi_core::model::Tool;

use super::{HubStore, parse_tool, to_u64};
use crate::hub::{HubStoreError, SEARCH_LIMIT_CAP, SearchFilter, TraceHit};

const SEARCH_SQL: &str = "
SELECT trace_fts.machine_id AS machine_id, trace_fts.tool AS tool, trace_fts.session_id AS session_id,
    trace_fts.source_hash AS source_hash, trace_fts.seq AS seq, trace_fts.kind AS kind, trace_fts.timestamp_us AS timestamp_us,
    trace_fts.doc_ordinal AS doc_ordinal,
    snippet(trace_fts, 0, '', '', '...', 32) AS snippet
FROM trace_fts
LEFT JOIN sessions s
    ON s.machine_id = trace_fts.machine_id AND s.tool = trace_fts.tool AND s.session_id = trace_fts.session_id
WHERE trace_fts MATCH ?1
    AND (?2 IS NULL OR trace_fts.machine_id = ?2)
    AND (?3 IS NULL OR trace_fts.tool = ?3)
    AND (?4 IS NULL OR s.project = ?4)
    AND (?5 IS NULL OR trace_fts.session_id = ?5)
    -- Undated turns (e.g. Antigravity steps) inherit their filtered session's scope.
    AND ((?8 IS NOT NULL AND trace_fts.timestamp_us IS NULL) OR (
        (?6 IS NULL OR trace_fts.timestamp_us >= ?6)
        AND (?7 IS NULL OR trace_fts.timestamp_us < ?7)
    ))
    AND (?8 IS NULL OR (trace_fts.machine_id, trace_fts.tool, trace_fts.session_id) IN (
        SELECT json_extract(value, '$[0]'), json_extract(value, '$[1]'), json_extract(value, '$[2]')
        FROM json_each(?8)
    ))
ORDER BY bm25(trace_fts), trace_fts.machine_id, trace_fts.tool, trace_fts.source_hash, trace_fts.seq, trace_fts.doc_ordinal
LIMIT ?9";

#[derive(QueryableByName)]
struct HitRow {
    #[diesel(sql_type = BigInt)]
    doc_ordinal: i64,
    #[diesel(sql_type = Text)]
    machine_id: String,
    #[diesel(sql_type = Text)]
    tool: String,
    #[diesel(sql_type = Text)]
    session_id: String,
    #[diesel(sql_type = Text)]
    source_hash: String,
    #[diesel(sql_type = BigInt)]
    seq: i64,
    #[diesel(sql_type = Text)]
    kind: String,
    #[diesel(sql_type = Nullable<BigInt>)]
    timestamp_us: Option<i64>,
    #[diesel(sql_type = Text)]
    snippet: String,
}

fn fts_query(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split(|c: char| c.is_whitespace() || c == '\0')
        .filter(|t| t.chars().any(char::is_alphanumeric))
        .map(|t| {
            // A trailing delimiter (including a user-typed '*') ends the word.
            let suffix = if t.ends_with(char::is_alphanumeric) {
                "*"
            } else {
                ""
            };
            format!("\"{}\"{suffix}", t.replace('"', "\"\""))
        })
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

impl HubStore {
    pub fn search_traces(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
    ) -> Result<Vec<TraceHit>, HubStoreError> {
        self.search_hits(query, filter, limit, None)
    }

    pub(super) fn search_hits(
        &self,
        query: &str,
        filter: &SearchFilter,
        limit: usize,
        scope: Option<&BTreeSet<(String, Tool, String)>>,
    ) -> Result<Vec<TraceHit>, HubStoreError> {
        let Some(fts) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let limit = i64::try_from(limit.min(SEARCH_LIMIT_CAP)).unwrap_or(0);
        let rows: Vec<HitRow> = diesel::sql_query(SEARCH_SQL)
            .bind::<Text, _>(fts)
            .bind::<Nullable<Text>, _>(filter.machine_id.as_deref())
            .bind::<Nullable<Text>, _>(filter.tool.as_ref().map(|t| t.as_str()))
            .bind::<Nullable<Text>, _>(filter.project.as_deref())
            .bind::<Nullable<Text>, _>(filter.session_id.as_deref())
            .bind::<Nullable<BigInt>, _>(filter.since_us)
            .bind::<Nullable<BigInt>, _>(filter.until_us)
            .bind::<Nullable<Text>, _>(scope.map(serde_json::to_string).transpose()?)
            .bind::<BigInt, _>(limit)
            .load(&mut *self.conn()?)?;
        rows.into_iter()
            .map(|r| {
                Ok(TraceHit {
                    doc_ordinal: usize::try_from(r.doc_ordinal)
                        .map_err(|e| HubStoreError::Database(e.to_string()))?,
                    tool: parse_tool(&r.tool)?,
                    kind: serde_json::from_value(serde_json::Value::String(r.kind))
                        .map_err(|e| HubStoreError::Database(e.to_string()))?,
                    machine_id: r.machine_id,
                    session_id: r.session_id,
                    source_hash: r.source_hash,
                    seq: to_u64(r.seq),
                    timestamp_us: r.timestamp_us,
                    snippet: r.snippet,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Covers: R-STOR-33 R-DRILL-4
    #[test]
    fn transcript_search_matches_plain_term_prefixes() -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let store = HubStore::open(&dir.path().join("tokonomi.sqlite"))?;
        diesel::sql_query(
            "INSERT INTO trace_fts (text, machine_id, tool, session_id, source_hash, seq, doc_ordinal, kind)
             VALUES ('ListAgents active', 'm', 'codex', 's', 'hash', 0, 0, 'tool_call')",
        )
        .execute(&mut *store.conn()?)?;
        let search = |q| store.search_traces(q, &SearchFilter::default(), 10);
        assert_eq!(search("ListA")?.len(), 1);
        assert_eq!(search("act listA")?.len(), 1);
        assert!(search("ListA missing")?.is_empty());
        assert!(search("ListA*")?.is_empty());
        assert!(search(r#"ListAgents" OR "missing*"#)?.is_empty());
        assert!(search("ListA\0missing")?.is_empty());
        Ok(())
    }
}
