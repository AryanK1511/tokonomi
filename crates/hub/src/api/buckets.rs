use std::collections::BTreeMap;

use axum::response::Response;
use jiff::{Timestamp, ToSpan};
use serde::Serialize;
use tokonomi_core::{
    model::{Tool, UsageEvent},
    pricing::{ConfiguredPrices, grouped_prices},
};
use tokonomi_store::hub::HubUsageEvent;
use ts_rs::TS;

use super::{ByToolNanodollars, activity::Activity, bad_request};

#[derive(Serialize, TS)]
#[ts(rename = "BurnPoint")]
pub(super) struct BurnPointDto {
    bucket: String,
    #[ts(type = "number")]
    pub start_us: i64,
    #[ts(type = "number")]
    pub end_us: i64,
    event_count: usize,
    unpriced_events: u64,
    by_tool_nanodollars: ByToolNanodollars,
    #[ts(type = "Record<string, number | bigint>")]
    by_tool_tokens: BTreeMap<Tool, u64>,
    #[ts(type = "number | bigint")]
    pub total_nanodollars: u64,
    #[ts(type = "number | bigint")]
    total_tokens: u64,
}

impl Activity {
    pub(super) fn bounds(
        &self,
        interval: &str,
        timestamp: Timestamp,
    ) -> Result<(i64, i64), jiff::Error> {
        let zone = &self.zone;
        let (start, end) = match interval {
            "minute" | "hour" => {
                // Floor in the offset at this instant, preserving both copies of a repeated hour.
                let size = if interval == "minute" {
                    60_000_000
                } else {
                    3_600_000_000
                };
                let us = timestamp.as_microsecond();
                let offset = i64::from(zone.to_offset(timestamp).seconds()) * 1_000_000;
                let mut start = us - (us + offset).rem_euclid(size);
                let mut end = start + size;
                // Some zones (e.g. Lord Howe) change offset partway through a local hour.
                if let Some(t) = zone.following(Timestamp::from_microsecond(start)?).next() {
                    let boundary = t.timestamp().as_microsecond();
                    if boundary <= us {
                        start = boundary;
                    } else {
                        end = end.min(boundary);
                    }
                }
                (start, end)
            }
            _ => {
                let date = zone.to_datetime(timestamp).date();
                let (first, next) = match interval {
                    "week" => {
                        let monday =
                            date.checked_sub(date.weekday().to_monday_zero_offset().days())?;
                        (monday, monday.checked_add(7.days())?)
                    }
                    "month" => (date.first_of_month(), date.last_of_month().tomorrow()?),
                    _ => (date, date.tomorrow()?),
                };
                (
                    zone.to_timestamp(first.at(0, 0, 0, 0))?.as_microsecond(),
                    zone.to_timestamp(next.at(0, 0, 0, 0))?.as_microsecond(),
                )
            }
        };
        Ok((
            start.max(self.since_us.unwrap_or(start)),
            end.min(self.until_us),
        ))
    }

    pub(super) fn series(
        &self,
        rows: &[HubUsageEvent],
        catalog: &ConfiguredPrices,
        total: u64,
    ) -> Result<Vec<BurnPointDto>, Response> {
        let mut groups = BTreeMap::<(i64, i64), Vec<&UsageEvent>>::new();
        let mut bounds = (0, 0);
        for row in rows {
            let time = row.event.timestamp.as_microsecond();
            if !(bounds.0..bounds.1).contains(&time) {
                bounds = self
                    .bounds(self.interval, row.event.timestamp)
                    .map_err(|_| bad_request("interval outside supported dates"))?;
            }
            groups.entry(bounds).or_default().push(&row.event);
        }
        let prices = grouped_prices(
            groups
                .iter()
                .map(|(key, events)| (key, events.iter().copied())),
            catalog,
            total,
        );
        let mut points = Vec::with_capacity(groups.len());
        for (((start_us, end_us), events), cost) in groups.into_iter().zip(prices.into_values()) {
            let event_count = events.len();
            let mut by_tool_tokens = BTreeMap::new();
            for event in events {
                let sum = by_tool_tokens.entry(event.tool).or_insert(0u64);
                *sum = sum.saturating_add(event.tokens.total());
            }
            let instant = Timestamp::from_microsecond(start_us)
                .map_err(|_| bad_request("invalid bucket start"))?;
            let local = self.zone.to_datetime(instant);
            let bucket = match self.interval {
                "minute" | "hour" => format!(
                    "{} {}",
                    local.strftime("%Y-%m-%d %H:%M"),
                    self.zone.to_offset(instant)
                ),
                "month" => local.strftime("%Y-%m").to_string(),
                _ => local.date().to_string(),
            };
            points.push(BurnPointDto {
                start_us,
                end_us,
                bucket,
                event_count,
                unpriced_events: cost.unpriced_events,
                total_nanodollars: cost.total_nanodollars,
                by_tool_nanodollars: ByToolNanodollars(cost.by_tool),
                total_tokens: by_tool_tokens
                    .values()
                    .copied()
                    .fold(0, u64::saturating_add),
                by_tool_tokens,
            });
        }
        Ok(points)
    }
}
