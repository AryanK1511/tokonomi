use proptest::prelude::*;
use serde_json::{Value, json};
use tokonomi_core::model::Tool;
use tokonomi_integrations::config::{
    CollectionPolicy, ConfigError, HubConfig, RedactionPolicy, Subscription, bundled_plan_catalog,
    default_tokonomi_config_json, parse_tokonomi_config, parse_usd_nanodollars, provider_for_tool,
    resolve_plan_prices,
};

fn default_config() -> Value {
    json!({
        "subscriptions": [],
        "hub": {
            "local_collection": true,
            "server": { "url": "http://127.0.0.1:7742" },
            "logging": {
                "traces": true,
                "exclude_projects": [],
                "exclude_trace_projects": [],
                "redaction": { "enabled": true, "extra_patterns": [] }
            },
            "machines": {}
        }
    })
}

fn parse_hub_config(text: &str) -> Result<HubConfig, ConfigError> {
    parse_tokonomi_config(text).map(|c| c.hub_config())
}

fn with(path: &[&str], value: Value) -> String {
    let mut config = default_config();
    let mut slot = &mut config;
    for key in path {
        slot = &mut slot[*key];
    }
    *slot = value;
    config.to_string()
}

fn sub(provider: &str, plan: &str, custom: Option<u64>) -> Subscription {
    Subscription {
        provider: provider.to_owned(),
        plan: plan.to_owned(),
        custom_monthly_nanodollars: custom,
    }
}

fn catalog_price(provider: &str, plan: &str) -> Option<u64> {
    bundled_plan_catalog()
        .into_iter()
        .find(|p| p.provider == provider && p.plan == plan)
        .map(|p| p.monthly_nanodollars)
}

const USD: u64 = 1_000_000_000;

// Covers: R-CFG-1
#[test]
fn bundled_plan_catalog_has_exact_nanodollar_prices() {
    let expected: &[(&str, &str, u64)] = &[
        ("anthropic", "free", 0),
        ("anthropic", "pro", 20 * USD),
        ("anthropic", "max", 100 * USD),
        ("anthropic", "ultra", 200 * USD),
        ("openai", "free", 0),
        ("openai", "go", 8 * USD),
        ("openai", "plus", 20 * USD),
        ("openai", "pro_100", 100 * USD),
        ("openai", "pro_200", 200 * USD),
        ("openai", "pro_500", 500 * USD),
        ("openai", "business", 25 * USD),
        ("google", "free", 0),
        ("google", "ai_pro", 19_990_000_000),
        ("google", "ai_ultra_5x", 99_990_000_000),
        ("google", "ai_ultra_20x", 199_990_000_000),
        ("google", "enterprise", 30 * USD),
    ];
    let catalog = bundled_plan_catalog();
    assert_eq!(catalog.len(), expected.len());
    for (provider, plan, price) in expected {
        assert_eq!(
            catalog_price(provider, plan),
            Some(*price),
            "{provider}/{plan}"
        );
    }
}

// Covers: R-CFG-2
#[test]
fn plan_price_per_tool_sums_provider_subscriptions_with_custom_override() {
    assert_eq!(provider_for_tool(Tool::ClaudeCode), "anthropic");
    assert_eq!(provider_for_tool(Tool::Codex), "openai");
    assert_eq!(provider_for_tool(Tool::Antigravity), "google");

    let prices = resolve_plan_prices(&[
        sub("anthropic", "max", None),
        sub("anthropic", "max", None),
        sub("openai", "plus", Some(25 * USD)),
        sub("openai", "business", None),
    ]);
    assert_eq!(prices.by_tool.get(&Tool::ClaudeCode), Some(&(200 * USD)));
    assert_eq!(prices.by_tool.get(&Tool::Codex), Some(&(50 * USD)));
    assert_eq!(
        prices.by_tool.get(&Tool::Antigravity).copied().unwrap_or(0),
        0
    );
    assert_eq!(prices.overall_nanodollars, 250 * USD);
}

proptest! {
    // Covers: R-CFG-2
    #[test]
    fn plan_price_sums_saturate_without_overflow(customs in proptest::collection::vec(any::<u64>(), 0..6)) {
        let subs: Vec<_> = customs.iter().map(|c| sub("anthropic", "pro", Some(*c))).collect();
        let expected = customs.iter().fold(0u64, |acc, c| acc.saturating_add(*c));
        let prices = resolve_plan_prices(&subs);
        prop_assert_eq!(prices.by_tool.get(&Tool::ClaudeCode).copied().unwrap_or(0), expected);
        prop_assert_eq!(prices.overall_nanodollars, expected);
    }
}

// Covers: R-CFG-3
#[test]
fn unmapped_provider_counts_only_toward_overall_plan_price() {
    let prices = resolve_plan_prices(&[
        sub("mistral", "le_chat_pro", Some(15 * USD)),
        sub("anthropic", "pro", None),
    ]);
    assert_eq!(prices.by_tool.get(&Tool::ClaudeCode), Some(&(20 * USD)));
    assert_eq!(prices.by_tool.values().sum::<u64>(), 20 * USD);
    assert_eq!(prices.overall_nanodollars, 35 * USD);
}

// Covers: R-CFG-4
#[test]
fn custom_monthly_usd_accepts_only_plain_non_negative_decimals() {
    for (literal, expected) in [
        ("0", 0),
        ("20", 20 * USD),
        ("19.99", 19_990_000_000),
        ("0.000000001", 1),
        ("100.5", 100_500_000_000),
    ] {
        assert_eq!(parse_usd_nanodollars(literal), Ok(expected), "{literal}");
    }
    for literal in [
        "\"19.99\"",
        "-5",
        "1e2",
        "1E2",
        "19.9999999999",
        "18446744074",
        "",
        "abc",
    ] {
        assert!(parse_usd_nanodollars(literal).is_err(), "{literal}");
    }

    let parsed = parse_hub_config(&with(
        &["subscriptions"],
        json!([{ "provider": "google", "plan": "ai_pro", "custom_monthly_usd": 19.99 }]),
    ));
    assert_eq!(
        parsed.map(|c| c.subscriptions),
        Ok(vec![sub("google", "ai_pro", Some(19_990_000_000))])
    );
    for raw in [r#""19.99""#, "-1", "1e2", "1.0000000001"] {
        let text = default_config().to_string().replace(
            r#""subscriptions":[]"#,
            &format!(r#""subscriptions":[{{"provider":"openai","plan":"plus","custom_monthly_usd":{raw}}}]"#),
        );
        assert!(parse_hub_config(&text).is_err(), "{raw}");
    }
}

proptest! {
    // Covers: R-CFG-4
    #[test]
    fn custom_monthly_usd_round_trips_integer_math(whole in 0u64..1_000_000, frac in 0u64..1_000_000_000) {
        let literal = format!("{whole}.{frac:09}");
        prop_assert_eq!(parse_usd_nanodollars(&literal), Ok(whole * USD + frac));
    }
}

// Covers: R-CFG-5
#[test]
fn unknown_provider_or_plan_requires_custom_price() {
    for entry in [
        json!({ "provider": "anthropic", "plan": "mega" }),
        json!({ "provider": "mistral", "plan": "pro" }),
    ] {
        let err = parse_hub_config(&with(&["subscriptions"], json!([entry.clone()])));
        let message = err.err().map(|e| e.message).unwrap_or_default();
        assert!(
            message.contains(entry["plan"].as_str().unwrap_or_default()),
            "{entry}: {message}"
        );
    }
    assert!(
        parse_hub_config(&with(
            &["subscriptions"],
            json!([{ "provider": "mistral", "plan": "pro", "custom_monthly_usd": 15 }]),
        ))
        .is_ok()
    );
}

// Covers: R-CFG-6
#[test]
fn server_url_validation_matches_agent_transport_guard() {
    for ok in [
        "http://127.0.0.1:7742",
        "http://localhost:9000/",
        "http://[::1]:7742",
        "https://hub.example.ts.net",
        "https://hub.example.com:8443/",
    ] {
        assert!(
            parse_hub_config(&with(&["hub", "server", "url"], json!(ok))).is_ok(),
            "{ok}"
        );
    }
    for bad in [
        "127.0.0.1:7742",
        "ftp://127.0.0.1",
        "http://0.0.0.0:7742",
        "http://100.101.102.103:7742",
        "http://hub.local:7742",
        "https://user:pw@hub.example.com",
        "https://hub.example.com/tokonomi",
        "https://hub.example.com/?x=1",
        "https://hub.example.com/#frag",
        "",
    ] {
        assert!(
            parse_hub_config(&with(&["hub", "server", "url"], json!(bad))).is_err(),
            "{bad}"
        );
    }
}

// Covers: R-CFG-7
#[test]
fn bind_address_follows_server_url_scheme() -> Result<(), Box<dyn std::error::Error>> {
    for (url, bind) in [
        ("http://127.0.0.1:7742", "127.0.0.1:7742"),
        ("http://localhost:9000", "localhost:9000"),
        ("http://127.0.0.1", "127.0.0.1:80"),
        ("http://[::1]:7000", "[::1]:7000"),
        ("https://hub.example.ts.net", "127.0.0.1:7742"),
        ("https://hub.example.com:8443", "127.0.0.1:7742"),
    ] {
        let config = parse_hub_config(&with(&["hub", "server", "url"], json!(url)))?;
        assert_eq!(config.bind_addr(), bind, "{url}");
    }
    Ok(())
}

// Covers: R-CFG-8
#[test]
fn invalid_extra_pattern_is_rejected_with_its_text() {
    let err = parse_hub_config(&with(
        &["hub", "logging", "redaction", "extra_patterns"],
        json!(["ok-[0-9]+", "(unclosed"]),
    ));
    assert!(err.err().is_some_and(|e| e.message.contains("(unclosed")));

    let mut config = default_config();
    config["hub"]["machines"] = json!({ "m_x": { "hostname": "h", "logging": { "redaction": { "extra_patterns": ["[z-a]"] } } } });
    let err = parse_hub_config(&config.to_string());
    assert!(err.err().is_some_and(|e| e.message.contains("[z-a]")));
}

// Covers: R-CFG-9
#[test]
fn unknown_keys_and_tools_are_rejected_by_name() {
    let mut machine_typo = default_config();
    machine_typo["hub"]["machines"] =
        json!({ "m_x": { "hostname": "h", "logging": { "trace": false } } });
    let cases = [
        (with(&["hub", "logging", "trace"], json!(false)), "trace"),
        (with(&["extra"], json!(1)), "extra"),
        (with(&["hub", "server", "port"], json!(1)), "port"),
        (
            with(&["hub", "logging", "tools"], json!(["cursor"])),
            "cursor",
        ),
        (machine_typo.to_string(), "trace"),
    ];
    for (text, name) in cases {
        let err = parse_hub_config(&text);
        assert!(
            err.as_ref().err().is_some_and(|e| e.message.contains(name)),
            "{name}: {err:?}"
        );
    }
    let err = parse_hub_config("{\n  \"hub\": ");
    assert!(
        err.err()
            .is_some_and(|e| e.line == Some(2) && e.column.is_some())
    );
}

// Covers: R-CFG-10
#[test]
fn default_config_text_parses_to_hub_defaults() -> Result<(), Box<dyn std::error::Error>> {
    let text = default_tokonomi_config_json();
    let value = serde_json::from_str::<Value>(&text)?;
    assert_eq!(value["hub"], default_config()["hub"]);
    let config = parse_hub_config(&text)?;
    assert_eq!(config.server_url, "http://127.0.0.1:7742");
    assert!(config.subscriptions.is_empty() && config.machines.is_empty());
    Ok(())
}

fn policy(traces: bool, tools: &[Tool], enabled: bool, patterns: &[&str]) -> CollectionPolicy {
    CollectionPolicy {
        traces,
        tools: tools.to_vec(),
        exclude_projects: vec![],
        exclude_trace_projects: vec![],
        redaction: RedactionPolicy {
            enabled,
            extra_patterns: patterns.iter().map(|p| (*p).to_owned()).collect(),
        },
    }
}

// Covers: R-CFG-24
#[test]
fn collection_policy_replaces_set_fields_and_inherits_omitted_ones()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = default_config();
    config["hub"]["logging"]["exclude_projects"] = json!(["github.com/acme/secret"]);
    config["hub"]["logging"]["redaction"]["extra_patterns"] = json!(["acme-[0-9]+"]);
    config["hub"]["machines"] = json!({
        "m_a": { "hostname": "a", "logging": { "tools": ["codex"], "redaction": { "enabled": false } } },
        "m_b": { "hostname": "b", "logging": { "exclude_projects": [], "redaction": { "extra_patterns": ["b-[0-9]+"] } } },
        "m_c": { "hostname": "c" }
    });
    let parsed = parse_hub_config(&config.to_string())?;

    let a = parsed.collection_policy("m_a");
    assert_eq!(a.tools, vec![Tool::Codex]);
    assert!(a.traces);
    assert_eq!(
        a.exclude_projects,
        vec!["github.com/acme/secret".to_owned()]
    );
    assert!(!a.redaction.enabled);
    assert_eq!(a.redaction.extra_patterns, vec!["acme-[0-9]+".to_owned()]);

    let b = parsed.collection_policy("m_b");
    assert!(b.exclude_projects.is_empty());
    assert!(b.redaction.enabled);
    assert_eq!(b.redaction.extra_patterns, vec!["b-[0-9]+".to_owned()]);
    assert_eq!(
        b.tools,
        tokonomi_integrations::registry::Registry::builtin().tools()
    );

    assert_eq!(parsed.collection_policy("m_c"), parsed.logging);
    assert_eq!(parsed.collection_policy("m_unknown"), parsed.logging);
    Ok(())
}

// Covers: R-CFG-31
#[test]
fn collection_policy_allows_only_listed_tools() {
    let p = policy(true, &[Tool::Codex], true, &[]);
    assert!(p.allows_tool(Tool::Codex));
    assert!(!p.allows_tool(Tool::ClaudeCode));
    assert!(!p.allows_tool(Tool::Antigravity));
}
