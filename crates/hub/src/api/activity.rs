use std::collections::{BTreeMap, BTreeSet};

use axum::response::Response;
use jiff::{Timestamp, tz::TimeZone};
use tokonomi_core::{billing::reporting_time_zone, config::TokonomiConfig, model::Tool};
use tokonomi_store::SubagentFilter;
use tokonomi_store::hub::{HubUsageEvent, UsageQueryFilter};

use super::{DAY_US, bad_request, parse_range};
use crate::{HubState, error_response, store_err};

pub(super) struct Activity {
    pub config: TokonomiConfig,
    pub now_us: i64,
    pub range: &'static str,
    pub since_us: Option<i64>,
    pub until_us: i64,
    pub interval: &'static str,
    pub zone: TimeZone,
    options: BTreeMap<String, String>,
}

#[derive(Default)]
struct Filters {
    tools: BTreeSet<Tool>,
    machines: BTreeSet<String>,
    projects: BTreeSet<String>,
    models: BTreeSet<String>,
    providers: BTreeSet<String>,
    subagents: BTreeSet<bool>,
}

pub(super) fn project_key(machine: &str, project: Option<&str>) -> String {
    let Some(value) = project.map(str::trim).filter(|v| !v.is_empty()) else {
        return "unattributed".into();
    };
    // The collector emits a normalized host/repo for Git, or a local path.
    if value.contains('/') && !value.starts_with(['/', '~', '.']) && !value.contains(":/") {
        value.to_owned()
    } else {
        format!("local:{machine}:{value}")
    }
}

pub(super) fn provider_key(provider: Option<&str>) -> &str {
    provider
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or("unattributed")
}

// The store supports one value per dimension. Keep unions in matches().
fn single<T: Ord>(values: &BTreeSet<T>) -> Option<&T> {
    values.first().filter(|_| values.len() == 1)
}

impl Filters {
    fn matches(&self, row: &HubUsageEvent) -> bool {
        let e = &row.event;
        (self.tools.is_empty() || self.tools.contains(&e.tool))
            && (self.machines.is_empty() || self.machines.contains(&row.machine_id))
            && (self.models.is_empty() || self.models.contains(&e.model))
            && (self.subagents.is_empty() || self.subagents.contains(&e.is_subagent))
            && (self.providers.is_empty()
                || self.providers.contains(provider_key(e.provider.as_deref())))
            && (self.projects.is_empty()
                || self
                    .projects
                    .contains(&project_key(&row.machine_id, e.project.as_deref())))
    }
}

fn parse_bound(field: &str, raw: &str) -> Result<i64, Response> {
    let error = || bad_request(format!("invalid {field}"));
    let value = raw.parse::<i64>().map_err(|_| error())?;
    Timestamp::from_microsecond(value).map_err(|_| error())?;
    Ok(value)
}

impl Activity {
    pub(super) fn get(&self, key: &str) -> Option<&str> {
        self.options.get(key).map(String::as_str)
    }

    pub(super) fn load(
        state: &HubState,
        raw: Option<&str>,
        extra: &[&str],
    ) -> Result<(Self, Vec<HubUsageEvent>), Response> {
        let pairs: Vec<(String, String)> = serde_urlencoded::from_str(raw.unwrap_or_default())
            .map_err(|error| bad_request(error.to_string()))?;
        let mut filters = Filters::default();
        let mut options = BTreeMap::new();
        let mut all_tools = false;
        for (key, value) in pairs {
            let name = key.as_str();
            if value.trim().is_empty() && name != "q" {
                return Err(bad_request(format!("empty {key}")));
            }
            match name {
                "tool" => match state.parse_tool(Some(&value)).map_err(bad_request)? {
                    Some(tool) => {
                        filters.tools.insert(tool);
                    }
                    None => all_tools = true,
                },
                "machine_id" => {
                    filters.machines.insert(value);
                }
                "project" => {
                    filters.projects.insert(value);
                }
                "model" => {
                    filters.models.insert(value);
                }
                "provider" => {
                    filters.providers.insert(value);
                }
                "subagents" => match value.as_str() {
                    "all" => filters.subagents.extend([true, false]),
                    "only" | "true" => {
                        filters.subagents.insert(true);
                    }
                    "exclude" | "false" => {
                        filters.subagents.insert(false);
                    }
                    _ => return Err(bad_request("invalid subagents")),
                },
                _ if matches!(
                    name,
                    "range" | "interval" | "since_us" | "until_us" | "time_zone"
                ) || extra.contains(&name) =>
                {
                    if options.insert(key.clone(), value).is_some() {
                        return Err(bad_request(format!("repeated {key}")));
                    }
                }
                _ => return Err(bad_request(format!("unknown parameter {key}"))),
            }
        }
        if all_tools {
            filters.tools.clear();
        }
        if filters.machines.contains("all") {
            filters.machines.clear();
        }
        let get = |key: &str| options.get(key).map(String::as_str);
        let config = state.with_document(Clone::clone);
        let zone = reporting_time_zone(config.reporting_time_zone.as_deref(), get("time_zone"))
            .map_err(|e| bad_request(e.message))?;
        let now_us = state.clock.now_us();
        let (range, since_us, until_us) = match (get("range"), get("since_us"), get("until_us")) {
            (range, None, None) => {
                // The clock is sampled at microsecond precision. Include that last instant.
                let end = now_us.saturating_add(1);
                let (label, start) = parse_range(range, end).map_err(bad_request)?;
                (label, start, end)
            }
            (Some(_), _, _) => return Err(bad_request("range conflicts with explicit bounds")),
            (None, None, _) => return Err(bad_request("missing since_us")),
            (None, _, None) => return Err(bad_request("missing until_us")),
            (None, Some(start), Some(end)) => {
                let start = parse_bound("since_us", start)?;
                let end = parse_bound("until_us", end)?;
                if end <= start {
                    return Err(bad_request("until_us must follow since_us"));
                }
                ("custom", Some(start), end)
            }
        };
        let interval = match get("interval").unwrap_or("auto") {
            "auto" => match since_us.map(|start| until_us.saturating_sub(start)) {
                Some(us) if us <= DAY_US / 12 => "minute",
                Some(us) if us <= DAY_US => "hour",
                Some(us) if us <= 90 * DAY_US => "day",
                _ => "month",
            },
            raw => ["minute", "hour", "day", "week", "month"]
                .into_iter()
                .find(|name| *name == raw)
                .ok_or_else(|| bad_request("invalid interval"))?,
        };
        let mut events = state
            .store
            .query_usage_events(&UsageQueryFilter {
                since_us,
                until_us: Some(until_us),
                // Credit merging can change provider and amount, but never these fields.
                tool: single(&filters.tools).copied(),
                machine_id: single(&filters.machines).cloned(),
                subagents: match single(&filters.subagents) {
                    Some(true) => SubagentFilter::Only,
                    Some(false) => SubagentFilter::Exclude,
                    None => SubagentFilter::All,
                },
            })
            .map_err(|e| error_response(&store_err(e)))?;
        let credits = state
            .store
            .credits(false)
            .map_err(|e| error_response(&store_err(e)))?;
        events.retain_mut(|row| {
            credits.include(&row.machine_id, &mut row.event) && filters.matches(row)
        });
        Ok((
            Self {
                config,
                now_us,
                range,
                since_us,
                until_us,
                interval,
                zone,
                options,
            },
            events,
        ))
    }
}
