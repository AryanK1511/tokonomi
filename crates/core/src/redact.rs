use std::sync::LazyLock;

use regex::Regex;

const REDACTED: &str = "[REDACTED]";

static TOKONOMI_SECRET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"tk[js]_[A-Za-z0-9_-]+").ok());

pub fn redact_secrets(input: &str) -> String {
    match TOKONOMI_SECRET.as_ref() {
        Some(re) => re.replace_all(input, REDACTED).into_owned(),
        None => input.to_owned(),
    }
}

// Usage metadata and integration identifiers must not carry credentials.
static CREDENTIAL_PATTERNS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
    r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
    r"(?i)authorization:",
    r"[A-Za-z][A-Za-z0-9+.-]*://[^\s:/@]+:[^\s@/]+@",
    r#"(?i)\b[A-Z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)\s*[=:]\s*[^\s'"]+"#,
    r"\b(?:sk-ant-|sk-|ghp_|gho_|ghs_|github_pat_|AKIA|xoxa-|xoxb-|xoxp-|AIza|sk_live_|rk_live_)[A-Za-z0-9_-]+",
].into_iter().filter_map(|pattern|Regex::new(pattern).ok()).collect()
});

pub fn contains_secret(input: &str) -> bool {
    TOKONOMI_SECRET
        .as_ref()
        .is_some_and(|re| re.is_match(input))
        || CREDENTIAL_PATTERNS.iter().any(|re| re.is_match(input))
}
