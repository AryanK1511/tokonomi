# Estimate usage from publisher prices

When a desktop gateway reports a different provider or an internal model spelling, Tokonomi can leave its events unpriced even when a publisher card exists. To deliberately use publisher equivalents, run

    python3 scripts/catalog-rates.py --db ~/.local/share/tokonomi/tokonomi.sqlite

Review the output and merge only the desired entries into the existing pricing_overrides object in ~/.config/tokonomi/config.json. Back up the config first. The command reads the latest local observations in read-only mode and never edits the config. Use an integer-preserving JSON editor so missing components retain their sentinel values.

Overrides apply across providers and dates for each selected model. They are fixed snapshots. Remove them to resume automatic pricing or regenerate to refresh. These estimates do not represent gateway invoices.

- [OpenAI Standard rates](https://developers.openai.com/api/docs/pricing/) for Luna, Astra and Sol. The [Codex auto-review timeline](https://github.com/ccusage/ccusage/blob/main/rust/adapters/codex/src/codex-auto-review-fallbacks.json) selects GPT-5.6 Luna from July 30, 2026. Keep the fallback target so the Hub still labels estimates.
- [DeepSeek release history](https://api-docs.deepseek.com/updates/) identifies Flash 1017 and 1214 as revisions of the same API with unchanged pricing. Check the current deepseek-flash target before reusing this mapping.
- Use Google Gemini 4 Neon and Z.ai GLM 5.3 and Flash publisher entries from the [LiteLLM catalog](https://github.com/BerriAI/litellm/blob/main/model_prices_and_context_window.json). GLM IDs using p instead of a decimal point are mapped explicitly.
