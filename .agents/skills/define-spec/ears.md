# EARS Reference for `SPEC.md`

Tokonomi uses **EARS** (*Easy Approach to Requirements Syntax*) for behavioral requirements in `SPEC.md` (and `spec/*.md`). Every `R-<AREA>-<N>` bullet is linted mechanically by `scripts/hooks/check-spec-links.sh`.

## Required Bullet Format

```markdown
- `R-<AREA>-<N>` [<oracle>, ...]: <EARS sentence>
- `INV-<N>` [<oracle>, ...]: <Universal invariant statement>
```

Valid `<oracle>` tags (at least one required): `golden`, `proptest`, `differential`, `negative`, `lint`.

## The 5 EARS Patterns

Every `R-*` statement must start with one of these 5 starters and contain **`shall`** (or **`shall not`**):

1. **Ubiquitous** *(always true)*
   `The <system> shall <response>.`
   - Example: ``- `R-PR-1` [lint, proptest]: The pricing engine shall compute all costs in integer nanodollars without floating-point arithmetic.``
2. **Event-driven** *(triggered by an event/input)*
   `When <trigger>, the <system> shall <response>.`
   - Example: ``- `R-CL-1` [golden, proptest]: When multiple `assistant` JSONL records share `(message.id, requestId)`, the Claude parser shall emit one `UsageEvent` retaining the highest `output_tokens` observed.``
3. **State-driven** *(active while in a state/mode)*
   `While <state>, the <system> shall <response>.`
   - Example: ``- `R-CL-2` [golden]: While scanning a Claude project directory, the Claude parser shall traverse `*/subagents/*.jsonl` and mark those events with `is_subagent = true`.``
4. **Optional feature** *(when a config/flag is present)*
   `Where <feature/config>, the <system> shall <response>.`
   - Example: ``- `R-PR-2` [golden, proptest]: Where a model alias is configured, the pricing engine shall resolve the alias before looking up token rates.``
5. **Unwanted behavior** *(errors, corruption, missing data — `If` must pair with `then`)*
   `If <unwanted condition>, then the <system> shall <response>.`
   - Example: ``- `R-AG-3` [golden, negative]: If an Antigravity `gen_metadata` row contains no token fields, then the Antigravity parser shall ignore that row without emitting a `UsageEvent` or failing the scan.``

*(Complex rules may combine clauses as long as the sentence starts with one of the 5 starters and uses `shall`, e.g., `While ..., if ..., then the <system> shall ...`.)*

## Forbidden Weasel Words

Never use ambiguous words in `R-*` statements (blocked by the linter):
`gracefully`, `properly`, `appropriately`, `reasonably`, `quickly`, `fast`, `usually`, `normally`, `etc.`, `and/or`, `TBD`, `TODO`.

- **Bad:** `If a line is malformed JSON, then the parser shall handle it gracefully.`
- **Good:** `If a line fails JSON parsing, then the parser shall skip that line, record a ParseWarning, and continue parsing subsequent lines.`

## Authoring Rules
- **One behavior per ID** so each test maps cleanly via `// Covers: R-XX-N`.
- **Public boundaries only** — describe observable inputs/outputs, never internal data structures.
- **No duplicated Rust structs** — `crates/core/src/model.rs` owns the types.
- **Never recycle deleted IDs** — increment to the next unused number instead.
