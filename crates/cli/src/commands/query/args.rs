use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::str::FromStr;

use jiff::Timestamp;
use jiff::civil::{Date, Time};
use jiff::tz::TimeZone;
use tokonomi_client::{ActivityFilter, AttributionDim, QueryClientError, SessionsFilter};

use crate::cli::{CliError, take_value};

#[derive(Clone, Debug, Default)]
pub(super) struct ConnectionOptions {
    pub hub_url: Option<String>,
    pub token: Option<String>,
    pub credentials_path: Option<PathBuf>,
    pub config_path: Option<PathBuf>,
    pub allow_insecure_http: bool,
}

#[derive(Clone, Debug)]
pub(super) struct Pagination {
    pub limit: Option<NonZeroUsize>,
    pub offset: usize,
}

#[derive(Clone, Debug)]
pub(super) struct QueryOptions {
    pub conn: ConnectionOptions,
    pub json: bool,
    pub pagination: Pagination,
    pub command: QueryCommand,
}

#[derive(Clone, Debug)]
pub(super) enum BoundInput {
    TimestampUs(i64),
    CalendarDate(Date),
}

#[derive(Clone, Debug, Default)]
pub(super) struct ActivityFilterSpec {
    pub filter: ActivityFilter,
    pub since: Option<BoundInput>,
    pub until: Option<BoundInput>,
}

impl ActivityFilterSpec {
    pub(super) fn has_calendar_bounds(&self) -> bool {
        matches!(self.since, Some(BoundInput::CalendarDate(_)))
            || matches!(self.until, Some(BoundInput::CalendarDate(_)))
    }

    pub(super) fn resolve_with_zone(mut self, zone: &TimeZone) -> Result<ActivityFilter, CliError> {
        let since_us = self
            .since
            .map(|bound| resolve_bound(bound, zone, false))
            .transpose()?;
        let until_us = self
            .until
            .map(|bound| resolve_bound(bound, zone, true))
            .transpose()?;
        if let (Some(start), Some(end)) = (since_us, until_us)
            && end <= start
        {
            return Err(CliError::Args("--until must be after --since".to_owned()));
        }
        self.filter.since_us = since_us;
        self.filter.until_us = until_us;
        Ok(self.filter)
    }
}

#[derive(Clone, Debug)]
pub(super) struct SessionsFilterSpec {
    pub activity: ActivityFilterSpec,
    pub query: Option<String>,
    pub measure: Option<String>,
    pub bucket_start_us: Option<i64>,
}

impl SessionsFilterSpec {
    pub(super) fn resolve_with_zone(self, zone: &TimeZone) -> Result<SessionsFilter, CliError> {
        Ok(SessionsFilter {
            activity: self.activity.resolve_with_zone(zone)?,
            query: self.query,
            measure: self.measure,
            bucket_start_us: self.bucket_start_us,
        })
    }
}

#[derive(Clone, Debug)]
pub(super) enum QueryCommand {
    AuthSet {
        hub_url: String,
    },
    AuthStatus,
    AuthClear,
    Overview {
        filter: ActivityFilterSpec,
    },
    Usage {
        group_by: AttributionDim,
        filter: ActivityFilterSpec,
    },
    Projects {
        filter: ActivityFilterSpec,
        search: Option<String>,
    },
    Billing {
        filter: ActivityFilterSpec,
    },
    Sessions {
        filter: SessionsFilterSpec,
    },
    SessionDetail {
        machine_id: String,
        session_id: String,
        tool: Option<String>,
    },
    Machines {
        filter: ActivityFilterSpec,
    },
    Progress,
    Subscriptions,
    Integrations,
    TraceSearch {
        filter: SessionsFilterSpec,
    },
    TraceSession {
        machine_id: String,
        session_id: String,
        tool: Option<String>,
    },
}

#[derive(Default)]
struct RawActivityFlags {
    range: Option<String>,
    since: Option<String>,
    until: Option<String>,
    interval: Option<String>,
    time_zone: Option<String>,
    tools: Vec<String>,
    machine_ids: Vec<String>,
    projects: Vec<String>,
    models: Vec<String>,
    providers: Vec<String>,
    subagents: Vec<String>,
}

impl RawActivityFlags {
    fn resolve(self) -> Result<ActivityFilterSpec, CliError> {
        if let Some(name) = self.time_zone.as_deref() {
            TimeZone::get(name)
                .map_err(|_| CliError::Args(format!("invalid time zone `{name}`")))?;
        }
        let since = self.since.as_deref().map(parse_bound_input).transpose()?;
        let until = self.until.as_deref().map(parse_bound_input).transpose()?;
        if self.range.is_some() && (since.is_some() || until.is_some()) {
            return Err(CliError::Args(
                "--range cannot be combined with --since or --until".to_owned(),
            ));
        }
        if since.is_some() != until.is_some() {
            return Err(CliError::Args(
                "--since and --until must be provided together".to_owned(),
            ));
        }
        if let (Some(BoundInput::TimestampUs(start)), Some(BoundInput::TimestampUs(end))) =
            (&since, &until)
            && end <= start
        {
            return Err(CliError::Args("--until must be after --since".to_owned()));
        }
        if let (Some(BoundInput::CalendarDate(start)), Some(BoundInput::CalendarDate(end))) =
            (&since, &until)
            && end < start
        {
            return Err(CliError::Args("--until must be after --since".to_owned()));
        }
        Ok(ActivityFilterSpec {
            filter: ActivityFilter {
                range: self.range,
                since_us: None,
                until_us: None,
                interval: self.interval,
                time_zone: self.time_zone,
                tools: self.tools,
                machine_ids: self.machine_ids,
                projects: self.projects,
                models: self.models,
                providers: self.providers,
                subagents: self.subagents,
            },
            since,
            until,
        })
    }
}

fn parse_bound_input(raw: &str) -> Result<BoundInput, CliError> {
    let trimmed = raw.trim();
    if let Ok(us) = trimmed.parse::<i64>() {
        Timestamp::from_microsecond(us)
            .map_err(|_| CliError::Args(format!("invalid timestamp `{raw}`")))?;
        return Ok(BoundInput::TimestampUs(us));
    }
    if let Ok(ts) = trimmed.parse::<Timestamp>() {
        return Ok(BoundInput::TimestampUs(ts.as_microsecond()));
    }
    if let Ok(date) = Date::strptime("%Y-%m-%d", trimmed) {
        return Ok(BoundInput::CalendarDate(date));
    }
    Err(CliError::Args(format!(
        "invalid timestamp or date `{raw}` (expected RFC3339, YYYY-MM-DD, or Unix microseconds)"
    )))
}

fn resolve_bound(bound: BoundInput, zone: &TimeZone, is_until: bool) -> Result<i64, CliError> {
    match bound {
        BoundInput::TimestampUs(us) => Ok(us),
        BoundInput::CalendarDate(date) => {
            let target = if is_until {
                date.tomorrow()
                    .map_err(|_| CliError::Args(format!("date out of range `{date}`")))?
            } else {
                date
            };
            let ts = zone
                .to_timestamp(target.to_datetime(Time::MIN))
                .map_err(|_| {
                    CliError::Args(format!("date cannot be resolved in time zone `{date}`"))
                })?;
            Ok(ts.as_microsecond())
        }
    }
}

fn split_flag(arg: &str) -> (&str, Option<String>) {
    match arg.split_once('=') {
        Some((flag, value)) if flag.starts_with('-') => (flag, Some(value.to_owned())),
        _ => (arg, None),
    }
}

fn flag_value(
    args: &[String],
    idx: &mut usize,
    flag: &str,
    inline: Option<String>,
) -> Result<String, CliError> {
    match inline {
        Some(v) => Ok(v),
        None => take_value(args, idx, flag),
    }
}

fn parse_common_flag(
    flag: &str,
    inline: Option<String>,
    args: &[String],
    idx: &mut usize,
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<bool, CliError> {
    match flag {
        "--hub" => conn.hub_url = Some(flag_value(args, idx, "--hub", inline)?),
        "--token" => conn.token = Some(flag_value(args, idx, "--token", inline)?),
        "--credentials" => {
            conn.credentials_path = Some(PathBuf::from(flag_value(
                args,
                idx,
                "--credentials",
                inline,
            )?))
        }
        "--config" => {
            conn.config_path = Some(PathBuf::from(flag_value(args, idx, "--config", inline)?))
        }
        "--allow-insecure-http" => conn.allow_insecure_http = true,
        "--json" => *json = true,
        "--limit" => {
            let val = flag_value(args, idx, "--limit", inline)?;
            pagination.limit =
                Some(val.parse().map_err(|_| {
                    CliError::Args("--limit requires a positive integer".to_owned())
                })?);
        }
        "--offset" => {
            let val = flag_value(args, idx, "--offset", inline)?;
            pagination.offset = val.parse().map_err(|_| {
                CliError::Args("--offset requires a non-negative integer".to_owned())
            })?;
        }
        _ => return Ok(false),
    }
    Ok(true)
}

fn parse_activity_flag(
    flag: &str,
    inline: Option<String>,
    args: &[String],
    idx: &mut usize,
    activity: &mut RawActivityFlags,
) -> Result<bool, CliError> {
    match flag {
        "--range" => activity.range = Some(flag_value(args, idx, "--range", inline)?),
        "--since" => activity.since = Some(flag_value(args, idx, "--since", inline)?),
        "--until" => activity.until = Some(flag_value(args, idx, "--until", inline)?),
        "--interval" => activity.interval = Some(flag_value(args, idx, "--interval", inline)?),
        "--time-zone" | "--tz" => {
            activity.time_zone = Some(flag_value(args, idx, flag, inline)?);
        }
        "--tool" => activity
            .tools
            .push(flag_value(args, idx, "--tool", inline)?),
        "--machine" | "--machine-id" => {
            activity
                .machine_ids
                .push(flag_value(args, idx, flag, inline)?);
        }
        "--project" => activity
            .projects
            .push(flag_value(args, idx, "--project", inline)?),
        "--model" => activity
            .models
            .push(flag_value(args, idx, "--model", inline)?),
        "--provider" => activity
            .providers
            .push(flag_value(args, idx, "--provider", inline)?),
        "--subagents" => activity
            .subagents
            .push(flag_value(args, idx, "--subagents", inline)?),
        "--subagents-only" => activity.subagents.push("only".to_owned()),
        "--exclude-subagents" => activity.subagents.push("exclude".to_owned()),
        _ => return Ok(false),
    }
    Ok(true)
}

pub(super) fn parse_query_args(args: &[String]) -> Result<QueryOptions, CliError> {
    let mut conn = ConnectionOptions::default();
    let mut json = false;
    let mut pagination = Pagination {
        limit: None,
        offset: 0,
    };

    // Allow connection/output flags before the subcommand as well as after it.
    let mut i = 0;
    let mut subcommand: Option<&str> = None;
    let mut remaining: Vec<String> = Vec::new();
    while i < args.len() {
        let arg = &args[i];
        if subcommand.is_none() {
            if arg.starts_with('-') {
                let (flag, inline) = split_flag(arg);
                if parse_common_flag(
                    flag,
                    inline,
                    args,
                    &mut i,
                    &mut conn,
                    &mut json,
                    &mut pagination,
                )? {
                    i += 1;
                    continue;
                }
                return Err(CliError::Args(format!(
                    "unknown option before `tokonomi query` subcommand: {flag}"
                )));
            }
            subcommand = Some(arg.as_str());
            i += 1;
            remaining.extend(args[i..].iter().cloned());
            break;
        }
        i += 1;
    }

    let Some(subcommand) = subcommand else {
        return Err(CliError::Args(
            "missing subcommand for `tokonomi query` (expected `overview`, `usage`, `projects`, `billing`, `sessions`, `session`, `machines`, `progress`, `subscriptions`, `integrations`, `traces`, or `auth`)"
                .to_owned(),
        ));
    };

    let command = match subcommand {
        "auth" => parse_auth(&remaining, &mut conn, &mut json, &mut pagination)?,
        "overview" => {
            let filter = parse_activity_only(
                "overview",
                &remaining,
                &mut conn,
                &mut json,
                &mut pagination,
            )?;
            QueryCommand::Overview { filter }
        }
        "usage" | "attribution" => parse_usage(&remaining, &mut conn, &mut json, &mut pagination)?,
        "projects" => parse_projects(&remaining, &mut conn, &mut json, &mut pagination)?,
        "billing" => {
            let filter =
                parse_activity_only("billing", &remaining, &mut conn, &mut json, &mut pagination)?;
            QueryCommand::Billing { filter }
        }
        "sessions" => parse_sessions(&remaining, &mut conn, &mut json, &mut pagination)?,
        "session" => parse_session_detail(&remaining, &mut conn, &mut json, &mut pagination)?,
        "machines" => {
            let filter = parse_activity_only(
                "machines",
                &remaining,
                &mut conn,
                &mut json,
                &mut pagination,
            )?;
            QueryCommand::Machines { filter }
        }
        "subscriptions" => {
            parse_no_extra(
                "subscriptions",
                &remaining,
                &mut conn,
                &mut json,
                &mut pagination,
            )?;
            QueryCommand::Subscriptions
        }
        "progress" => {
            parse_no_extra(
                "progress",
                &remaining,
                &mut conn,
                &mut json,
                &mut pagination,
            )?;
            QueryCommand::Progress
        }
        "integrations" => {
            parse_no_extra(
                "integrations",
                &remaining,
                &mut conn,
                &mut json,
                &mut pagination,
            )?;
            QueryCommand::Integrations
        }
        "traces" => parse_traces(&remaining, &mut conn, &mut json, &mut pagination)?,
        other => {
            return Err(CliError::Args(format!(
                "unknown subcommand `tokonomi query {other}` (run `tokonomi query --help`)"
            )));
        }
    };

    Ok(QueryOptions {
        conn,
        json,
        pagination,
        command,
    })
}

fn parse_auth(
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<QueryCommand, CliError> {
    let mut positionals = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline, args, &mut i, conn, json, pagination)? {
            i += 1;
            continue;
        }
        if args[i].starts_with('-') {
            return Err(CliError::Args(format!(
                "unknown argument for `tokonomi query auth`: {}",
                args[i]
            )));
        }
        positionals.push(args[i].clone());
        i += 1;
    }
    match positionals
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["set", hub_url] => Ok(QueryCommand::AuthSet {
            hub_url: (*hub_url).to_owned(),
        }),
        ["status"] => Ok(QueryCommand::AuthStatus),
        ["clear"] => Ok(QueryCommand::AuthClear),
        _ => Err(CliError::Args(
            "usage: tokonomi query auth <set <hub_url> [--token <tkq_...>] | status | clear>"
                .to_owned(),
        )),
    }
}

fn parse_no_extra(
    name: &str,
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<(), CliError> {
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline, args, &mut i, conn, json, pagination)? {
            i += 1;
            continue;
        }
        return Err(CliError::Args(format!(
            "unknown argument for `tokonomi query {name}`: {}",
            args[i]
        )));
    }
    Ok(())
}

fn parse_activity_only(
    name: &str,
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<ActivityFilterSpec, CliError> {
    let mut activity = RawActivityFlags::default();
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline.clone(), args, &mut i, conn, json, pagination)?
            || parse_activity_flag(flag, inline, args, &mut i, &mut activity)?
        {
            i += 1;
            continue;
        }
        return Err(CliError::Args(format!(
            "unknown argument for `tokonomi query {name}`: {}",
            args[i]
        )));
    }
    activity.resolve()
}

fn parse_usage(
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<QueryCommand, CliError> {
    let mut activity = RawActivityFlags::default();
    let mut group_by = AttributionDim::Project;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline.clone(), args, &mut i, conn, json, pagination)?
            || parse_activity_flag(flag, inline.clone(), args, &mut i, &mut activity)?
        {
            i += 1;
            continue;
        }
        if flag == "--by" {
            let val = flag_value(args, &mut i, "--by", inline)?;
            group_by = AttributionDim::from_str(&val)
                .map_err(|e: QueryClientError| CliError::Args(e.to_string()))?;
            i += 1;
            continue;
        }
        return Err(CliError::Args(format!(
            "unknown argument for `tokonomi query usage`: {}",
            args[i]
        )));
    }
    Ok(QueryCommand::Usage {
        group_by,
        filter: activity.resolve()?,
    })
}

fn parse_projects(
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<QueryCommand, CliError> {
    let mut activity = RawActivityFlags::default();
    let mut search = None;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline.clone(), args, &mut i, conn, json, pagination)?
            || parse_activity_flag(flag, inline.clone(), args, &mut i, &mut activity)?
        {
            i += 1;
            continue;
        }
        if matches!(flag, "--search" | "-q") {
            search = Some(flag_value(args, &mut i, flag, inline)?);
            i += 1;
            continue;
        }
        return Err(CliError::Args(format!(
            "unknown argument for `tokonomi query projects`: {}",
            args[i]
        )));
    }
    Ok(QueryCommand::Projects {
        filter: activity.resolve()?,
        search,
    })
}

fn parse_sessions(
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<QueryCommand, CliError> {
    if args.first().map(String::as_str) == Some("show") {
        return parse_session_detail(&args[1..], conn, json, pagination);
    }
    let mut activity = RawActivityFlags::default();
    let mut query = None;
    let mut measure = None;
    let mut bucket_start_us = None;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline.clone(), args, &mut i, conn, json, pagination)?
            || parse_activity_flag(flag, inline.clone(), args, &mut i, &mut activity)?
        {
            i += 1;
            continue;
        }
        match flag {
            "--search" | "-q" => query = Some(flag_value(args, &mut i, flag, inline)?),
            "--measure" => {
                let val = flag_value(args, &mut i, "--measure", inline)?;
                if !matches!(val.as_str(), "tokens" | "cost") {
                    return Err(CliError::Args(format!(
                        "invalid --measure `{val}`; expected `tokens` or `cost`"
                    )));
                }
                measure = Some(val);
            }
            "--bucket-start-us" => {
                let val = flag_value(args, &mut i, "--bucket-start-us", inline)?;
                bucket_start_us = Some(val.parse::<i64>().map_err(|_| {
                    CliError::Args(
                        "--bucket-start-us requires an integer microsecond timestamp".to_owned(),
                    )
                })?);
            }
            _ => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi query sessions`: {}",
                    args[i]
                )));
            }
        }
        i += 1;
    }
    Ok(QueryCommand::Sessions {
        filter: SessionsFilterSpec {
            activity: activity.resolve()?,
            query,
            measure,
            bucket_start_us,
        },
    })
}

fn parse_session_detail(
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<QueryCommand, CliError> {
    let mut positionals = Vec::new();
    let mut tool = None;
    let mut i = 0;
    while i < args.len() {
        let (flag, inline) = split_flag(&args[i]);
        if parse_common_flag(flag, inline.clone(), args, &mut i, conn, json, pagination)? {
            i += 1;
            continue;
        }
        if flag == "--tool" {
            tool = Some(flag_value(args, &mut i, "--tool", inline)?);
            i += 1;
            continue;
        }
        if args[i].starts_with('-') {
            return Err(CliError::Args(format!(
                "unknown argument for `tokonomi query session`: {}",
                args[i]
            )));
        }
        positionals.push(args[i].clone());
        i += 1;
    }
    if positionals.len() != 2 {
        return Err(CliError::Args(
            "usage: tokonomi query session <machine_id> <session_id> [--tool <id>] [--limit <N>] [--offset <N>] [--json]"
                .to_owned(),
        ));
    }
    Ok(QueryCommand::SessionDetail {
        machine_id: positionals[0].clone(),
        session_id: positionals[1].clone(),
        tool,
    })
}

fn parse_traces(
    args: &[String],
    conn: &mut ConnectionOptions,
    json: &mut bool,
    pagination: &mut Pagination,
) -> Result<QueryCommand, CliError> {
    let slice = if args.first().map(String::as_str) == Some("show") {
        &args[1..]
    } else {
        args
    };
    let mut activity = RawActivityFlags::default();
    let mut search = None;
    let mut measure = None;
    let mut bucket_start_us = None;
    let mut positionals = Vec::new();
    let mut i = 0;
    while i < slice.len() {
        let (flag, inline) = split_flag(&slice[i]);
        if parse_common_flag(flag, inline.clone(), slice, &mut i, conn, json, pagination)?
            || parse_activity_flag(flag, inline.clone(), slice, &mut i, &mut activity)?
        {
            i += 1;
            continue;
        }
        match flag {
            "--search" | "-q" => search = Some(flag_value(slice, &mut i, flag, inline)?),
            "--measure" => {
                let val = flag_value(slice, &mut i, "--measure", inline)?;
                if !matches!(val.as_str(), "tokens" | "cost") {
                    return Err(CliError::Args(format!(
                        "invalid --measure `{val}`; expected `tokens` or `cost`"
                    )));
                }
                measure = Some(val);
            }
            "--bucket-start-us" => {
                let val = flag_value(slice, &mut i, "--bucket-start-us", inline)?;
                bucket_start_us = Some(val.parse::<i64>().map_err(|_| {
                    CliError::Args(
                        "--bucket-start-us requires an integer microsecond timestamp".to_owned(),
                    )
                })?);
            }
            _ if slice[i].starts_with('-') => {
                return Err(CliError::Args(format!(
                    "unknown argument for `tokonomi query traces`: {}",
                    slice[i]
                )));
            }
            _ => positionals.push(slice[i].clone()),
        }
        i += 1;
    }

    if let Some(q) = search {
        if !positionals.is_empty() {
            return Err(CliError::Args(
                "cannot combine --search with <machine_id> <session_id>".to_owned(),
            ));
        }
        if q.trim().is_empty() {
            return Err(CliError::Args(
                "--search requires a non-empty query".to_owned(),
            ));
        }
        return Ok(QueryCommand::TraceSearch {
            filter: SessionsFilterSpec {
                activity: activity.resolve()?,
                query: Some(q),
                measure,
                bucket_start_us,
            },
        });
    }

    if positionals.len() == 2 {
        if activity.range.is_some()
            || activity.since.is_some()
            || activity.until.is_some()
            || activity.interval.is_some()
            || activity.time_zone.is_some()
            || !activity.machine_ids.is_empty()
            || !activity.projects.is_empty()
            || !activity.models.is_empty()
            || !activity.providers.is_empty()
            || !activity.subagents.is_empty()
            || activity.tools.len() > 1
            || measure.is_some()
            || bucket_start_us.is_some()
        {
            return Err(CliError::Args(
                "transcript retrieval accepts only <machine_id> <session_id> and optional single --tool"
                    .to_owned(),
            ));
        }
        return Ok(QueryCommand::TraceSession {
            machine_id: positionals[0].clone(),
            session_id: positionals[1].clone(),
            tool: activity.tools.into_iter().next(),
        });
    }

    Err(CliError::Args(
        "usage: tokonomi query traces --search <query> [filters] [--json] | tokonomi query traces <machine_id> <session_id> [--tool <id>] [--json]"
            .to_owned(),
    ))
}
