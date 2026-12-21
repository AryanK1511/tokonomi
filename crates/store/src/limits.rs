use crate::{StoreError, TokonomiStore};
use diesel::prelude::*;
use diesel::sql_types::{BigInt, Text};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::Tool;

#[derive(Debug, QueryableByName, Serialize, Deserialize, Clone)]
#[serde(deny_unknown_fields)]
pub struct PlanUsage {
    #[diesel(sql_type = Text)]
    pub tool: String,
    #[diesel(sql_type = BigInt)]
    pub profile: i64,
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
            profile: 0,
            minutes,
            observed,
            resets,
            used_bps,
        })
    }
}

#[derive(QueryableByName)]
struct Profile {
    #[diesel(sql_type = BigInt)]
    profile: i64,
    #[diesel(sql_type = BigInt)]
    share: i64,
}

pub(crate) fn record(conn: &mut SqliteConnection, samples: &[PlanUsage]) -> QueryResult<()> {
    for sample in samples {
        let slot = diesel::sql_query("SELECT profile,share FROM plan_profiles WHERE tool=? AND since<=? ORDER BY since DESC LIMIT 1")
            .bind::<Text,_>(&sample.tool).bind::<BigInt,_>(sample.observed)
            .get_result::<Profile>(conn).optional()?;
        let mut row = sample.clone();
        if let Some(p) = &slot {
            row.profile = p.profile;
        }
        insert(conn, &row, slot.is_some_and(|p| p.share == 1))?;
    }
    Ok(())
}

fn insert(conn: &mut SqliteConnection, s: &PlanUsage, share: bool) -> QueryResult<()> {
    diesel::sql_query("INSERT INTO plan_usage(tool,profile,minutes,resets,observed,used_bps,pending) VALUES(?,?,?,?,?,?,?)
        ON CONFLICT(tool,profile,minutes,resets,observed) DO UPDATE SET used_bps=excluded.used_bps,pending=excluded.pending
        WHERE excluded.used_bps > used_bps")
        .bind::<Text,_>(&s.tool).bind::<BigInt,_>(s.profile).bind::<BigInt,_>(s.minutes).bind::<BigInt,_>(s.resets)
        .bind::<BigInt,_>(s.observed).bind::<BigInt,_>(s.used_bps).bind::<BigInt,_>(i64::from(share)).execute(conn)?;
    Ok(())
}

impl TokonomiStore {
    pub fn select_profile(
        &self,
        tool: Tool,
        profile: u8,
        since: i64,
        share: bool,
    ) -> Result<(), StoreError> {
        if profile > 99 || (profile == 0 && share) {
            return Err(StoreError::Other("Invalid plan profile".into()));
        }
        diesel::sql_query(
            "INSERT INTO plan_profiles(tool,since,profile,share) VALUES(?,?,?,?)
            ON CONFLICT(tool,since) DO UPDATE SET profile=excluded.profile,share=excluded.share",
        )
        .bind::<Text, _>(tool.as_str())
        .bind::<BigInt, _>(since)
        .bind::<BigInt, _>(i64::from(profile))
        .bind::<BigInt, _>(i64::from(share))
        .execute(&mut *self.conn()?)?;
        Ok(())
    }

    pub fn pending_plans(&self, tools: &[Tool]) -> Result<Vec<PlanUsage>, StoreError> {
        let mut rows = Vec::new();
        let mut conn = self.conn()?;
        for tool in tools {
            if rows.len() >= 100 {
                break;
            }
            let page=diesel::sql_query("SELECT u.* FROM plan_usage u
                JOIN plan_profiles p ON u.tool=p.tool AND u.profile=p.profile
                WHERE u.pending=1 AND u.tool=? AND p.share=1 AND p.since=(SELECT max(since) FROM plan_profiles WHERE tool=u.tool)
                ORDER BY u.observed LIMIT ?")
                .bind::<Text,_>(tool.as_str()).bind::<BigInt,_>(100-i64::try_from(rows.len()).unwrap_or(100))
                .load::<PlanUsage>(&mut *conn)?;
            rows.extend(page);
        }
        Ok(rows)
    }

    pub fn acknowledge_plans(&self, rows: &[PlanUsage]) -> Result<(), StoreError> {
        self.conn()?.immediate_transaction(|conn|{
            for s in rows {
                diesel::sql_query("UPDATE plan_usage SET pending=2 WHERE tool=? AND profile=? AND minutes=? AND resets=? AND observed=? AND used_bps=? AND pending=1")
                    .bind::<Text,_>(&s.tool).bind::<BigInt,_>(s.profile).bind::<BigInt,_>(s.minutes).bind::<BigInt,_>(s.resets)
                    .bind::<BigInt,_>(s.observed).bind::<BigInt,_>(s.used_bps).execute(conn)?;
            }
            Ok(())
        })
    }

    pub fn ingest_plans(&self, rows: &[PlanUsage]) -> Result<(), StoreError> {
        self.conn()?.immediate_transaction(|conn| {
            for s in rows {
                insert(conn, s, false)?;
            }
            Ok(())
        })
    }

    pub fn record_status_line(&self, rows: &[PlanUsage], now: i64) -> Result<(), StoreError> {
        self.conn()?.immediate_transaction(|conn|{
            // Claude can render several times per second from the same response.
            for s in rows {
                let last=diesel::sql_query("SELECT * FROM plan_usage WHERE tool=? AND minutes=? AND resets=?
                    AND profile=coalesce((SELECT profile FROM plan_profiles WHERE tool=? AND since<=? ORDER BY since DESC LIMIT 1),0)
                    ORDER BY observed DESC LIMIT 1")
                    .bind::<Text,_>(&s.tool).bind::<BigInt,_>(s.minutes).bind::<BigInt,_>(s.resets)
                    .bind::<Text,_>(&s.tool).bind::<BigInt,_>(now).get_result::<PlanUsage>(conn).optional()?;
                if !last.is_some_and(|r|r.used_bps==s.used_bps && now-r.observed<300){
                    record(conn,std::slice::from_ref(s))?;
                }
            }
            diesel::sql_query("INSERT INTO status_line(singleton,seen,supplied) VALUES(1,?,?)
                ON CONFLICT(singleton) DO UPDATE SET seen=excluded.seen,supplied=excluded.supplied
                WHERE excluded.seen>=seen+300 OR excluded.supplied!=supplied")
                .bind::<BigInt,_>(now).bind::<BigInt,_>(i64::from(!rows.is_empty())).execute(conn)?;
            Ok(())
        })
    }

    pub fn status_line(&self) -> Result<Option<(i64, bool)>, StoreError> {
        #[derive(QueryableByName)]
        struct Status {
            #[diesel(sql_type=BigInt)]
            seen: i64,
            #[diesel(sql_type=BigInt)]
            supplied: i64,
        }
        Ok(diesel::sql_query("SELECT seen,supplied FROM status_line")
            .get_result::<Status>(&mut *self.conn()?)
            .optional()?
            .map(|s| (s.seen, s.supplied != 0)))
    }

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
            SELECT tool, profile, minutes, resets, max(observed) AS observed, max(used_bps) AS peak,
              row_number() OVER (PARTITION BY tool, profile, minutes ORDER BY max(observed) DESC, resets DESC) AS n
            FROM plan_usage WHERE observed <= ? GROUP BY tool, profile, minutes, resets
        ) SELECT tool, profile, minutes, resets, observed, used_bps, peak FROM periods
          JOIN plan_usage USING(tool, profile, minutes, resets, observed)
          WHERE n <= 30 ORDER BY observed DESC, resets DESC")
          .bind::<BigInt,_>(now).load::<Cycle>(&mut *self.conn()?)?;
        Ok(cycles.into_iter().map(|c| (c.latest, c.peak)).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_line_records_changes_and_samples_after_five_minutes()
    -> Result<(), Box<dyn std::error::Error>> {
        let db = TokonomiStore::open_in_memory()?;
        assert_eq!(db.status_line()?, None);
        db.record_status_line(&[], 1000)?;
        assert_eq!(db.status_line()?, Some((1000, false)));
        for (now, used, latest) in [
            (1010, 110, 1010),
            (1309, 110, 1010),
            (1310, 110, 1310),
            (1311, 115, 1311),
            (1700, 115, 1700),
        ] {
            let sample = PlanUsage::new(Tool::ClaudeCode, 300, now, 5000, used).ok_or("sample")?;
            db.record_status_line(&[sample], now)?;
            let row = &db.plan_usage(now)?[0].0;
            assert_eq!((row.observed, row.used_bps), (latest, used));
        }
        assert_eq!(db.status_line()?, Some((1700, true)));
        Ok(())
    }

    #[test]
    fn profile_bounds_and_pending_batch_limit_span_both_tools()
    -> Result<(), Box<dyn std::error::Error>> {
        let db = TokonomiStore::open_in_memory()?;
        assert!(db.select_profile(Tool::Codex, 100, 1, false).is_err());
        assert!(db.select_profile(Tool::Codex, 0, 1, true).is_err());
        db.select_profile(Tool::Codex, 0, 1, false)?;
        for (tool, count) in [(Tool::Codex, 70), (Tool::ClaudeCode, 50)] {
            db.select_profile(tool, 99, 2, true)?;
            for t in 2..count + 2 {
                db.record_plan_usage(&[PlanUsage::new(tool, 300, t, 500, 50).ok_or("sample")?])?;
            }
        }
        let tools = [Tool::Codex, Tool::ClaudeCode];
        let first = db.pending_plans(&tools)?;
        assert_eq!(first.len(), 100);
        db.acknowledge_plans(&first)?;
        assert_eq!(db.pending_plans(&tools)?.len(), 20);
        Ok(())
    }

    #[test]
    fn profiles_separate_accounts_and_keep_remote_replays_out_of_the_queue()
    -> Result<(), Box<dyn std::error::Error>> {
        let local = TokonomiStore::open_in_memory()?;
        let hub = TokonomiStore::open_in_memory()?;
        let tool = Tool::ClaudeCode;
        let sample = |t| PlanUsage::new(tool, 300, t, 900, 2500).ok_or("invalid");
        local.record_status_line(&[sample(1)?], 1)?;
        local.select_profile(tool, 1, 2, true)?;
        local.record_status_line(&[sample(3)?], 3)?;
        local.record_status_line(&[sample(4)?], 4)?;
        assert!(local.pending_plans(&[Tool::Codex])?.is_empty());
        let rows = local.pending_plans(&[tool])?;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].observed, 3);
        assert_eq!(local.plan_usage(10)?.len(), 2);
        local.select_profile(tool, 2, 5, false)?;
        local.record_status_line(&[sample(6)?], 6)?;
        assert!(local.pending_plans(&[tool])?.is_empty());
        hub.ingest_plans(&rows)?;
        hub.ingest_plans(&rows)?;
        assert!(hub.pending_plans(&[tool])?.is_empty());
        assert_eq!(hub.plan_usage(10)?.len(), 1);
        local.select_profile(tool, 1, 7, true)?;
        assert_eq!(local.pending_plans(&[tool])?.len(), 1);
        local.acknowledge_plans(&rows)?;
        assert!(local.pending_plans(&[tool])?.is_empty());
        Ok(())
    }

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
