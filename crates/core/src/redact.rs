use std::sync::LazyLock;

use regex::Regex;
use regex::bytes::{Captures, Regex as BytesRegex};

use crate::config::RedactionPolicy;
use crate::trace::redact_trace_secrets;

pub(crate) const REDACTED: &str = "[REDACTED]";

static TOKONOMI_SECRET: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"tk[js]_[A-Za-z0-9_-]+").ok());

pub fn redact_secrets(input: &str) -> String {
    match TOKONOMI_SECRET.as_ref() {
        Some(re) => re.replace_all(input, REDACTED).into_owned(),
        None => input.to_owned(),
    }
}

const AUTHORIZATION: &str = r"(?i)(authorization:)[^\r\n]*";

const BUILTIN_LAYER_PATTERNS: [(&str, &str); 5] = [
    (
        r"(?s)-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----.*?-----END [A-Z0-9 ]*PRIVATE KEY-----",
        "[REDACTED]",
    ),
    (AUTHORIZATION, "$1 [REDACTED]"),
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
];

static BUILTIN_LAYERS: LazyLock<Vec<(Regex, &'static str)>> = LazyLock::new(|| {
    BUILTIN_LAYER_PATTERNS
        .iter()
        .filter_map(|(pattern, replacement)| Regex::new(pattern).ok().map(|re| (re, *replacement)))
        .collect()
});

pub fn contains_secret(input: &str) -> bool {
    TOKONOMI_SECRET
        .as_ref()
        .is_some_and(|re| re.is_match(input))
        || BUILTIN_LAYERS.iter().any(|(re, _)| re.is_match(input))
}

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

static TOKONOMI_SECRET_BYTES: LazyLock<Option<BytesRegex>> =
    LazyLock::new(|| BytesRegex::new(r"(?-u)(?:tkj|tks)_[A-Za-z0-9_-]+").ok());

static BUILTIN_LAYERS_BYTES: LazyLock<Vec<(BytesRegex, &'static str)>> = LazyLock::new(|| {
    BUILTIN_LAYER_PATTERNS
        .iter()
        .filter_map(|(pattern, replacement)| {
            BytesRegex::new(pattern).ok().map(|re| (re, *replacement))
        })
        .collect()
});

const MAX_REDACTION_PASSES: usize = 8;

fn count_newlines(bytes: &[u8]) -> usize {
    bytes.iter().filter(|b| **b == b'\n').count()
}

fn replace_keeping_newlines(re: &BytesRegex, input: &[u8], template: &str) -> Vec<u8> {
    re.replace_all(input, |caps: &Captures<'_>| {
        let mut out = Vec::new();
        caps.expand(template.as_bytes(), &mut out);
        let missing = count_newlines(&caps[0]).saturating_sub(count_newlines(&out));
        out.extend(std::iter::repeat_n(b'\n', missing));
        out
    })
    .into_owned()
}

// Consume escaped quotes and backslashes as pairs, stopping at a JSON delimiter or line break.
#[expect(clippy::expect_used, reason = "compile-time constant pattern")]
static JSON_AUTHORIZATION: LazyLock<BytesRegex> = LazyLock::new(|| {
    BytesRegex::new(r#"((?i:authorization:))(?:[^"\\]|\\[^rn])*"#)
        .expect("valid JSON authorization pattern")
});

fn redact_headers(input: Vec<u8>, plain: &BytesRegex, replacement: &str) -> Vec<u8> {
    if !plain.is_match(&input) {
        return input;
    }
    let mut out = Vec::with_capacity(input.len());
    for line in input.split_inclusive(|b| *b == b'\n') {
        let re = if plain.is_match(line)
            && serde_json::from_slice::<&serde_json::value::RawValue>(line).is_ok()
        {
            &*JSON_AUTHORIZATION
        } else {
            plain
        };
        out.extend_from_slice(&re.replace_all(line, replacement.as_bytes()));
    }
    out
}

fn redact_trace_pass(input: &[u8], builtins: bool, extra: &[BytesRegex]) -> Vec<u8> {
    let mut out = match TOKONOMI_SECRET_BYTES.as_ref() {
        Some(re) => replace_keeping_newlines(re, input, REDACTED),
        None => input.to_vec(),
    };
    if !builtins {
        return out;
    }
    out = redact_trace_secrets(&out);
    for (re, replacement) in BUILTIN_LAYERS_BYTES.iter() {
        out = if re.as_str() == AUTHORIZATION {
            redact_headers(out, re, replacement)
        } else {
            replace_keeping_newlines(re, &out, replacement)
        };
    }
    for re in extra {
        out = replace_keeping_newlines(re, &out, REDACTED);
    }
    out
}

pub fn redact_trace_bytes(input: &[u8], policy: &RedactionPolicy) -> Vec<u8> {
    let extra: Vec<BytesRegex> = if policy.enabled {
        policy
            .extra_patterns
            .iter()
            .filter_map(|p| BytesRegex::new(p).ok())
            .collect()
    } else {
        Vec::new()
    };
    let mut current = redact_trace_pass(input, policy.enabled, &extra);
    for _ in 0..MAX_REDACTION_PASSES {
        let next = redact_trace_pass(&current, policy.enabled, &extra);
        if next == current {
            break;
        }
        current = next;
    }
    current
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Tool;
    use crate::trace::{TraceDocKind, extract_trace_docs};

    // Covers: R-LFT-10, R-STOR-17, R-STOR-32
    #[test]
    fn authorization_preserves_jsonl_turns() {
        let input = concat!(
            r#"{"type":"user","message":{"content":"Authorization: Bearer samplevalue"}}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":"Authorization: Basic \"hidden\" \\n tail\r\nnext"},"keep": "\u0061"}"#,
            "\r\n",
            r#"{"type":"user","message":{"content":"unchanged"}}"#,
            "\nAuthorization: Basic \"hidden\" \\n tail\nplain\n",
        );
        let policy = RedactionPolicy {
            enabled: true,
            extra_patterns: vec![],
        };
        let out = redact_trace_bytes(input.as_bytes(), &policy);
        let expected = input
            .replace("Bearer samplevalue", REDACTED)
            .replace(r#"Basic \"hidden\" \\n tail"#, REDACTED)
            .replace(r#"Basic "hidden" \n tail"#, REDACTED);
        assert_eq!(String::from_utf8_lossy(&out), expected);
        assert_eq!(count_newlines(&out), count_newlines(input.as_bytes()));
        assert_eq!(redact_trace_bytes(&out, &policy), out);
        let docs = extract_trace_docs(Tool::ClaudeCode, &out);
        assert_eq!(docs.len(), 3);
        assert_eq!(docs[0].kind, TraceDocKind::Prompt);
        assert_eq!(docs[1].kind, TraceDocKind::Reply);
        assert_eq!(docs[1].text, "Authorization: [REDACTED]\r\nnext");
        assert_eq!(docs[2].text, "unchanged");
    }
}
