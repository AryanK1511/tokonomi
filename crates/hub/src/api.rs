use std::str::FromStr;

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use jiff::Timestamp;
use serde_json::json;
use tokonomi_core::model::Tool;
use tokonomi_hub_store::SubagentFilter;

mod assets;
mod attribution;
mod machines;
mod overview;
mod sessions;
mod traces;

pub(crate) use assets::spa_fallback_route;
pub(crate) use attribution::attribution_route;
pub(crate) use machines::machines_route;
pub(crate) use overview::overview_route;
pub(crate) use sessions::{session_detail_route, sessions_route};
pub(crate) use traces::{delete_traces_route, trace_search_route, trace_session_route};

const DAY_US: i64 = 86_400_000_000;

pub(crate) fn format_ts_us(us: i64) -> String {
    Timestamp::from_microsecond(us)
        .unwrap_or(Timestamp::UNIX_EPOCH)
        .to_string()
}

pub(crate) fn is_project_excluded(project: Option<&str>, patterns: &[String]) -> bool {
    let Some(raw_project) = project.map(str::trim).filter(|s| !s.is_empty()) else {
        return false;
    };
    let proj_norm = normalize_project_path(raw_project);
    for raw_pattern in patterns {
        let trimmed = raw_pattern.trim();
        if trimmed.is_empty() {
            continue;
        }
        let stripped = trimmed.strip_suffix("/*").unwrap_or(trimmed);
        let pat_norm = normalize_project_path(stripped);
        if pat_norm.is_empty() {
            continue;
        }
        if pat_norm == "/" {
            if proj_norm.starts_with('/') {
                return true;
            }
            continue;
        }
        if proj_norm
            .strip_prefix(&pat_norm)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        {
            return true;
        }
    }
    false
}

fn normalize_project_path(path: &str) -> String {
    let lower = path.to_ascii_lowercase();
    let trimmed = lower.trim_end_matches('/');
    if trimmed.is_empty() && lower.starts_with('/') {
        "/".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn bad_request(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        Json(json!({ "error": message.into() })),
    )
        .into_response()
}

fn not_found(message: impl Into<String>) -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": message.into() })),
    )
        .into_response()
}

fn parse_range(raw: Option<&str>, now_us: i64) -> Result<(&'static str, Option<i64>), String> {
    match raw.unwrap_or("30d") {
        "24h" => Ok(("24h", Some(now_us.saturating_sub(DAY_US)))),
        "7d" => Ok(("7d", Some(now_us.saturating_sub(7 * DAY_US)))),
        "30d" => Ok(("30d", Some(now_us.saturating_sub(30 * DAY_US)))),
        "90d" => Ok(("90d", Some(now_us.saturating_sub(90 * DAY_US)))),
        "all" => Ok(("all", None)),
        other => Err(format!(
            "invalid range `{other}`; expected one of 24h, 7d, 30d, 90d, all"
        )),
    }
}

fn parse_optional_tool(raw: Option<&str>) -> Result<Option<Tool>, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty() && *s != "all") {
        None => Ok(None),
        Some(s) => Tool::from_str(s)
            .map(Some)
            .map_err(|_| format!("unknown tool `{s}`")),
    }
}

fn parse_subagent_filter(raw: Option<&str>) -> Result<SubagentFilter, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        None | Some("all") => Ok(SubagentFilter::All),
        Some("only" | "true") => Ok(SubagentFilter::Only),
        Some("exclude" | "false") => Ok(SubagentFilter::Exclude),
        Some(other) => Err(format!(
            "invalid subagents filter `{other}`; expected all, only, or exclude"
        )),
    }
}

fn ratio_bps(numerator: u64, denominator: u64) -> u64 {
    if denominator == 0 {
        return 0;
    }
    let val = u128::from(numerator).saturating_mul(10_000) / u128::from(denominator);
    u64::try_from(val).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use jiff::Timestamp;
    use tokonomi_core::config::Subscription;
    use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
    use tokonomi_hub_store::MachineRecord;

    use super::attribution::{short_project_label, tool_display_label};
    use super::machines::{ONLINE_WINDOW_US, machine_status};
    use super::overview::plan_display_for_tool;
    use super::sessions::{dominant_model, duration_ms};
    use super::traces::doc_kind_to_role;
    use super::{
        DAY_US, format_ts_us, is_project_excluded, parse_optional_tool, parse_range, ratio_bps,
    };

    #[test]
    fn project_exclusion_handles_exact_prefix_glob_root_and_empty() {
        let patterns = vec![
            "/Users/Dev/Private".to_owned(),
            "github.com/org/secret/*".to_owned(),
            "  ".to_owned(),
        ];
        assert!(!is_project_excluded(None, &patterns));
        assert!(!is_project_excluded(Some(""), &patterns));
        assert!(!is_project_excluded(Some("   "), &patterns));
        assert!(is_project_excluded(Some("/users/dev/private"), &patterns));
        assert!(is_project_excluded(Some("/users/dev/private/"), &patterns));
        assert!(is_project_excluded(
            Some("/Users/Dev/Private/sub/dir"),
            &patterns
        ));
        assert!(!is_project_excluded(Some("/Users/Dev/Private2"), &patterns));
        assert!(is_project_excluded(
            Some("GitHub.com/Org/Secret/repo"),
            &patterns
        ));
        assert!(is_project_excluded(
            Some("github.com/org/secret"),
            &patterns
        ));
        assert!(!is_project_excluded(
            Some("github.com/org/secret-2"),
            &patterns
        ));
        assert!(is_project_excluded(Some("/anything"), &["/".to_owned()]));
        assert!(!is_project_excluded(
            Some("relative/path"),
            &["/".to_owned()]
        ));
    }

    #[test]
    fn range_and_ratio_and_machine_status_boundaries_are_exact() {
        let now = 100 * DAY_US;
        assert_eq!(parse_range(None, now), Ok(("30d", Some(70 * DAY_US))));
        assert_eq!(
            parse_range(Some("24h"), now),
            Ok(("24h", Some(99 * DAY_US)))
        );
        assert_eq!(parse_range(Some("7d"), now), Ok(("7d", Some(93 * DAY_US))));
        assert_eq!(
            parse_range(Some("90d"), now),
            Ok(("90d", Some(10 * DAY_US)))
        );
        assert_eq!(parse_range(Some("all"), now), Ok(("all", None)));
        assert!(parse_range(Some("invalid"), now).is_err());

        assert_eq!(ratio_bps(0, 0), 0);
        assert_eq!(ratio_bps(1, 2), 5_000);
        assert_eq!(ratio_bps(3, 4), 7_500);

        assert_eq!(short_project_label(None), "unattributed");
        assert_eq!(short_project_label(Some("")), "unattributed");
        assert_eq!(
            short_project_label(Some("/Users/dev/tokonomi/")),
            "dev/tokonomi"
        );
        assert_eq!(short_project_label(Some("solo")), "solo");

        let base = MachineRecord {
            machine_id: "m_1".to_owned(),
            hostname: "h".to_owned(),
            os: None,
            arch: None,
            agent_version: None,
            last_seen_at_us: Some(now - ONLINE_WINDOW_US),
            created_at_us: 1,
            revoked_at_us: None,
        };
        assert_eq!(machine_status(&base, now), "online");
        let stale = MachineRecord {
            last_seen_at_us: Some(now - ONLINE_WINDOW_US - 1),
            ..base.clone()
        };
        assert_eq!(machine_status(&stale, now), "offline");
        let never_seen = MachineRecord {
            last_seen_at_us: None,
            ..base.clone()
        };
        assert_eq!(machine_status(&never_seen, now), "offline");
        let revoked = MachineRecord {
            revoked_at_us: Some(now),
            ..base
        };
        assert_eq!(machine_status(&revoked, now), "revoked");
    }

    fn event_with_model(model: &str) -> UsageEvent {
        UsageEvent {
            event_id: String::new(),
            tool: Tool::ClaudeCode,
            model: model.to_owned(),
            session_id: "s".to_owned(),
            is_subagent: false,
            subagent_id: None,
            timestamp: Timestamp::UNIX_EPOCH,
            tokens: TokenCounts::default(),
            project: None,
            parent_session_id: None,
        }
    }

    fn sub(provider: &str, plan: &str) -> Subscription {
        Subscription {
            provider: provider.to_owned(),
            plan: plan.to_owned(),
            custom_monthly_nanodollars: None,
        }
    }

    #[test]
    fn display_helpers_format_labels_plans_models_durations_and_roles() {
        assert_eq!(format_ts_us(1_500_000), "1970-01-01T00:00:01.5Z");
        assert_eq!(parse_optional_tool(Some("all")), Ok(None));
        assert_eq!(parse_optional_tool(Some(" ")), Ok(None));
        assert_eq!(parse_optional_tool(Some("codex")), Ok(Some(Tool::Codex)));
        assert!(parse_optional_tool(Some("cursor")).is_err());

        assert_eq!(tool_display_label(Tool::ClaudeCode), "Claude Code");
        assert_eq!(tool_display_label(Tool::Codex), "OpenAI Codex");
        assert_eq!(tool_display_label(Tool::Antigravity), "Antigravity");

        let subs = vec![
            sub("anthropic", "pro"),
            sub("openai", "plus"),
            sub("anthropic", "max_5x"),
        ];
        assert_eq!(
            plan_display_for_tool(&subs, Tool::ClaudeCode),
            (
                Some("pro, max_5x".to_owned()),
                Some("anthropic/pro + anthropic/max_5x".to_owned())
            )
        );
        assert_eq!(
            plan_display_for_tool(&subs, Tool::Codex),
            (Some("plus".to_owned()), Some("openai/plus".to_owned()))
        );
        assert_eq!(
            plan_display_for_tool(&subs, Tool::Antigravity),
            (None, None)
        );

        let evs: Vec<UsageEvent> = ["b", "", "a", "b", "", ""]
            .into_iter()
            .map(event_with_model)
            .collect();
        assert_eq!(dominant_model(&evs), "b");
        let tie: Vec<UsageEvent> = ["b", "a"].into_iter().map(event_with_model).collect();
        assert_eq!(dominant_model(&tie), "a");
        assert_eq!(dominant_model(&[event_with_model("")]), "unknown");

        assert_eq!(duration_ms(1_000, 3_500_000), 3_499);
        assert_eq!(duration_ms(5_000, 1_000), 0);

        use tokonomi_core::trace::TraceDocKind;
        assert_eq!(doc_kind_to_role(TraceDocKind::Prompt), "user");
        assert_eq!(doc_kind_to_role(TraceDocKind::Reply), "assistant");
        assert_eq!(doc_kind_to_role(TraceDocKind::ToolCall), "tool_call");
        assert_eq!(doc_kind_to_role(TraceDocKind::ToolOutput), "tool_result");
    }
}
