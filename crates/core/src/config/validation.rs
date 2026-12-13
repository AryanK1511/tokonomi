use regex::Regex;

use super::error::ConfigError;

const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

pub(super) struct ServerUrl<'a> {
    pub(super) https: bool,
    pub(super) host: &'a str,
    pub(super) port: Option<u16>,
}

pub(super) fn parse_server_url(url: &str) -> Result<ServerUrl<'_>, String> {
    let invalid = || format!("invalid server.url `{url}`");
    let (https, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("{}: scheme must be http or https", invalid()));
    };
    if rest.contains(['?', '#', '@']) {
        return Err(format!(
            "{}: userinfo, query, and fragment are not allowed",
            invalid()
        ));
    }
    let (authority, path) = rest.split_once('/').unwrap_or((rest, ""));
    if !path.is_empty() {
        return Err(format!("{}: path must be empty or `/`", invalid()));
    }
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']').ok_or_else(invalid)?;
        let (host, after) = authority.split_at(end + 1);
        match after {
            "" => (host, None),
            _ => (host, Some(after.strip_prefix(':').ok_or_else(invalid)?)),
        }
    } else {
        match authority.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (authority, None),
        }
    };
    if host.is_empty() {
        return Err(invalid());
    }
    let port = port
        .map(|p| p.parse::<u16>().map_err(|_| invalid()))
        .transpose()?;
    if !https && !LOOPBACK_HOSTS.contains(&host) {
        return Err(format!(
            "{}: http is only allowed for 127.0.0.1, localhost, or [::1]; use https for remote Machines",
            invalid()
        ));
    }
    Ok(ServerUrl { https, host, port })
}

pub(super) fn check_patterns(patterns: &[String]) -> Result<(), ConfigError> {
    for pattern in patterns {
        Regex::new(pattern).map_err(|e| {
            ConfigError::invalid(format!("invalid redaction pattern `{pattern}`: {e}"))
        })?;
    }
    Ok(())
}
