use serde::Serialize;
use tokonomi_client::{
    AttributionResponse, AttributionRow, BillingReport, Integration, IntegrationsResponse,
    MachineSummary, MachinesResponse, OverviewResponse, ProgressResponse, SessionDetailResponse,
    SessionStep, SessionSummary, SessionTreeNode, SessionsResponse, TraceSessionResponse,
    TraceTurn,
};
use tokonomi_core::model::Tool;
use tokonomi_core::pricing::format_usd_from_nanodollars;

use super::args::Pagination;
use crate::cli::CliError;

pub(super) const DEFAULT_ROWS_LIMIT: usize = 100;
pub(super) const DEFAULT_SESSIONS_LIMIT: usize = 50;
pub(super) const DEFAULT_STEPS_LIMIT: usize = 200;
pub(super) const DEFAULT_TURNS_LIMIT: usize = 100;

struct SliceWindow<T> {
    items: Vec<T>,
    total: usize,
    returned: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
}

fn paginate<T>(items: Vec<T>, pagination: &Pagination, default_limit: usize) -> SliceWindow<T> {
    let total = items.len();
    let limit = pagination.limit.map_or(default_limit, |n| n.get());
    let offset = pagination.offset.min(total);
    let sliced: Vec<T> = items.into_iter().skip(offset).take(limit).collect();
    let returned = sliced.len();
    let truncated = offset.saturating_add(returned) < total;
    SliceWindow {
        items: sliced,
        total,
        returned,
        offset,
        limit,
        truncated,
    }
}

fn to_json<T: Serialize>(value: &T) -> Result<String, CliError> {
    serde_json::to_string_pretty(value)
        .map(|s| format!("{s}\n"))
        .map_err(|e| CliError::Args(format!("failed to serialize JSON output: {e}")))
}

fn format_optional_usd(raw: Option<&str>) -> String {
    match raw {
        None => "unavailable".to_owned(),
        Some(s) => s
            .parse::<u128>()
            .map(format_usd_from_nanodollars)
            .unwrap_or_else(|_| format!("{s} nUSD")),
    }
}

fn format_usd(nanodollars: u64) -> String {
    format_usd_from_nanodollars(u128::from(nanodollars))
}

pub(super) fn render_overview(report: &OverviewResponse, json: bool) -> Result<String, CliError> {
    if json {
        return to_json(report);
    }
    let mut out = format!(
        "Overview ({}, interval={}, tz={})\n",
        report.range, report.interval, report.time_zone
    );
    out.push_str(&format!(
        "Tokens: {} (in {} / out {} / think {} / cache_read {} / cache_w5m {} / cache_w1h {})\n",
        report.total_tokens.total(),
        report.total_tokens.input_tokens,
        report.total_tokens.output_tokens,
        report.total_tokens.thinking_tokens,
        report.total_tokens.cache_read_tokens,
        report.total_tokens.cache_write_5m_tokens,
        report.total_tokens.cache_write_1h_tokens,
    ));
    out.push_str(&format!(
        "API-Equivalent Value: {}  Reported Charges: {}  Sessions: {}\n",
        format_usd(report.cost_nanodollars),
        format_optional_usd(report.actual_spend_nanodollars.as_deref()),
        report.session_count,
    ));
    if report.unpriced_events > 0 {
        out.push_str(&format!(
            "Unpriced events: {} (models: {})\n",
            report.unpriced_events,
            report.unpriced_models.join(", ")
        ));
    }
    if !report.by_tool.is_empty() {
        out.push_str("By tool:\n");
        for row in &report.by_tool {
            out.push_str(&format!(
                "  {}\t{} tokens\t{}\t{} sessions\n",
                row.tool.as_str(),
                row.tokens.total(),
                format_usd(row.cost_nanodollars),
                row.session_count,
            ));
        }
    }
    Ok(out)
}

pub(super) fn render_billing(report: &BillingReport, json: bool) -> Result<String, CliError> {
    if json {
        return to_json(report);
    }
    let mut out = format!("Billing ({}, tz={})\n", report.range, report.time_zone);
    out.push_str(&format!(
        "Reported Charges: {}\nAPI-Equivalent Value: {}\nTotal Tokens: {}\n",
        format_optional_usd(report.reported_charges_nanodollars.as_deref()),
        format_usd(report.api_equivalent_nanodollars),
        report.total_tokens.total(),
    ));
    if let Some(ref pricing) = report.pricing {
        out.push_str(&format!(
            "Pricing status: {} ({} rate cards applied)\n",
            pricing.status,
            pricing.rates.len()
        ));
    }
    if report.unpriced_events > 0 {
        out.push_str(&format!(
            "Unpriced events: {} ({})\n",
            report.unpriced_events,
            report.unpriced_models.join(", ")
        ));
    }
    Ok(out)
}

#[derive(Serialize)]
struct BoundedAttributionResponse {
    group_by: String,
    range: String,
    total_cost_nanodollars: u64,
    total_tokens: u64,
    total_rows: usize,
    returned_rows: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
    rows: Vec<AttributionRow>,
}

pub(super) fn render_attribution(
    report: AttributionResponse,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.rows, pagination, DEFAULT_ROWS_LIMIT);
    let bounded = BoundedAttributionResponse {
        group_by: report.group_by,
        range: report.range,
        total_cost_nanodollars: report.total_cost_nanodollars,
        total_tokens: report.total_tokens,
        total_rows: page.total,
        returned_rows: page.returned,
        offset: page.offset,
        limit: page.limit,
        truncated: page.truncated,
        rows: page.items,
    };
    if json {
        return to_json(&bounded);
    }
    let mut out = format!(
        "Usage by {} ({}) — {} tokens, {}\n",
        bounded.group_by,
        bounded.range,
        bounded.total_tokens,
        format_usd(bounded.total_cost_nanodollars)
    );
    for row in &bounded.rows {
        out.push_str(&format!(
            "{}\t{}\t{} tokens\t{}\t{:.2}%\t{} sessions\n",
            row.key,
            row.label,
            row.total_tokens,
            format_usd(row.cost_nanodollars),
            (row.share_bps as f64) / 100.0,
            row.session_count,
        ));
    }
    if bounded.truncated {
        out.push_str(&format!(
            "... showing {} of {} rows (use --limit / --offset)\n",
            bounded.returned_rows, bounded.total_rows
        ));
    }
    Ok(out)
}

#[derive(Serialize)]
struct BoundedSessionsResponse {
    total: usize,
    returned: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
    matches_truncated: bool,
    sessions: Vec<SessionSummary>,
}

pub(super) fn render_sessions(
    report: SessionsResponse,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.sessions, pagination, DEFAULT_SESSIONS_LIMIT);
    let bounded = BoundedSessionsResponse {
        total: report.total,
        returned: page.returned,
        offset: page.offset,
        limit: page.limit,
        truncated: page.truncated,
        matches_truncated: report.matches_truncated,
        sessions: page.items,
    };
    if json {
        return to_json(&bounded);
    }
    let mut out = format!(
        "Sessions ({} shown of {})\n",
        bounded.returned, bounded.total
    );
    for s in &bounded.sessions {
        out.push_str(&format!(
            "{}\t{}\t{}\t{}\t{} tokens\t{}\t{}\n",
            s.machine_id,
            s.session_id,
            s.tool.as_str(),
            s.model,
            s.total_tokens,
            format_usd(s.cost_nanodollars),
            s.project.as_deref().unwrap_or("unattributed"),
        ));
        for m in &s.matches {
            out.push_str(&format!(
                "  match turn={} role={} session={}: {}\n",
                m.turn_index, m.role, m.session_id, m.snippet
            ));
        }
    }
    if bounded.truncated {
        out.push_str("... more sessions available (use --limit / --offset)\n");
    }
    if bounded.matches_truncated {
        out.push_str("... transcript matches were truncated by the Hub\n");
    }
    Ok(out)
}

#[derive(Serialize)]
struct BoundedSessionDetailResponse {
    session: SessionSummary,
    tree: SessionTreeNode,
    total_steps: usize,
    returned_steps: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
    steps: Vec<SessionStep>,
}

pub(super) fn render_session_detail(
    report: SessionDetailResponse,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.steps, pagination, DEFAULT_STEPS_LIMIT);
    let bounded = BoundedSessionDetailResponse {
        session: report.session,
        tree: report.tree,
        total_steps: page.total,
        returned_steps: page.returned,
        offset: page.offset,
        limit: page.limit,
        truncated: page.truncated,
        steps: page.items,
    };
    if json {
        return to_json(&bounded);
    }
    let mut out = format!(
        "Session {} on {} ({}, {})\n",
        bounded.session.session_id,
        bounded.session.machine_id,
        bounded.session.tool.as_str(),
        bounded.session.model
    );
    out.push_str(&format!(
        "Tokens: {}  API-Equivalent Value: {}  Steps: {}/{}\n",
        bounded.session.total_tokens,
        format_usd(bounded.session.cost_nanodollars),
        bounded.returned_steps,
        bounded.total_steps
    ));
    for step in &bounded.steps {
        out.push_str(&format!(
            "  {}\t{}\t{} tokens\t{}\n",
            step.timestamp,
            step.label,
            step.tokens.total(),
            format_usd(step.cost_nanodollars)
        ));
    }
    if bounded.truncated {
        out.push_str("... more steps available (use --limit / --offset)\n");
    }
    Ok(out)
}

#[derive(Serialize)]
struct BoundedMachinesResponse {
    total: usize,
    returned: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
    machines: Vec<MachineSummary>,
}

pub(super) fn render_machines(
    report: MachinesResponse,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.machines, pagination, DEFAULT_ROWS_LIMIT);
    let bounded = BoundedMachinesResponse {
        total: page.total,
        returned: page.returned,
        offset: page.offset,
        limit: page.limit,
        truncated: page.truncated,
        machines: page.items,
    };
    if json {
        return to_json(&bounded);
    }
    let mut out = String::new();
    for m in &bounded.machines {
        out.push_str(&format!(
            "{}\t{}\t{}\t{} tokens\t{}\n",
            m.machine_id,
            m.hostname,
            m.status,
            m.total_tokens,
            format_usd(m.cost_nanodollars)
        ));
    }
    if bounded.truncated {
        out.push_str(&format!(
            "... showing {} of {} machines (use --limit / --offset)\n",
            bounded.returned, bounded.total
        ));
    }
    Ok(out)
}

#[derive(Serialize)]
struct SubscriptionPage {
    #[serde(flatten)]
    report: tokonomi_client::PlanReport,
    total: usize,
    returned: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
}

pub(super) fn render_subscriptions(
    mut report: tokonomi_client::PlanReport,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.cycles, pagination, DEFAULT_ROWS_LIMIT);
    report.cycles = page.items;
    if json {
        return to_json(&SubscriptionPage {
            report,
            total: page.total,
            returned: page.returned,
            offset: page.offset,
            limit: page.limit,
            truncated: page.truncated,
        });
    }
    let mut out = format!(
        "Claude setup={} last_seen={} limits_supplied={}\n",
        report.claude_setup,
        report
            .claude_seen
            .map_or_else(|| "never".to_owned(), |n| n.to_string()),
        report.claude_supplied
    );
    for row in report.cycles {
        out.push_str(&format!(
            "{}\tprofile={}\t{}m\tused={}.{:02}%\tpeak={}.{:02}%\tobserved={}\tresets={}\n",
            row.tool.as_str(),
            row.profile,
            row.minutes,
            row.used_bps / 100,
            row.used_bps % 100,
            row.peak_bps / 100,
            row.peak_bps % 100,
            row.observed,
            row.resets
        ));
    }
    if page.truncated {
        out.push_str(&format!(
            "... showing {} of {} windows (use --limit / --offset)\n",
            page.returned, page.total
        ));
    }
    Ok(out)
}

pub(super) fn render_progress(report: &ProgressResponse, json: bool) -> Result<String, CliError> {
    if json {
        return to_json(report);
    }
    let mut out = String::new();
    for m in &report.machines {
        out.push_str(&format!(
            "{}\t{}\tusage={}/{}\tcapture={}/{}\n",
            m.machine_id,
            m.status,
            m.usage.processed,
            m.usage.total,
            m.capture.processed,
            m.capture.total
        ));
    }
    Ok(out)
}

#[derive(Serialize)]
struct BoundedIntegrationsResponse {
    local_machine_id: String,
    revision: Option<String>,
    rejected: Vec<String>,
    total: usize,
    returned: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
    integrations: Vec<Integration>,
}

pub(super) fn render_integrations(
    report: IntegrationsResponse,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.integrations, pagination, DEFAULT_ROWS_LIMIT);
    let bounded = BoundedIntegrationsResponse {
        local_machine_id: report.local_machine_id,
        revision: report.revision,
        rejected: report.rejected,
        total: page.total,
        returned: page.returned,
        offset: page.offset,
        limit: page.limit,
        truncated: page.truncated,
        integrations: page.items,
    };
    if json {
        return to_json(&bounded);
    }
    let mut out = String::new();
    for item in &bounded.integrations {
        out.push_str(&format!(
            "{}\t{}\tmachines={}\n",
            item.id.as_str(),
            item.name,
            item.machines.len()
        ));
    }
    if bounded.truncated {
        out.push_str(&format!(
            "... showing {} of {} integrations (use --limit / --offset)\n",
            bounded.returned, bounded.total
        ));
    }
    Ok(out)
}

#[derive(Serialize)]
struct BoundedTraceSessionResponse {
    machine_id: String,
    machine_hostname: String,
    session_id: String,
    tool: Tool,
    project: Option<String>,
    started_at: Option<String>,
    turn_count: usize,
    returned_turns: usize,
    offset: usize,
    limit: usize,
    truncated: bool,
    skipped_chunks: u64,
    turns: Vec<TraceTurn>,
}

pub(super) fn render_trace_session(
    report: TraceSessionResponse,
    pagination: &Pagination,
    json: bool,
) -> Result<String, CliError> {
    let page = paginate(report.turns, pagination, DEFAULT_TURNS_LIMIT);
    let bounded = BoundedTraceSessionResponse {
        machine_id: report.machine_id,
        machine_hostname: report.machine_hostname,
        session_id: report.session_id,
        tool: report.tool,
        project: report.project,
        started_at: report.started_at,
        turn_count: report.turn_count,
        returned_turns: page.returned,
        offset: page.offset,
        limit: page.limit,
        truncated: page.truncated,
        skipped_chunks: report.skipped_chunks,
        turns: page.items,
    };
    if json {
        return to_json(&bounded);
    }
    let mut out = format!(
        "Trace {} on {} ({}, {}/{} turns)\n",
        bounded.session_id,
        bounded.machine_id,
        bounded.tool.as_str(),
        bounded.returned_turns,
        bounded.turn_count
    );
    for turn in &bounded.turns {
        out.push_str(&format!(
            "[{}] {}: {}\n",
            turn.turn_index, turn.role, turn.content
        ));
    }
    if bounded.truncated {
        out.push_str("... more turns available (use --limit / --offset)\n");
    }
    Ok(out)
}

#[cfg(test)]
mod subscription_tests {
    use super::*;
    use tokonomi_client::{PlanCycle, PlanReport};

    #[test]
    fn subscription_pages_preserve_percentages_and_status() -> Result<(), CliError> {
        let cycle = PlanCycle {
            tool: Tool::Codex,
            profile: 7,
            minutes: 300,
            observed: 123,
            resets: 456,
            used_bps: 4257,
            peak_bps: 5103,
        };
        let report = PlanReport {
            cycles: vec![
                cycle.clone(),
                PlanCycle {
                    profile: 8,
                    ..cycle
                },
            ],
            claude_setup: "disabled".into(),
            claude_seen: None,
            claude_supplied: false,
        };
        let mut page = Pagination {
            limit: std::num::NonZeroUsize::new(1),
            offset: 0,
        };
        assert_eq!(
            render_subscriptions(report.clone(), &page, false)?,
            "Claude setup=disabled last_seen=never limits_supplied=false\ncodex\tprofile=7\t300m\tused=42.57%\tpeak=51.03%\tobserved=123\tresets=456\n... showing 1 of 2 windows (use --limit / --offset)\n"
        );
        page.offset = 1;
        let last = render_subscriptions(report.clone(), &page, false)?;
        assert!(last.contains("profile=8"));
        assert!(!last.contains("showing"));
        let json = render_subscriptions(report, &page, true)?;
        let parsed = serde_json::from_str::<serde_json::Value>(&json).ok();
        assert_eq!(
            parsed,
            Some(serde_json::json!({
                "cycles":[{"tool":"codex","profile":8,"minutes":300,"observed":123,"resets":456,"used_bps":4257,"peak_bps":5103}],
                "claude_setup":"disabled","claude_seen":null,"claude_supplied":false,
                "total":2,"returned":1,"offset":1,"limit":1,"truncated":false
            }))
        );
        Ok(())
    }
}
