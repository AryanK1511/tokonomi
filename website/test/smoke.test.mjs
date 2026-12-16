import assert from "node:assert/strict";
import { once } from "node:events";
import { createServer } from "node:http";
import { test } from "node:test";
import next from "next";

test("the production site serves the homepage, guides and search", async (t) => {
  const app = next({ dev: false });
  await app.prepare();
  const server = createServer(app.getRequestHandler());
  t.after(async () => {
    await new Promise((resolve) => server.close(resolve));
    await app.close();
  });
  server.listen(0, "127.0.0.1");
  await once(server, "listening");
  const base = `http://127.0.0.1:${server.address().port}`;

  for (const path of ["/", "/docs", "/docs/integrations", "/docs/usage", "/docs/privacy", "/docs/machines"]) {
    const response = await fetch(base + path, { redirect: "manual" });
    assert.equal(response.status, 200, path);
    assert.match(await response.text(), /<h1[ >]/, path);
  }

  const results = await fetch(base + "/api/search?query=privacy");
  assert.equal(results.status, 200);
  assert.ok((await results.json()).some((result) => result.url === "/docs/privacy"));
  assert.equal((await fetch(base + "/docs/does-not-exist")).status, 404);
});
