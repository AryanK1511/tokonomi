use proptest::prelude::*;
use tokonomi_core::config::RedactionPolicy;
use tokonomi_core::redact::redact_with_policy;

fn enabled(patterns: &[&str]) -> RedactionPolicy {
    RedactionPolicy {
        enabled: true,
        extra_patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
    }
}

fn disabled() -> RedactionPolicy {
    RedactionPolicy {
        enabled: false,
        extra_patterns: vec!["acme-[0-9]+".to_owned()],
    }
}

// Covers: R-CFG-34
#[test]
fn tokonomi_credentials_are_redacted_even_when_redaction_is_disabled() {
    let input = "join tkj_abcDEF-_123 secret tks_XYZ789 key sk-ant-api03-abc";
    assert_eq!(
        redact_with_policy(input, &disabled()),
        "join [REDACTED] secret [REDACTED] key sk-ant-api03-abc"
    );
    assert_eq!(
        redact_with_policy("acme-42 stays", &disabled()),
        "acme-42 stays"
    );
}

proptest! {
    // Covers: R-CFG-34
    #[test]
    fn tokonomi_credentials_never_survive(suffix in "[A-Za-z0-9_-]{1,64}", on in any::<bool>()) {
        let policy = RedactionPolicy { enabled: on, extra_patterns: vec![] };
        let out = redact_with_policy(&format!("x tks_{suffix} y tkj_{suffix} z"), &policy);
        prop_assert_eq!(out, "x [REDACTED] y [REDACTED] z".to_owned());
    }
}

// Covers: R-CFG-35
#[test]
fn known_provider_and_saas_key_prefixes_are_redacted() {
    for key in [
        "sk-ant-api03-Ab_9-xyz",
        "sk-proj-abc123",
        "ghp_abcdef123456",
        "gho_abcdef123456",
        "ghs_abcdef123456",
        "github_pat_11ABC_def",
        "AKIAIOSFODNN7EXAMPLE",
        "xoxa-1-abc",
        "xoxb-123-456-abc",
        "xoxp-123-abc",
        "AIzaSyD-abc_123",
        "sk_live_abc123",
        "rk_live_abc123",
    ] {
        let input = format!("use {key}. done");
        assert_eq!(
            redact_with_policy(&input, &enabled(&[])),
            "use [REDACTED]. done",
            "{key}"
        );
    }
}

// Covers: R-CFG-36
#[test]
fn pem_private_key_blocks_are_redacted() {
    let input = "before\n-----BEGIN RSA PRIVATE KEY-----\nMIIEow\nAAAA\n-----END RSA PRIVATE KEY-----\nafter\n-----BEGIN PRIVATE KEY-----\nabc\n-----END PRIVATE KEY-----";
    assert_eq!(
        redact_with_policy(input, &enabled(&[])),
        "before\n[REDACTED]\nafter\n[REDACTED]"
    );
    let public = "-----BEGIN PUBLIC KEY-----\nabc\n-----END PUBLIC KEY-----";
    assert_eq!(redact_with_policy(public, &enabled(&[])), public);
}

// Covers: R-CFG-37
#[test]
fn authorization_headers_and_url_passwords_are_redacted() {
    assert_eq!(
        redact_with_policy(
            "curl -H 'Authorization: Basic dXNlcjpwYXNz'\nnext line",
            &enabled(&[])
        ),
        "curl -H 'Authorization: [REDACTED]\nnext line"
    );
    assert_eq!(
        redact_with_policy(
            "clone https://alice:s3cr3t@git.example.com/repo.git",
            &enabled(&[])
        ),
        "clone https://alice:[REDACTED]@git.example.com/repo.git"
    );
    assert_eq!(
        redact_with_policy("visit https://example.com/a:b", &enabled(&[])),
        "visit https://example.com/a:b"
    );
}

// Covers: R-CFG-38
#[test]
fn secret_env_assignments_keep_name_and_redact_value() {
    for (input, expected) in [
        ("OPENAI_API_KEY=abc123", "OPENAI_API_KEY=[REDACTED]"),
        ("export GH_TOKEN=xyz", "export GH_TOKEN=[REDACTED]"),
        ("db_password: hunter2", "db_password: [REDACTED]"),
        ("CLIENT_SECRET=a b", "CLIENT_SECRET=[REDACTED] b"),
        ("PATH=/usr/bin", "PATH=/usr/bin"),
        ("TOKEN_COUNT=5", "TOKEN_COUNT=5"),
    ] {
        assert_eq!(
            redact_with_policy(input, &enabled(&[])),
            expected,
            "{input}"
        );
    }
}

// Covers: R-CFG-39
#[test]
fn extra_patterns_are_redacted_when_enabled() {
    assert_eq!(
        redact_with_policy(
            "id acme-1234 and corp-77",
            &enabled(&["acme-[0-9]+", "corp-\\d+"])
        ),
        "id [REDACTED] and [REDACTED]"
    );
}

proptest! {
    // Covers: R-CFG-40
    #[test]
    fn redaction_is_idempotent_and_leaves_plain_text_unchanged(text in "[a-z ,.]{0,200}", noisy in ".{0,200}") {
        let policy = enabled(&["acme-[0-9]+"]);
        prop_assert_eq!(redact_with_policy(&text, &policy), text.clone());
        let once = redact_with_policy(&noisy, &policy);
        prop_assert_eq!(redact_with_policy(&once, &policy), once);
    }
}
