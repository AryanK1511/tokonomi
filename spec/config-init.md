# Tokonomi Specification — Config Initialization, Tool-Keyed Sources & Subscription Inference

> Scope: creating the **Initial Config** when `~/.config/tokonomi/config.json` is missing, the tool-keyed `sources` section that replaces the flat source keys and `capture.tools`, single-segment `*` folder expansion, inferring `subscriptions` from local Claude Code and Codex files, and `config.db_path` for `tokonomi hub serve` / `tokonomi dashboard`.
>
> Amends `R-CLI-4` (`SPEC.md`), `R-CFG-1` and `R-CFG-10` (`spec/config.md`), `R-LFT-6`, `R-LFT-9`, `R-LFT-11`, `R-LFT-13`, `R-LFT-22` (`spec/local-first-traces.md`), and `R-AGNT-24` (`spec/agent.md`).
>
> Deferred: per-month subscription history from Codex `plan_type`, Antigravity plan detection, and a `tokonomi init` command.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: parses and validates the tool-keyed `sources` section and rejects removed keys; pure plan-string mapping for Claude Code and Codex.
- **`crates/agent` (`tokonomi-agent`)**: the config initializer (builds the **Initial Config**, reads `~/.claude.json` and Codex session logs, no-clobber file creation) and `*` folder expansion in the source resolver.
- **`crates/cli` (`tokonomi-cli`)**: runs the config initializer before loading config, reports creation and failure on `stderr`, and resolves `config.db_path` for Hub commands.
- **`crates/hub` (`tokonomi-hub`)**: plain-default fallback creation under the same no-clobber rule.

## Tool-Keyed Sources Shape

```json
"sources": {
  "claude_code": { "enabled": true, "projects_dirs": ["<home>/.claude/projects"] },
  "codex":       { "enabled": true, "sessions_dirs": ["<home>/.codex/sessions"] },
  "antigravity": { "enabled": true, "conversations_dirs": [
    "<home>/.gemini/antigravity-cli/conversations",
    "<home>/Library/Application Support/orca/agy-sessions/*/conversations"
  ] }
}
```

`<home>` is the absolute home directory. Every key inside `sources` is optional.

---

## Sources Parsing & Resolution (`INIT`)

- `R-INIT-1` [golden, negative]: The **Tokonomi Config** parser shall accept `sources` as an object whose only allowed keys are `claude_code` (`enabled`, `projects_dirs`), `codex` (`enabled`, `sessions_dirs`), and `antigravity` (`enabled`, `conversations_dirs`), defaulting each omitted `enabled` to `true`; if any other key appears inside `sources` or a tool entry, then the config parser shall reject the file with an error naming that key.
- `R-INIT-2` [negative]: If a **Tokonomi Config** contains `sources.claude_projects_dir`, `sources.codex_sessions_dir`, `sources.antigravity_dirs`, or `capture.tools`, then the config parser shall reject the file with an error naming that key and its replacement (`sources.claude_code.projects_dirs`, `sources.codex.sessions_dirs`, `sources.antigravity.conversations_dirs`, or `sources.<tool>.enabled`).
- `R-INIT-3` [golden]: Where a tool entry or its folder list is omitted from `sources`, the source resolver shall use that tool's default folders: `<home>/.claude/projects` for `claude_code`, `<home>/.codex/sessions` for `codex`, and `<home>/.gemini/antigravity-cli/conversations` plus `<home>/Library/Application Support/orca/agy-sessions/*/conversations` for `antigravity`.
- `R-INIT-4` [golden]: Where a tool's folder list is an empty array, the source resolver shall resolve no folders for that tool.
- `R-INIT-5` [golden, proptest]: Where a folder path component is exactly `*`, the source resolver shall expand it to every existing directory name at that position, in byte-wise sorted order, on watcher startup and on every periodic rescan; a `*` inside a longer component shall match only a literal `*`.
- `R-INIT-6` [golden]: Where `sources.<tool>.enabled = false`, the **Agent** and `tokonomi local` shall scan no folder of that Tool, store no **Usage Event** from it, and capture no **Trace Chunk** from it.

## Initial Config Creation (`INIT`)

- `R-INIT-7` [golden]: When `tokonomi local`, any `tokonomi agent` subcommand, `tokonomi hub serve`, or `tokonomi dashboard` runs without `--config` and `~/.config/tokonomi/config.json` does not exist, the CLI shall create that file with the **Initial Config** before loading configuration and then load the created file.
- `R-INIT-8` [negative]: Where `--config <path>` is passed or the command is `tokonomi pricing update`, the CLI shall create no **Tokonomi Config** file.
- `R-INIT-9` [golden]: The config initializer shall write the **Initial Config** as the `R-LFT-6` default shape with `db_path` set to the absolute path `<home>/.local/share/tokonomi/tokonomi.sqlite`, `sources` set to the Tool-Keyed Sources Shape above with every default folder written as an absolute path whether or not it exists, and `subscriptions` set to the inferred entries of `R-INIT-16` to `R-INIT-20` in the order `anthropic`, `openai`; the written file shall parse under `R-LFT-6`.
- `R-INIT-10` [golden, negative]: The config initializer shall create the file by writing a temporary file in the target directory and hard-linking it to the target path; if the target path exists at link time, then the config initializer shall remove its temporary file, leave the existing file byte-for-byte unchanged, and load the existing file.
- `R-INIT-11` [golden]: When the config initializer creates the file, the CLI shall write exactly one line `tokonomi: created config at <path>` to `stderr` and nothing to `stdout`; where the file already exists, the CLI shall write no such line.
- `R-INIT-12` [negative]: If `tokonomi local` or a `tokonomi agent` subcommand cannot create the config directory or file, then the CLI shall write one line naming the path and the OS error to `stderr`, continue with the **Initial Config** held in memory, and leave its exit status unaffected by the failure.
- `R-INIT-13` [negative]: If `tokonomi hub serve` or `tokonomi dashboard` cannot create the config directory or file, then the CLI shall exit with a non-zero status and write the path and the OS error to `stderr`.
- `R-INIT-14` [golden]: If the **Tokonomi Config** file is deleted while the **Agent** is running, then the **Agent** shall keep the last valid config active and shall not recreate the file.
- `R-INIT-15` [golden]: When `tokonomi hub serve` or `tokonomi dashboard` runs without `--db`, the CLI shall open the legacy `~/.local/share/tokonomi/hub.sqlite` where it exists, otherwise `config.db_path` where set, otherwise `~/.local/share/tokonomi/tokonomi.sqlite`.

## Subscription Inference (`INIT`)

- `R-INIT-16` [golden]: When building the **Initial Config**, the config initializer shall read `oauthAccount.organizationType` and `oauthAccount.organizationRateLimitTier` from `<home>/.claude.json`, trim and lowercase both, and add `{ "provider": "anthropic", "plan": "pro" }` for `claude_pro`, `{ "provider": "anthropic", "plan": "max" }` for `claude_max` with a tier matching `(?:^|_)max_5x$`, and `{ "provider": "anthropic", "plan": "ultra" }` for `claude_max` with a tier matching `(?:^|_)max_20x$`.
- `R-INIT-17` [golden, negative]: If `<home>/.claude.json` is missing, unreadable, or invalid JSON, lacks `oauthAccount`, or holds an `organizationType` other than `claude_pro` or `claude_max`, or `claude_max` with a tier matching neither `max_5x` nor `max_20x`, then the config initializer shall add no `anthropic` subscription and continue without error.
- `R-INIT-18` [golden]: When building the **Initial Config**, the config initializer shall take `payload.rate_limits.plan_type` from the `payload.type = "token_count"` line with the greatest parsed top-level `timestamp` across every `*.jsonl` file under `<home>/.codex/sessions`, independent of file modification time and path order, trim and lowercase it, and add an `openai` subscription with plan `free`, `go`, or `plus` for the same value, `business` for `business` or `team`, and `pro_100` for `prolite`.
- `R-INIT-19` [golden, negative]: If no Codex `token_count` line carries a `plan_type`, or the selected value is `pro`, `unknown`, empty, or absent from `R-INIT-18`, then the config initializer shall add no `openai` subscription; the config initializer shall skip unreadable files and unparseable lines without error.
- `R-INIT-20` [golden]: The config initializer shall add no `google` subscription.
- `R-INIT-21` [negative, lint]: The config initializer shall read no macOS Keychain item and no `<home>/.codex/auth.json`, send no network request, and write no value from `<home>/.claude.json` or Codex session logs other than the inferred `provider` and `plan` to the config file, `stdout`, or `stderr`.
