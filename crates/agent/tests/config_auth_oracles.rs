use proptest::prelude::*;
use tempfile::TempDir;
use tokonomi_agent::config::{AgentConfig, AgentConfigError, load_agent_config};
use tokonomi_agent::credentials::{
    Credentials, CredentialsError, load_credentials, save_credentials,
};
use tokonomi_agent::transport::{TransportError, validate_hub_url};

// Covers: R-AGNT-1
#[test]
fn agent_config_defaults_missing_explicit_and_invalid_json()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let missing_default = dir.path().join("config.json");

    let cfg = load_agent_config(None, &missing_default)?;
    assert_eq!(cfg, AgentConfig::default());
    assert_eq!(cfg.watcher.debounce_ms, 300);
    assert_eq!(cfg.watcher.rescan_interval_secs, 300);
    assert_eq!(cfg.watcher.wake_jump_threshold_secs, 30);
    assert!(!cfg.allow_insecure_http);

    let missing_explicit = dir.path().join("explicit-missing.json");
    let err = load_agent_config(Some(&missing_explicit), &missing_default);
    assert!(matches!(err, Err(AgentConfigError::MissingExplicitFile(_))));

    let bad_json = dir.path().join("bad.json");
    std::fs::write(&bad_json, "{not valid json")?;
    let parse_err = load_agent_config(Some(&bad_json), &missing_default);
    assert!(matches!(parse_err, Err(AgentConfigError::Parse(_))));

    let good_json = dir.path().join("good.json");
    std::fs::write(
        &good_json,
        r#"{
  "allow_insecure_http": true,
  "watcher": {
    "debounce_ms": 150,
    "rescan_interval_secs": 120,
    "wake_jump_threshold_secs": 45
  }
}"#,
    )?;
    let loaded = load_agent_config(Some(&good_json), &missing_default)?;
    assert!(loaded.allow_insecure_http);
    assert_eq!(loaded.watcher.debounce_ms, 150);
    assert_eq!(loaded.watcher.rescan_interval_secs, 120);
    assert_eq!(loaded.watcher.wake_jump_threshold_secs, 45);
    Ok(())
}

// Covers: R-AGNT-2
#[test]
fn transport_guard_enforces_https_and_loopback_exemptions() -> Result<(), Box<dyn std::error::Error>>
{
    assert_eq!(
        validate_hub_url("https://hub.tokonomi.sh/", false)?,
        "https://hub.tokonomi.sh"
    );
    assert_eq!(
        validate_hub_url("http://127.0.0.1:8080/", false)?,
        "http://127.0.0.1:8080"
    );
    assert_eq!(
        validate_hub_url("http://localhost:3000", false)?,
        "http://localhost:3000"
    );
    assert_eq!(
        validate_hub_url("http://LOCALHOST", false)?,
        "http://LOCALHOST"
    );
    assert_eq!(
        validate_hub_url("http://[::1]:8080", false)?,
        "http://[::1]:8080"
    );

    assert!(matches!(
        validate_hub_url("http://hub.example.com", false),
        Err(TransportError::InsecureUrl(_))
    ));
    assert!(matches!(
        validate_hub_url("http://192.168.1.10:8080", false),
        Err(TransportError::InsecureUrl(_))
    ));
    assert!(matches!(
        validate_hub_url("http://user:pass@127.0.0.1:8080", false),
        Err(TransportError::InsecureUrl(_))
    ));
    assert_eq!(
        validate_hub_url("http://hub.example.com:8080/", true)?,
        "http://hub.example.com:8080"
    );

    assert!(matches!(
        validate_hub_url("ftp://hub.example.com", true),
        Err(TransportError::InvalidUrl(_))
    ));
    assert!(matches!(
        validate_hub_url("https://", true),
        Err(TransportError::InvalidUrl(_))
    ));
    assert!(matches!(
        validate_hub_url("", false),
        Err(TransportError::InvalidUrl(_))
    ));
    Ok(())
}

// Covers: R-AGNT-2
proptest! {
    #[test]
    fn non_loopback_http_rejected_without_allow_flag(
        host in "[a-z]{3,12}\\.[a-z]{2,6}",
        port in prop::option::of(1u16..65535u16),
    ) {
        let url = match port {
            Some(p) => format!("http://{host}:{p}"),
            None => format!("http://{host}"),
        };
        prop_assert!(matches!(
            validate_hub_url(&url, false),
            Err(TransportError::InsecureUrl(_))
        ));
        prop_assert!(validate_hub_url(&url, true).is_ok());

        let https_url = format!("https://{host}");
        prop_assert!(validate_hub_url(&https_url, false).is_ok());
    }
}

// Covers: R-AGNT-3
#[test]
fn credentials_saved_atomically_with_0600_and_rejects_permissive_mode()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = TempDir::new()?;
    let path = dir.path().join("nested/credentials.json");

    let missing = load_credentials(&path);
    assert!(matches!(missing, Err(CredentialsError::NotFound(_))));

    let creds = Credentials {
        hub_url: "https://hub.example.com".to_owned(),
        machine_id: "m_abc123".to_owned(),
        machine_secret: "tks_secret_value_0123456789".to_owned(),
    };
    save_credentials(&path, &creds)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(&path)?.permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    let loaded = load_credentials(&path)?;
    assert_eq!(loaded, creds);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        let err = match load_credentials(&path) {
            Ok(_) => return Err("expected InsecurePermissions error".into()),
            Err(e) => e,
        };
        assert!(matches!(err, CredentialsError::InsecurePermissions(_)));
        assert!(err.to_string().contains("chmod 600"));
    }

    Ok(())
}

// Covers: R-AGNT-4
#[test]
fn credentials_debug_redacts_machine_secret() {
    let creds = Credentials {
        hub_url: "https://hub.example.com".to_owned(),
        machine_id: "m_xyz".to_owned(),
        machine_secret: "tks_super_secret_should_never_leak".to_owned(),
    };
    let rendered = format!("{creds:?}");
    assert!(rendered.contains("https://hub.example.com"));
    assert!(rendered.contains("m_xyz"));
    assert!(rendered.contains("[REDACTED]"));
    assert!(!rendered.contains("tks_super_secret_should_never_leak"));
}
