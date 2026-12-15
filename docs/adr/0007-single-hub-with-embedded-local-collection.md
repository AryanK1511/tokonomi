# Single Hub with Embedded Local Collection

One command, `tokonomi hub serve`, runs the dashboard and watches local tool logs. The CLI starts synchronous collection on a dedicated thread after the HTTP listener binds. It shares the Hub's store, Trace Archive and host Capture Policy. The embedded collector ignores `credentials.json` and never forwards data to another Hub.

Use `hub.local_collection = false` or `--no-scan` to serve without local collection. Remote machines run `tokonomi agent run` to push their activity. This keeps [the async server separate from the synchronous Agent](0003-async-only-in-hub.md).

## Considered Options

- **Separate `tokonomi dashboard` and `tokonomi hub serve` commands**: Duplicated the CLI surface and mental model for two entrypoints running identical server code.
- **Two processes (`tokonomi agent run` + `tokonomi hub serve`) on every single-machine setup**: Forced solo users on one computer to manage two daemons and two background services (`sh.tokonomi.agent` and `sh.tokonomi.hub`).
- **Move filesystem watching into `tokonomi-hub`**: Coupled the HTTP server crate to OS filesystem watchers and broke ADR 0003's separation between synchronous collection and the async Hub server.
- **Allow the Hub's embedded collector to sync out via `credentials.json`**: Introduced cascading Hub-to-Hub forwarding and could fail Hub startup on unrelated remote credential errors.
