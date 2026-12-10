use proptest::prelude::*;
use tokonomi_core::config::{CollectionPolicy, RedactionPolicy};
use tokonomi_core::model::Tool;

fn policy_with(exclude_projects: &[&str], exclude_trace_projects: &[&str]) -> CollectionPolicy {
    CollectionPolicy {
        traces: true,
        tools: vec![Tool::ClaudeCode, Tool::Codex, Tool::Antigravity],
        exclude_projects: exclude_projects.iter().map(|s| (*s).to_owned()).collect(),
        exclude_trace_projects: exclude_trace_projects
            .iter()
            .map(|s| (*s).to_owned())
            .collect(),
        redaction: RedactionPolicy::default(),
    }
}

// Covers: R-POL-1
#[test]
fn project_exclusion_matching_rules_exact_wildcard_prefix_case_and_empty() {
    let policy = policy_with(
        &[
            "",
            "   ",
            "  github.com/Acme/Exact  ",
            "github.com/Wild/*",
            "github.com/Org",
            "~/private/work",
        ],
        &[],
    );

    // None and empty project are never excluded.
    assert!(policy.allows_project(None));
    assert!(policy.allows_project(Some("")));
    assert!(policy.allows_trace_project(None));
    assert!(policy.allows_trace_project(Some("")));

    // Exact match (case-insensitive ASCII, trimmed pattern).
    assert!(!policy.allows_project(Some("github.com/acme/exact")));
    assert!(!policy.allows_project(Some("GITHUB.COM/ACME/EXACT")));
    assert!(policy.allows_project(Some("github.com/acme/exact2")));

    // Wildcard `/*` matches descendants case-insensitively, not bare prefix or sibling.
    assert!(!policy.allows_project(Some("github.com/wild/repo")));
    assert!(!policy.allows_project(Some("GITHUB.COM/WILD/sub/repo")));
    assert!(policy.allows_project(Some("github.com/wild")));
    assert!(policy.allows_project(Some("github.com/wild2/repo")));

    // Prefix match without `/*` matches exact and `<pat>/...`, never sibling `<pat>2`.
    assert!(!policy.allows_project(Some("github.com/org")));
    assert!(!policy.allows_project(Some("github.com/org/repo")));
    assert!(!policy.allows_project(Some("GITHUB.COM/ORG/sub/repo")));
    assert!(policy.allows_project(Some("github.com/org2")));
    assert!(policy.allows_project(Some("github.com/org2/repo")));

    // Local tilde paths follow the same rules.
    assert!(!policy.allows_project(Some("~/private/work")));
    assert!(!policy.allows_project(Some("~/PRIVATE/WORK/secret")));
    assert!(policy.allows_project(Some("~/private/workspace")));
    assert!(policy.allows_project(Some("~/public/app")));
}

// Covers: R-POL-1
#[test]
fn empty_or_whitespace_only_patterns_never_exclude_any_project() {
    let policy = policy_with(&["", "   ", "\t\n"], &["", "  "]);
    for project in [
        "github.com/acme/app",
        "~/code",
        "/tmp/work",
        "/",
        "a",
        "café/repo",
    ] {
        assert!(policy.allows_project(Some(project)), "{project}");
        assert!(policy.allows_trace_project(Some(project)), "{project}");
    }
}

// Covers: R-POL-2
#[test]
fn allows_project_and_allows_trace_project_respect_both_exclusion_lists() {
    let policy = policy_with(
        &["github.com/secret-org", "github.com/blocked/*"],
        &["github.com/trace-only/repo", "github.com/no-traces/*"],
    );

    // Excluded in exclude_projects -> blocked for BOTH usage events and traces.
    assert!(!policy.allows_project(Some("github.com/secret-org/app")));
    assert!(!policy.allows_trace_project(Some("github.com/secret-org/app")));
    assert!(!policy.allows_project(Some("github.com/blocked/service")));
    assert!(!policy.allows_trace_project(Some("github.com/blocked/service")));

    // Excluded only in exclude_trace_projects -> allowed for usage events, blocked for traces.
    assert!(policy.allows_project(Some("github.com/trace-only/repo")));
    assert!(!policy.allows_trace_project(Some("github.com/trace-only/repo")));
    assert!(policy.allows_project(Some("github.com/trace-only/repo/sub")));
    assert!(!policy.allows_trace_project(Some("github.com/trace-only/repo/sub")));
    assert!(policy.allows_project(Some("github.com/no-traces/a")));
    assert!(!policy.allows_trace_project(Some("github.com/no-traces/a")));

    // Allowed in both.
    assert!(policy.allows_project(Some("github.com/public/app")));
    assert!(policy.allows_trace_project(Some("github.com/public/app")));
    assert!(policy.allows_trace_project(Some("github.com/no-traces")));
}

proptest! {
    // Covers: R-POL-1, R-POL-2
    #[test]
    fn excluded_project_always_excludes_traces_and_none_empty_always_allowed(
        excl in proptest::collection::vec("[A-Za-z0-9_./*-]{0,24}", 0..6),
        trace_excl in proptest::collection::vec("[A-Za-z0-9_./*-]{0,24}", 0..6),
        project in "[A-Za-z0-9_./-]{1,32}",
    ) {
        let policy = CollectionPolicy {
            traces: true,
            tools: vec![Tool::ClaudeCode],
            exclude_projects: excl,
            exclude_trace_projects: trace_excl,
            redaction: RedactionPolicy::default(),
        };

        prop_assert!(policy.allows_project(None));
        prop_assert!(policy.allows_project(Some("")));
        prop_assert!(policy.allows_trace_project(None));
        prop_assert!(policy.allows_trace_project(Some("")));

        if !policy.allows_project(Some(&project)) {
            prop_assert!(!policy.allows_trace_project(Some(&project)));
        }

        // ASCII case-insensitivity invariant.
        let upper = project.to_ascii_uppercase();
        let lower = project.to_ascii_lowercase();
        prop_assert_eq!(policy.allows_project(Some(&upper)), policy.allows_project(Some(&lower)));
        prop_assert_eq!(
            policy.allows_trace_project(Some(&upper)),
            policy.allows_trace_project(Some(&lower))
        );
    }

    // Covers: R-POL-1
    #[test]
    fn org_prefix_never_matches_sibling_with_extra_suffix(
        org in "[a-z]{2,8}",
        suffix in "[a-z0-9]{1,5}",
        repo in "[a-z]{2,8}",
    ) {
        let pat = format!("github.com/{org}");
        let child = format!("github.com/{org}/{repo}");
        let sibling = format!("github.com/{org}{suffix}/{repo}");
        let policy = policy_with(&[&pat], &[]);
        prop_assert!(!policy.allows_project(Some(&pat)));
        prop_assert!(!policy.allows_project(Some(&child)));
        prop_assert!(policy.allows_project(Some(&sibling)));
    }
}
