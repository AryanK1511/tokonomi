set positional-arguments

default:
    @just --list

cli *args:
    cargo run -p tokonomi-cli -- "$@"

local *args:
    cargo run -p tokonomi-cli -- local "$@"

agent *args:
    cargo run -p tokonomi-cli -- agent run "$@"

dashboard *args:
    cargo run -p tokonomi-cli -- dashboard "$@"

hub *args:
    cargo run -p tokonomi-cli -- hub "$@"

hub-scratch:
    #!/usr/bin/env bash
    set -euo pipefail
    scratch=$(mktemp -d)
    trap 'rm -rf -- "$scratch"' EXIT
    cargo run -p tokonomi-cli -- hub serve --db "$scratch/tokonomi.sqlite" --config "$scratch/config.json"

build:
    cargo build -p tokonomi-cli

build-dashboard: web-build build

check *args:
    cargo check --workspace "$@"

fmt:
    cargo fmt --all

test *args:
    cargo nextest run --workspace "$@"

verify:
    scripts/hooks/verify.sh

[working-directory('web')]
web-install:
    pnpm install --frozen-lockfile

[working-directory('web')]
web-dev:
    pnpm run dev

[working-directory('web')]
web-test:
    pnpm test

[working-directory('web')]
web-build:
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
