# Domain Language & Decisions

Sharpen the domain model while grilling, and write it down the moment it settles.

## During the session
- **Challenge against the glossary.** If the user uses a term that conflicts with `GLOSSARY.md`, say so immediately: "The glossary defines *reported charges* as X, but you seem to mean Y. Which is it?"
- **Sharpen fuzzy language.** For a vague or overloaded noun, propose one precise canonical term.
- **Stress-test with scenarios.** Invent concrete edge cases that force a precise boundary between concepts.
- **Cross-reference the code.** When the user says how something works, check the code. Surface any contradiction instead of silently picking one.

## `GLOSSARY.md` (repo root)
Create it when the first term is resolved. Update it inline as each term settles; don't batch updates to the end.

```md
# Tokonomi

Names here have a Tokonomi-specific meaning. Ordinary words are not listed.

## Language

**Usage Event**:
One deduplicated record of tokens consumed by a single model response.
_Avoid_: Log line, request
```

- **Be opinionated.** Pick one word per concept; list the rejected ones under `_Avoid_`.
- **One or two sentences.** Define what it *is*, not what it does.
- **Bold other glossary terms** inside a definition.
- **Skip obvious words.** Add a term only when Tokonomi uses it differently from the ordinary meaning, or when it must stay distinct from a similar term. Do not define a model, a machine, a user id, or any other word a reader already understands.
- **Project-specific only.** No general programming concepts, implementation details, or spec rules. It is a glossary and nothing else.
- Group terms under subheadings only when natural clusters emerge.
- Remove terms that are no longer used; the file should shrink as often as it grows.

## ADRs (`docs/adr/NNNN-slug.md`)
Offer an ADR only when all three hold; otherwise skip it and say which test failed:
1. **Hard to reverse:** changing your mind later is costly.
2. **Surprising without context:** a future reader would ask "why this way?"
3. **A real trade-off:** there were genuine alternatives.

```md
# {Short title of the decision}

{1-3 sentences: the context, what was decided, and why.}
```

- Number sequentially: find the highest number in `docs/adr/` and add one. Create the directory with the first ADR.
- Add a `Considered Options` section only when the rejected alternatives are worth remembering.
- When a decision changes, write a new ADR that lists the old approach under Considered Options, and delete the old one. Git keeps the history.
