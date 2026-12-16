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
    scripts/hooks/verify.sh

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

# Verify the independent public website in a temporary copy and HOME.
website-check *args:
    python3 scripts/website/verify.py "$@"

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
    printf 'Stop all your local Tokonomi processes and services, then permanently delete these directories?\n'
    printf '  %s\n' "${paths[@]}"
    printf 'Continue? [y/N] '
    if ! read -r answer || [[ "$answer" != [yY] && "$answer" != [yY][eE][sS] ]]; then
        printf 'Reset cancelled.\n'
        exit 0
    fi

    # Stop managed services first so their supervisors do not restart them.
    for service in agent hub; do
        case "$OSTYPE" in
            darwin*)
                target="gui/$UID/sh.tokonomi.$service"
                if launchctl print "$target" >/dev/null 2>&1; then
                    launchctl bootout "$target"
                fi
                ;;
            linux*)
                unit="tokonomi-$service.service"
                if [[ -f "$HOME/.config/systemd/user/$unit" ]]; then
                    systemctl --user stop "$unit"
                fi
                ;;
        esac
    done

    tokonomi_pids() {
        ps -A -o uid=,pid=,stat=,ucomm= |
            awk -v owner="$UID" '$1 == owner && $3 !~ /^Z/ && $4 == "tokonomi" && NF == 4 {print $2}'
    }

    pids=$(tokonomi_pids)
    if [[ -n "$pids" ]]; then
        printf 'Waiting for Tokonomi and its workers to stop...\n'
        for pid in $pids; do
            if ! kill -TERM "$pid" 2>/dev/null && kill -0 "$pid" 2>/dev/null; then
                printf 'Reset aborted. Could not stop Tokonomi (PID %s).\n' "$pid" >&2
                exit 1
            fi
        done
        deadline=$((SECONDS + 30))
        while true; do
            pids=$(tokonomi_pids)
            [[ -z "$pids" ]] && break
            if (( SECONDS >= deadline )); then
                printf 'Reset aborted. Tokonomi is still running (PIDs %s).\n' "$pids" >&2
                exit 1
            fi
            sleep 0.2
        done
    fi

    rm -rf -- "${paths[@]}"
    printf 'Tokonomi data, configuration, and pricing cache removed.\n'

# Build the native archive locally without publishing.
release-build:
    python3 scripts/release/run.py build

# Verify the current branch, package and test the installed binary.
release-check:
    python3 scripts/release/run.py check

# Dispatch a new candidate from a clean checkout of origin/main.
release-rc:
    python3 scripts/release/run.py dispatch rc

# Promote a tested release candidate without recompiling its executables.
release-promote label:
    python3 scripts/release/run.py dispatch promote "$1"

# Retry only the Homebrew formula for a published stable release.
release-homebrew label:
    python3 scripts/release/run.py dispatch homebrew "$1"

# List stable and candidate releases.
release-list:
    python3 scripts/release/run.py list
