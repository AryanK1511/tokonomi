# Measure dashboard navigation

Run this against your own local Hub at `http://127.0.0.1:7742` with recent activity and sessions. Use a test account if possible. This script signs in, measures the dashboard in headless Chromium and signs out. It needs Node.js and Playwright Core. Install the benchmark dependencies outside the repository.

Run these commands from the repository root in Bash.

```bash
deps=$(mktemp -d)
npm install --prefix "$deps" playwright-core@1.66.0
"$deps/node_modules/.bin/playwright-core" install chromium
read -r -p "Local Hub email " TOKONOMI_EMAIL
export TOKONOMI_EMAIL
read -rs -p "Local Hub password " password
printf '\n'
printf '%s' "$password" | NODE_PATH="$deps/node_modules" node scripts/dev/dashboard-latency.cjs
unset password TOKONOMI_EMAIL
```

To use an existing Chromium executable, skip the browser install and export `CHROMIUM` with its absolute path. Set `RUNS` to change the default of five rounds.

Each round loads Overview as a new document, clicks Analytics, clicks Sessions and returns to Overview through the sidebar. Timings include navigation and rendering through the first visible chart canvas or table row plus two animation frames. The browser context, HTTP cache and Hub stay warm across rounds. Returning to Overview can also reuse the dashboard's in-memory query cache.

The output gives raw milliseconds per round and a median per step. Background requests and animations may continue after those elements appear. Missing activity can cause a timeout. Compare versions with the same Hub data, machine, browser, date range and cache conditions. Avoid concurrent builds.
