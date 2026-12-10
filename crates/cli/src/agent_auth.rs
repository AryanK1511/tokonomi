use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde::{Deserialize, Serialize};
use serde_json::json;
use thiserror::Error;
use tokonomi_core::config::CollectionPolicy;

use crate::config::home_dir;

const ENROLL_PATH: &str = "/api/v1/agent/enroll";
const LOOPBACK_HOSTS: [&str; 3] = ["127.0.0.1", "localhost", "[::1]"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubResponse {
    pub status: u16,
    pub body: String,
}

pub trait HubTransport {
    fn post(&self, url: &str, bearer: Option<&str>, json_body: &str)
    -> Result<HubResponse, String>;
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Credentials {
    pub hub_url: String,
    pub machine_id: String,
    pub machine_secret: String,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Credentials")
            .field("hub_url", &self.hub_url)
            .field("machine_id", &self.machine_id)
            .field("machine_secret", &"[REDACTED]")
            .finish()
    }
}

#[derive(Clone, Debug)]
pub struct EnrollOptions<'a> {
    pub hub_url: &'a str,
    pub join_token: &'a str,
    pub hostname: &'a str,
    pub credentials_path: &'a Path,
    pub allow_insecure_http: bool,
    pub force: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum AgentEndpoint {
    Ingest,
    TraceChunks,
    Heartbeat,
}

impl AgentEndpoint {
    fn path(self) -> &'static str {
        match self {
            Self::Ingest => "/api/v1/agent/ingest",
            Self::TraceChunks => "/api/v1/agent/traces/chunks",
            Self::Heartbeat => "/api/v1/agent/heartbeat",
        }
    }
}

#[derive(Debug, Error)]
pub enum AgentAuthError {
    #[error(
        "refusing to send credentials over insecure transport to {0}; use https:// or pass --allow-insecure-http"
    )]
    InsecureTransport(String),
    #[error("credentials already exist at {0}; pass --force to overwrite")]
    CredentialsExist(PathBuf),
    #[error("credentials file {0} is readable by other users; run `chmod 600 {0}`")]
    InsecurePermissions(PathBuf),
    #[error("hub rejected enrollment with HTTP {0}")]
    EnrollRejected(u16),
    #[error("hub transport failed: {0}")]
    Transport(String),
    #[error("hub rejected this machine's credentials; re-run `tokonomi agent enroll`")]
    ReEnrollRequired,
    #[error("no collection policy received from the hub yet; send a heartbeat first")]
    PolicyMissing,
    #[error("traces are disabled by this machine's collection policy")]
    TracesDisabled,
    #[error("credentials I/O error: {0}")]
    Io(String),
    #[error("invalid credentials or hub response: {0}")]
    Parse(String),
}

pub fn default_credentials_path() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".config")
        .join("tokonomi")
        .join("credentials.json")
}

fn is_loopback_http(rest: &str) -> bool {
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') {
        return false;
    }
    let (host, port) = if authority.starts_with('[') {
        match authority.find(']') {
            Some(end) => authority.split_at(end + 1),
            None => return false,
        }
    } else {
        authority.split_at(authority.find(':').unwrap_or(authority.len()))
    };
    let port_ok = port.is_empty()
        || port
            .strip_prefix(':')
            .is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    port_ok && LOOPBACK_HOSTS.iter().any(|h| h.eq_ignore_ascii_case(host))
}

pub fn check_transport(hub_url: &str, allow_insecure_http: bool) -> Result<(), AgentAuthError> {
    let allowed = if let Some(rest) = hub_url.strip_prefix("https://") {
        !rest.is_empty()
    } else if let Some(rest) = hub_url.strip_prefix("http://") {
        !rest.is_empty() && (allow_insecure_http || is_loopback_http(rest))
    } else {
        false
    };
    if allowed {
        Ok(())
    } else {
        Err(AgentAuthError::InsecureTransport(hub_url.to_owned()))
    }
}

fn endpoint_url(hub_url: &str, path: &str) -> String {
    format!("{}{path}", hub_url.trim_end_matches('/'))
}

#[derive(Deserialize)]
struct EnrollResponse {
    machine_id: String,
    machine_secret: String,
}

fn write_credentials(path: &Path, credentials: &Credentials) -> Result<(), AgentAuthError> {
    let io = |e: std::io::Error| AgentAuthError::Io(format!("{}: {e}", path.display()));
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    fs::create_dir_all(parent).map_err(io)?;
    let contents =
        serde_json::to_vec_pretty(credentials).map_err(|e| AgentAuthError::Parse(e.to_string()))?;
    let tmp = parent.join(format!(".credentials.json.tmp-{}", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let result = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(&contents)?;
            file.sync_all()
        })
        .and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result.map_err(io)
}

pub fn enroll(
    transport: &dyn HubTransport,
    opts: &EnrollOptions<'_>,
) -> Result<Credentials, AgentAuthError> {
    check_transport(opts.hub_url, opts.allow_insecure_http)?;
    if !opts.force && opts.credentials_path.exists() {
        return Err(AgentAuthError::CredentialsExist(
            opts.credentials_path.to_path_buf(),
        ));
    }
    let body = json!({ "join_token": opts.join_token, "hostname": opts.hostname }).to_string();
    let response = transport
        .post(&endpoint_url(opts.hub_url, ENROLL_PATH), None, &body)
        .map_err(AgentAuthError::Transport)?;
    if response.status != 201 {
        return Err(AgentAuthError::EnrollRejected(response.status));
    }
    let parsed: EnrollResponse =
        serde_json::from_str(&response.body).map_err(|e| AgentAuthError::Parse(e.to_string()))?;
    let credentials = Credentials {
        hub_url: opts.hub_url.to_owned(),
        machine_id: parsed.machine_id,
        machine_secret: parsed.machine_secret,
    };
    write_credentials(opts.credentials_path, &credentials)?;
    Ok(credentials)
}

pub fn load_credentials(path: &Path) -> Result<Credentials, AgentAuthError> {
    let io = |e: std::io::Error| AgentAuthError::Io(format!("{}: {e}", path.display()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(path).map_err(io)?.permissions().mode() & 0o077 != 0 {
            return Err(AgentAuthError::InsecurePermissions(path.to_path_buf()));
        }
    }
    let contents = fs::read_to_string(path).map_err(io)?;
    serde_json::from_str(&contents).map_err(|e| AgentAuthError::Parse(e.to_string()))
}

pub struct HubClient {
    credentials: Credentials,
    transport: Box<dyn HubTransport>,
    stopped: bool,
    policy: Option<CollectionPolicy>,
}

impl fmt::Debug for HubClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HubClient")
            .field("credentials", &self.credentials)
            .field("stopped", &self.stopped)
            .finish_non_exhaustive()
    }
}

impl HubClient {
    pub fn new(
        credentials: Credentials,
        transport: Box<dyn HubTransport>,
        allow_insecure_http: bool,
    ) -> Result<Self, AgentAuthError> {
        check_transport(&credentials.hub_url, allow_insecure_http)?;
        Ok(Self {
            credentials,
            transport,
            stopped: false,
            policy: None,
        })
    }

    pub fn post(
        &mut self,
        endpoint: AgentEndpoint,
        json_body: &str,
    ) -> Result<HubResponse, AgentAuthError> {
        if self.stopped {
            return Err(AgentAuthError::ReEnrollRequired);
        }
        match (endpoint, &self.policy) {
            (AgentEndpoint::Heartbeat, _) => {}
            (_, None) => return Err(AgentAuthError::PolicyMissing),
            (AgentEndpoint::TraceChunks, Some(p)) if !p.traces => {
                return Err(AgentAuthError::TracesDisabled);
            }
            _ => {}
        }
        let response = self
            .transport
            .post(
                &endpoint_url(&self.credentials.hub_url, endpoint.path()),
                Some(&self.credentials.machine_secret),
                json_body,
            )
            .map_err(AgentAuthError::Transport)?;
        if response.status == 401 {
            self.stopped = true;
            return Err(AgentAuthError::ReEnrollRequired);
        }
        if let Ok(PolicyEnvelope {
            collection_policy: Some(policy),
        }) = serde_json::from_str(&response.body)
        {
            self.policy = Some(policy);
        }
        Ok(response)
    }
}

#[derive(Deserialize)]
struct PolicyEnvelope {
    collection_policy: Option<CollectionPolicy>,
}

#[derive(Copy, Clone, Debug, Default)]
pub struct CurlHubTransport;

fn curl_config_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            other => out.push(other),
        }
    }
    out.push('"');
    out
}

impl HubTransport for CurlHubTransport {
    fn post(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &str,
    ) -> Result<HubResponse, String> {
        // Secrets and the body go through stdin so they never appear in the process list.
        let mut config = format!(
            "url = {}\ndata-binary = {}\n",
            curl_config_quote(url),
            curl_config_quote(json_body)
        );
        if let Some(secret) = bearer {
            config.push_str(&format!(
                "header = {}\n",
                curl_config_quote(&format!("Authorization: Bearer {secret}"))
            ));
        }
        let mut child = Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "30",
                "-X",
                "POST",
                "-H",
                "Content-Type: application/json",
                "-w",
                "\n%{http_code}",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("failed to invoke curl: {e}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(config.as_bytes())
                .map_err(|e| format!("failed to write curl config: {e}"))?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| format!("curl failed: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "curl failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        let stdout = String::from_utf8(output.stdout)
            .map_err(|e| format!("response body is not valid UTF-8: {e}"))?;
        let (body, status) = stdout
            .rsplit_once('\n')
            .ok_or_else(|| "missing HTTP response status".to_owned())?;
        let status = status
            .trim()
            .parse()
            .map_err(|_| format!("invalid HTTP status `{status}`"))?;
        Ok(HubResponse {
            status,
            body: body.to_owned(),
        })
    }
}
