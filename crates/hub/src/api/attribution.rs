use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::{RawQuery, State};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use tokonomi_core::model::{TokenCounts, Tool, UsageEvent};
use tokonomi_core::pricing::{grouped_prices, price_events};
use tokonomi_store::hub::HubUsageEvent;
use ts_rs::TS;

use super::groups::SessionGroups;
use super::{
    activity::{Activity, project_key, provider_key},
    bad_request, ratio_bps,
};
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

pub(super) fn tool_display_label(tool: Tool) -> String {
    tokonomi_integrations::registry::builtin(tool)
        .map_or_else(|| tool.as_str().to_owned(), |m| m.name.to_owned())
}

#[derive(Copy, Clone, Eq, PartialEq, TS)]
#[ts(rename = "AttributionGroupBy", rename_all = "lowercase")]
enum AttributionDim {
    Machine,
    Project,
    Tool,
    Model,
    Subagent,
    Provider,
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
            "provider" => Ok(Self::Provider),
            "day" => Ok(Self::Day),
            other => Err(format!(
                "invalid attribution grouping `{other}`; expected machine, project, tool, model, provider, subagent, or day"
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
            Self::Provider => "provider",
            Self::Day => "day",
        }
    }
}

#[derive(Serialize, TS)]
#[ts(rename = "AttributionRow")]
struct AttributionRowDto {
    key: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    start_us: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    end_us: Option<i64>,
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
    #[ts(type = "number | bigint")]
    total_tokens: u64,
    #[ts(type = "number | bigint")]
    cost_nanodollars: u64,
    share_bps: u64,
    event_count: u64,
    unpriced_events: u64,
    session_count: u64,
    by_tool_nanodollars: super::ByToolNanodollars,
}

#[derive(Serialize, TS)]
#[ts(export, rename = "AttributionResponse")]
struct AttributionResponseDto {
    #[ts(as = "AttributionDim")]
    group_by: &'static str,
    range: &'static str,
    #[ts(type = "number | bigint")]
    total_cost_nanodollars: u64,
    #[ts(type = "number | bigint")]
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
    RawQuery(raw): RawQuery,
) -> Result<impl IntoResponse, Response> {
    let (scope, events) = Activity::load(&state, raw.as_deref(), &["by"])?;
    let dim = AttributionDim::parse(scope.get("by")).map_err(bad_request)?;
    let hostnames: BTreeMap<_, _> = state
        .store
        .list_machine_records()
        .map_err(|e| error_response(&store_err(e)))?
        .into_iter()
        .map(|r| (r.machine_id, r.hostname))
        .collect();
    let catalog = scope.config.configured_prices(state.price_catalog());

    let sessions = SessionGroups::load(&state)?;
    let mut groups: BTreeMap<String, GroupAccumulator> = BTreeMap::new();
    let mut total_tokens = 0u64;
    let total_cost_nanodollars =
        price_events(events.iter().map(|r| &r.event), &catalog).total_cost_nanodollars;

    for HubUsageEvent {
        machine_id: m_id,
        event,
    } in events
    {
        total_tokens = total_tokens.saturating_add(event.tokens.total());

        let (key, label, row_tool, row_machine, row_subagent) = match dim {
            AttributionDim::Provider => {
                let provider = event.provider.as_deref().filter(|s| !s.trim().is_empty());
                let label = provider.unwrap_or("Unknown provider").to_owned();
                (provider_key(provider).to_owned(), label, None, None, None)
            }
            AttributionDim::Machine => {
                let lbl = hostnames
                    .get(&m_id)
                    .cloned()
                    .unwrap_or_else(|| m_id.clone());
                (m_id.clone(), lbl, None, Some(m_id.clone()), None)
            }
            AttributionDim::Project => {
                let key = project_key(&m_id, event.project.as_deref());
                let local = key.starts_with("local:").then(|| m_id.clone());
                let lbl = short_project_label(event.project.as_deref());
                (key, lbl, None, local, None)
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
                let day = scope.zone.to_datetime(event.timestamp).date().to_string();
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
        if entry.tool != row_tool {
            entry.tool = None;
        }
        entry.tokens = entry.tokens.saturating_add(&event.tokens);
        entry.sessions.insert(sessions.event_root(&m_id, &event));
        entry.events.push(event);
    }

    let priced_groups = grouped_prices(
        groups.iter().map(|(key, acc)| (key, acc.events.as_slice())),
        &catalog,
        total_cost_nanodollars,
    );
    let mut rows: Vec<AttributionRowDto> = groups
        .into_iter()
        .zip(priced_groups.into_values())
        .map(|((key, acc), priced)| {
            let row_tokens = acc.tokens.total();
            let share_bps = if total_cost_nanodollars > 0 {
                ratio_bps(priced.total_nanodollars, total_cost_nanodollars)
            } else {
                ratio_bps(row_tokens, total_tokens)
            };
            let day = if dim == AttributionDim::Day {
                Some(
                    scope
                        .bounds("day", acc.events[0].timestamp)
                        .map_err(|_| bad_request("invalid day range"))?,
                )
            } else {
                None
            };
            Ok(AttributionRowDto {
                key,
                start_us: day.map(|(start, _)| start),
                end_us: day.map(|(_, end)| end),
                label: acc.label,
                tool: acc.tool,
                machine_id: acc.machine_id,
                is_subagent: acc.is_subagent,
                tokens: acc.tokens,
                total_tokens: row_tokens,
                cost_nanodollars: priced.total_nanodollars,
                share_bps,
                unpriced_events: priced.unpriced_events,
                event_count: u64::try_from(acc.events.len()).unwrap_or(u64::MAX),
                session_count: u64::try_from(acc.sessions.len()).unwrap_or(u64::MAX),
                by_tool_nanodollars: super::ByToolNanodollars(priced.by_tool),
            })
        })
        .collect::<Result<_, Response>>()?;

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

    Ok(Json(AttributionResponseDto {
        group_by: dim.as_str(),
        range: scope.range,
        total_cost_nanodollars,
        total_tokens,
        rows,
    }))
}
