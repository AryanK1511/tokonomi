use std::sync::LazyLock;

use regex::Regex;

use crate::config::RedactionPolicy;

const REDACTED: &str = "[REDACTED]";

static TOKONOMI_SECRET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"tk[js]_[A-Za-z0-9_-]+").ok());

pub fn redact_secrets(input: &str) -> String {
    match TOKONOMI_SECRET.as_ref() {
        Some(re) => re.replace_all(input, REDACTED).into_owned(),
        None => input.to_owned(),
    }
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
