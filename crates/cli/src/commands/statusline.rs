use crate::cli::CliError;
use crate::config::{default_config_path, default_db_path, load_config};
use std::path::Path;
use tokonomi_store::TokonomiStore;

pub(crate) fn record(args: &[String], now: jiff::Timestamp) -> Result<String, CliError> {
    use std::io::{IsTerminal, Read, Write};
    let forward = args.first().is_some_and(|a| a == "--forward");
    let mut input = Vec::new();
    if forward {
        if std::io::stdout().is_terminal() {
            return Err(CliError::Args(
                "--forward requires a pipe to your existing status line".into(),
            ));
        }
        std::io::stdin()
            .read_to_end(&mut input)
            .map_err(crate::config::ConfigError::Io)?;
        std::io::stdout()
            .write_all(&input)
            .map_err(crate::config::ConfigError::Io)?;
        std::io::stdout()
            .flush()
            .map_err(crate::config::ConfigError::Io)?;
        // Forward first. A disabled source, unreadable config or unavailable database
        // must never take the user's original status line down.
        if collect(&args[1..], now, input.as_slice()).is_err() {
            eprintln!("Tokonomi could not save the plan reading.");
        }
        return Ok(String::new());
    }
    collect(args, now, std::io::stdin().lock())
}

fn collect(
    args: &[String],
    now: jiff::Timestamp,
    input: impl std::io::Read,
) -> Result<String, CliError> {
    let path = match args {
        [] => None,
        [flag, path] if flag == "--config" => Some(Path::new(path)),
        _ => {
            return Err(CliError::Args(
                "Usage: tokonomi claude-statusline [--config <path>]".into(),
            ));
        }
    };
    let config = load_config(path, &default_config_path())?;
    let value = serde_json::from_reader(input)
        .map_err(|_| CliError::Args("Expected Claude Code status line JSON on stdin".into()))?;
    if !config
        .sources
        .enabled(tokonomi_core::model::Tool::ClaudeCode)
    {
        return Ok(String::new());
    }
    let samples = tokonomi_integrations::parsers::claude::status_limits(&value, now.as_second());
    let db = config.db_path.unwrap_or_else(default_db_path);
    TokonomiStore::open(&db)?.record_status_line(&samples, now.as_second())?;
    Ok(display(&samples))
}

pub(super) fn display(samples: &[tokonomi_store::PlanUsage]) -> String {
    samples
        .iter()
        .map(|s| {
            format!(
                "{} {}.{:02}%",
                if s.minutes == 300 { "5h" } else { "7d" },
                s.used_bps / 100,
                s.used_bps % 100
            )
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[test]
fn parses_only_enabled_sources_and_explicit_config_flags() -> Result<(), Box<dyn std::error::Error>>
{
    let dir = tempfile::tempdir()?;
    let cfg = dir.path().join("config.json");
    let db = dir.path().join("store");
    let now = jiff::Timestamp::from_second(100)?;
    let read = |flag: &str| {
        collect(
            &[flag.into(), cfg.to_string_lossy().into_owned()],
            now,
            br#"{"rate_limits":{"seven_day":{"used_percentage":45.5,"resets_at":500}}}"#.as_slice(),
        )
    };
    for enabled in [false, true] {
        std::fs::write(
            &cfg,
            serde_json::json!({"db_path":db,"sources":{"claude_code":{"enabled":enabled}}})
                .to_string(),
        )?;
        assert!(read("--unknown").is_err());
        assert_eq!(read("--config")?, if enabled { "7d 45.50%" } else { "" });
        assert_eq!(db.exists(), enabled);
    }
    Ok(())
}
