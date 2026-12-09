# Tokonomi

Local-first AI coding subscription ROI tracker that prices raw token usage from local tool logs against monthly subscription plans.

## Language

**Usage Event**:
One deduplicated record of tokens consumed by a single model response.
_Avoid_: Log line, request

**Rate Card**:
The integer token prices in microdollars per 1,000,000 tokens for one model, comprising base-tier rates and optional long-context (`> 200_000` tokens) rates.
_Avoid_: Price entry, rate row

**Price Catalog**:
A read-only, timestamped collection of **Rate Cards** keyed by model ID.
_Avoid_: Price table, pricing database

**Bundled Catalog**:
The compiled-in **Price Catalog** snapshot shipped inside the binary as an offline baseline.
_Avoid_: Built-in table, default prices

**Cached Catalog**:
The on-disk **Price Catalog** refreshed from upstream LiteLLM and `models.dev` feeds with HTTP `ETag` metadata.
_Avoid_: Local cache, downloaded prices
