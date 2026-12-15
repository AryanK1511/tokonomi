use serde_json::{Value, json};
use tokonomi_core::model::Tool;
use tokonomi_integrations::config::{
    CollectionPolicy, ConfigError, HubConfig, default_tokonomi_config_json, parse_tokonomi_config,
};

fn default_config() -> Value {
    json!({
        "hub": {
            "local_collection": true,
            "server": { "url": "http://127.0.0.1:7742" },
            "logging": {
                "traces": true,
                "exclude_projects": [],
                "exclude_trace_projects": []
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

// Covers: R-CFG-42, R-LFT-6
#[test]
fn default_config_and_resolved_policy_omit_trace_redaction()
-> Result<(), Box<dyn std::error::Error>> {
    let config = default_tokonomi_config_json();
    let value: Value = serde_json::from_str(&config)?;
    for section in [&value["capture"], &value["hub"]["logging"]] {
        assert_eq!(section["traces"], true);
        assert!(section.get("redaction").is_none(), "{section}");
    }
    assert_eq!(value["sync"], json!({"usage":true,"traces":true}));
    let policy = parse_hub_config(&config)?.collection_policy("m_x");
    assert!(serde_json::to_value(policy)?.get("redaction").is_none());
    Ok(())
}

// Covers: R-CFG-42, R-CFG-9
#[test]
fn obsolete_redaction_is_unknown_even_with_valid_patterns() {
    let old = json!({"enabled":false,"extra_patterns":["example"]});
    for config in [
        json!({"capture":{"redaction":old}}),
        json!({"hub":{"logging":{"redaction":old}}}),
        json!({"hub":{"machines":{"m_x":{"hostname":"x","logging":{"redaction":old}}}}}),
    ] {
        let result = parse_tokonomi_config(&config.to_string());
        assert!(
            result.is_err_and(|e| e.message.contains("redaction")),
            "{config}"
        );
    }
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
    assert!(config.machines.is_empty());
    for key in ["usage_mappings", "subscriptions"] {
        assert!(value.get(key).is_none());
    }
    Ok(())
}

fn policy(traces: bool, tools: &[Tool]) -> CollectionPolicy {
    CollectionPolicy {
        traces,
        tools: tools.to_vec(),
        exclude_projects: vec![],
        exclude_trace_projects: vec![],
    }
}

// Covers: R-CFG-24
#[test]
fn collection_policy_replaces_set_fields_and_inherits_omitted_ones()
-> Result<(), Box<dyn std::error::Error>> {
    let mut config = default_config();
    config["hub"]["logging"]["exclude_projects"] = json!(["github.com/acme/secret"]);
    config["hub"]["machines"] = json!({
        "m_a": { "hostname": "a", "logging": { "tools": ["codex"] } },
        "m_b": { "hostname": "b", "logging": { "exclude_projects": [] } },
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

    let b = parsed.collection_policy("m_b");
    assert!(b.exclude_projects.is_empty());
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
    let p = policy(true, &[Tool::Codex]);
    assert!(p.allows_tool(Tool::Codex));
    assert!(!p.allows_tool(Tool::ClaudeCode));
    assert!(!p.allows_tool(Tool::Antigravity));
}
