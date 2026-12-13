use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{PricingConfig, price_events};
use tokonomi_hub_store::{HubUsageEvent, UsageQueryFilter};
use ts_rs::TS;

use super::{bad_request, parse_optional_tool, parse_range, parse_subagent_filter, ratio_bps};
use crate::{HubState, error_response, store_err};

pub(super) fn short_project_label(project: Option<&str>) -> String {
    let Some(raw) = project.map(str::trim).filter(|s| !s.is_empty()) else {
        return "unattributed".to_owned();
    };
    let cleaned = raw.trim_end_matches('/');
    let parts: Vec<&str> = cleaned.split('/').filter(|p| !p.is_empty()).collect();
    if parts.len() >= 2 {
        format!("{}/{}", parts[parts.len() - 2], parts[parts.len() - 1])
    } else {
        cleaned.to_owned()
    }
}

pub(super) fn tool_display_label(tool: Tool) -> &'static str {
    match tool {
        Tool::ClaudeCode => "Claude Code",
        Tool::Codex => "OpenAI Codex",
        Tool::Antigravity => "Antigravity",
    }
}

#[derive(Deserialize)]
pub(crate) struct AttributionQuery {
    by: Option<String>,
    range: Option<String>,
    tool: Option<String>,
    machine_id: Option<String>,
    subagents: Option<String>,
}

#[derive(Copy, Clone, Eq, PartialEq, TS)]
#[ts(rename = "AttributionGroupBy", rename_all = "lowercase")]
enum AttributionDim {
    Machine,
    Project,
    Tool,
    Model,
    Subagent,
    Day,
}

impl AttributionDim {
    fn parse(raw: Option<&str>) -> Result<Self, String> {
        match raw.unwrap_or("project") {
            "machine" => Ok(Self::Machine),
            "project" => Ok(Self::Project),
            "tool" => Ok(Self::Tool),
            "model" => Ok(Self::Model),
            "subagent" => Ok(Self::Subagent),
            "day" => Ok(Self::Day),
            other => Err(format!(
                "invalid attribution grouping `{other}`; expected machine, project, tool, model, subagent, or day"
            )),
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Machine => "machine",
            Self::Project => "project",
            Self::Tool => "tool",
            Self::Model => "model",
            Self::Subagent => "subagent",
            Self::Day => "day",
        }
    }
}

#[derive(Serialize, TS)]
#[ts(rename = "ByToolNanodollars")]
struct ByToolNanodollarsDto {
    claude_code: u64,
    codex: u64,
    antigravity: u64,
}

#[derive(Serialize, TS)]
#[ts(rename = "AttributionRow")]
struct AttributionRowDto {
    key: String,
    label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    tool: Option<Tool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    machine_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    is_subagent: Option<bool>,
    tokens: TokenCounts,
    total_tokens: u64,
    cost_nanodollars: u64,
    share_bps: u64,
    event_count: u64,
    session_count: u64,
    by_tool_nanodollars: ByToolNanodollarsDto,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "AttributionResponse")]
struct AttributionResponseDto {
    #[ts(as = "AttributionDim")]
    group_by: &'static str,
    range: &'static str,
    total_cost_nanodollars: u64,
    total_tokens: u64,
    rows: Vec<AttributionRowDto>,
}

struct GroupAccumulator {
    label: String,
    tool: Option<Tool>,
    machine_id: Option<String>,
    is_subagent: Option<bool>,
    tokens: TokenCounts,
    events: Vec<UsageEvent>,
    sessions: BTreeSet<(String, Tool, String)>,
}

pub(crate) async fn attribution_route(
    State(state): State<HubState>,
    Query(query): Query<AttributionQuery>,
) -> Response {
    let now_us = state.clock.now_us();
    let dim = match AttributionDim::parse(query.by.as_deref()) {
        Ok(d) => d,
        Err(err) => return bad_request(err),
    };
    let (range_label, since_us) = match parse_range(query.range.as_deref(), now_us) {
        Ok(r) => r,
        Err(err) => return bad_request(err),
    };
    let tool = match parse_optional_tool(query.tool.as_deref()) {
        Ok(t) => t,
        Err(err) => return bad_request(err),
    };
    let subagents = match parse_subagent_filter(query.subagents.as_deref()) {
        Ok(s) => s,
        Err(err) => return bad_request(err),
    };
    let machine_id = query
        .machine_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "all")
        .map(str::to_owned);

    let events = match state.store.query_usage_events(&UsageQueryFilter {
        since_us,
        until_us: None,
        tool,
        machine_id,
        subagents,
    }) {
        Ok(evs) => evs,
        Err(err) => return error_response(&store_err(err)),
    };

    let hostnames: BTreeMap<String, String> = match state.store.list_machine_records() {
        Ok(recs) => recs
            .into_iter()
            .map(|r| (r.machine_id, r.hostname))
            .collect(),
        Err(err) => return error_response(&store_err(err)),
    };

    let catalog = state.price_catalog();
    let empty_cfg = PricingConfig::default();

    let mut groups: BTreeMap<String, GroupAccumulator> = BTreeMap::new();
    let mut total_tokens = 0u64;
    let mut all_raw_events = Vec::with_capacity(events.len());

    for HubUsageEvent {
        machine_id: m_id,
        event,
    } in events
    {
        total_tokens = total_tokens.saturating_add(event.tokens.total());
        all_raw_events.push(event.clone());

        let (key, label, row_tool, row_machine, row_subagent) = match dim {
            AttributionDim::Machine => {
                let lbl = hostnames
                    .get(&m_id)
                    .cloned()
                    .unwrap_or_else(|| m_id.clone());
                (m_id.clone(), lbl, None, Some(m_id.clone()), None)
            }
            AttributionDim::Project => {
                let key = event
                    .project
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("unattributed")
                    .to_owned();
                let lbl = short_project_label(event.project.as_deref());
                (key, lbl, None, None, None)
            }
            AttributionDim::Tool => (
                event.tool.as_str().to_owned(),
                tool_display_label(event.tool).to_owned(),
                Some(event.tool),
                None,
                None,
            ),
            AttributionDim::Model => (
                event.model.clone(),
                event.model.clone(),
                Some(event.tool),
                None,
                None,
            ),
            AttributionDim::Subagent => {
                if event.is_subagent {
                    (
                        "subagent".to_owned(),
                        "Subagent Workers".to_owned(),
                        None,
                        None,
                        Some(true),
                    )
                } else {
                    (
                        "primary".to_owned(),
                        "Primary Sessions".to_owned(),
                        None,
                        None,
                        Some(false),
                    )
                }
            }
            AttributionDim::Day => {
                let day = event.timestamp.strftime("%Y-%m-%d").to_string();
                (day.clone(), day, None, None, None)
            }
        };

        let entry = groups.entry(key).or_insert_with(|| GroupAccumulator {
            label,
            tool: row_tool,
            machine_id: row_machine,
            is_subagent: row_subagent,
            tokens: TokenCounts::default(),
            events: Vec::new(),
            sessions: BTreeSet::new(),
        });
        entry.tokens = entry.tokens.saturating_add(&event.tokens);
        entry
            .sessions
            .insert((m_id, event.tool, event.session_id.clone()));
        entry.events.push(event);
    }

    let total_cost_nanodollars =
        price_events(&all_raw_events, &catalog, &empty_cfg).total_cost_nanodollars;

    let mut rows: Vec<AttributionRowDto> = groups
        .into_iter()
        .map(|(key, acc)| {
            let priced = price_events(&acc.events, &catalog, &empty_cfg);
            let row_tokens = acc.tokens.total();
            let share_bps = if total_cost_nanodollars > 0 {
                ratio_bps(priced.total_cost_nanodollars, total_cost_nanodollars)
            } else {
                ratio_bps(row_tokens, total_tokens)
            };
            AttributionRowDto {
                key,
                label: acc.label,
                tool: acc.tool,
                machine_id: acc.machine_id,
                is_subagent: acc.is_subagent,
                tokens: acc.tokens,
                total_tokens: row_tokens,
                cost_nanodollars: priced.total_cost_nanodollars,
                share_bps,
                event_count: u64::try_from(acc.events.len()).unwrap_or(u64::MAX),
                session_count: u64::try_from(acc.sessions.len()).unwrap_or(u64::MAX),
                by_tool_nanodollars: ByToolNanodollarsDto {
                    claude_code: priced
                        .cost_by_tool
                        .get(&Tool::ClaudeCode)
                        .copied()
                        .unwrap_or(0),
                    codex: priced.cost_by_tool.get(&Tool::Codex).copied().unwrap_or(0),
                    antigravity: priced
                        .cost_by_tool
                        .get(&Tool::Antigravity)
                        .copied()
                        .unwrap_or(0),
                },
            }
        })
        .collect();

    if dim == AttributionDim::Day {
        rows.sort_by(|a, b| b.key.cmp(&a.key));
    } else {
        rows.sort_by(|a, b| {
            b.cost_nanodollars
                .cmp(&a.cost_nanodollars)
                .then_with(|| b.total_tokens.cmp(&a.total_tokens))
                .then_with(|| a.key.cmp(&b.key))
        });
    }

    (
        StatusCode::OK,
        Json(AttributionResponseDto {
            group_by: dim.as_str(),
            range: range_label,
            total_cost_nanodollars,
            total_tokens,
            rows,
        }),
    )
        .into_response()
}
