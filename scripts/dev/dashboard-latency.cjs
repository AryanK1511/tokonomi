// Run against a local Hub with recent activity. See dashboard-latency.md.
const { readFileSync } = require("node:fs");
const { performance } = require("node:perf_hooks");
const { chromium } = require("playwright-core");

const origin = "http://127.0.0.1:7742";
const headers = { Origin: origin, "X-Tokonomi-Request": "1" };
const overview = 'section[aria-labelledby="usage"] canvas';
const steps = [
  ["Open", "/", overview],
  ["Analytics", "/analytics", "table.activity-breakdown tbody tr"],
  ["Sessions", "/sessions", "table.session-rows tbody tr"],
  ["Overview", "/", overview],
];

async function measure(page, name, path, selector) {
  const start = performance.now();
  if (name === "Open") {
    await page.goto(origin + path, { waitUntil: "domcontentloaded" });
  } else {
    await page.locator(`aside a[href="${path}"], aside a[href^="${path}?"]`).first().click();
  }
  await page.locator(selector).first().waitFor({ state: "visible" });
  // Give the browser a paint opportunity after the target appears.
  await page.evaluate(() => new Promise(resolve =>
    requestAnimationFrame(() => requestAnimationFrame(() => resolve()))));
  return Math.round(performance.now() - start);
}

async function main() {
  const runs = Number(process.env.RUNS ?? 5);
  if (!Number.isSafeInteger(runs) || runs < 1) throw Error("RUNS must be a positive integer");
  const email = process.env.TOKONOMI_EMAIL;
  if (!email || process.stdin.isTTY) throw Error("Set TOKONOMI_EMAIL and pipe the password on stdin");
  const password = readFileSync(0, "utf8").replace(/\r?\n$/, "");
  if (!password) throw Error("Empty password");

  const browser = await chromium.launch({ executablePath: process.env.CHROMIUM });
  try {
    const context = await browser.newContext({ viewport: { width: 1440, height: 900 } });
    const login = await context.request.post(origin + "/api/v1/auth/login", {
      headers, maxRedirects: 0, data: { email, password },
    });
    if (!login.ok()) throw Error("Login failed with status " + login.status());
    try {
      const page = await context.newPage();
      page.setDefaultTimeout(20_000);
      const failures = [];
      page.on("response", response => {
        if (response.status() >= 400 && response.url().startsWith(origin + "/api/")) {
          failures.push(response.status());
        }
      });
      const timings = new Map(steps.map(([name]) => [name, []]));
      for (let i = 1; i <= runs; i++) {
        for (const [name, path, selector] of steps) {
          const elapsed = await measure(page, name, path, selector);
          timings.get(name).push(elapsed);
          console.log(i, name, elapsed);
        }
      }
      if (failures.length) throw Error("Hub error statuses " + failures.join(", "));
      for (const [name, values] of timings) {
        values.sort((a, b) => a - b);
        const mid = Math.floor(runs / 2);
        const median = (values[mid] + values[Math.floor((runs - 1) / 2)]) / 2;
        console.log(name, "median ms", median);
      }
    } finally {
      const logout = await context.request.post(origin + "/api/v1/auth/logout", {
        headers, maxRedirects: 0,
      });
      if (!logout.ok()) throw Error("Logout failed with status " + logout.status());
    }
  } finally {
    await browser.close();
  }
}

main().catch(error => {
  console.error(error.message.split("\n")[0]);
  process.exitCode = 1;
});
