use std::collections::BTreeMap;

use super::*;
use crate::config::validation::parse_server_url;

#[test]
fn bracketed_loopback_without_port_binds_port_80() {
    let config = HubConfig {
        server_url: "http://[::1]".to_owned(),
        subscriptions: vec![],
        logging: CollectionPolicy::default(),
        machines: BTreeMap::new(),
    };
    assert!(parse_server_url("http://[::1]").is_ok());
    assert!(parse_server_url("http://[::1]x").is_err());
    assert_eq!(config.bind_addr(), "[::1]:80");
}

#[test]
fn bare_asterisk_without_slash_is_not_treated_as_wildcard() {
    let policy = CollectionPolicy {
        exclude_projects: vec!["github.com/org*".to_owned()],
        ..CollectionPolicy::default()
    };
    assert!(policy.allows_project(Some("github.com/org/repo")));
    assert!(policy.allows_project(Some("github.com/org2")));
    assert!(!policy.allows_project(Some("github.com/org*")));
}
