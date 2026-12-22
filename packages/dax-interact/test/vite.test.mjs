import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { cpSync, mkdtempSync, readdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { chromium } from "playwright-core";
import { build, createServer, preview } from "vite";

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "dax-vite-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  cpSync(new URL("./vite/", import.meta.url), root, { recursive: true });
  writeFileSync(join(root, "package.json"), JSON.stringify({ name: "vite-example", type: "module" }));
  const npm = (cwd, ...args) => execFileSync(process.execPath, [process.env.npm_execpath, ...args],
    { cwd, encoding: "utf8" });
  const tarball = npm(process.cwd(), "pack", "--silent", "--pack-destination", root).trim();
  npm(root, "install", "--offline", "--no-audit", "--no-fund", "./" + tarball);
  const files = readdirSync(join(root, "node_modules/dax-interact/dist"));
  assert.deepEqual(files.filter(f => f.endsWith(".wasm")), ["dax_interact_wasm_bg.wasm"]);
  assert.ok(!files.includes("_framework"));
  writeFileSync(join(root, "query.dax"), 'EVALUATE ROW("Value", 1)');
  writeFileSync(join(root, "request.json"), "{}");
  const cli = (command, ...args) => JSON.parse(npm(root, "exec", "--offline", "--", "dax-interact",
    command, "query.dax", "--json", ...args));
  assert.equal(cli("check")[0].path, "query.dax");
  assert.equal(cli("rewrite", "--request", "request.json").dax, 'EVALUATE ROW("Value", 1)');
  assert.equal(cli("bench", "--request", "request.json", "--iterations", "2").iterations, 2);
  const result = execFileSync(process.execPath, ["--input-type=module", "-e",
    `import "dax-interact/target"; import { rewrite } from "./rewrite.js"; console.log(JSON.stringify(await rewrite()))`], { cwd: root });
  assertRewrite(JSON.parse(result));
  return root;
}

function assertRewrite(result) {
  assert.equal(result.dax, 'EVALUATE ROW("Count", 7)', JSON.stringify(result));
  assert.deepEqual(result.appliedStrategy.boundParameters, ["Count"]);
}

test("packed ESM works in Node, Vite pages and module workers without a plugin", { timeout: 120000 }, async t => {
  const originalEnv = process.env.NODE_ENV;
  t.after(() => {
    if (originalEnv === undefined) delete process.env.NODE_ENV;
    else process.env.NODE_ENV = originalEnv;
  });

  const root = fixture(t);
  const browser = await chromium.launch({ channel: "chrome" });
  t.after(() => browser.close());
  async function checkTarget(t) {
    cpSync(new URL("./target.html", import.meta.url), join(root, "target.html"));
    // Supply the host's peers only after the isolated Node import has passed.
    for (const name of ["react", "react-dom", "@microsoft"]) {
      symlinkSync(join(process.cwd(), "node_modules", name), join(root, "node_modules", name), "junction");
    }
    const options = { root, logLevel: "error", preview: { port: 0 },
      build: { rollupOptions: { input: join(root, "target.html") } } };
    await build(options);
    const server = await preview(options);
    t.after(() => server.close());
    const page = await browser.newPage();
    t.after(() => page.close());
    await page.goto(server.resolvedUrls.local[0] + "target.html");
    const expectCalls = async count => {
      await page.waitForFunction(n => window.calls?.length >= n && window.renders.at(-1)?.[0] === "success",
        count, { timeout: 10000 });
      const calls = await page.evaluate(() => window.calls);
      assert.equal(calls.length, count);
      return calls.at(-1);
    };
    assert.match(await expectCalls(1), /"Bike"/);
    const first = () => page.evaluate(() => window.renders[0][0]);
    await page.evaluate(() => window.render("Helmet"));
    assert.equal(await first(), "loading");
    assert.match(await expectCalls(2), /"Helmet"/);
    await page.evaluate(() => window.render("Helmet", "Updated"));
    assert.equal(await first(), "loading");
    assert.match(await expectCalls(3), /"Updated"/);
    await page.evaluate(() => window.render("Helmet", "Updated", 1));
    assert.equal(await first(), "loading");
    assert.match(await expectCalls(4), /"Helmet"/);
    await page.evaluate(() => {
      window.render("Helmet", "Updated", 1, "latest");
      window.select(0);
      window.select(1);
    });
    assert.match(await expectCalls(5), /^latest:.*"Retail"/s);
    await page.evaluate(() => window.render("Helmet", "Updated", 1, "latest", "trend", "Name", "missing"));
    assert.equal(await first(), "loading");
    assert.match(await page.evaluate(() => window.renders.at(-1)[2]), /Missing group-on key/);
    assert.equal(await page.evaluate(() => window.calls.length), 5);
    await page.evaluate(() => {
      window.unmount();
      window.clear();
      window.render("Remount");
    });
    assert.match(await expectCalls(6), /"Remount"/);
    await page.evaluate(() => window.render("Remount", "Sales", 0, "first", "other"));
    assert.equal(await first(), "loading");
    await expectCalls(7);
    await page.evaluate(() => window.render("Remount", "Sales", 0, "first", "other", "Label"));
    assert.equal(await first(), "loading");
    await expectCalls(8);
    await page.evaluate(() => window.render(null));
    await page.waitForFunction(() => window.renders.at(-1)?.[0] === "refused", null, { timeout: 5000 });
    assert.equal(await page.evaluate(() => window.renders.at(-1)[1]), "DAXR1004_INVALID_REQUEST");
    assert.equal(await page.evaluate(() => window.calls.length), 8);
  }
  for (const base of ["/", "/demo/"]) {
    const options = { root, base, logLevel: "error", server: { port: 0 }, preview: { port: 0 } };
    for (const mode of ["dev", "preview"]) {
      // Vite sets NODE_ENV on first use. Match separate `vite` and `vite build` processes.
      process.env.NODE_ENV = mode === "dev" ? "development" : "production";
      if (mode === "preview") {
        const { output } = await build(options);
        assert.equal(output.filter(f => f.fileName.endsWith(".wasm")).length, 1);
      }
      const server = mode === "dev" ? await (await createServer(options)).listen() : await preview(options);
      try {
        const page = await browser.newPage();
        const paths = new Set();
        page.on("response", response => {
          const path = new URL(response.url()).pathname;
          if (path.endsWith(".wasm")) paths.add(path);
        });
        await page.goto(server.resolvedUrls.local[0] + "reports/weekly");
        await page.waitForFunction(() => window.result !== undefined, null, { timeout: 10000 });
        assertRewrite(await page.evaluate(() => window.result));
        assertRewrite(await page.evaluate(() => window.workerResult));
        assert.equal(paths.size, 1, [...paths].join(", "));
        assert.ok([...paths][0].startsWith(base));
        await page.close();
      } finally {
        await server.close();
      }
    }
  }
  await t.test("packed React target follows template and model replacements in Chrome", checkTarget);
});
