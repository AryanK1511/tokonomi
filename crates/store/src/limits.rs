use crate::{StoreError, TokonomiStore};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use tokonomi_core::model::Tool;

#[derive(Debug, QueryableByName)]
pub struct PlanUsage {
    #[diesel(sql_type = Text)]
    pub tool: String,
    #[diesel(sql_type = BigInt)]
    pub minutes: i64,
    #[diesel(sql_type = BigInt)]
    pub observed: i64,
    #[diesel(sql_type = BigInt)]
    pub resets: i64,
    #[diesel(sql_type = BigInt)]
    pub used_bps: i64,
}

impl PlanUsage {
    pub fn new(
        tool: Tool,
        minutes: i64,
        observed: i64,
        resets: i64,
        used_bps: i64,
    ) -> Option<Self> {
        if !matches!(minutes, 300 | 10080)
            || !(0..=10000).contains(&used_bps)
            || observed <= 0
            || resets <= observed
            || resets - observed > minutes * 60 + 60
        {
            return None;
        }
        Some(Self {
            tool: tool.as_str().to_owned(),
            minutes,
            observed,
            resets,
            used_bps,
        })
    }
}

pub(crate) fn record(conn: &mut SqliteConnection, samples: &[PlanUsage]) -> QueryResult<()> {
    for s in samples {
        diesel::sql_query("INSERT INTO plan_usage(tool,minutes,resets,observed,used_bps) VALUES(?,?,?,?,?)
            ON CONFLICT(tool,minutes,resets,observed) DO UPDATE SET used_bps = max(used_bps,excluded.used_bps)
            WHERE excluded.used_bps > used_bps")
            .bind::<Text,_>(&s.tool).bind::<BigInt,_>(s.minutes).bind::<BigInt,_>(s.resets)
            .bind::<BigInt,_>(s.observed).bind::<BigInt,_>(s.used_bps).execute(conn)?;
    }
    Ok(())
}

impl TokonomiStore {
    pub fn record_plan_usage(&self, samples: &[PlanUsage]) -> Result<(), StoreError> {
        Ok(self
            .conn()?
            .immediate_transaction(|conn| record(conn, samples))?)
    }

    /// The latest observation and the peak in each of the last 30 observed cycles.
    pub fn plan_usage(&self, now: i64) -> Result<Vec<(PlanUsage, i64)>, StoreError> {
        #[derive(QueryableByName)]
        struct Cycle {
            #[diesel(embed)]
            latest: PlanUsage,
            #[diesel(sql_type = BigInt)]
            peak: i64,
        }
        let cycles = diesel::sql_query("WITH periods AS (
            SELECT tool, minutes, resets, max(observed) AS observed, max(used_bps) AS peak,
              row_number() OVER (PARTITION BY tool, minutes ORDER BY max(observed) DESC, resets DESC) AS n
            FROM plan_usage WHERE observed <= ? GROUP BY tool, minutes, resets
        ) SELECT tool, minutes, resets, observed, used_bps, peak FROM periods
          JOIN plan_usage USING(tool, minutes, resets, observed)
          WHERE n <= 30 ORDER BY observed DESC, resets DESC")
          .bind::<BigInt,_>(now).load::<Cycle>(&mut *self.conn()?)?;
        Ok(cycles.into_iter().map(|c| (c.latest, c.peak)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readings_follow_scan_rollback_and_keep_peaks_across_resets() -> Result<(), StoreError> {
        let mut store = TokonomiStore::open_in_memory()?;
        let sample = |time, reset, used| PlanUsage::new(Tool::Codex, 300, time, reset, used);
        assert!(sample(1, 2, 10100).is_none());
        assert!(sample(2, 2, 0).is_none());
        let rows = [
            sample(1, 10, 9850).ok_or_else(|| StoreError::Other("missing reading".into()))?,
            sample(2, 10, 9200).ok_or_else(|| StoreError::Other("missing reading".into()))?,
            sample(12, 20, 0).ok_or_else(|| StoreError::Other("missing reading".into()))?,
        ];
        store.commit_scan_with_limits(&crate::SourceCursor::default(), &[], &rows, || false)?;
        assert!(store.plan_usage(15)?.is_empty());
        store.record_plan_usage(&rows)?;
        store.record_plan_usage(&rows)?;
        assert_eq!(store.plan_usage(11)?.len(), 1);
        let history = store.plan_usage(15)?;
        assert_eq!(history.len(), 2);
        assert_eq!(history[0].0.used_bps, 0);
        assert_eq!(history[1].0.used_bps, 9200);
        assert_eq!(history[1].1, 9850);
        Ok(())
    }
}
