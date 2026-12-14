# Single Hub with Embedded Local Collection

Tokonomi exposes one server command (`tokonomi hub serve`, removing `tokonomi dashboard`) that runs both on a single computer and on a remote host. By default, `tokonomi hub serve` runs local log collection on a dedicated OS thread in `tokonomi-cli` against the same **Tokonomi Store**, **Trace Archive**, and host **Capture Policy** without reading `credentials.json` or syncing to another **Hub**, preserving ADR 0003's sync-agent / async-hub crate split while letting single-machine users run one process and one background service. Headless remote **Hubs** opt out via `hub.local_collection = false` or `--no-scan`, and standalone `tokonomi agent` remains for remote **Machines** pushing to a **Hub**.

## Considered Options

- **Separate `tokonomi dashboard` and `tokonomi hub serve` commands**: Duplicated the CLI surface and mental model for two entrypoints running identical server code.
- **Two processes (`tokonomi agent run` + `tokonomi hub serve`) on every single-machine setup**: Forced solo users on one computer to manage two daemons and two background services (`sh.tokonomi.agent` and `sh.tokonomi.hub`).
- **Move filesystem watching into `tokonomi-hub`**: Coupled the HTTP server crate to OS filesystem watchers and broke ADR 0003's separation between synchronous collection and the async Hub server.
- **Allow the Hub's embedded collector to sync out via `credentials.json`**: Introduced cascading Hub-to-Hub forwarding and could fail Hub startup on unrelated remote credential errors.
