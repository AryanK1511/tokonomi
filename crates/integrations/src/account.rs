//! Fixed, read-only Provider requests and sanitized measurements. Behavior in spec/agent.md.

use base64::{Engine, engine::general_purpose::STANDARD};
use jiff::Timestamp;
use serde_json::Value;
use tokonomi_core::accounts::Measurement;
use tokonomi_core::billing::month_window;
use tokonomi_core::model::Tool;

pub trait AccountTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Option<&str>,
    ) -> Result<(u16, String), String>;
}

#[derive(Debug)]
pub struct Provider {
    pub id: Tool,
    pub name: &'static str,
    pub color: &'static str,
    pub logo: &'static [u8],
    pub access: &'static str,
    pub scope: &'static str,
    pub(crate) fetch: fn(&Context<'_>) -> PollResult,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PollError {
    Expired,
    Unavailable,
    Invalid,
}

pub(crate) type PollResult = Result<Vec<Measurement>, PollError>;

#[derive(Copy, Clone)]
pub(crate) enum Auth {
    Bearer,
    ApiKey,
    Raw,
    Basic,
    ServiceKey,
}

pub(crate) struct Context<'a> {
    pub(crate) scope: &'a str,
    pub(crate) month: String,
    pub(crate) start: Timestamp,
    pub(crate) now: Timestamp,
    pub(crate) secret: &'a str,
    transport: &'a dyn AccountTransport,
}

impl Provider {
    pub fn inventory(&self, include_logo: bool) -> tokonomi_core::inventory::InventoryItem {
        use tokonomi_core::inventory::{Capability, IntegrationStatus, InventoryItem};
        InventoryItem {
            id: self.id,
            name: self.name.to_owned(),
            color: self.color.to_owned(),
            icon: if include_logo { self.icon() } else { None },
            capabilities: vec![Capability::Account],
            status: IntegrationStatus::Missing,
            last_success_us: None,
            error: None,
        }
    }

    fn icon(&self) -> Option<String> {
        (!self.logo.is_empty()).then(|| crate::icons::data_url(self.logo))
    }

    pub fn accepts_scope(&self, scope: Option<&str>) -> bool {
        if self.scope.is_empty() {
            return scope.is_none();
        }
        scope.is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        })
    }

    pub fn poll(
        &self,
        transport: &dyn AccountTransport,
        scope: Option<&str>,
        secret: &str,
        now: Timestamp,
    ) -> PollResult {
        if !self.accepts_scope(scope) || !valid_secret(secret) {
            return Err(PollError::Invalid);
        }
        let month = now.strftime("%Y-%m").to_string();
        let (start, _) = month_window(&month).ok_or(PollError::Invalid)?;
        let ctx = Context {
            scope: scope.unwrap_or_default(),
            month,
            start,
            now,
            secret,
            transport,
        };
        let measured = (self.fetch)(&ctx)?;
        if measured.is_empty() {
            return Err(PollError::Invalid);
        }
        Ok(measured)
    }
}

pub fn valid_secret(secret: &str) -> bool {
    !secret.is_empty() && secret.len() <= 8192 && secret.bytes().all(|b| b.is_ascii_graphic())
}

impl Context<'_> {
    pub(crate) fn get(&self, url: &str, auth: Auth) -> Result<Value, PollError> {
        self.request(url, auth, &[], None)
    }
    pub(crate) fn post(&self, url: &str, auth: Auth, body: Value) -> Result<Value, PollError> {
        self.request(url, auth, &[], Some(body))
    }
    pub(crate) fn request(
        &self,
        url: &str,
        auth: Auth,
        extra: &[(&str, &str)],
        body: Option<Value>,
    ) -> Result<Value, PollError> {
        let mut headers = Vec::new();
        match auth {
            Auth::Bearer => headers.push(("Authorization", format!("Bearer {}", self.secret))),
            Auth::ApiKey => headers.push(("x-api-key", self.secret.to_owned())),
            Auth::Raw => headers.push(("Authorization", self.secret.to_owned())),
            Auth::Basic => headers.push((
                "Authorization",
                format!("Basic {}", STANDARD.encode(format!("{}:", self.secret))),
            )),
            Auth::ServiceKey => {}
        }
        for &(k, v) in extra {
            headers.push((k, v.to_owned()));
        }
        let method = if body.is_some() {
            headers.push(("Content-Type", "application/json".to_owned()));
            "POST"
        } else {
            "GET"
        };
        let body = body.map(|v| v.to_string());
        let (code, data) = self
            .transport
            .request(method, url, &headers, body.as_deref())
            .map_err(|_| PollError::Unavailable)?;
        match code {
            401 | 403 => Err(PollError::Expired),
            200 if data.len() <= 8 * 1024 * 1024 => {
                serde_json::from_str(&data).map_err(|_| PollError::Invalid)
            }
            _ => Err(PollError::Unavailable),
        }
    }

    pub(crate) fn validate_window(
        &self,
        start: Timestamp,
        end: Timestamp,
    ) -> Result<(), PollError> {
        // A daily bucket can extend to the next UTC midnight, including the first of next month.
        let today = jiff::tz::TimeZone::UTC.to_datetime(self.now).date();
        let tomorrow = today.tomorrow().map_err(|_| PollError::Invalid)?;
        if start < self.start
            || start > self.now
            || end <= start
            || jiff::tz::TimeZone::UTC.to_datetime(end) > tomorrow.at(0, 0, 0, 0)
        {
            return Err(PollError::Invalid);
        }
        Ok(())
    }

    pub(crate) fn daily_rows<'a>(&self, data: &'a Value) -> Result<&'a [Value], PollError> {
        let rows = rows(data)?;
        let mut seen = std::collections::BTreeSet::new();
        let start = jiff::tz::TimeZone::UTC.to_datetime(self.start).date();
        let today = jiff::tz::TimeZone::UTC.to_datetime(self.now).date();
        for row in rows {
            let date = row["date"]
                .as_str()
                .filter(|s| s.len() == 10)
                .and_then(|s| s.parse::<jiff::civil::Date>().ok())
                .ok_or(PollError::Invalid)?;
            if date < start || date > today || !seen.insert(date) {
                return Err(PollError::Invalid);
            }
        }
        Ok(rows)
    }

    pub(crate) fn monthly(&self, label: &str, unit: &str, value: String) -> Measurement {
        let mut m = measurement(label, unit, value);
        m.month = Some(self.month.clone());
        m
    }
}

pub(crate) fn measurement(label: &str, unit: &str, value: String) -> Measurement {
    Measurement {
        label: label.into(),
        unit: unit.into(),
        value,
        reset_at: None,
        reset_interval: None,
        month: None,
    }
}

pub(crate) fn reset(v: &Value) -> Result<Option<String>, PollError> {
    if v.is_null() {
        return Ok(None);
    }
    Ok(Some(
        v.as_str()
            .ok_or(PollError::Invalid)?
            .parse::<Timestamp>()
            .map_err(|_| PollError::Invalid)?
            .to_string(),
    ))
}

pub(crate) fn currency(v: &Value) -> Result<&str, PollError> {
    v.as_str()
        .filter(|s| s.len() == 3 && s.bytes().all(|b| b.is_ascii_uppercase()))
        .ok_or(PollError::Invalid)
}

pub(crate) fn integer(v: &Value) -> Result<u64, PollError> {
    v.as_u64().ok_or(PollError::Invalid)
}

pub(crate) fn rows(v: &Value) -> Result<&[Value], PollError> {
    v.as_array().map(Vec::as_slice).ok_or(PollError::Invalid)
}

const SCALE: u128 = 1_000_000_000;

// Provider numbers are decoded losslessly. Reject excess precision instead of rounding
// balances, fractional credits or costs into an apparent payment.
pub(crate) fn nanos(v: &Value) -> Result<u128, PollError> {
    let raw = match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.to_string(),
        _ => return Err(PollError::Invalid),
    };
    let (whole, frac) = raw.split_once('.').unwrap_or((&raw, ""));
    if whole.is_empty()
        || raw.ends_with('.')
        || !whole
            .bytes()
            .chain(frac.bytes())
            .all(|b| b.is_ascii_digit())
    {
        return Err(PollError::Invalid);
    }
    let frac = frac.trim_end_matches('0');
    if frac.len() > 9 {
        return Err(PollError::Invalid);
    }
    let fraction = format!("{frac:0<9}")
        .parse::<u128>()
        .map_err(|_| PollError::Invalid)?;
    whole
        .parse::<u128>()
        .ok()
        .and_then(|n| n.checked_mul(SCALE))
        .and_then(|n| n.checked_add(fraction))
        .ok_or(PollError::Invalid)
}

pub(crate) fn format_nanos(n: u128) -> String {
    format!("{}.{:09}", n / SCALE, n % SCALE)
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

pub(crate) fn decimal(v: &Value) -> Result<String, PollError> {
    Ok(format_nanos(nanos(v)?))
}

pub(crate) fn sum_values(
    mut values: impl Iterator<Item = Result<u128, PollError>>,
) -> Result<u128, PollError> {
    values.try_fold(0u128, |total, v| {
        total.checked_add(v?).ok_or(PollError::Invalid)
    })
}
