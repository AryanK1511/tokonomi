# Tokonomi

Tokonomi tracks token usage from local AI coding tool logs and prices it at API rates to measure subscription ROI across machines.

## Language

**Usage Event**:
One deduplicated record of tokens consumed by a single model response, identified by a deterministic event ID.
_Avoid_: Log line, request

**Source Cursor**:
The saved read position (byte offset, row index, and parser checkpoint) for one tool log file or database.
_Avoid_: Offset, bookmark

**Local Store**:
The SQLite database on one machine that holds deduplicated **Usage Events** and **Source Cursors**.
_Avoid_: Local queue, local SQLite queue

**Unsynced Event**:
A **Usage Event** in the **Local Store** that the hub has not yet received at its current token counts.
_Avoid_: Unsent event, pending event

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
