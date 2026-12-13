use std::borrow::Cow;
use std::sync::LazyLock;

use regex::bytes::{Captures, Regex};

const REDACTED: &[u8] = crate::redact::REDACTED.as_bytes();

#[expect(clippy::expect_used, reason = "patterns are compile-time constants")]
fn pattern(re: &str) -> Regex {
    Regex::new(re).expect("valid redaction pattern")
}

static PEM_BLOCK: LazyLock<Regex> = LazyLock::new(|| {
    pattern(r"(?s-u)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----")
});

static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    pattern(concat!(
        r"(?-u)(?:tkj|tks)_[A-Za-z0-9_-]+",
        r"|\bsk-ant-[A-Za-z0-9_-]{8,}",
        r"|\bsk-(?:proj-)?[A-Za-z0-9_-]{16,}",
        r"|\bAIza[0-9A-Za-z_-]{30,}",
        r"|\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}",
        r"|\bgithub_pat_[A-Za-z0-9_]{20,}",
        r"|\bxox[abprs]-[A-Za-z0-9-]{6,}",
        r"|\b(?:sk|rk)_live_[A-Za-z0-9]{8,}",
        r"|\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
    ))
});

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i-u)(\bBearer\s+)[A-Za-z0-9._~+/=-]{8,}"));

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    pattern(
        r#"(?i-u)(\b[A-Za-z0-9_]*(?:KEY|TOKEN|SECRET|PASSWORD)[A-Za-z0-9_]*=)(?:'[^'\n]*'|"[^"\n]*"|[^\s'"\\,;&|)]+)"#,
    )
});

fn quote_of(value: &[u8]) -> Option<u8> {
    value.first().copied().filter(|q| matches!(q, b'\'' | b'"'))
}

pub fn redact_trace_secrets(input: &[u8]) -> Vec<u8> {
    // A redaction can expose a new word boundary, so repeat until stable to stay idempotent.
    let mut current = redact_pass(input);
    for _ in 0..8 {
        let next = redact_pass(&current);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

fn redact_pass(input: &[u8]) -> Vec<u8> {
    let out = PEM_BLOCK.replace_all(input, |c: &Captures<'_>| {
        let newlines = c[0].iter().filter(|b| **b == b'\n').count();
        let mut r = REDACTED.to_vec();
        r.extend(std::iter::repeat_n(b'\n', newlines));
        r
    });
    let out = TOKENS.replace_all(&out, REDACTED);
    let out = BEARER.replace_all(&out, |c: &Captures<'_>| [&c[1], REDACTED].concat());
    let out: Cow<'_, [u8]> = ASSIGNMENT.replace_all(&out, |c: &Captures<'_>| {
        let value = &c[0][c[1].len()..];
        match quote_of(value) {
            Some(q) => [&c[1], &[q][..], REDACTED, &[q][..]].concat(),
            None => [&c[1], REDACTED].concat(),
        }
    });
    out.into_owned()
}
