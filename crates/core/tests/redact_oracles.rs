use proptest::prelude::*;
use tokonomi_core::redact::redact_secrets;

// Covers: R-AUTH-25
#[test]
fn redacts_join_tokens_and_machine_secrets_and_leaves_other_text() {
    let secret = format!("tks_{}", "Ab9-_".repeat(8));
    let cases = [
        (
            "join with tkj_abcDEF-_123 now".to_owned(),
            "join with [REDACTED] now".to_owned(),
        ),
        (
            format!("Authorization: Bearer {secret}"),
            "Authorization: Bearer [REDACTED]".to_owned(),
        ),
        (
            format!(r#"{{"machine_secret":"{secret}","machine_id":"m_x"}}"#),
            r#"{"machine_secret":"[REDACTED]","machine_id":"m_x"}"#.to_owned(),
        ),
        (
            "a=tkj_x b=tks_y".to_owned(),
            "a=[REDACTED] b=[REDACTED]".to_owned(),
        ),
        ("xtks_abc.".to_owned(), "x[REDACTED].".to_owned()),
        (
            "bare tkj_ and tks_ prefixes".to_owned(),
            "bare tkj_ and tks_ prefixes".to_owned(),
        ),
        (
            "tkj tks_ tk_abc héllo ✓".to_owned(),
            "tkj tks_ tk_abc héllo ✓".to_owned(),
        ),
        (String::new(), String::new()),
    ];
    for (input, expected) in cases {
        assert_eq!(redact_secrets(&input), expected, "input {input:?}");
    }
}

proptest! {
    // Covers: R-AUTH-25
    #[test]
    fn text_without_secret_prefixes_is_unchanged(text in "[a-zA-Z0-9 .,:=\"{}é_-]{0,80}") {
        prop_assume!(!text.contains("tkj_") && !text.contains("tks_"));
        prop_assert_eq!(redact_secrets(&text), text);
    }

    // Covers: R-AUTH-25
    #[test]
    fn embedded_secrets_are_fully_replaced(
        before in "[a-z ]{0,12}",
        kind in prop_oneof![Just("tkj_"), Just("tks_")],
        body in "[A-Za-z0-9_-]{1,64}",
        after in "[ .,:\"]{0,12}",
    ) {
        let input = format!("{before}{kind}{body}{after}");
        prop_assert_eq!(redact_secrets(&input), format!("{before}[REDACTED]{after}"));
    }
}
