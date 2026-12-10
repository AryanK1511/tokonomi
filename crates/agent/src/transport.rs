use std::fs::{self, OpenOptions};
use std::io::Write as _;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use thiserror::Error;

pub const ENROLL_PATH: &str = "/api/v1/enroll";
pub const INGEST_PATH: &str = "/api/v1/ingest";
pub const TRACES_CHUNKS_PATH: &str = "/api/v1/traces/chunks";

const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];
static CURL_CFG_SEQ: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HubResponse {
    pub status: u16,
    pub body: Vec<u8>,
}

impl HubResponse {
    pub fn body_text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum TransportError {
    #[error(
        "refusing to send credentials over insecure URL `{0}`; use https:// or pass --allow-insecure-http"
    )]
    InsecureUrl(String),
    #[error("invalid hub URL `{0}`")]
    InvalidUrl(String),
    #[error("hub transport failed: {0}")]
    RequestFailed(String),
}

pub trait HubTransport: Send + Sync {
    fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &[u8],
    ) -> Result<HubResponse, TransportError>;

    fn post_binary(
        &self,
        url: &str,
        bearer: Option<&str>,
        content_type: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HubResponse, TransportError>;
}

#[derive(Clone, Debug)]
pub struct CurlHubTransport {
    pub timeout: Duration,
    pub curl_bin: String,
}

impl Default for CurlHubTransport {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(30),
            curl_bin: "curl".to_owned(),
        }
    }
}

fn find_header_end(buf: &[u8]) -> Option<(usize, usize)> {
    let crlf = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|i| (i, i + 4));
    let lf = buf
        .windows(2)
        .position(|w| w == b"\n\n")
        .map(|i| (i, i + 2));
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(if a.0 <= b.0 { a } else { b }),
        (a, b) => a.or(b),
    }
}

fn parse_http_response(raw: &[u8]) -> Result<HubResponse, TransportError> {
    let mut rest = raw;
    let mut last_status: Option<u16> = None;

    while rest.starts_with(b"HTTP/") {
        let Some((hdr_end, body_start)) = find_header_end(rest) else {
            return Err(TransportError::RequestFailed(
                "incomplete HTTP response headers".to_owned(),
            ));
        };
        let header_str = String::from_utf8_lossy(&rest[..hdr_end]);
        let status_line = header_str.lines().next().unwrap_or_default();
        let status = status_line
            .split_whitespace()
            .nth(1)
            .and_then(|code| code.parse::<u16>().ok())
            .ok_or_else(|| {
                TransportError::RequestFailed(format!("invalid HTTP status line: {status_line}"))
            })?;
        last_status = Some(status);
        rest = &rest[body_start..];
    }

    let status = last_status
        .ok_or_else(|| TransportError::RequestFailed("missing HTTP response status".to_owned()))?;
    Ok(HubResponse {
        status,
        body: rest.to_vec(),
    })
}

fn escape_curl_config_value(val: &str) -> String {
    let mut escaped = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\r' | '\n' => {}
            _ => escaped.push(ch),
        }
    }
    escaped
}

impl CurlHubTransport {
    fn execute_post(
        &self,
        url: &str,
        bearer: Option<&str>,
        content_type: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        let secs = self.timeout.as_secs().max(1).to_string();
        let mut cmd = Command::new(&self.curl_bin);
        cmd.args([
            "-sS",
            "--connect-timeout",
            &secs,
            "--max-time",
            &secs,
            "-i",
            "-X",
            "POST",
            "-H",
            &format!("Content-Type: {content_type}"),
            "--data-binary",
            "@-",
        ]);

        for (k, v) in headers {
            cmd.arg("-H").arg(format!("{k}: {v}"));
        }

        let mut auth_cfg_path = None;
        if let Some(secret) = bearer {
            let seq = CURL_CFG_SEQ.fetch_add(1, Ordering::Relaxed);
            let cfg_path = std::env::temp_dir()
                .join(format!("tokonomi-curl-{}-{seq}.cfg", std::process::id()));
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt as _;
                opts.mode(0o600);
            }
            let mut file = opts
                .open(&cfg_path)
                .map_err(|e| TransportError::RequestFailed(e.to_string()))?;
            let header_val = escape_curl_config_value(&format!("Authorization: Bearer {secret}"));
            writeln!(file, "header = \"{header_val}\"")
                .map_err(|e| TransportError::RequestFailed(e.to_string()))?;
            cmd.arg("-K").arg(&cfg_path);
            auth_cfg_path = Some(cfg_path);
        }

        cmd.arg("--").arg(url);
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        let result = (|| {
            let mut child = cmd
                .spawn()
                .map_err(|e| TransportError::RequestFailed(format!("failed to spawn curl: {e}")))?;
            if let Some(mut stdin) = child.stdin.take() {
                stdin.write_all(body).map_err(|e| {
                    TransportError::RequestFailed(format!("failed to write request body: {e}"))
                })?;
            }
            let output = child
                .wait_with_output()
                .map_err(|e| TransportError::RequestFailed(format!("curl wait failed: {e}")))?;
            if !output.status.success() {
                let stderr = String::from_utf8_lossy(&output.stderr);
                return Err(TransportError::RequestFailed(format!(
                    "curl exited with failure: {}",
                    stderr.trim()
                )));
            }
            parse_http_response(&output.stdout)
        })();

        if let Some(cfg_path) = auth_cfg_path {
            let _ = fs::remove_file(cfg_path);
        }

        result
    }
}

impl HubTransport for CurlHubTransport {
    fn post_json(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        self.execute_post(url, bearer, "application/json", &[], json_body)
    }

    fn post_binary(
        &self,
        url: &str,
        bearer: Option<&str>,
        content_type: &str,
        headers: &[(&str, &str)],
        body: &[u8],
    ) -> Result<HubResponse, TransportError> {
        self.execute_post(url, bearer, content_type, headers, body)
    }
}

fn parse_authority_host(rest: &str) -> Option<&str> {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.is_empty() {
        return None;
    }
    let (host, port) = if authority.starts_with('[') {
        let end = authority.find(']')?;
        authority.split_at(end + 1)
    } else {
        authority.split_at(authority.find(':').unwrap_or(authority.len()))
    };
    if host.is_empty() {
        return None;
    }
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if !port_ok {
        return None;
    }
    Some(host)
}

fn is_loopback_http(rest: &str) -> bool {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    parse_authority_host(rest)
        .is_some_and(|host| LOOPBACK_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host)))
}

pub fn validate_hub_url(url: &str, allow_insecure_http: bool) -> Result<String, TransportError> {
    let trimmed = url.trim().trim_end_matches('/');
    if let Some(rest) = trimmed.strip_prefix("https://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty() {
            return Err(TransportError::InvalidUrl(url.to_owned()));
        }
        return Ok(trimmed.to_owned());
    }
    if let Some(rest) = trimmed.strip_prefix("http://") {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        if authority.is_empty() {
            return Err(TransportError::InvalidUrl(url.to_owned()));
        }
        if is_loopback_http(rest) || allow_insecure_http {
            return Ok(trimmed.to_owned());
        }
        return Err(TransportError::InsecureUrl(url.to_owned()));
    }
    Err(TransportError::InvalidUrl(url.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn header_end_picks_earliest_separator_and_port_must_be_digits() {
        assert_eq!(find_header_end(b"H\n\nbody\r\n\r\n"), Some((1, 3)));
        assert_eq!(parse_authority_host("h:"), None);
        assert_eq!(parse_authority_host("h:8a"), None);
        assert_eq!(parse_authority_host("h:80/x"), Some("h"));
    }

    #[test]
    fn parse_http_response_handles_continue_and_crlf_or_lf() -> Result<(), TransportError> {
        let raw = b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        let resp = parse_http_response(raw)?;
        assert_eq!(resp.status, 200);
        assert_eq!(resp.body_text(), "{\"ok\":true}");

        let lf_raw = b"HTTP/1.1 201 Created\n\ncreated";
        let resp2 = parse_http_response(lf_raw)?;
        assert_eq!(resp2.status, 201);
        assert_eq!(resp2.body_text(), "created");

        assert!(parse_http_response(b"not http").is_err());
        assert!(parse_http_response(b"HTTP/1.1 200 OK\r\nno-end").is_err());
        Ok(())
    }

    #[test]
    fn escape_curl_config_value_strips_newlines_and_escapes_quotes() {
        assert_eq!(escape_curl_config_value("a\"b\\c\r\nd"), "a\\\"b\\\\cd");
    }

    #[cfg(unix)]
    #[test]
    fn curl_hub_transport_executes_json_binary_and_propagates_failure()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::TempDir::new()?;

        let ok_script = dir.path().join("fake-curl-ok.sh");
        std::fs::write(
            &ok_script,
            "#!/bin/sh\ncat >/dev/null\nprintf 'HTTP/1.1 200 OK\\r\\n\\r\\n{\"ok\":true}'\n",
        )?;
        std::fs::set_permissions(&ok_script, std::fs::Permissions::from_mode(0o755))?;

        let transport = CurlHubTransport {
            timeout: Duration::from_secs(5),
            curl_bin: ok_script.to_string_lossy().into_owned(),
        };
        let r1 = transport.post_json("https://hub.example.com/api", Some("tks_abc"), b"{}")?;
        assert_eq!(r1.status, 200);
        assert_eq!(r1.body_text(), "{\"ok\":true}");

        let r2 = transport.post_binary(
            "https://hub.example.com/api",
            None,
            "application/zstd",
            &[("X-Test", "1")],
            b"bin",
        )?;
        assert_eq!(r2.status, 200);

        let fail_script = dir.path().join("fake-curl-fail.sh");
        std::fs::write(&fail_script, "#!/bin/sh\necho 'boom' >&2\nexit 22\n")?;
        std::fs::set_permissions(&fail_script, std::fs::Permissions::from_mode(0o755))?;
        let bad_transport = CurlHubTransport {
            timeout: Duration::from_secs(5),
            curl_bin: fail_script.to_string_lossy().into_owned(),
        };
        let err = bad_transport.post_json("https://hub.example.com/api", None, b"{}");
        assert!(matches!(err, Err(TransportError::RequestFailed(_))));
        Ok(())
    }
}
