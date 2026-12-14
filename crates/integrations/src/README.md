# Tokonomi integrations

## Use an integration

Run `tokonomi local` to scan on demand, or run `tokonomi agent run` to watch for changes. A local-only installation needs no enrollment or account key. Open `tokonomi dashboard` and choose **Integrations** to check the last scan, configure directories or disable collection on this machine. Changes take effect on the next Agent rescan. Disabling a source preserves its history. Only Claude Code, Codex and Antigravity have trace decoders.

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

## Billing and connections

1. In **Integrations → Billing accounts**, add one Billing Account per plan or payment source. Use the same account for all machines and tools that share a fee. Choose the payer, add dated prices and record payments separately.
2. Add assignment rules. All fields in a rule must match. A more specific rule wins. If equally specific rules point to different accounts, the usage stays unassigned. The Hub applies its own rules and prices to fleet usage.
3. For a provider in the table below, you can authorize polling on the machine holding its account config. Run `tokonomi account connect <account_id>` and enter the key at the hidden prompt. Both connect and disconnect accept `--config <path>`. Keep credentials out of config and command arguments.
4. Keep the Agent running for hourly observations. A failed refresh keeps the last successful result. A 401 or 403, a changed provider or scope, or `tokonomi account disconnect <account_id>` ends consent. Reconnecting requires a new key entry. The Agent uses macOS Keychain or the Unix Secret Service when available. Its Unix file fallback requires an owner-only directory and file. Unsupported platforms fail closed.

Monthly figures use UTC. **Actual Spend** adds payments and top-ups in the month paid. **Effective Cost** allocates recurring prices to each covered month, plus metered usage, prepaid consumption and overages. For example, enter one $120 annual price starting in January and a January payment of $120. January shows $120 paid and $10 effective. The next month shows $10 effective with actual spend unavailable unless there is payment evidence. Use a zero entry for a confirmed zero. A free account has known zero cost.

**API-Equivalent Value** estimates the measured usage at API rates. ROI divides that value by Effective Cost for the same period and payer. Unassigned usage, balances and employer-funded accounts do not contribute to personal ROI. Provider measurements stay separate from the payment ledger. Record payments manually when a provider exposes only usage, allowances, credits or balances. Legacy subscriptions still drive the existing plan comparisons.

A manual monthly report can be reconciled with assigned usage for the same provider and disjoint buckets. A positive difference is unattributed and a negative difference is a discrepancy. For individual responses, choose **One response** and hash the exact provider response ID in your browser, or paste its lowercase SHA-256 digest. The local hashing option requires a secure browser context such as localhost or HTTPS. Matching requires an assigned account, the same provider and the same hash. A report never creates a second local event or a session.

## Supported inputs

The linked manifests define every discovery root and file selector. Folder overrides for the original tools keep their old config keys. Other tools use `sources.<id>.dirs`. Controls for an absent machine do not change that machine's config.

| Tool | Accepted usage evidence |
| --- | --- |
| [Claude Code](tools/claude_code/manifest.rs) | Assistant records in project JSONL, including subagents |
| [Codex](tools/codex/manifest.rs) | Session rollouts and token-count checkpoints |
| [Antigravity](tools/antigravity/manifest.rs) | Conversation SQLite databases, including Orca-hosted conversations |
| [Muse Code](tools/muse_code/manifest.rs) | [Streaming session records](https://dev.meta.ai/docs/cookbook/audit-agent-sessions) with measured model completions, including [Orca envelopes](https://github.com/stablyai/orca/blob/main/src/main/muse-usage/muse-usage-record-parser.ts) |
| [Grok Build](tools/grok_build/manifest.rs) | [Completed inferences](https://github.com/xai-org/grok-build/blob/main/crates/codegen/xai-grok-shell/src/session/acp_session_impl/turn.rs) with model context in the bounded unified log |
| [OpenCode](tools/opencode/manifest.rs) | [Assistant messages](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/opencode.rs) from the SQLite message tables or legacy message JSON |
| [Gemini CLI](tools/gemini_cli/manifest.rs) | [Chat recordings](https://github.com/google-gemini/gemini-cli/blob/main/packages/core/src/services/chatRecordingService.ts) in session JSON and JSONL |
| [Copilot CLI](tools/copilot_cli/manifest.rs) | [Session usage receipts](https://github.com/ccusage/ccusage/blob/main/rust/adapters/copilot/tests/fixtures/session-state/session-receipts/events.jsonl) |
| [Pi](tools/pi/manifest.rs) | [Session header and assistant message usage](https://docs.pi.dev/latest/session-format) |
| [OpenClaw](tools/openclaw/manifest.rs) | [Session JSONL and SQLite transcript records](https://docs.openclaw.ai/reference/session-management-compaction/store) with matching identities counted once |
| [Qwen Code](tools/qwen_code/manifest.rs) | [Version 1 usage records](https://github.com/QwenLM/qwen-code/blob/main/packages/core/src/services/tokenUsageService.ts) |
| [Kimi Code](tools/kimi_code/manifest.rs) | [Turn-scoped agent wire usage](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/kimi.rs) |
| [Amp](tools/amp/manifest.rs) | [Assistant usage in thread snapshots](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/amp.rs) |
| [Cline](tools/cline/manifest.rs) | [Assistant metrics](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/cline.rs) and completed VS Code request records |
| [Roo Code](tools/roo_code/manifest.rs) | Task snapshots with model and measured request counters |
| [Kilo Code](tools/kilo_code/manifest.rs) | Task snapshots and Kilo message databases |
| [Goose](tools/goose/manifest.rs) | [SQLite usage ledger](https://github.com/junhoyeo/tokscale/blob/main/crates/tokscale-core/src/sessions/goose.rs), excluding carried-forward totals |
| [Hermes Agent](tools/hermes/manifest.rs) | Session-tagged API calls with response IDs in the main and profile agent logs |
| [Warp](tools/warp/manifest.rs) | SQLite task messages with single-generation, single-model [request metadata](https://github.com/warpdotdev/warp-proto-apis/blob/c70916a6c1b491a5a430b1e9ae839ed14b30b99d/apis/multi_agent/v1/task.proto) |

### Account measurements

The connection tests use [redacted responses](../../agent/tests/fixtures/account_responses.json) and a fixture transport. Access depends on the provider's plan, permissions and API availability. No connection is made during discovery. Cursor, Windsurf and Droid are account measurements only.

| Provider | Authorization and measurement | Additional scope |
| --- | --- | --- |
| [Anthropic](https://platform.claude.com/docs/en/manage-claude/usage-cost-analytics-api) | Console Admin or Enterprise analytics key · organization usage | — |
| [Cursor](https://cursor.com/docs/account/teams/admin-api) | Team Admin API key · team token usage | — |
| [DeepSeek](https://api-docs.deepseek.com/api/get-user-balance/) | API key · balances | — |
| [Droid](https://docs.factory.com/api-reference/analytics) | Factory Enterprise API key · personal credits | — |
| [Fireworks AI](https://docs.fireworks.ai/api-reference/query-usage-costs) | Administrator API key · rated usage subtotal | Account ID |
| [GitHub Copilot](https://docs.github.com/en/rest/billing/usage) | Personal access token with Plan read access · net AI credits | GitHub username |
| [MiniMax](https://platform.minimax.io/docs/api-reference/admin/account/balance) | Admin key · balance and vouchers | — |
| [Mistral AI](https://docs.mistral.ai/admin/admin-api/usage-metrics) | Admin key · monthly completion limit | — |
| [Ollama](https://docs.ollama.com/api/balance) | Cloud API key · included and purchased balances | — |
| [OpenAI](https://developers.openai.com/api/reference/resources/admin/subresources/organization/subresources/usage/methods/completions) | Admin API key · organization completions | — |
| [OpenRouter](https://openrouter.ai/docs/api/api-reference/api-keys/get-current-key) | API key · limits and usage | — |
| [Together AI](https://github.com/togethercomputer/together-py/blob/main/src/together/resources/organization/usage/costs.py) | Project API key · itemized usage costs | — |
| [Windsurf](https://docs.windsurf.com/windsurf/accounts/api-reference/get-team-credit-balance) | Enterprise service key · team credit balance | — |
| [xAI](https://docs.grok.com/developers/rest-api-reference/management/billing) | Management key · team prepaid balance | Team ID |
| [Z.ai](https://github.com/zai-org/zai-coding-plugins/blob/main/plugins/glm-plan-usage/skills/usage-query-skill/scripts/query-usage.mjs) | GLM Coding Plan key · token quota | — |

### Deliberate limits

- [Continue's token logger](https://github.com/continuedev/continue/blob/main/core/llm/index.ts) counts text locally. [Aider's optional analytics log](https://github.com/Aider-AI/aider/blob/main/aider/analytics.py) does not establish the stable response and session identities this reader needs. Neither appears as a measured usage source.
- No suitable automatic account connection was verified for [Google AI](https://ai.google.dev/gemini-api/docs/billing), [Groq](https://console.groq.com/docs/api-reference) or [LM Studio](https://lmstudio.ai/docs/developer/rest). Use manual billing or map an existing compatible usage export. Local Gemini CLI collection works independently.
- Some providers expose only organization or team totals. Keep those as observations unless the scope and bucket definitions can be reconciled. Tokonomi never distributes a team total across personal sessions. API keys cannot be entered in the web UI.
- The built-in readers cover the listed records only. A missing record, unsupported log version or ambiguous aggregate cannot establish a per-response charge. Configuring a directory does not add a new decoder.

## Add a built-in

1. Pick a stable lowercase ID beginning with a letter, using letters, digits or underscores up to 64 bytes. Add a folder under [tools](tools) or [providers](providers) with `mod.rs`, `manifest.rs`, any source-specific code and an attributed PNG when available. See [icon licensing](LOGOS.md).
2. For an existing format, reuse the appropriate [shared reader](sources). [Pi](tools/pi/manifest.rs) shows a reader registration with no tool-specific parser. Declare a trace codec only for supported archive formats. For a provider, define the fixed HTTPS request and return only validated measurements with units.
3. Add the folder name once to the corresponding registration in [registry.rs](registry.rs). The compiler checks the ID against the folder name. New IDs do not need a schema column, dashboard list or application version of their own.
4. In the project's spec-definition stage, supply a redacted success and failure sample and link the relevant requirements. See the [reader oracles](../../cli/tests/readers.rs), [portable fixture](../tests/fixtures/fourth), [registry checks](../tests/registry_oracles.rs) and [account transport checks](../../agent/tests/accounts.rs). Exercise replacement, incomplete writes, repeated scans and policy exclusions where applicable.
