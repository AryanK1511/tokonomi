# Tokonomi

> Self-hosted, open-source multi-machine AI subscription ROI tracker (`API-equivalent $ ÷ plan price`).

Tokonomi reads local usage logs from your AI coding tools—with **no OAuth, no API proxies, and no prompt/code collection**—and computes your real API-equivalent spend and subscription ROI across all of your machines.

See [docs/context.md](docs/context.md) for the full product context and non-goals.

## Supported Tools (v1)

- **Claude Code** (main sessions, subagents, 5m & 1h prompt caching)
- **OpenAI Codex** (sessions, cached inputs, reasoning output, subagents)
- **Antigravity** (CLI & Orca-hosted sessions, thinking & visible output)

## Status

Early development (Phase 1 bootstrap complete). Vertical Slice 1 (`tokonomi-core` parsers, deduplication, exact integer pricing, and `tokonomi local` CLI) is up next.

## Development

```sh
# Run the full verification gate (fmt, clippy, nextest, spec-link & EARS lint)
scripts/hooks/verify.sh
```

## License

[MIT](LICENSE)
