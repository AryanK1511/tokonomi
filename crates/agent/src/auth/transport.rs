use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

use super::{HubResponse, HubTransport};

#[derive(Copy, Clone, Debug, Default)]
pub struct CurlHubTransport;

pub(super) fn curl_config_quote(value: &str) -> String {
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

fn curl_config(url: &str, bearer: Option<&str>, headers: &[(&str, String)]) -> String {
    let mut config = format!("url = {}\n", curl_config_quote(url));
    for (name, value) in headers {
        config.push_str(&format!(
            "header = {}\n",
            curl_config_quote(&format!("{name}: {value}"))
        ));
    }
    if let Some(secret) = bearer {
        config.push_str(&format!(
            "header = {}\n",
            curl_config_quote(&format!("Authorization: Bearer {secret}"))
        ));
    }
    config
}

fn run_curl(
    method: &str,
    config_arg: &str,
    extra: &[&str],
    stdin_bytes: &[u8],
) -> Result<HubResponse, String> {
    let mut child = Command::new("curl")
        .args([
            "-q",
            "-sS",
            "--max-time",
            "30",
            "-X",
            method,
            "-w",
            "\n%{http_code}",
        ])
        .args(extra)
        .args(["--config", config_arg])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("failed to invoke curl: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(stdin_bytes)
            .map_err(|e| format!("failed to write curl input: {e}"))?;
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

fn write_private_temp(contents: &str) -> Result<PathBuf, String> {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!("tokonomi-curl-{}-{seq}.cfg", std::process::id()));
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&path)
        .and_then(|mut file| file.write_all(contents.as_bytes()))
        .map_err(|e| format!("failed to write curl config: {e}"))?;
    Ok(path)
}

impl HubTransport for CurlHubTransport {
    fn post(
        &self,
        url: &str,
        bearer: Option<&str>,
        json_body: &str,
    ) -> Result<HubResponse, String> {
        // Secrets and the body go through stdin so they never appear in the process list.
        let config = format!(
            "{}data-binary = {}\n",
            curl_config(url, bearer, &[]),
            curl_config_quote(json_body)
        );
        run_curl(
            "POST",
            "-",
            &["-H", "Content-Type: application/json"],
            config.as_bytes(),
        )
    }

    fn post_bytes(
        &self,
        url: &str,
        bearer: Option<&str>,
        headers: &[(&str, String)],
        body: &[u8],
    ) -> Result<HubResponse, String> {
        // The body owns stdin here, so the secret-bearing config goes through a 0600 temp file.
        let config_path = write_private_temp(&curl_config(url, bearer, headers))?;
        let result = run_curl(
            "POST",
            &config_path.to_string_lossy(),
            &[
                "-H",
                "Content-Type: application/zstd",
                "--data-binary",
                "@-",
            ],
            body,
        );
        let _ = fs::remove_file(&config_path);
        result
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CurlAccountTransport;

impl crate::accounts::AccountTransport for CurlAccountTransport {
    fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(&str, String)],
        body: Option<&str>,
    ) -> Result<(u16, String), String> {
        let mut config = curl_config(url, None, headers);
        if let Some(json) = body {
            config.push_str(&format!("data-raw = {}\n", curl_config_quote(json)));
        }
        // Don't follow redirects or include a response, URL or diagnostic in the error.
        run_curl(
            method,
            "-",
            &[
                "--proto",
                "=https",
                "--max-filesize",
                "8388608",
                "--globoff",
            ],
            config.as_bytes(),
        )
        .map(|r| (r.status, r.body))
        .map_err(|_| "account unavailable".into())
    }
}
