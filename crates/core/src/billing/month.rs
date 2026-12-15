use crate::config::ConfigError;
use jiff::{Timestamp, civil::Date, tz::TimeZone};

pub fn reporting_time_zone(
    configured: Option<&str>,
    requested: Option<&str>,
) -> Result<TimeZone, ConfigError> {
    let resolve = |zone: &str| {
        TimeZone::get(zone).map_err(|_| ConfigError::invalid(format!("invalid time_zone: {zone}")))
    };
    let browser = requested.map(resolve).transpose()?;
    Ok(configured
        .map(resolve)
        .transpose()?
        .or(browser)
        .unwrap_or(TimeZone::UTC))
}

#[derive(Clone, Debug)]
pub struct ReportingMonth {
    pub label: String,
    pub start: Timestamp,
    pub end: Timestamp,
    pub through: Timestamp,
    pub is_current: bool,
    pub(super) index: u32,
}

impl ReportingMonth {
    pub fn new(
        requested: Option<&str>,
        zone: &TimeZone,
        now: Timestamp,
    ) -> Result<Self, ConfigError> {
        let current = zone.to_datetime(now).strftime("%Y-%m").to_string();
        let month = requested.unwrap_or(&current);
        let invalid = || ConfigError::invalid("invalid month, expected YYYY-MM");
        let (year, number) = month.split_once('-').ok_or_else(invalid)?;
        if year.len() != 4
            || number.len() != 2
            || !year
                .bytes()
                .chain(number.bytes())
                .all(|b| b.is_ascii_digit())
        {
            return Err(invalid());
        }
        let first = Date::new(
            year.parse().map_err(|_| invalid())?,
            number.parse().map_err(|_| invalid())?,
            1,
        )
        .map_err(|_| invalid())?;
        let next = first.last_of_month().tomorrow().map_err(|_| invalid())?;
        let midnight = |date: Date| {
            zone.to_timestamp(date.at(0, 0, 0, 0))
                .map_err(|_| invalid())
        };
        let end = midnight(next)?;
        let last = Timestamp::from_microsecond(end.as_microsecond().saturating_sub(1))
            .map_err(|_| invalid())?;
        Ok(Self {
            label: month.to_owned(),
            start: midnight(first)?,
            end,
            through: now.min(last),
            is_current: month == current,
            index: u32::try_from(first.month() - 1).map_err(|_| invalid())?,
        })
    }
}

pub fn monthly_share(amount: u64, months: u32, index: u32) -> Option<u64> {
    if index >= months {
        return None;
    }
    let count = u64::from(months);
    Some(amount / count + u64::from(u64::from(index) < amount % count))
}
