# Tokonomi Specification — Hub Config, Plan Catalog & Collection Policy

> Scope: the **Hub Config** file (`hub.json`) as the single source of truth for Hub settings, the **Plan Catalog** and subscription pricing in `tokonomi-core`, **Collection Policy** resolution and enforcement on the **Hub** and **Agent**, and layered secret redaction in `tokonomi-core`.
>
> Deferred to later specs: **Trace** storage backend, ingest and trace chunk payload formats, enforcement of `exclude_projects` and `exclude_trace_projects` (needs **Project** attribution), and DB-backend settings. `R-CFG-26` to `R-CFG-29` only become satisfiable once the ingest spec defines `/api/v1/agent/ingest` and `/api/v1/agent/traces/chunks`.

## Hub Config Shape

Default path `~/.config/tokonomi/hub.json` (overridable via `tokonomi hub --config <path>`). Default content:

```json
{
  "server": { "url": "http://127.0.0.1:7742" },
  "subscriptions": [],
  "logging": {
    "traces": true,
    "tools": ["claude_code", "codex", "antigravity"],
    "exclude_projects": [],
    "exclude_trace_projects": [],
    "redaction": { "enabled": true, "extra_patterns": [] }
  },
  "machines": {}
}
```

- `subscriptions[]`: `{ "provider", "plan", "custom_monthly_usd"? }`.
- `machines`: map keyed by **Machine** ID to `{ "hostname", "logging"? }`, where `logging` holds any subset of the `logging` fields (`redaction` may itself be partial).
- The **Revision** of a **Hub Config** is the lowercase hex SHA-256 digest of the file bytes.

---

## Plan Catalog & Subscription Pricing (`CFG`)

- `R-CFG-1` [golden]: The **Plan Catalog** shall ship compiled into `tokonomi-core` with these monthly prices in integer nanodollars: `anthropic` (`free` 0, `pro` 20_000_000_000, `max` 100_000_000_000, `ultra` 200_000_000_000), `openai` (`free` 0, `go` 8_000_000_000, `plus` 20_000_000_000, `pro_100` 100_000_000_000, `pro_200` 200_000_000_000, `pro_500` 500_000_000_000, `business` 25_000_000_000), and `google` (`free` 0, `ai_pro` 19_990_000_000, `ai_ultra_5x` 99_990_000_000, `ai_ultra_20x` 199_990_000_000, `enterprise` 30_000_000_000).
- `R-CFG-2` [golden, proptest]: When resolving the plan price for a Tool, the pricing engine shall map `claude_code` to `anthropic`, `codex` to `openai`, and `antigravity` to `google`, and sum with saturating integer addition the monthly price of every subscription for that provider, using `custom_monthly_usd` when present and the **Plan Catalog** price otherwise.
- `R-CFG-3` [golden]: Where a subscription names a provider that no Tool maps to, the pricing engine shall add its monthly price to the overall plan price used for overall ROI and to no per-Tool plan price.
- `R-CFG-4` [golden, proptest, negative]: When parsing `custom_monthly_usd`, the config parser shall accept only a non-negative JSON number literal without an exponent and with at most 9 fractional digits, converting it to nanodollars with integer arithmetic; if the value is a string, negative, uses an exponent, has more than 9 fractional digits, or exceeds `u64` nanodollars, then the config parser shall reject the config.
- `R-CFG-5` [negative]: If a subscription names a provider or plan absent from the **Plan Catalog** and omits `custom_monthly_usd`, then the config parser shall reject the config with an error naming that subscription.

## Hub Config Validation (`CFG`)

- `R-CFG-6` [golden, negative]: If `server.url` is not an absolute URL, uses a scheme other than `http` or `https`, contains userinfo, a query, or a fragment, has a path other than empty or `/`, or uses `http` with a host other than `127.0.0.1`, `localhost`, or `[::1]`, then the config parser shall reject the config.
- `R-CFG-7` [golden]: When the **Hub** starts, the **Hub** shall bind the host and port of `server.url` where it uses `http` (default port 80), and bind `127.0.0.1:7742` where it uses `https`.
- `R-CFG-8` [negative]: If any entry of `redaction.extra_patterns` in `logging` or a **Machine** override fails to compile as a regular expression, then the config parser shall reject the config with an error naming that pattern.
- `R-CFG-9` [negative]: If a **Hub Config** contains an unknown key at any level or a `tools` entry other than `claude_code`, `codex`, or `antigravity`, then the config parser shall reject the config with an error naming that key or entry.

## Hub Config File Lifecycle (`CFG`)

- `R-CFG-10` [golden]: When the **Hub** starts and its **Tokonomi Config** file does not exist, the **Hub** shall create the default **Tokonomi Config** at that path under the no-clobber rule of `R-INIT-10` and start with the file found at that path.
- `R-CFG-11` [negative]: If the **Hub Config** file exists but fails parsing or validation when the **Hub** starts, then the **Hub** shall exit with a non-zero status, write the file path, line, column, and reason to `stderr`, and leave the file byte-for-byte unchanged.
- `R-CFG-12` [golden]: When `GET /api/v1/config` is requested, the **Hub** shall respond `200` with JSON `{config, revision, error}` and an `ETag` header holding the quoted **Revision**, where `config` is the active **Hub Config** and `error` is `null` unless the on-disk file currently fails validation.
- `R-CFG-13` [golden]: When `PUT /api/v1/config` carries a valid **Hub Config** and an `If-Match` equal to the **Revision** of the on-disk file, the **Hub** shall write the body via a temporary file renamed into place, make it the active **Hub Config**, and respond `200` with the new **Revision**.
- `R-CFG-14` [negative]: If `PUT /api/v1/config` omits `If-Match`, then the **Hub** shall respond `428` and leave the file unchanged.
- `R-CFG-15` [negative]: If `PUT /api/v1/config` carries an `If-Match` that differs from the **Revision** of the on-disk file, or the on-disk file currently fails validation, then the **Hub** shall respond `409` and leave the file unchanged.
- `R-CFG-16` [negative]: If `PUT /api/v1/config` carries a body that fails parsing or validation, then the **Hub** shall respond `400` with a JSON `error` describing the first failure and leave the file and the active **Hub Config** unchanged.
- `R-CFG-17` [golden]: When the **Hub** handles `GET /api/v1/config`, `PUT /api/v1/config`, enroll, heartbeat, ingest, or trace chunk requests and the digest of the on-disk **Hub Config** differs from the active **Revision**, the **Hub** shall reload the file before handling the request.
- `R-CFG-18` [golden, negative]: If a reload finds a **Hub Config** that fails parsing or validation, then the **Hub** shall keep the last valid **Hub Config** active, report the failure in the `error` field of `GET /api/v1/config`, keep serving requests, and leave the file unchanged.
- `R-CFG-19` [golden]: While running, the **Hub** shall detect a changed **Hub Config** file within `2 seconds` without any incoming request and reload it under the rules of `R-CFG-18`.

## Machines in Hub Config (`CFG`)

- `R-CFG-20` [golden]: When an enrollment succeeds and the `machines` map lacks that **Machine** ID, the **Hub** shall add `{ "hostname": <enrolled hostname> }` under that ID via a temporary file renamed into place, preserving every other field; where the entry already exists, the **Hub** shall leave it unchanged.
- `R-CFG-21` [golden]: Where the `machines` map holds an ID that matches no **Machine** in the **Hub Store**, the **Hub** shall accept the **Hub Config** and ignore that entry.
- `R-CFG-22` [golden]: When a **Machine** is revoked, the **Hub** shall leave its `machines` entry in the **Hub Config** unchanged.
- `R-CFG-23` [negative, proptest]: The **Hub** shall never write a **Join Token** or **Machine Secret** to the **Hub Config** file.

## Collection Policy (`CFG`)

- `R-CFG-24` [golden, proptest]: When resolving the **Collection Policy** for a **Machine**, the **Hub** shall start from `logging` and replace each field that the **Machine** override sets (lists replaced whole, `redaction.enabled` and `redaction.extra_patterns` resolved independently), inheriting every field the override omits.
- `R-CFG-25` [golden]: When enrollment responds `201`, the **Hub** shall include `collection_policy` for that **Machine** in the response body.
- `R-CFG-26` [golden]: When `/api/v1/agent/ingest` accepts a request from a non-revoked **Machine**, the **Hub** shall include `collection_policy` for that **Machine** in the response body.
- `R-CFG-27` [golden]: If ingest receives **Usage Events** for a Tool absent from the **Machine**'s **Collection Policy** `tools`, then the **Hub** shall respond `200` with the current `collection_policy` and store none of those **Usage Events**.
- `R-CFG-28` [golden]: If `/api/v1/agent/traces/chunks` receives a chunk while the **Machine**'s **Collection Policy** has `traces = false`, then the **Hub** shall respond `200` with the current `collection_policy` and store nothing.
- `R-CFG-29` [golden]: When a **Collection Policy** changes, the **Hub** shall leave every stored **Usage Event** and **Trace** unchanged and visible.
- `R-CFG-30` [golden]: While the **Agent** has not received a **Collection Policy** in the current process, the **Agent** shall send no ingest or trace chunk requests.
- `R-CFG-31` [golden]: Where a Tool is absent from the **Collection Policy** `tools`, the **Agent** shall still scan and store that Tool's sources in the **Tokonomi Store** as the **Capture Policy** allows, and shall exclude its **Unsynced Events** and **Unsynced Chunks** from upload while leaving them unsynced.
- `R-CFG-32` [golden]: While the **Collection Policy** has `traces = false`, the **Agent** shall send no trace chunk requests.
- `R-CFG-33` [golden]: When a **Join Token** is created, the **Hub** shall include `join_command` equal to `tokonomi agent enroll <server.url> <token>` in the response.

## Layered Secret Redaction (`CFG`)

- `R-CFG-34` [golden, proptest]: The secret redactor shall apply `R-AUTH-25` to every input whether `redaction.enabled` is true or false.
- `R-CFG-35` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace with `[REDACTED]` each token starting with `sk-ant-`, `sk-`, `ghp_`, `gho_`, `ghs_`, `github_pat_`, `AKIA`, `xoxa-`, `xoxb-`, `xoxp-`, `AIza`, `sk_live_`, or `rk_live_` through the end of its run of `[A-Za-z0-9_-]` characters.
- `R-CFG-36` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace each PEM block from `-----BEGIN ... PRIVATE KEY-----` through the matching `-----END ... PRIVATE KEY-----` with `[REDACTED]`.
- `R-CFG-37` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace the value of each `Authorization:` header through end of line, and the password of each URL `scheme://user:password@`, with `[REDACTED]`.
- `R-CFG-38` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace the value of each `NAME=value` or `NAME: value` assignment whose upper-cased `NAME` ends in `KEY`, `TOKEN`, `SECRET`, or `PASSWORD` with `[REDACTED]`, keeping `NAME`.
- `R-CFG-39` [golden]: Where `redaction.enabled` is true, the secret redactor shall replace every match of each `redaction.extra_patterns` entry with `[REDACTED]`.
- `R-CFG-40` [proptest]: The secret redactor shall be idempotent and shall return input that matches no active layer unchanged.

## Local Config (`CFG`)

- `R-CFG-41` [golden]: When `tokonomi local` computes plan prices and ROI, the CLI shall resolve them from the `subscriptions` array in the local config under `R-CFG-2` to `R-CFG-5`.
