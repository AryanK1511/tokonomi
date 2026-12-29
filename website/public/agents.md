# Set up Tokonomi on this machine

Tokonomi tracks AI coding usage and costs. Follow the user's requested scope. Keep setup codes, credentials, logs and conversation content out of chat.

## Check the installation

Work on the computer where the user runs their coding tools. If your shell runs in a container, remote workspace or WSL, confirm the target before installing. Check for `tokonomi --version` first. Keep an existing installation and its settings. Do not start a second Hub.

If Tokonomi is missing, use the matching stable installer without sudo. Explain any missing prerequisites. Follow the installer's PATH instructions and verify with `tokonomi --version`.

- macOS with Homebrew: `brew install aryank1511/tap/tokonomi`
- Linux x64 or ARM64 with curl, Python 3 and OpenSSL: `curl -fsSL https://raw.githubusercontent.com/AryanK1511/tokonomi/main/install.sh | sh`
- Windows x64 in PowerShell: `irm https://raw.githubusercontent.com/AryanK1511/tokonomi/main/install.ps1 | iex`

## Choose what to collect

For a new local dashboard, have the user run `tokonomi hub serve --no-scan` in their own terminal so the Setup Code stays private. Ask them to open http://127.0.0.1:7742 and enter the code there to create their account.

Before collecting anything, explain that the first scan can import existing history and that conversation traces can include secrets from prompts and tool output. Have the user choose tools in Settings > Integrations and review trace capture in Settings > Privacy & Storage. For usage alone, disable trace capture before scanning.

Once the user has saved their choices and wants collection to start, have them stop the paused Hub with Ctrl+C and run `tokonomi hub serve`. Check Overview together. If they already have a Hub elsewhere, follow the [remote machine guide](https://tokonomi.sh/docs/machines) instead and review sync choices before uploading anything.

## Offer usage reports in chat

Check `tokonomi --help`. If it lists `skill`, offer to install the user-wide Tokonomi skill for the user's chosen coding agent. Follow `tokonomi skill --help` for the installed version. Otherwise use `tokonomi local --help` directly. No project files need editing.

For a local report without scanning logs, use `tokonomi local --no-scan --json`. This may refresh public pricing data. An empty report means no matching stored events. Keep API estimates separate from tool-reported charges.

Finish with the installed version, what is running and any steps still waiting on the user. See the [getting started guide](https://tokonomi.sh/docs) for details.
