use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::QueryClientError;

const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];
const QUERY_TOKEN_PREFIX: &str = "tkq_";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct QueryCredentials {
    pub hub_url: String,
    pub token: String,
}

impl fmt::Debug for QueryCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QueryCredentials")
            .field("hub_url", &self.hub_url)
            .field("token", &"[REDACTED]")
            .finish()
    }
}

pub fn default_query_credentials_path() -> PathBuf {
    std::env::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("query-credentials.json")
}

pub fn validate_query_token(token: &str) -> Result<&str, QueryClientError> {
    let trimmed = token.trim();
    if !trimmed.starts_with(QUERY_TOKEN_PREFIX) || trimmed.len() <= QUERY_TOKEN_PREFIX.len() {
        return Err(QueryClientError::InvalidInput(
            "query token must start with `tkq_`".to_owned(),
        ));
    }
    if trimmed
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(QueryClientError::InvalidInput(
            "query token must not contain whitespace or control characters".to_owned(),
        ));
    }
    Ok(trimmed)
}

fn split_url(raw: &str) -> Result<(&str, &str, &str), QueryClientError> {
    let trimmed = raw.trim();
    let (scheme, rest) = if let Some(rest) = trimmed.strip_prefix("https://") {
        ("https", rest)
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        ("http", rest)
    } else {
        return Err(QueryClientError::InvalidInput(format!(
            "hub URL `{trimmed}` must start with http:// or https://"
        )));
    };
    if rest.is_empty() || rest.contains('?') || rest.contains('#') {
        return Err(QueryClientError::InvalidInput(format!(
            "invalid hub URL `{trimmed}`"
        )));
    }
    if rest
        .bytes()
        .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return Err(QueryClientError::InvalidInput(format!(
            "hub URL `{trimmed}` must not contain whitespace or control characters"
        )));
    }
    let (authority, path) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, ""),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(QueryClientError::InvalidInput(format!(
            "invalid hub authority in `{trimmed}`"
        )));
    }
    Ok((scheme, authority, path.trim_end_matches('/')))
}

fn split_authority(authority: &str) -> Result<(&str, Option<u16>), QueryClientError> {
    let (host, port_part) = if authority.starts_with('[') {
        let end = authority.find(']').ok_or_else(|| {
            QueryClientError::InvalidInput(format!("invalid IPv6 host in `{authority}`"))
        })?;
        authority.split_at(end + 1)
    } else {
        authority.split_at(authority.find(':').unwrap_or(authority.len()))
    };
    if host.is_empty() {
        return Err(QueryClientError::InvalidInput(format!(
            "missing host in `{authority}`"
        )));
    }
    let port = if port_part.is_empty() {
        None
    } else {
        let raw_port = port_part.strip_prefix(':').ok_or_else(|| {
            QueryClientError::InvalidInput(format!("invalid port in `{authority}`"))
        })?;
        let parsed = raw_port.parse::<u16>().map_err(|_| {
            QueryClientError::InvalidInput(format!("invalid port `{raw_port}` in `{authority}`"))
        })?;
        Some(parsed)
    };
    Ok((host, port))
}

pub fn normalize_hub_url(raw: &str) -> Result<String, QueryClientError> {
    let (scheme, authority, path) = split_url(raw)?;
    let _ = split_authority(authority)?;
    Ok(format!("{scheme}://{authority}{path}"))
}

fn canonical_origin(raw: &str) -> Result<(String, String, u16, String), QueryClientError> {
    let (scheme, authority, path) = split_url(raw)?;
    let (host, explicit_port) = split_authority(authority)?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    let port = explicit_port.unwrap_or(default_port);
    Ok((
        scheme.to_owned(),
        host.to_ascii_lowercase(),
        port,
        path.to_owned(),
    ))
}

pub fn same_hub_origin(a: &str, b: &str) -> Result<bool, QueryClientError> {
    Ok(canonical_origin(a)? == canonical_origin(b)?)
}

pub fn check_transport(hub_url: &str, allow_insecure_http: bool) -> Result<(), QueryClientError> {
    let (scheme, authority, _) = split_url(hub_url)?;
    let (host, _) = split_authority(authority)?;
    if scheme == "https" {
        return Ok(());
    }
    let is_loopback = LOOPBACK_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host));
    if allow_insecure_http || is_loopback {
        Ok(())
    } else {
        Err(QueryClientError::InsecureTransport(hub_url.to_owned()))
    }
}

pub fn load_query_credentials(path: &Path) -> Result<Option<QueryCredentials>, QueryClientError> {
    if !path.exists() {
        return Ok(None);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let meta = fs::metadata(path).map_err(|e| QueryClientError::Io(e.to_string()))?;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(QueryClientError::InsecurePermissions(path.to_path_buf()));
        }
    }
    let raw = fs::read_to_string(path).map_err(|e| QueryClientError::Io(e.to_string()))?;
    let mut creds: QueryCredentials =
        serde_json::from_str(&raw).map_err(|e| QueryClientError::Decode(e.to_string()))?;
    creds.hub_url = normalize_hub_url(&creds.hub_url)?;
    creds.token = validate_query_token(&creds.token)?.to_owned();
    Ok(Some(creds))
}

pub fn save_query_credentials(
    path: &Path,
    hub_url: &str,
    token: &str,
    allow_insecure_http: bool,
) -> Result<QueryCredentials, QueryClientError> {
    let hub_url = normalize_hub_url(hub_url)?;
    check_transport(&hub_url, allow_insecure_http)?;
    let token = validate_query_token(token)?.to_owned();
    let creds = QueryCredentials { hub_url, token };
    let serialized =
        serde_json::to_string_pretty(&creds).map_err(|e| QueryClientError::Io(e.to_string()))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent).map_err(|e| QueryClientError::Io(e.to_string()))?;
    }
    let tmp = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let write_res = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(serialized.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()
        })
        .map_err(|e| QueryClientError::Io(e.to_string()));
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(QueryClientError::Io(err.to_string()));
    }
    Ok(creds)
}

pub fn clear_query_credentials(path: &Path) -> Result<bool, QueryClientError> {
    if !path.exists() {
        return Ok(false);
    }
    fs::remove_file(path).map_err(|e| QueryClientError::Io(e.to_string()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn origin_matching_normalizes_case_and_default_ports() {
        assert!(
            same_hub_origin("https://Hub.Example.com:443/", "https://hub.example.com").unwrap()
        );
        assert!(same_hub_origin("http://localhost:80/sub/", "http://LOCALHOST/sub").unwrap());
        assert!(!same_hub_origin("https://hub.example.com", "https://other.example.com").unwrap());
        assert!(!same_hub_origin("http://127.0.0.1:4193", "http://127.0.0.1:9999").unwrap());
    }

    #[test]
    fn transport_allows_https_and_loopback_only_by_default() {
        assert!(check_transport("https://hub.example.com", false).is_ok());
        assert!(check_transport("http://127.0.0.1:4193", false).is_ok());
        assert!(check_transport("http://localhost:4193", false).is_ok());
        assert!(check_transport("http://[::1]:4193", false).is_ok());
        assert!(matches!(
            check_transport("http://hub.example.com:4193", false),
            Err(QueryClientError::InsecureTransport(_))
        ));
        assert!(check_transport("http://hub.example.com:4193", true).is_ok());
    }
}
