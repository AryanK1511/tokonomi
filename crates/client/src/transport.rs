use std::io::Write;
use std::process::{Command, Stdio};

use crate::QueryClientError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub body: String,
}

pub trait QueryTransport: Send + Sync {
    fn get(&self, url: &str, bearer: &str) -> Result<HttpResponse, QueryClientError>;
}

#[derive(Copy, Clone, Debug, Default)]
pub struct CurlQueryTransport;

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

impl QueryTransport for CurlQueryTransport {
    fn get(&self, url: &str, bearer: &str) -> Result<HttpResponse, QueryClientError> {
        // Pass URL and Authorization header via stdin so the token never appears in argv.
        let config = format!(
            "url = {}\nheader = {}\nheader = \"Accept: application/json\"\n",
            curl_config_quote(url),
            curl_config_quote(&format!("Authorization: Bearer {bearer}")),
        );
        let mut child = Command::new("curl")
            .args([
                "-q",
                "-sS",
                "--max-time",
                "30",
                "-X",
                "GET",
                "-w",
                "\n%{http_code}",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| QueryClientError::Unreachable(format!("failed to invoke curl: {e}")))?;

        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(config.as_bytes()).map_err(|e| {
                QueryClientError::Unreachable(format!("failed to send curl config: {e}"))
            })?;
        }
        let output = child
            .wait_with_output()
            .map_err(|e| QueryClientError::Unreachable(format!("curl failed: {e}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
            return Err(QueryClientError::Unreachable(if stderr.is_empty() {
                "failed to reach Hub".to_owned()
            } else {
                stderr
            }));
        }
        let stdout = String::from_utf8(output.stdout).map_err(|e| {
            QueryClientError::Decode(format!("response body is not valid UTF-8: {e}"))
        })?;
        let (body, status) = stdout
            .rsplit_once('\n')
            .ok_or_else(|| QueryClientError::Decode("missing HTTP response status".to_owned()))?;
        let status = status
            .trim()
            .parse::<u16>()
            .map_err(|_| QueryClientError::Decode(format!("invalid HTTP status `{status}`")))?;
        Ok(HttpResponse {
            status,
            body: body.to_owned(),
        })
    }
}
