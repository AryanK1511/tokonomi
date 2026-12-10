# Async Only Inside the Hub

The **Hub** is a long-running HTTP server, so it uses axum on tokio in its own `tokonomi-hub` crate, which the `tokonomi` binary pulls in behind the default-on `hub` Cargo feature. The **Agent** stays synchronous: it reaches the Hub through a `HubTransport` trait, the same way the pricing refresh uses `CatalogFetcher`, so agent code paths never start a tokio runtime and `--no-default-features` builds an agent-only binary without axum or tokio.

## Considered Options

- **Synchronous HTTP server (`tiny_http`)**: Keeps the whole repo sync, but leaves us hand-rolling routing, body limits, and the concurrent request handling the Hub needs for many Agents.
- **Async everywhere**: One runtime model, but it forces tokio onto the local CLI and watcher, which ADR 0001 deliberately avoided.
