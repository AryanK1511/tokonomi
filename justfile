set positional-arguments

default:
    @just --list

# Build the UI and start the Hub with local collection. Pass --no-scan to opt out.
dev *args: web-build
    @echo "Default Hub URL: http://127.0.0.1:7742  (Ctrl+C to stop)"
    cargo run -p tokonomi-cli -- hub serve "$@"

cli *args:
    cargo run -p tokonomi-cli -- "$@"

local *args:
    cargo run -p tokonomi-cli -- local "$@"

agent *args:
    cargo run -p tokonomi-cli -- agent run "$@"

hub *args:
    cargo run -p tokonomi-cli -- hub "$@"

# Run an empty Hub with a temporary config and database, without scanning local logs.
hub-scratch: web-build
    #!/usr/bin/env bash
    set -euo pipefail
    scratch=$(mktemp -d)
    trap 'rm -rf -- "$scratch"' EXIT
    cargo run -p tokonomi-cli -- hub serve --no-scan --db "$scratch/tokonomi.sqlite" --config "$scratch/config.json"

build:
    cargo build -p tokonomi-cli

build-hub: web-build build

check *args:
    cargo check --workspace "$@"

fmt:
    cargo fmt --all

test *args:
    @just _test-home cargo nextest run --workspace "$@"

verify:
    @just _test-home scripts/hooks/verify.sh

_test-home +command:
    #!/usr/bin/env bash
    set -euo pipefail
    export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
    test_home=$(mktemp -d)
    trap 'rm -rf -- "$test_home"' EXIT
    HOME="$test_home" "$@"

[working-directory('web')]
web-install:
    pnpm install --frozen-lockfile

[working-directory('web')]
web-dev: web-install
    pnpm run dev

[working-directory('web')]
web-test: web-install
    pnpm test

[working-directory('web')]
web-build: web-install
    pnpm run build

migrate *args:
    cargo run -p tokonomi-cli -- local --no-scan "$@"

reset:
    #!/usr/bin/env bash
    set -euo pipefail
    : "${HOME:?HOME must be set}"
    paths=("$HOME/.local/share/tokonomi" "$HOME/.config/tokonomi" "$HOME/.cache/tokonomi")
    if [[ -n ${XDG_CACHE_HOME:-} && "$XDG_CACHE_HOME" != "$HOME/.cache" ]]; then
        paths+=("$XDG_CACHE_HOME/tokonomi")
    fi
    printf 'Stop any running Tokonomi agent or Hub before resetting.\n'
    printf 'Permanently delete these Tokonomi directories?\n'
    printf '  %s\n' "${paths[@]}"
    printf 'Continue? [y/N] '
    if read -r answer && [[ "$answer" == [yY] || "$answer" == [yY][eE][sS] ]]; then
        rm -rf -- "${paths[@]}"
        printf 'Tokonomi data, configuration, and pricing cache removed.\n'
    else
        printf 'Reset cancelled.\n'
    fi
