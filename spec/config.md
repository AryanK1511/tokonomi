# Tokonomi Specification — Config: Tokonomi Config, Plans, Policies & Redaction

> Scope: the **Tokonomi Config** file (`config.json`) as the single source of settings for the **Agent**, `tokonomi local`, and the **Hub**; creating the **Initial Config** and inferring subscriptions; the tool-keyed `sources` section; the **Plan Catalog** and subscription pricing; **Capture Policy**, **Sync Policy**, and **Collection Policy** resolution and enforcement, including **Project** exclusion; and layered secret redaction.
>
> Deferred: per-month subscription history from Codex `plan_type`, Antigravity plan detection, a `tokonomi init` command, and DB-backend settings.

## Crate Boundaries

- **`crates/core` (`tokonomi-core`)**: **Tokonomi Config** parser and validator (including tool-keyed `sources`), **Plan Catalog**, pure plan-string mapping for Claude Code and Codex, **Capture Policy** / **Sync Policy** / **Collection Policy** intersection helpers, **Project** exclusion matching (`CollectionPolicy::allows_project`, `CollectionPolicy::allows_trace_project`), and the secret redactor.
- **`crates/agent` (`tokonomi-agent`)**: the config initializer (builds the **Initial Config**, reads `~/.claude.json` and Codex session logs, no-clobber file creation), `*` folder expansion in the source resolver, live config reload, and `EventSyncer` **Project** exclusion.
- **`crates/cli` (`tokonomi-cli`)**: runs the config initializer before loading config, reports creation and failure on `stderr`, and resolves `config.db_path` for Hub commands.
- **`crates/hub` (`tokonomi-hub`)**: reads and writes the **Tokonomi Config** over `/api/v1/config`, resolves **Collection Policies**, and creates a default config under the same no-clobber rule.

## Tokonomi Config Shape

Default path `~/.config/tokonomi/config.json`. The default file omits `hub.logging.tools`. Omission resolves to the registered built-in **Tools** at load time. Every explicit list, including a legacy three-Tool list or an empty list, remains fixed.

```json
{
  "db_path": null,
  "sources": {},
  "watcher": {
    "debounce_ms": 300,
    "rescan_interval_secs": 300,
    "wake_jump_threshold_secs": 30
  },
  "subscriptions": [],
  "capture": {
    "traces": true,
    "exclude_projects": [],
    "exclude_trace_projects": [],
    "redaction": { "enabled": true, "extra_patterns": [] },
    "trace_retention_days": null
  },
  "sync": {
    "usage": true,
    "traces": true
  },
  "hub": {
    "server": { "url": "http://127.0.0.1:7742" },
    "local_collection": true,
    "logging": {
      "traces": true,
      "exclude_projects": [],
      "exclude_trace_projects": [],
      "redaction": { "enabled": true, "extra_patterns": [] }
    },
    "machines": {}
  }
}
```

Legacy-compatible example of the tool-keyed `sources` shape (every key is optional; `<home>` is the absolute home directory):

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

- `subscriptions[]`: `{ "provider", "plan", "custom_monthly_usd"? }`.
- `hub.machines`: map keyed by **Machine** ID to `{ "hostname", "logging"? }`, where `logging` holds any subset of the `hub.logging` fields (`redaction` may itself be partial).
- The **Revision** of a **Tokonomi Config** is the lowercase hex SHA-256 digest of the file bytes.

---

## Config File Parsing & Reload (`LFT`)

- `R-LFT-6` [golden, negative]: The **Tokonomi Config** parser shall read `~/.config/tokonomi/config.json` with optional `db_path`, `sources`, `watcher`, `subscriptions`, optional model aliases, pricing overrides and billing preferences, `capture`, `sync`, and `hub` sections using the defaults above when omitted (defaulting `hub.local_collection` to `true`) and parsing `sources` under `R-INIT-1` to `R-INIT-4`; if any unknown key, invalid regex in `extra_patterns`, invalid tool name, invalid `hub.server.url`, non-boolean `hub.local_collection`, invalid subscription, or `capture.trace_retention_days = 0` appears, then the config parser shall reject the file with an error naming the offending field.
- `R-LFT-7` [golden, negative]: While running, the **Agent** shall check the SHA-256 **Revision** of the **Tokonomi Config** file before each scan pass and reload valid changes without restarting; if a modified **Tokonomi Config** fails parsing or validation, then the **Agent** shall keep the last valid config active and continue scanning.
- `R-LFT-8` [golden]: When the **Hub** starts or handles `GET /api/v1/config` and `PUT /api/v1/config`, the **Hub** shall read and atomically write the unified **Tokonomi Config** file (default `~/.config/tokonomi/config.json`) with `ETag` and `If-Match` **Revision** checks, accepting valid updates to every section (including `db_path`, `sources`, `watcher`, `capture`, `sync`, and `hub.local_collection`) while preserving Agent-owned fields (`db_path`, `sources`, `watcher`, `capture`, `sync`) when omitted and rejecting unknown keys.

## Sources Parsing & Resolution (`INIT`)

- `R-INIT-1` [golden, negative]: The **Tokonomi Config** parser shall accept `sources` as an object keyed by locally registered **Tool** IDs, accepting each manifest’s declared settings and retaining `claude_code` (`enabled`, `projects_dirs`), `codex` (`enabled`, `sessions_dirs`), and `antigravity` (`enabled`, `conversations_dirs`), defaulting each omitted `enabled` to `true`; if any other key appears inside `sources` or a tool entry, then the config parser shall reject the file with an error naming that key.
- `R-INIT-3` [golden]: Where a tool entry or its folder list is omitted from `sources`, the source resolver shall use the **Integration Manifest** defaults, including `<home>/.claude/projects` for `claude_code`, `<home>/.codex/sessions` for `codex`, and `<home>/.gemini/antigravity-cli/conversations` plus `<home>/Library/Application Support/orca/agy-sessions/*/conversations` for `antigravity`.
- `R-INIT-4` [golden]: Where a tool's folder list is an empty array, the source resolver shall resolve no folders for that tool.
- `R-INIT-5` [golden, proptest]: Where a folder path component is exactly `*`, the source resolver shall expand it to every existing directory name at that position, in byte-wise sorted order, on watcher startup and on every periodic rescan; a `*` inside a longer component shall match only a literal `*`.
- `R-INIT-6` [golden]: Where `sources.<tool>.enabled = false`, the **Agent** and `tokonomi local` shall scan no folder of that Tool, store no **Usage Event** from it, and capture no **Trace Chunk** from it.

## Custom definitions · Phase 2

- `R-MAN-1` [golden]: When starting or periodically rescanning, the registry shall discover custom `~/.config/tokonomi/integrations/<id>/manifest.json` definitions and optional local logos, keeping source overrides, enablement, model aliases and pricing overrides in **Tokonomi Config**.
- `R-MAN-2` [negative]: If a custom definition collides with a built-in, differs from its folder ID, escapes its folder for assets or requests executable code, then the registry shall reject that definition, report its ID and preserve unrelated **Integrations**.
- `R-MAN-3` [golden, negative]: Where a custom **Integration** is configured, the registry shall accept only declarative field mappings and user-selected source locations and shall exclude raw file contents from **Traces**.

A custom definition lives beside the active config at `integrations/<id>/manifest.json`. Copying that folder transfers its definition. The JSON object contains `id`, `name` (1–64 printable characters), `color` (#RRGGBB), optional `icon` (a sibling PNG filename or an inline PNG data URL, at most 64 KiB decoded, no links) and `fields`. A missing icon uses a monogram. Allowed mappings are JSON Pointers into a single object. Required keys are `timestamp` (RFC 3339), `session_id`, `response_id`, `model`, `input_tokens` and `output_tokens`. Optional keys are `provider`, `project` (working directory), `thinking_tokens`, `cache_read_tokens`, `cache_write_5m_tokens` and `cache_write_1h_tokens`. Counts are disjoint integers from zero through SQLite's signed maximum. Only explicitly configured `sources.<id>.dirs` are scanned for custom Tools. A rejected definition cannot enable scanning. Source settings for a present but rejected folder remain inactive.

- `R-MAN-4` [golden, negative]: When pricing usage, the Hub and CLI shall resolve an exact `model_aliases` entry once, prefer a matching `pricing_overrides` **Rate Card** over the **Price Catalog**, preserve the recorded **Model** and reject alias chains, blank IDs and malformed rates.

## Initial Config Creation (`INIT`)

- `R-INIT-7` [golden]: When `tokonomi local`, any `tokonomi agent` subcommand, or `tokonomi hub serve` runs without `--config` and `~/.config/tokonomi/config.json` does not exist, the CLI shall create that file with the **Initial Config** before loading configuration and then load the created file.
- `R-INIT-8` [negative]: Where `--config <path>` is passed or the command is `tokonomi pricing update`, the CLI shall create no **Tokonomi Config** file.
- `R-INIT-9` [golden]: The config initializer shall write the **Initial Config** as the `R-LFT-6` default shape with `db_path` set to the absolute path `<home>/.local/share/tokonomi/tokonomi.sqlite`, `sources` set to the Tool-Keyed Sources Shape above with the original three absolute default folder lists for compatibility and no generated entries for additional **Tools**, and `subscriptions` set to the inferred entries of `R-INIT-16` to `R-INIT-20` in the order `anthropic`, `openai`; the written file shall parse under `R-LFT-6`.
- `R-INIT-10` [golden, negative]: The config initializer shall create the file by writing a temporary file in the target directory and hard-linking it to the target path; if the target path exists at link time, then the config initializer shall remove its temporary file, leave the existing file byte-for-byte unchanged, and load the existing file.
- `R-INIT-11` [golden]: When the config initializer creates the file, the CLI shall write exactly one line `tokonomi: created config at <path>` to `stderr` and nothing to `stdout`; where the file already exists, the CLI shall write no such line.
- `R-INIT-12` [negative]: If `tokonomi local` or a `tokonomi agent` subcommand cannot create the config directory or file, then the CLI shall write one line naming the path and the OS error to `stderr`, continue with the **Initial Config** held in memory, and leave its exit status unaffected by the failure.
- `R-INIT-13` [negative]: If `tokonomi hub serve` cannot create the config directory or file, then the CLI shall exit with a non-zero status and write the path and the OS error to `stderr`.
- `R-INIT-14` [golden]: If the **Tokonomi Config** file is deleted while the **Agent** is running, then the **Agent** shall keep the last valid config active and shall not recreate the file.
- `R-INIT-15` [golden]: When `tokonomi hub serve` runs without `--db`, the CLI shall open `config.db_path` where set, otherwise `~/.local/share/tokonomi/tokonomi.sqlite`, and shall ignore any `~/.local/share/tokonomi/hub.sqlite`.

## Subscription Inference (`INIT`)

- `R-INIT-16` [golden]: When building the **Initial Config**, the config initializer shall read `oauthAccount.organizationType` and `oauthAccount.organizationRateLimitTier` from `<home>/.claude.json`, trim and lowercase both, and add `{ "provider": "anthropic", "plan": "pro" }` for `claude_pro`, `{ "provider": "anthropic", "plan": "max" }` for `claude_max` with a tier matching `(?:^|_)max_5x$`, and `{ "provider": "anthropic", "plan": "ultra" }` for `claude_max` with a tier matching `(?:^|_)max_20x$`.
- `R-INIT-17` [golden, negative]: If `<home>/.claude.json` is missing, unreadable, or invalid JSON, lacks `oauthAccount`, or holds an `organizationType` other than `claude_pro` or `claude_max`, or `claude_max` with a tier matching neither `max_5x` nor `max_20x`, then the config initializer shall add no `anthropic` subscription and continue without error.
- `R-INIT-18` [golden]: When building the **Initial Config**, the config initializer shall take `payload.rate_limits.plan_type` from the `payload.type = "token_count"` line with the greatest parsed top-level `timestamp` across every `*.jsonl` file under `<home>/.codex/sessions`, independent of file modification time and path order, trim and lowercase it, and add an `openai` subscription with plan `free`, `go`, or `plus` for the same value, `business` for `business` or `team`, and `pro_100` for `prolite`.
- `R-INIT-19` [golden, negative]: If no Codex `token_count` line carries a `plan_type`, or the selected value is `pro`, `unknown`, empty, or absent from `R-INIT-18`, then the config initializer shall add no `openai` subscription; the config initializer shall skip unreadable files and unparseable lines without error.
- `R-INIT-20` [golden]: The config initializer shall add no `google` subscription.
- `R-INIT-21` [negative, lint]: The config initializer shall read no macOS Keychain item and no `<home>/.codex/auth.json`, send no network request, and write no value from `<home>/.claude.json` or Codex session logs other than the inferred `provider` and `plan` to the config file, `stdout`, or `stderr`.

## Plan Catalog & Subscription Pricing (`CFG`)

- `R-CFG-1` [golden]: The **Plan Catalog** shall ship compiled into `tokonomi-core` with these monthly prices in integer nanodollars: `anthropic` (`free` 0, `pro` 20_000_000_000, `max` 100_000_000_000, `ultra` 200_000_000_000), `openai` (`free` 0, `go` 8_000_000_000, `plus` 20_000_000_000, `pro_100` 100_000_000_000, `pro_200` 200_000_000_000, `pro_500` 500_000_000_000, `business` 25_000_000_000), and `google` (`free` 0, `ai_pro` 19_990_000_000, `ai_ultra_5x` 99_990_000_000, `ai_ultra_20x` 199_990_000_000, `enterprise` 30_000_000_000).
- `R-CFG-2` [golden, proptest]: When resolving the plan price for a Tool, the pricing engine shall use the manifest’s default subscription mapping, preserving `claude_code` to `anthropic`, `codex` to `openai`, and `antigravity` to `google`, and shall sum with saturating integer addition the monthly price of every subscription for that provider, using `custom_monthly_usd` when present and the **Plan Catalog** price otherwise.
- `R-CFG-3` [golden]: Where a subscription names a provider that no Tool maps to, the pricing engine shall add its monthly price to the overall plan price used for overall ROI and to no per-Tool plan price.
- `R-CFG-4` [golden, proptest, negative]: When parsing `custom_monthly_usd`, the config parser shall accept only a non-negative JSON number literal without an exponent and with at most 9 fractional digits, converting it to nanodollars with integer arithmetic; if the value is a string, negative, uses an exponent, has more than 9 fractional digits, or exceeds `u64` nanodollars, then the config parser shall reject the config.
- `R-CFG-5` [negative]: If a subscription names a provider or plan absent from the **Plan Catalog** and omits `custom_monthly_usd`, then the config parser shall reject the config with an error naming that subscription.
- `R-CFG-41` [golden]: When `tokonomi local` computes plan prices and ROI, the CLI shall resolve them from the `subscriptions` array in the **Tokonomi Config** under `R-CFG-2` to `R-CFG-5`.

## Billing preferences · Phase 3

- `R-PAY-1` [golden, negative]: Where the user configures **Billing Accounts**, **Tokonomi Config** shall support named personal and employer-paid accounts, shared subscriptions, monthly, quarterly, annual and custom periods, dated price overrides, prepaid and metered billing, free plans and self-hosted usage without requiring changes to legacy subscriptions.
- `R-PAY-2` [golden]: When reporting across **Machines**, the **Hub** shall use its own subscription prices and account assignments while preserving each **Machine**’s local settings.

The optional `billing` object holds `accounts`, `assignments` and `reports` arrays. Account IDs and charge IDs follow the Integration ID grammar. Each account has an `id`, `name`, `payer` (personal or employer), `kind` (subscription, metered, prepaid, free or self_hosted), optional `provider`, provider-specific `scope_id` (account, team or username for scoped APIs), `prices` and `charges`. Prices specify a UTC start `month` (YYYY-MM), `months` (1–120) and `nanodollars` for that whole recurring period, until superseded at another month. Charges specify `id`, `month`, `kind` and `nanodollars`. The file stores nanodollars as unsigned decimal strings for lossless browser editing. Unknown references, duplicate IDs within their scope, duplicate price months and malformed periods or amounts invalidate a save.

An assignment names an `account` and at least one of `machine_id`, `tool`, `session_id` or `provider`. All specified values must match. The most specific match (most fields) wins. A tie between accounts leaves usage unattributed. Account choices never overwrite event metadata. Reports contain `account`, `provider`, UTC `month`, `tokens`, a `definition` (disjoint or other) and optionally a `response_hash`. A monthly aggregate and response-level reports are independent evidence.

## Hub Settings Validation (`CFG`)

- `R-CFG-6` [golden, negative]: If `hub.server.url` is not an absolute URL, uses a scheme other than `http` or `https`, contains userinfo, a query, or a fragment, has a path other than empty or `/`, or uses `http` with a host other than `127.0.0.1`, `localhost`, or `[::1]`, then the config parser shall reject the config.
- `R-CFG-7` [golden]: When the **Hub** starts, the **Hub** shall bind the host and port of `hub.server.url` where it uses `http` (default port 80), and bind `127.0.0.1:7742` where it uses `https`.
- `R-CFG-8` [negative]: If any entry of `redaction.extra_patterns` in `capture`, `hub.logging`, or a **Machine** override fails to compile as a regular expression, then the config parser shall reject the config with an error naming that pattern.
- `R-CFG-9` [negative]: If a **Tokonomi Config** contains an unknown key at any level or a `tools` entry unknown to both the registry and the authenticated fleet inventory, then the config parser shall reject the config with an error naming that key or entry.

## Config File Lifecycle on the Hub (`CFG`)

- `R-CFG-10` [golden]: When the **Hub** starts and its **Tokonomi Config** file does not exist, the **Hub** shall create the default **Tokonomi Config** at that path under the no-clobber rule of `R-INIT-10` and start with the file found at that path.
- `R-CFG-11` [negative]: If the **Tokonomi Config** file exists but fails parsing or validation when the **Hub** starts, then the **Hub** shall exit with a non-zero status, write the file path, line, column, and reason to `stderr`, and leave the file byte-for-byte unchanged.
- `R-CFG-12` [golden]: When `GET /api/v1/config` is requested, the **Hub** shall respond `200` with JSON `{config, revision, error}` and an `ETag` header holding the quoted **Revision**, where `config` is the active **Tokonomi Config** and `error` is `null` unless the on-disk file currently fails validation.
- `R-CFG-13` [golden]: When `PUT /api/v1/config` carries a valid **Tokonomi Config** and an `If-Match` equal to the **Revision** of the on-disk file, the **Hub** shall write the body via a temporary file renamed into place, make it the active **Tokonomi Config**, and respond `200` with the new **Revision**.
- `R-CFG-14` [negative]: If `PUT /api/v1/config` omits `If-Match`, then the **Hub** shall respond `428` and leave the file unchanged.
- `R-CFG-15` [negative]: If `PUT /api/v1/config` carries an `If-Match` that differs from the **Revision** of the on-disk file, or the on-disk file currently fails validation, then the **Hub** shall respond `409` and leave the file unchanged.
- `R-CFG-16` [negative]: If `PUT /api/v1/config` carries a body that fails parsing or validation, then the **Hub** shall respond `400` with a JSON `error` describing the first failure and leave the file and the active **Tokonomi Config** unchanged.
- `R-CFG-17` [golden]: When the **Hub** handles `GET /api/v1/config`, `PUT /api/v1/config`, enroll, heartbeat, ingest, or trace chunk requests and the digest of the on-disk **Tokonomi Config** differs from the active **Revision**, the **Hub** shall reload the file before handling the request.
- `R-CFG-18` [golden, negative]: If a reload finds a **Tokonomi Config** that fails parsing or validation, then the **Hub** shall keep the last valid **Tokonomi Config** active, report the failure in the `error` field of `GET /api/v1/config`, keep serving requests, and leave the file unchanged.
- `R-CFG-19` [golden]: While running, the **Hub** shall detect a changed **Tokonomi Config** file within `2 seconds` without any incoming request and reload it under the rules of `R-CFG-18`.

## Machines in Tokonomi Config (`CFG`)

- `R-CFG-20` [golden]: When an enrollment succeeds and the `hub.machines` map lacks that **Machine** ID, the **Hub** shall add `{ "hostname": <enrolled hostname> }` under that ID via a temporary file renamed into place, preserving every other field; where the entry already exists, the **Hub** shall leave it unchanged.
- `R-CFG-21` [golden]: Where the `hub.machines` map holds an ID that matches no **Machine** in the **Tokonomi Store**, the **Hub** shall accept the **Tokonomi Config** and ignore that entry.
- `R-CFG-22` [golden]: When a **Machine** is revoked, the **Hub** shall leave its `hub.machines` entry in the **Tokonomi Config** unchanged.
- `R-CFG-23` [negative, proptest]: The **Hub** shall never write a **Join Token** or **Machine Secret** to the **Tokonomi Config** file.

## Collection Policy (`CFG`)

- `R-CFG-24` [golden, proptest]: When resolving the **Collection Policy** for a **Machine**, the **Hub** shall start from `hub.logging` and replace each field that the **Machine** override sets (lists replaced whole, `redaction.enabled` and `redaction.extra_patterns` resolved independently), inheriting every field the override omits.
- `R-CFG-25` [golden]: When enrollment responds `201`, the **Hub** shall include `collection_policy` for that **Machine** in the response body.
- `R-CFG-26` [golden]: When `/api/v1/agent/ingest` accepts a request from a non-revoked **Machine**, the **Hub** shall include `collection_policy` for that **Machine** in the response body.
- `R-CFG-27` [golden]: If ingest receives **Usage Events** for a Tool absent from the **Machine**'s **Collection Policy** `tools`, then the **Hub** shall respond `200` with the current `collection_policy` and store none of those **Usage Events**.
- `R-CFG-28` [golden]: If `/api/v1/agent/traces/chunks` receives a chunk while the **Machine**'s **Collection Policy** has `traces = false`, then the **Hub** shall respond `200` with the current `collection_policy` and store nothing.
- `R-CFG-29` [golden]: When a **Collection Policy** changes, the **Hub** shall leave every stored **Usage Event** and **Trace** unchanged and visible.
- `R-CFG-30` [golden]: While the **Agent** has not received a **Collection Policy** in the current process, the **Agent** shall send no ingest or trace chunk requests.
- `R-CFG-31` [golden]: Where a Tool is absent from the **Collection Policy** `tools`, the **Agent** shall still scan and store that Tool's sources in the **Tokonomi Store** as the **Capture Policy** allows, and shall exclude its **Unsynced Events** and **Unsynced Chunks** from upload while leaving them unsynced.
- `R-CFG-32` [golden]: While the **Collection Policy** has `traces = false`, the **Agent** shall send no trace chunk requests.
- `R-CFG-33` [golden]: When a **Join Token** is created, the **Hub** shall include `join_command` equal to `tokonomi agent enroll <hub.server.url> <token>` in the response.

## Effective Sync Filter (`LFT`)

- `R-LFT-9` [golden, proptest]: When computing the effective remote sync filter from a **Machine**'s **Tokonomi Config** and a remote **Hub**'s **Collection Policy**, the **Agent** shall allow usage sync only where `sync.usage = true`, `sources.<tool>.enabled = true` and the Tool is in `collection_policy.tools`, and the **Project** is allowed by both `exclude_projects` lists, and shall allow trace sync only where `sync.traces = true`, `collection_policy.traces = true`, `sources.<tool>.enabled = true` and the Tool is in `collection_policy.tools`, and the **Project** is allowed by both `exclude_projects` and `exclude_trace_projects` lists.

## Project Exclusion (`POL`)

- `R-POL-1` [golden, proptest]: When evaluating a **Project** against `exclude_projects` or `exclude_trace_projects`, `CollectionPolicy` shall treat `None` or an empty **Project** string as allowed, ignore empty or whitespace-only patterns, and match a trimmed non-empty pattern case-insensitively in ASCII when the **Project** equals the pattern, when the pattern ends with `/*` and the **Project** begins with the prefix before `*`, or when the **Project** begins with the pattern immediately followed by `/`.
- `R-POL-2` [golden, proptest]: When `CollectionPolicy::allows_project` is queried, `CollectionPolicy` shall return `false` if any entry in `exclude_projects` matches the **Project** and `true` otherwise; when `CollectionPolicy::allows_trace_project` is queried, `CollectionPolicy` shall return `false` if any entry in `exclude_projects` or `exclude_trace_projects` matches the **Project** and `true` otherwise.
- `R-POL-3` [golden, negative]: When draining **Unsynced Events**, `EventSyncer` shall exclude every event whose stored **Project** is disallowed by `CollectionPolicy::allows_project`, leaving excluded events in the **Tokonomi Store** with `synced_at` unset and sending no `/api/v1/agent/ingest` request when no allowed events remain.
- `R-POL-4` [golden]: While more than `500` **Unsynced Events** at the front of the **Tokonomi Store** belong to excluded **Projects**, `EventSyncer` shall advance past those excluded rows to deliver subsequent allowed **Unsynced Events** in batches of at most `500` and terminate with `SyncOutcome::Synced` or `SyncOutcome::Idle` without stalling.
- `R-POL-6` [golden]: When `tokonomi agent run --once` captures and syncs after scanning, the **Agent** shall resolve each source's **Project** from the session tracker, **Tokonomi Store**, or source metadata before capturing or uploading its **Trace Chunks**, so **Projects** in `exclude_trace_projects` still sync **Usage Events** while sending no **Trace Chunks**, and **Projects** in `exclude_projects` send neither **Usage Events** nor **Trace Chunks**.

## Layered Secret Redaction (`CFG`)

- `R-CFG-34` [golden, proptest]: The secret redactor shall apply `R-AUTH-25` to every input whether `redaction.enabled` is true or false.
- `R-CFG-35` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace with `[REDACTED]` each token starting with `sk-ant-`, `sk-`, `ghp_`, `gho_`, `ghs_`, `github_pat_`, `AKIA`, `xoxa-`, `xoxb-`, `xoxp-`, `AIza`, `sk_live_`, or `rk_live_` through the end of its run of `[A-Za-z0-9_-]` characters.
- `R-CFG-36` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace each PEM block from `-----BEGIN ... PRIVATE KEY-----` through the matching `-----END ... PRIVATE KEY-----` with `[REDACTED]`.
- `R-CFG-37` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace the value of each `Authorization:` header through end of line, and the password of each URL `scheme://user:password@`, with `[REDACTED]`.
- `R-CFG-38` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace the value of each `NAME=value` or `NAME: value` assignment whose upper-cased `NAME` ends in `KEY`, `TOKEN`, `SECRET`, or `PASSWORD` with `[REDACTED]`, keeping `NAME`.
- `R-CFG-39` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace every match of each `redaction.extra_patterns` entry with `[REDACTED]`.
- `R-CFG-40` [proptest]: The secret redactor shall be idempotent and shall return input that matches no active layer unchanged.
- `R-LFT-10` [golden, proptest]: The unified trace redactor in `tokonomi-core` shall apply `R-AUTH-25` unconditionally regardless of `redaction.enabled`, and where `redaction.enabled = true` shall redact every built-in secret pattern (`R-STOR-16` and `R-CFG-35` through `R-CFG-38`) plus every `redaction.extra_patterns` regex, remaining idempotent and preserving the exact number of newline bytes in the input.
