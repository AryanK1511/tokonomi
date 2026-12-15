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
    pub start: Timestamp,
    pub end: Timestamp,
}

impl ReportingMonth {
    pub fn new(month: &str, zone: &TimeZone) -> Result<Self, ConfigError> {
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
        Ok(Self {
            start: midnight(first)?,
            end: midnight(next)?,
        })
    }
}
