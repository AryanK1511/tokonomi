use std::borrow::Cow;
use std::sync::OnceLock;

use regex::{Captures, Regex};
use thiserror::Error;

pub const REDACTED_MARKER: &str = "[REDACTED]";

#[derive(Debug, Error)]
pub enum RedactorError {
    #[error("invalid extra redaction regex `{pattern}`: {message}")]
    InvalidPattern { pattern: String, message: String },
}

#[derive(Clone, Debug)]
struct BuiltinRegexes {
    pem_block: Regex,
    pem_escaped: Regex,
    prefix_secrets: Regex,
    openai_sk: Regex,
    auth_header: Regex,
    url_password: Regex,
    env_quoted: Regex,
    env_unquoted: Regex,
}

fn builtin_regexes() -> Option<&'static BuiltinRegexes> {
    static BUILTIN: OnceLock<Option<BuiltinRegexes>> = OnceLock::new();
    BUILTIN
        .get_or_init(|| {
            Some(BuiltinRegexes {
                pem_block: Regex::new(
                    r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
                )
                .ok()?,
                pem_escaped: Regex::new(
                    r"-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----\\n(?:[^\\\r\n]|\\.)*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
                )
                .ok()?,
                prefix_secrets: Regex::new(concat!(
                    r"\b(?:",
                    r"tk[js]_[A-Za-z0-9_-]+|",
                    r"sk-ant-[A-Za-z0-9_-]+|",
                    r"sk-proj-[A-Za-z0-9_-]+|",
                    r"AIza[0-9A-Za-z_-]{16,}|",
                    r"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9_]{12,}|",
                    r"github_pat_[A-Za-z0-9_]{12,}|",
                    r"xox[abprs]-[A-Za-z0-9-]+|",
                    r"(?:sk|rk)_live_[A-Za-z0-9]+|",
                    r"(?:AKIA|ASIA)[0-9A-Z]{16}",
                    r")\b"
                ))
                .ok()?,
                openai_sk: Regex::new(r"(^|[^A-Za-z0-9_-])(sk-[A-Za-z0-9_-]{8,})").ok()?,
                auth_header: Regex::new(r"(?i)\b(Bearer|Basic)([ \t]+)([A-Za-z0-9._~+/=-]{4,})")
                    .ok()?,
                url_password: Regex::new(
                    r"([a-zA-Z][a-zA-Z0-9+.-]*://[^/\s:@]+:)([^/\s@]+)(@)",
                )
                .ok()?,
                env_quoted: Regex::new(
                    r#"(?i)((?:^|[\s,{])["']?[A-Za-z_][A-Za-z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)[A-Za-z0-9_]*["']?[ \t]*[=:][ \t]*)(["'])([^"'\r\n]+)(["'])"#,
                )
                .ok()?,
                env_unquoted: Regex::new(
                    r#"(?i)((?:^|[\s,])(?:export[ \t]+)?[A-Za-z_][A-Za-z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)[A-Za-z0-9_]*[ \t]*[=:][ \t]*)([^\s"'\r\n,;]+)"#,
                )
                .ok()?,
            })
        })
        .as_ref()
}

#[derive(Clone, Debug)]
pub struct TraceRedactor {
    extra: Vec<Regex>,
}

impl Default for TraceRedactor {
    fn default() -> Self {
        Self::with_defaults()
    }
}

fn compile_extra(pattern: &str) -> Result<Regex, RedactorError> {
    Regex::new(pattern).map_err(|err| RedactorError::InvalidPattern {
        pattern: pattern.to_owned(),
        message: err.to_string(),
    })
}

fn replace_preserving_newlines(re: &Regex, text: &str) -> String {
    re.replace_all(text, |caps: &Captures<'_>| {
        let matched = caps.get(0).map_or("", |m| m.as_str());
        let newlines = matched.bytes().filter(|&b| b == b'\n').count();
        if newlines == 0 {
            REDACTED_MARKER.to_owned()
        } else {
            let mut out = String::with_capacity(REDACTED_MARKER.len() + newlines);
            out.push_str(REDACTED_MARKER);
            for _ in 0..newlines {
                out.push('\n');
            }
            out
        }
    })
    .into_owned()
}

impl TraceRedactor {
    pub fn new(extra_patterns: &[String]) -> Result<Self, RedactorError> {
        let mut extra = Vec::with_capacity(extra_patterns.len());
        for pat in extra_patterns {
            if !pat.is_empty() {
                extra.push(compile_extra(pat)?);
            }
        }
        Ok(Self { extra })
    }

    pub fn with_defaults() -> Self {
        Self { extra: Vec::new() }
    }

    pub fn redact_str(&self, input: &str) -> String {
        let mut s = input.to_owned();
        if let Some(re) = builtin_regexes() {
            s = replace_preserving_newlines(&re.pem_block, &s);
            s = replace_preserving_newlines(&re.pem_escaped, &s);
            s = re
                .prefix_secrets
                .replace_all(&s, REDACTED_MARKER)
                .into_owned();
            s = re
                .openai_sk
                .replace_all(&s, |caps: &Captures<'_>| {
                    let prefix = caps.get(1).map_or("", |m| m.as_str());
                    format!("{prefix}{REDACTED_MARKER}")
                })
                .into_owned();
            s = re
                .auth_header
                .replace_all(&s, |caps: &Captures<'_>| {
                    let scheme = caps.get(1).map_or("", |m| m.as_str());
                    let space = caps.get(2).map_or(" ", |m| m.as_str());
                    format!("{scheme}{space}{REDACTED_MARKER}")
                })
                .into_owned();
            s = re
                .url_password
                .replace_all(&s, |caps: &Captures<'_>| {
                    let prefix = caps.get(1).map_or("", |m| m.as_str());
                    let pass = caps.get(2).map_or("", |m| m.as_str());
                    let at = caps.get(3).map_or("@", |m| m.as_str());
                    if pass == REDACTED_MARKER {
                        caps.get(0).map_or("", |m| m.as_str()).to_owned()
                    } else {
                        format!("{prefix}{REDACTED_MARKER}{at}")
                    }
                })
                .into_owned();
            s = re
                .env_quoted
                .replace_all(&s, |caps: &Captures<'_>| {
                    let lhs = caps.get(1).map_or("", |m| m.as_str());
                    let q1 = caps.get(2).map_or("\"", |m| m.as_str());
                    let val = caps.get(3).map_or("", |m| m.as_str());
                    let q2 = caps.get(4).map_or("\"", |m| m.as_str());
                    if val == REDACTED_MARKER {
                        caps.get(0).map_or("", |m| m.as_str()).to_owned()
                    } else {
                        format!("{lhs}{q1}{REDACTED_MARKER}{q2}")
                    }
                })
                .into_owned();
            s = re
                .env_unquoted
                .replace_all(&s, |caps: &Captures<'_>| {
                    let lhs = caps.get(1).map_or("", |m| m.as_str());
                    let val = caps.get(2).map_or("", |m| m.as_str());
                    if val == REDACTED_MARKER {
                        caps.get(0).map_or("", |m| m.as_str()).to_owned()
                    } else {
                        format!("{lhs}{REDACTED_MARKER}")
                    }
                })
                .into_owned();
        }

        for extra_re in &self.extra {
            s = replace_preserving_newlines(extra_re, &s);
        }

        s
    }

    pub fn redact_bytes(&self, input: &[u8]) -> Vec<u8> {
        let text: Cow<'_, str> = String::from_utf8_lossy(input);
        self.redact_str(&text).into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_extra_pattern_returns_error() {
        let err = TraceRedactor::new(&["[unclosed".to_owned()]);
        assert!(matches!(err, Err(RedactorError::InvalidPattern { .. })));
    }

    #[test]
    fn escaped_pem_multiline_extra_and_empty_extra_handled() -> Result<(), RedactorError> {
        let r = TraceRedactor::new(&[String::new(), r"MULTI_A\nMULTI_B".to_owned()])?;
        let escaped_pem =
            r#"{"pem":"-----BEGIN EC PRIVATE KEY-----\nABC123\n-----END EC PRIVATE KEY-----"}"#;
        let out = r.redact_str(escaped_pem);
        assert!(!out.contains("ABC123"));
        assert!(out.contains(REDACTED_MARKER));

        let multi = "x MULTI_A\nMULTI_B y";
        let out_m = r.redact_str(multi);
        assert_eq!(out_m.matches('\n').count(), 1);
        assert!(!out_m.contains("MULTI_A"));
        assert!(!out_m.contains("MULTI_B"));

        let bytes = r.redact_bytes(
            b"https://u:[REDACTED]@host\nAPI_KEY=\"[REDACTED]\"\nAPI_SECRET=[REDACTED]",
        );
        assert_eq!(
            String::from_utf8_lossy(&bytes),
            "https://u:[REDACTED]@host\nAPI_KEY=\"[REDACTED]\"\nAPI_SECRET=[REDACTED]"
        );
        Ok(())
    }
}
