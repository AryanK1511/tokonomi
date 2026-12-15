# Tokonomi integrations

## Use an integration

Run `tokonomi local` to scan on demand or `tokonomi hub serve` to watch for changes and serve the web UI. A local-only installation needs no enrollment or account key. In the Hub, choose **Settings → Integrations** to check the last scan, configure directories or disable collection on this machine. Changes take effect on the next scan. Disabling a source preserves its history. Only Claude Code, Codex and Antigravity have trace decoders.

### Add a JSONL tool

Choose **Add custom tool** and select absolute local directories containing newline-delimited JSON. Map only usage metadata. Use stable session and response identifiers, an RFC 3339 timestamp and disjoint counts. Subtract cached input and reasoning output upstream if the source includes them in another bucket. Counts must be non-negative integers. The reader leaves the final line pending until it has a newline.

For example, a single record might look like this.

```json
{"at":"2026-01-03T14:15:00Z","session":"s1","response":"r1","model":"model-a","via":"provider-a","usage":{"input":75,"output":12,"cached":25}}
```

The matching file lives at `integrations/studio/manifest.json` beside `config.json`.

```json
{
  "id": "studio",
  "name": "Studio",
  "color": "#147C86",
  "fields": {
    "timestamp": "/at",
    "session_id": "/session",
    "response_id": "/response",
    "model": "/model",
    "provider": "/via",
    "input_tokens": "/usage/input",
    "output_tokens": "/usage/output",
    "cache_read_tokens": "/usage/cached"
  }
}
```

Copy the folder to another machine and choose its directories there. An optional `icon` can be a sibling PNG filename or an inline PNG data URL. The size limit is 64 KiB before base64 encoding. The Hub receives sanitized display metadata and status. It never installs a reader from a heartbeat. Source directories, field mappings, credentials and JSONL contents stay on the originating machine. A custom tool needs an explicit Hub allowlist entry to sync usage. If machines use different names or icons for the same ID, the catalog retains their separate presentations.

Set an exact model alias or override USD rates per million tokens in **Settings**. Pricing on read preserves the original model name and recorded buckets. Missing rates appear as unpriced usage. Set an explicit zero rate for known free inference.

## Subscriptions

You can set prices and map usage under **Settings → Subscriptions**. A provider identifies the service behind a response. It does not determine how you paid. The Agent reads local coding activity and requires no provider credentials.

Claude Code, Codex and OpenCode keep explicit `billing_method` and `actual_spend_nanodollars` fields on a response when present. Codex also reads the plan from that response’s token-count rate limits. A missing charge stays unknown. A reported zero charge stays zero. Tool cost estimates and service tiers cannot establish a charge.

## Supported inputs

The linked manifests define every discovery root and file selector. Folder overrides for the original tools keep their old config keys. Other tools use `sources.<id>.dirs`. Controls for an absent machine do not change that machine's config.

| Tool | Accepted usage evidence |
| --- | --- |
| [Claude Code](claude_code/manifest.rs) | Assistant records in project JSONL, including subagents |
| [Codex](codex/manifest.rs) | Session rollouts and token-count checkpoints |
| [Antigravity](antigravity/manifest.rs) | Conversation SQLite databases, including Orca-hosted conversations |
| [Muse Code](muse_code/manifest.rs) | [Streaming session records](https://dev.meta.ai/docs/cookbook/audit-agent-sessions) with measured model completions, including [Orca envelopes](https://github.com/stablyai/orca/blob/main/src/main/muse-usage/muse-usage-record-parser.ts) |
| [Grok Build](grok_build/manifest.rs) | [Completed inferences](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-shell/src/session/acp_session_impl/turn.rs) with model context in the bounded unified log |
| [OpenCode](opencode/manifest.rs) | [Assistant messages](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/opencode.rs) from the SQLite message tables or legacy message JSON |
| [Gemini CLI](gemini_cli/manifest.rs) | [Chat recordings](https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/services/chatRecordingService.ts) in session JSON and JSONL |
| [Copilot CLI](copilot_cli/manifest.rs) | [Session usage receipts](https://github.com/ccusage/ccusage/blob/main/rust/adapters/copilot/tests/fixtures/session-state/session-receipts/events.jsonl) |
| [Pi](pi/manifest.rs) | [Session header and assistant message usage](https://docs.pi.dev/latest/session-format) |
| [OpenClaw](openclaw/manifest.rs) | [Session JSONL and SQLite transcript records](https://docs.openclaw.ai/reference/session-management-compaction/store) with matching identities counted once |
| [Qwen Code](qwen_code/manifest.rs) | [Version 1 usage records](https://github.com/QwenLM/qwen-code/blob/main/packages/core/src/services/tokenUsageService.ts) |
| [Kimi Code](kimi_code/manifest.rs) | [Turn-scoped agent wire usage](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/kimi.rs) |
| [Amp](amp/manifest.rs) | [Assistant usage in thread snapshots](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/amp.rs) |
| [Cline](cline/manifest.rs) | [Assistant metrics](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/cline.rs) and completed VS Code request records |
| [Roo Code](roo_code/manifest.rs) | Task snapshots with model and measured request counters |
| [Kilo Code](kilo_code/manifest.rs) | Task snapshots and Kilo message databases |
| [Goose](goose/manifest.rs) | [SQLite usage ledger](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/goose.rs), excluding carried-forward totals |
| [Hermes Agent](hermes/manifest.rs) | Session-tagged API calls with response IDs in the main and profile agent logs |
| [Warp](warp/manifest.rs) | SQLite task messages with single-generation, single-model [request metadata](https://github.com/warpdotdev/warp-proto-apis/blob/c70916a6c1b491a5a430b1e9ae839ed14b30b99d/apis/multi_agent/v1/task.proto) |

### Deliberate limits

- [Continue's token logger](https://github.com/continuedev/continue/blob/main/core/llm/index.ts) counts text locally. [Aider's optional analytics log](https://github.com/Aider-AI/aider/blob/main/aider/analytics.py) does not establish the stable response and session identities this reader needs. Neither appears as a measured usage source.
- The built-in readers cover the listed records only. A missing record, unsupported log version or ambiguous aggregate cannot establish a per-response charge. Configuring a directory does not add a new decoder.

## Add a built-in

1. Pick a stable lowercase ID beginning with a letter, using letters, digits or underscores up to 64 bytes. Add a folder directly under [the integration source root](.) with `mod.rs`, `manifest.rs`, any source-specific code and an attributed PNG when available. See [icon licensing](LOGOS.md).
2. For an existing format, reuse the appropriate [shared reader](sources). [Pi](pi/manifest.rs) shows a reader registration with no tool-specific parser. Declare a trace codec only for supported archive formats.
3. Add the folder name once to the corresponding registration in [registry.rs](registry.rs). The compiler checks the ID against the folder name. New IDs do not need a schema column, dashboard list or application version of their own.
4. In the project's spec-definition stage, supply a redacted success and failure sample and link the relevant requirements. See the [reader oracles](../../cli/tests/readers.rs), [portable fixture](../tests/fixtures/fourth), [registry checks](../tests/registry_oracles.rs). Exercise replacement, incomplete writes, repeated scans and policy exclusions where applicable.
