import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { once } from "node:events";
import {
  appendFileSync, cpSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync,
  rmSync, symlinkSync, writeFileSync,
} from "node:fs";
import { createServer as createHttpServer } from "node:http";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright-core";
import { build, createServer, preview } from "vite";
import { daxPlugin } from "dax-interact/build";
import { rewrite } from "./vite/rewrite.js";

const sdk = fileURLToPath(new URL("../", import.meta.url));

function fixture(t) {
  const parent = join(sdk, "obj");
  mkdirSync(parent, { recursive: true });
  const root = mkdtempSync(join(parent, "vite-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  cpSync(join(sdk, "test/vite"), root, { recursive: true });
  // Give the consumer its own package scope so Node doesn't self-resolve the SDK under test.
  writeFileSync(join(root, "package.json"), JSON.stringify({ name: "vite-example", type: "module" }));
  const installed = join(root, "node_modules/dax-interact");
  mkdirSync(installed, { recursive: true });
  for (const path of ["package.json", "dist"]) cpSync(join(sdk, path), join(installed, path), { recursive: true });
  // Avoid background PostCSS config discovery racing fixture teardown after a failed build on Vite 6.
  return { root, framework: join(installed, "dist/_framework"), logLevel: "error", css: { postcss: {} } };
}

function assertRewrite(result) {
  assert.equal(result.dax, 'EVALUATE ROW("Count", 7)', JSON.stringify(result.diagnostics));
  assert.deepEqual(result.appliedStrategy.boundParameters, ["Count"]);
}

test("Vite serves and builds one matching runtime independent of the app route", async t => {
  const { framework, ...config } = fixture(t);
  const browser = await chromium.launch({ channel: "chrome" });
  t.after(() => browser.close());
  for (const base of ["/", "/demo/"]) {
    const options = { ...config, base, server: { port: 0 }, preview: { port: 0 } };
    for (const mode of ["dev", "preview"]) {
      if (mode === "preview") {
        const { output } = await build(options);
        const assets = output.filter(file => file.type === "asset" && file.fileName !== "index.html");
        const prefix = assets.find(file => file.fileName.endsWith("/dotnet.js")).fileName.slice(0, -"dotnet.js".length);
        assert.deepEqual(assets.map(a => a.fileName).sort(), readdirSync(framework).map(name => prefix + name).sort());
        for (const asset of assets)
          assert.deepEqual(Buffer.from(asset.source), readFileSync(join(framework, asset.fileName.slice(prefix.length))));
      }
      const server = mode === "dev" ? await (await createServer(options)).listen() : await preview(options);
      try {
        const page = await browser.newPage();
        const paths = [];
        page.on("response", response => {
          const path = new URL(response.url()).pathname;
          if (path.includes("/_framework/")) paths.push(path);
        });
        await page.goto(server.resolvedUrls.local[0] + "reports/weekly");
        assertRewrite(await page.evaluate(() => window.result));
        const loaders = paths.filter(path => path.endsWith("/dotnet.js"));
        assert.equal(loaders.length, 1);
        assert.ok(loaders[0].startsWith(base + "dax-interact-"), loaders[0]);
        assert.ok(paths.includes(loaders[0].replace("dotnet.js", "blazor.boot.json")));
        assert.ok(paths.includes(loaders[0].replace("dotnet.js", "DaxInteract.Wasm.wasm")));
        if (mode === "dev") {
          await page.route("**/override.js", route => route.fulfill({
            contentType: "text/javascript", body: 'throw new Error("explicit loader");',
          }));
          await assert.rejects(page.evaluate(async base => {
            const { rewrite } = await import(base + "rewrite.js");
            return rewrite({ runtimeUrl: new URL("/override.js", location.origin).href });
          }, base), /explicit loader/);
        }
        await page.close();
      } finally {
        await server.close();
      }
    }
  }
});

test("Vite applies server.cors to development runtime assets", async t => {
  const { framework, ...config } = fixture(t);
  const { output } = await build({ ...config, build: { write: false } });
  const loader = output.find(file => file.fileName.endsWith("/dotnet.js")).fileName;
  const backend = createHttpServer((_, res) => {
    res.setHeader("Content-Type", "text/html");
    res.end("<title>Backend</title>");
  }).listen(0, "127.0.0.1");
  t.after(() => backend.close());
  await once(backend, "listening");
  const allowed = `http://127.0.0.1:${backend.address().port}`;
  for (const cors of [{ origin: [allowed], credentials: true }, false]) {
    const server = await (await createServer({ ...config, base: "/demo/", server: { host: "127.0.0.1", port: 0, cors } })).listen();
    try {
      const url = new URL(loader, server.resolvedUrls.local[0]);
      for (const name of ["dotnet.js", "blazor.boot.json", "DaxInteract.Wasm.wasm"]) {
        const response = await fetch(new URL(name, url), { headers: { Origin: allowed } });
        assert.equal(response.status, 200);
        assert.equal(response.headers.get("access-control-allow-origin"), cors ? allowed : null);
        assert.equal(response.headers.get("access-control-allow-credentials"), cors ? "true" : null);
        assert.deepEqual(Buffer.from(await response.arrayBuffer()), readFileSync(join(framework, name)));
      }
      const denied = await fetch(url, { headers: { Origin: "https://other.example" } });
      assert.equal(denied.headers.get("access-control-allow-origin"), null);
      await denied.arrayBuffer();
      if (cors) {
        const browser = await chromium.launch({ channel: "chrome" });
        t.after(() => browser.close());
        const page = await browser.newPage();
        await page.goto(allowed);
        assertRewrite(await page.evaluate(async base => {
          const { rewrite } = await import(base + "rewrite.js");
          return rewrite();
        }, server.resolvedUrls.local[0]));
      }
    } finally {
      await server.close();
    }
  }
});

test("Vite replaces the fallback URL for a linked SDK with preserveSymlinks", async t => {
  const { root } = fixture(t);
  const installed = join(root, "node_modules/dax-interact");
  const linked = join(root, "linked-sdk");
  renameSync(installed, linked);
  symlinkSync(linked, installed, "junction");
  for (const appRoot of new Set([root, root.replace(/^[A-Z]:/, drive => drive.toLowerCase())])) {
    const { output } = await build({ root: appRoot, logLevel: "error", resolve: { preserveSymlinks: true }, build: { write: false } });
    const loader = output.find(file => file.fileName.endsWith("/dotnet.js"));
    assert.ok(output.some(file => file.type === "chunk" && file.code.includes(loader.fileName)), appRoot);
  }
});

test("Vite rejects a substituted loader or incomplete boot manifest before serving or emitting", async t => {
  const { framework, ...config } = fixture(t);
  const loader = join(framework, "dotnet.js");
  const original = readFileSync(loader);
  writeFileSync(loader, "export const dotnet = {};");
  await assert.rejects(build({ ...config, logLevel: "silent", build: { write: false } }), /Reinstall dax-interact.*dotnet\.js/s);
  writeFileSync(loader, original);
  const boot = join(framework, "blazor.boot.json");
  const manifest = JSON.parse(readFileSync(boot, "utf8"));
  assert.ok(manifest.resources.assembly["DaxInteract.Core.wasm"]);
  delete manifest.resources.assembly["DaxInteract.Core.wasm"];
  writeFileSync(boot, JSON.stringify(manifest));
  await assert.rejects(build({ ...config, logLevel: "silent", build: { write: false } }), /Reinstall dax-interact.*blazor\.boot\.json/s);
  await assert.rejects(createServer({ ...config, server: { middlewareMode: true, watch: null } }), /Reinstall dax-interact.*blazor\.boot\.json/s);
});

test("Vite follows the installed boot manifest, invalidates old URLs and rejects incomplete runtimes", async t => {
  const { framework, ...config } = fixture(t);
  const compile = () => build({ ...config, logLevel: "silent", build: { write: false } });
  const loaderPath = result => result.output.find(file => file.fileName.endsWith("/dotnet.js")).fileName;
  const first = loaderPath(await compile());
  const installed = join(framework, "../..");
  const published = join(installed, "obj/publish/wwwroot/_framework");
  cpSync(framework, published, { recursive: true });
  appendFileSync(join(published, "dotnet.js"), "\n// upgraded SDK");
  execFileSync(process.execPath, [join(sdk, "copy-runtime.mjs")], { cwd: installed });
  writeFileSync(join(framework, "obsolete.wasm"), "obsolete");
  const rebuilt = await compile();
  assert.notEqual(loaderPath(rebuilt), first);
  assert.ok(rebuilt.output.every(file => !file.fileName.endsWith("obsolete.wasm")));
  assert.ok(rebuilt.output.some(file => file.type === "chunk" && file.code.includes(loaderPath(rebuilt))));
  appendFileSync(join(framework, "DaxInteract.Wasm.wasm"), "stale");
  await assert.rejects(compile(), /does not match blazor\.boot\.json: DaxInteract\.Wasm\.wasm/);
  rmSync(join(framework, "DaxInteract.Wasm.wasm"));
  await assert.rejects(compile(), /Reinstall dax-interact.*DaxInteract\.Wasm\.wasm/s);
  rmSync(join(framework, "blazor.boot.json"));
  await assert.rejects(compile(), /Reinstall dax-interact.*blazor\.boot\.json/s);
});

test("lint-only builds emit no runtime and Node still uses adjacent assets", async t => {
  const { framework, ...config } = fixture(t);
  rmSync(join(framework, "dotnet.js"));
  const { output } = await build({ ...config, configFile: false, plugins: [daxPlugin([])], build: { write: false } });
  assert.ok(output.every(file => !file.fileName.includes("_framework") && !file.fileName.endsWith(".wasm")));
  assertRewrite(await rewrite());
});
