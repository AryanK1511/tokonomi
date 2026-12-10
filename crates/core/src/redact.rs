use std::sync::LazyLock;

use regex::Regex;

use crate::config::RedactionPolicy;

const SECRET_PREFIXES: [&str; 2] = ["tkj_", "tks_"];
const REDACTED: &str = "[REDACTED]";

fn is_base64url(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'-' || *b == b'_'
}

pub fn redact_secrets(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = SECRET_PREFIXES.iter().filter_map(|p| rest.find(p)).min() {
        let body_start = start + 4;
        let body_len = rest.as_bytes()[body_start..]
            .iter()
            .take_while(|b| is_base64url(b))
            .count();
        if body_len == 0 {
            out.push_str(&rest[..body_start]);
        } else {
            out.push_str(&rest[..start]);
            out.push_str(REDACTED);
        }
        rest = &rest[body_start + body_len..];
    }
    out.push_str(rest);
    out
}

static BUILTIN_LAYERS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    [
        (
            r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
            "[REDACTED]",
        ),
        (r"(?i)(authorization:)[^\r\n]*", "$1 [REDACTED]"),
        (
            r"([A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]+:)[^\s@/]+@",
            "${1}[REDACTED]@",
        ),
        (
            r#"(?i)\b([A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD))(\s*[=:]\s*)[^\s'"]+"#,
            "$1$2[REDACTED]",
        ),
        (
            r"\b(?:sk-ant-|sk-|ghp_|gho_|ghs_|github_pat_|AKIA|xoxa-|xoxb-|xoxp-|AIza|sk_live_|rk_live_)[A-Za-z0-9_-]+",
            "[REDACTED]",
        ),
    ]
    .into_iter()
    .filter_map(|(pattern, replacement)| Regex::new(pattern).ok().map(|re| (re, replacement)))
    .collect()
});

pub fn redact_with_policy(input: &str, policy: &RedactionPolicy) -> String {
    let mut out = redact_secrets(input);
    if !policy.enabled {
        return out;
    }
    for (re, replacement) in BUILTIN_LAYERS.iter() {
        out = re.replace_all(&out, *replacement).into_owned();
    }
    for pattern in &policy.extra_patterns {
        if let Ok(re) = Regex::new(pattern) {
            out = re.replace_all(&out, REDACTED).into_owned();
        }
    }
    out
}
