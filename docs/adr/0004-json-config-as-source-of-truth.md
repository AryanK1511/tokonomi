# JSON Config as Source of Truth

People, external AI coding tools, and the Hub web UI all edit Hub settings, so the **Hub Config** lives in a plain `hub.json` file that the Hub reloads on change, not in `hub.sqlite`. UI saves are guarded by a content-digest revision (`If-Match`, `409` on conflict) and written via temp file + rename, and a broken external edit never replaces the last valid config. The local config moves from TOML to JSON so every Tokonomi config file has one format.

## Considered Options

- **Settings table in `hub.sqlite`**: Atomic and easy for the UI, but AI tools and people could no longer edit settings with a text editor or version them in git.
- **TOML files**: Comment-friendly, but a second format next to the JSON API, and harder for the UI to rewrite without losing formatting.
