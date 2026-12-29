use tokonomi_core::model::Tool;
use tokonomi_store::{PlanUsage, TokonomiStore};

type TestResult = Result<(), Box<dyn std::error::Error>>;

// Covers: R-PLAN-1 R-PLAN-4 R-PLAN-5 R-PLAN-7
#[test]
fn historical_profiles_keep_their_own_peaks_and_sharing_scope() -> TestResult {
    let dir = tempfile::tempdir()?;
    let store = TokonomiStore::open(&dir.path().join("plans.sqlite"))?;
    let tool = Tool::Codex;
    assert!(store.select_profile(tool, 0, 1, true).is_err());
    assert!(store.select_profile(tool, 100, 1, false).is_err());
    store.select_profile(tool, 1, 10, true)?;
    for (observed, used) in [(12, 1500), (9, 3000), (10, 4200), (10, 2100), (13, 0)] {
        store.record_plan_usage(&[
            PlanUsage::new(tool, 300, observed, 100, used).ok_or("window")?
        ])?;
    }
    let cycles = store.plan_usage(12)?;
    assert_eq!(cycles.len(), 2);
    assert_eq!(
        (cycles[0].0.profile, cycles[0].0.used_bps, cycles[0].1),
        (1, 1500, 4200)
    );
    assert_eq!((cycles[1].0.profile, cycles[1].1), (0, 3000));
    assert_eq!(store.plan_usage(13)?[0].0.used_bps, 0);
    assert_eq!(store.pending_plans(&[tool])?.len(), 3);
    store.select_profile(tool, 2, 14, false)?;
    assert!(store.pending_plans(&[tool])?.is_empty());
    assert_eq!(store.plan_usage(14)?[0].0.profile, 1);
    Ok(())
}

// Covers: R-PLAN-1 R-PLAN-5 R-PLAN-7
#[test]
fn report_and_upload_have_independent_bounds() -> TestResult {
    let dir = tempfile::tempdir()?;
    let store = TokonomiStore::open(&dir.path().join("cycles.sqlite"))?;
    let tool = Tool::ClaudeCode;
    store.select_profile(tool, 99, 1, true)?;
    for (minutes, observed, resets, bps) in [
        (300, 0, 1, 1),
        (300, 1, 1, 1),
        (300, 1, 18062, 1),
        (300, 1, 2, -1),
        (10080, 1, 2, 10001),
        (60, 1, 2, 1),
    ] {
        assert!(PlanUsage::new(tool, minutes, observed, resets, bps).is_none());
    }
    for n in 1..=101 {
        store.record_plan_usage(&[
            PlanUsage::new(tool, 300, n, n + 18060, 10000).ok_or("window")?
        ])?;
    }
    let cycles = store.plan_usage(101)?;
    assert_eq!(cycles.len(), 30);
    assert_eq!(cycles[0].0.observed, 101);
    assert_eq!(cycles[29].0.observed, 72);
    assert_eq!(store.pending_plans(&[tool])?.len(), 100);
    assert!(store.pending_plans(&[Tool::Codex])?.is_empty());
    Ok(())
}
