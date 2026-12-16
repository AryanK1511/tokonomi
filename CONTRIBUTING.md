# Contributing to Tokonomi

Open an [issue](https://github.com/AryanK1511/tokonomi/issues) for a bug or to discuss a larger change. For a bug, include the Tokonomi version, your operating system, what you expected, and steps to reproduce it. Use synthetic or redacted examples for usage records and Trace content. See [SECURITY.md](SECURITY.md) for private vulnerability reporting.

Fork the repo, make your changes on a branch, and open a pull request against `main`. Describe what changed, why, and what you ran to verify it. Pull requests require one approval. A repository admin can override the approval from the pull request when needed.

See [Develop locally](README.md#develop-locally) for setup. Before opening a pull request, run the checks that cover your change:

```sh
scripts/hooks/verify.sh
just _test-home just web-test
pnpm -C web typecheck
```

For public website changes in `website/`, run `just website-check`. The [project guide](AGENTS.md) explains where to find the subsystem specs and how to propose changes to behavior.
