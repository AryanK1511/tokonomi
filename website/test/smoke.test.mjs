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
  const documents = new Map();
  const preview = "/tokonomi-moonlake.jpg";
  const images = new Set(["/fuji.webp", "/shrine.webp", preview]);
  const site = "https://tokonomi.sh";
  const setup = await fetch(base + "/agents.md");
  assert.equal(setup.status, 200);
  const guide = await setup.text();
  assert.ok(guide.startsWith("# Set up Tokonomi"));
  assert.ok(guide.includes("tokonomi hub serve --no-scan"));
  const robots = await fetch(base + "/robots.txt");
  assert.equal(robots.status, 200);
  assert.ok((await robots.text()).includes(`Sitemap: ${site}/sitemap.xml`));
  const sitemap = await fetch(base + "/sitemap.xml");
  assert.equal(sitemap.status, 200);
  const xml = await sitemap.text();

  for (const path of [
    "/",
    "/docs",
    "/docs/integrations",
    "/docs/usage",
    "/docs/privacy",
    "/docs/machines",
  ]) {
    const response = await fetch(base + path, { redirect: "manual" });
    assert.equal(response.status, 200, path);
    const html = await response.text();
    const head = html.split("</head>")[0];
    const title = head.match(/<title>([^<]+)<\/title>/)?.[1];
    assert.ok(title?.includes("Tokonomi"), path);
    assert.ok(xml.includes(`<loc>${site}${path}</loc>`), path);
    assert.ok(head.includes(`rel="canonical" href="${site}${path}"`), path);
    assert.ok(head.includes(`property="og:url" content="${site}${path}"`), path);
    assert.ok(head.includes(`property="og:title" content="${title}"`), path);
    assert.ok(head.includes(`property="og:image" content="${site}${preview}"`), path);
    assert.ok(head.includes('name="twitter:card" content="summary_large_image"'), path);
    assert.ok(head.includes(`name="twitter:image" content="${site}${preview}"`), path);
    if (path === "/") {
      const json = html.match(/<script type="application\/ld\+json">([^<]+)<\/script>/)?.[1];
      assert.equal(JSON.parse(json).about.name, "Tokonomi");
    }
    const content = html.replace(/<script\b[^>]*>[\s\S]*?<\/script>/g, "");
    documents.set(path, content);
    for (const [, src] of content.matchAll(/<img\b[^>]*\bsrc="([^"]+)"/g)) {
      assert.ok(src.startsWith("/") && !src.startsWith("//"), `local image on ${path}: ${src}`);
      images.add(src);
    }
    assert.match(html, /<h1[ >]/, path);
    if (path === "/" || path === "/docs") {
      for (const os of ["macOS", "Linux", "Windows"]) {
        assert.ok(html.includes(`>${os}</button>`), `${path} offers ${os}`);
      }
      assert.ok(content.includes('href="https://github.com/AryanK1511/tokonomi/releases/latest"'));
      const base = "https://raw.githubusercontent.com/AryanK1511/tokonomi/main";
      assert.ok(content.includes(`<code>curl -fsSL ${base}/install.sh | sh</code>`));
      assert.ok(content.includes(`<code>irm ${base}/install.ps1 | iex</code>`));
      const command = html.match(
        /<code>([^<]+)<\/code>\s*<button aria-label="Copy install command"/,
      )?.[1];
      assert.ok(content.includes('href="/agents.md"'));
      assert.ok(content.includes("Copy prompt"));
      assert.ok(guide.includes(command));
      assert.ok(guide.includes(`curl -fsSL ${base}/install.sh | sh`));
      assert.ok(guide.includes(`irm ${base}/install.ps1 | iex`));
      assert.ok(command, `${path} shows the macOS command`);
      assert.equal(command, "brew install aryank1511/tap/tokonomi");
      assert.ok(html.includes("Apple Silicon or Intel · Requires Homebrew"));
      if (path === "/docs") assert.ok(html.includes('href="https://brew.sh/"'));
    }
  }

  const home = documents.get("/");
  assert.doesNotMatch(home, /<iframe\b|data-doop-/);
  assert.equal((home.match(/<summary\b/g) ?? []).length >= 4, true);
  const text = home.replace(/<[^>]*>/g, "").replace(/\s+/g, " ");
  for (const phrase of [
    "Understand your AI spend",
    "tokonomi hub serve",
    "tokonomi agent run",
    "Reported charges",
    "160.71M",
    "duplicate orders?",
    "Is API-equivalent value my bill?",
    "Run Tokonomi locally.",
    "Download release files",
    "Fuse Labs Technologies Inc.",
  ]) {
    assert.ok(text.includes(phrase), `server-rendered content: ${phrase}`);
  }

  for (const [path, content] of documents) {
    for (const [, href] of content.matchAll(/<a\b[^>]*\bhref="([^"]+)"/g)) {
      const url = new URL(href, base + path);
      if (url.origin !== base || !url.hash) continue;
      const id = decodeURIComponent(url.hash.slice(1));
      assert.ok(documents.get(url.pathname)?.includes(`id="${id}"`), `${path} links to ${href}`);
    }
  }
  for (const src of images) {
    const asset = await fetch(base + src);
    assert.equal(asset.status, 200, src);
    assert.match(asset.headers.get("content-type"), /^image\//, src);
    assert.ok((await asset.arrayBuffer()).byteLength > 0, src);
  }

  const results = await fetch(base + "/api/search?query=privacy");
  assert.equal(results.status, 200);
  assert.ok((await results.json()).some((result) => result.url === "/docs/privacy"));
  assert.equal((await fetch(base + "/docs/does-not-exist")).status, 404);
});
