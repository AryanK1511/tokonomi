# JSON Config as Source of Truth

People, external AI coding tools, and the Hub web UI all edit settings, so the **Tokonomi Config** lives in a plain `config.json` file that both the **Agent** and **Hub** reload on change, not in `tokonomi.sqlite`. UI saves are guarded by a content-digest revision (`If-Match`, `409` on conflict) and written via temp file + rename, and a broken external edit never replaces the last valid config.

## Considered Options

- **Settings table in SQLite**: Atomic and easy for the UI, but AI tools and people could no longer edit settings with a text editor or version them in git.
- **TOML files**: Comment-friendly, but a second format next to the JSON API, and harder for the UI to rewrite without losing formatting.
