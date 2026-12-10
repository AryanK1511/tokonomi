# Tokonomi

## Setting up your local development environment

### Prerequisites

- Rustup - Installs Rust, Cargo, rustfmt, clippy, and other tools.
- Node.js and pnpm 12.28.0 for the web UI.

### Web UI

```sh
cd web
pnpm install --frozen-lockfile
pnpm run dev
```

Use `pnpm test` to run the web tests. To embed the dashboard in the Hub binary, run `pnpm run build` from `web/` before building the Rust binary.




### Commands

If you are coming from a node or python background, in rust you dont have to do an install first since the check and run commands will automatically handle that for you. 


cargo check --locked -p tokonomi-store



## License

[MIT](LICENSE)
