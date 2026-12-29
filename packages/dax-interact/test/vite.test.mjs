import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import fs, { cpSync, mkdirSync, mkdtempSync, readFileSync, realpathSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { fileURLToPath, pathToFileURL } from "node:url";
import { chromium } from "playwright-core";
import { build, createLogger, createServer, normalizePath, preview, searchForWorkspaceRoot } from "vite";
import { installPacked } from "./packed.mjs";
import { DaxClient } from "dax-interact";
import { daxPlugin } from "dax-interact/build";
import { WasmEngine } from "../dist/dax_interact_wasm.js";
import { queryDeclarations } from "../dist/vite.js";

test("literal stars share an SDK fallback per extension spelling without widening ordinary imports", t => {
  const root = mkdtempSync(join(tmpdir(), "dax-types-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, "node_modules"));
  symlinkSync(process.cwd(), join(root, "node_modules", "dax-interact"), "junction");
  // Windows cannot create these POSIX filenames, so feed the generator synthetic paths.
  const artifact = name => ({ input: { path: `/queries/${name}` }, query: { dax: 'EVALUATE ROW("N", 1)' } });
  const ordinary = artifact("plain.dax");
  assert.doesNotMatch(queryDeclarations([ordinary]), /"\*\.dax\?interact"/);
  writeFileSync(join(root, "queries.d.ts"), queryDeclarations([
    artifact("star*.dax"), artifact("Upper*.DAX"), artifact("mixed*.DaX"),
    ordinary, artifact("a*b.dax"), artifact("Plain.DAX"),
  ]));
  writeFileSync(join(root, "consumer.ts"), `
    import query, { type Parameters } from "./star*.dax?interact";
    import type { Parameters as Other } from "./a*b.dax?interact";
    import type { Parameters as Upper } from "./Upper*.DAX?interact";
    import type { Parameters as Mixed } from "./mixed*.DaX?interact";
    import type { Parameters as Plain } from "./plain.dax?interact";
    import type { Parameters as PlainUpper } from "./Plain.DAX?interact";
    const ready: import("dax-interact").InteractiveQuery = query;
    const input: Parameters = { Count: 7 };
    const other: Other = input;
    const upper: Upper = input;
    const mixed: Mixed = input;
    // @ts-expect-error the ordinary parameterless import stays specific
    const wrong: Plain = { Count: 7 };
    // @ts-expect-error the uppercase fallback also follows specific declarations
    const wrongUpper: PlainUpper = { Count: 7 };
  `);
  execFileSync(process.execPath, [fileURLToPath(import.meta.resolve("typescript/bin/tsc")),
    "--strict", "--noEmit", "--module", "nodenext", "consumer.ts", "queries.d.ts"], { cwd: root, stdio: "inherit" });
});

test("adding sibling and nested queries refreshes declarations and imports without another edit",
  t => checkAdditions(t, "queries/**/*.dax"));
test("terminal ** discovers new sibling and nested queries", t => checkAdditions(t, "queries/**"));

async function checkAdditions(t, pattern) {
  const project = mkdtempSync(join(tmpdir(), "dax-watch-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const root = join(project, "app"), queries = join(project, "queries");
  mkdirSync(root);
  mkdirSync(queries);
  writeFileSync(join(project, "dax-interact.config.json"), JSON.stringify({ include: [pattern] }));
  writeFileSync(join(queries, "seed.dax"), 'EVALUATE ROW("N", 1)');
  const dev = await (await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, fs: { allow: [project] } } })).listen();
  try {
    const types = () => readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
    assert.match(types(), /seed\.dax\?interact/);
    async function add(dir, name) {
      const file = join(dir, `${name}.dax`), dax = `EVALUATE ROW("${name}", 2)`;
      writeFileSync(file, dax);
      const deadline = Date.now() + 5000;
      while (!types().includes(`${name}.dax?interact`) && Date.now() < deadline) await delay(25);
      assert.ok(types().includes(`${name}.dax?interact`), `missing declaration for ${name}`);
      const result = await dev.transformRequest(`/@fs/${file.replaceAll("\\", "/")}?interact`);
      const mod = await import(`data:text/javascript;base64,${Buffer.from(result.code).toString("base64")}`);
      assert.equal(mod.default.dax, dax);
    }
    await add(queries, "sibling");
    const nested = join(queries, "nested");
    mkdirSync(nested);
    await add(nested, "child");
  } finally {
    await dev.close();
  }
}

test("an empty external include recovers on the first query", { timeout: 10000 },
  t => checkFirstQuery(t, "queries/*.dax"));
test("an exact external include recovers when the missing file appears", { timeout: 10000 },
  t => checkFirstQuery(t, "queries/first.dax"));

async function checkFirstQuery(t, pattern) {
  const project = mkdtempSync(join(tmpdir(), "dax-first-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const root = join(project, "app"), queries = join(project, "queries");
  mkdirSync(root);
  mkdirSync(queries);
  const config = join(project, "dax-interact.config.json");
  writeFileSync(config, JSON.stringify({ include: [pattern] }));
  const dev = await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, fs: { allow: [project] } } });
  try {
    const reloaded = Promise.withResolvers();
    t.signal.addEventListener("abort", () => reloaded.reject(t.signal.reason), { once: true });
    const original = dev.ws.send.bind(dev.ws);
    const send = t.mock.method(dev.ws, "send", (...args) => {
      if (args[0]?.type === "full-reload") reloaded.resolve();
      return original(...args);
    });
    await dev.listen();
    const error = send.mock.calls.find(call => call.arguments[0]?.type === "error");
    assert.equal(error?.arguments[0].err.message, `${config}: No .dax files matched '${pattern}'.`);
    const file = join(queries, "first.dax"), dax = 'EVALUATE ROW("First", 1)';
    writeFileSync(file, dax);
    await reloaded.promise;
    const result = await dev.transformRequest(`/@fs/${file.replaceAll("\\", "/")}?interact`);
    const mod = await import(`data:text/javascript;base64,${Buffer.from(result.code).toString("base64")}`);
    assert.equal(mod.default.dax, dax);
    assert.match(readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8"), /first\.dax\?interact/);
  } finally {
    await dev.close();
  }
}

test("manual reloads pick up DAX and config edits with HMR disabled", { timeout: 10000 }, async t => {
  const root = mkdtempSync(join(tmpdir(), "dax-no-hmr-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const file = join(root, "count.dax"), config = join(root, "dax-interact.config.json");
  const settings = value => JSON.stringify({ queries: {
    "count.dax": { parameters: { Count: { kind: "scalar", default: value } } },
  } });
  writeFileSync(file, 'EVALUATE ROW("Old", @Count)');
  writeFileSync(config, settings(7));
  writeFileSync(join(root, "model.json"), JSON.stringify({ tables: [], columns: [], measures: [], relationships: [] }));
  const edits = new Map();
  const observer = { name: "observe-edits", enforce: "post", watchChange: {
    sequential: true, handler(id) { edits.get(id)?.resolve(); },
  } };
  const dev = await (await createServer({ root, logLevel: "silent",
    plugins: [daxPlugin({ schema: "model.json" }), observer], server: { port: 0, hmr: false } })).listen();
  try {
    const send = t.mock.method(dev.ws, "send");
    async function reload() {
      const result = await dev.transformRequest("/count.dax?interact");
      return (await import(`data:text/javascript;base64,${Buffer.from(result.code).toString("base64")}`)).default;
    }
    async function edit(path, text) {
      const done = Promise.withResolvers();
      edits.set(normalizePath(path), done);
      writeFileSync(path, text);
      await done.promise;
    }
    assert.equal((await reload()).defaultDax, 'EVALUATE ROW("Old", 7)');
    await edit(file, 'EVALUATE ROW("New", @Count)');
    const updated = await reload();
    assert.equal(updated.dax, 'EVALUATE ROW("New", @Count)');
    assert.equal(updated.defaultDax, 'EVALUATE ROW("New", 7)');
    await edit(config, settings(9));
    assert.equal((await reload()).defaultDax, 'EVALUATE ROW("New", 9)');
    assert.equal(dev.config.server.hmr, false);
    assert.ok(!send.mock.calls.some(call => call.arguments[0]?.type === "full-reload"));
  } finally {
    await dev.close();
  }
});

for (const hmr of [true, false]) {
  test(`selected dependency queries and model snapshots refresh on edit (hmr: ${hmr})`,
    { timeout: 15000 }, t => checkDependencyEdits(t, hmr));
}

async function checkDependencyEdits(t, hmr) {
  const folder = "node_modules/sample", query = `${folder}/data.dax`;
  const { root } = buildProject(t, JSON.stringify({ include: [query], schema: `${folder}/model.json`,
    queries: { [query]: { parameters: { Id: { kind: "scalar", column: { table: "T", column: "Id" }, default: 1 } } } },
  }), "");
  mkdirSync(join(root, folder), { recursive: true });
  const file = join(root, query), schema = join(root, folder, "model.json");
  const model = dataType => JSON.stringify({ tables: [{ name: "T" }], measures: [], relationships: [],
    columns: [{ table: "T", name: "Id", dataType }] });
  writeFileSync(file, 'EVALUATE ROW("Old", @Id)');
  writeFileSync(schema, model("integer"));
  const dev = await (await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, hmr } })).listen();
  try {
    const send = t.mock.method(dev.ws, "send");
    const load = async () => (await dev.transformRequest(`/${query}?interact`)).code;
    const types = () => readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
    assert.match(await load(), /Old/);
    assert.doesNotMatch(types(), /"Id"\?: .*string/);
    writeFileSync(file, 'EVALUATE ROW("New", @Id)');
    const deadline = Date.now() + 5000;
    while (!(await load()).includes("New") && Date.now() < deadline) await delay(25);
    assert.match(await load(), /New/);
    writeFileSync(schema, model("string"));
    const modelDeadline = Date.now() + 5000;
    while (!types().includes('"Id"?: string') && Date.now() < modelDeadline) await delay(25);
    assert.match(types(), /"Id"\?: string/);
    assert.equal(send.mock.calls.some(call => call.arguments[0]?.type === "full-reload"), hmr);
  } finally {
    await dev.close();
  }
}

for (const hmr of [true, false]) {
  test(`a deleted dependency ${hmr ? "model" : "query"} invalidates imports and recovers (hmr: ${hmr})`,
    { timeout: 15000 }, t => checkDependencyRecovery(t, hmr));
}

async function checkDependencyRecovery(t, hmr) {
  const query = "node_modules/sample/data.dax", schema = "node_modules/sample/model.json";
  const { root } = buildProject(t, JSON.stringify({ include: [query], schema }), "");
  mkdirSync(dirname(join(root, query)), { recursive: true });
  const model = JSON.stringify({ tables: [], columns: [], measures: [], relationships: [] });
  writeFileSync(join(root, query), 'EVALUATE ROW("Old", 1)');
  writeFileSync(join(root, schema), model);
  const dev = await (await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, hmr } })).listen();
  try {
    const load = async () => (await dev.transformRequest(`/${query}?interact`)).code;
    assert.match(await load(), /Old/);
    const file = join(root, hmr ? schema : query);
    rmSync(file);
    const missing = hmr ? /File not found: .*model\.json/ : /No \.dax files matched/;
    const unavailable = Date.now() + 5000;
    while (Date.now() < unavailable) {
      try { await load(); }
      catch (error) {
        if (missing.test(error.message)) break;
        throw error;
      }
      await delay(25);
    }
    await assert.rejects(load(), missing);
    writeFileSync(file, hmr ? model : 'EVALUATE ROW("Restored", 2)');
    const restored = Date.now() + 5000;
    while (Date.now() < restored) {
      try { await load(); break; }
      catch (error) {
        if (!missing.test(error.message)) throw error;
      }
      await delay(25);
    }
    assert.match(await load(), hmr ? /Old/ : /Restored/);
  } finally {
    await dev.close();
  }
}

test("an explicitly included uppercase literal-star query loads and gets a declaration on POSIX",
  { skip: process.platform === "win32" }, async t => {
    const { root, load } = buildProject(t, JSON.stringify({ include: ["*.DAX"] }),
      'export { default as upper } from "./Upper*.DAX?interact";');
    const dax = 'EVALUATE ROW("Upper", 1)';
    writeFileSync(join(root, "Upper*.DAX"), dax);
    writeFileSync(join(root, "other.dax"), "invalid");
    assert.equal((await load()).upper.dax, dax);
    assert.match(readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8"), /"\*\.DAX\?interact"/);
  });

// Change a directory immediately after reading one input, before the selection is cached.
async function retargetDuringRead(t, file, link, destination, compile) {
  const read = fs.readFileSync, target = realpathSync.native(file);
  let retargeted = false;
  const hook = t.mock.method(fs, "readFileSync", (path, ...args) => {
    const contents = read(path, ...args);
    if (!retargeted && (path === file || path === target)) {
      fs.unlinkSync(link);
      symlinkSync(destination, link, "junction");
      retargeted = true;
    }
    return contents;
  });
  syncBuiltinESMExports();
  try {
    await compile();
  } finally {
    hook.mock.restore();
    syncBuiltinESMExports();
  }
  assert.equal(retargeted, true);
}

test("retargeted selected ancestors refresh membership even when all existing files resolve identically", async t => {
  const { root } = buildProject(t, JSON.stringify({ include: ["selected/**/*.dax"] }), "");
  const selected = join(root, "selected"), shared = join(root, "shared");
  const first = join(root, "first"), second = join(root, "second");
  mkdirSync(shared);
  for (const dir of [first, second]) {
    mkdirSync(dir);
    symlinkSync(shared, join(dir, "nested"), "junction");
  }
  symlinkSync(first, selected, "junction");
  const file = join(selected, "nested", "count.dax");
  writeFileSync(file, 'EVALUATE ROW("Count", 1)');
  writeFileSync(join(second, "new.dax"), 'EVALUATE ROW("New", 1)');
  const extra = join(second, "extra"), empty = join(root, "empty"), populated = join(root, "populated");
  mkdirSync(empty);
  mkdirSync(populated);
  symlinkSync(empty, extra, "junction");
  writeFileSync(join(populated, "added.dax"), 'EVALUATE ROW("Added", 1)');
  const dev = await createServer({ root, logLevel: "silent", server: { watch: null } });
  t.after(() => dev.close());
  const plugin = daxPlugin();
  plugin.configResolved({ root });
  plugin.configureServer(dev);
  await plugin.buildStart.call({ addWatchFile() {}, warn() {} });
  fs.unlinkSync(selected);
  symlinkSync(second, selected, "junction");
  const update = () => plugin.hotUpdate.call({ environment: dev.environments.client },
    { server: dev, file, type: "update", read: async () => readFileSync(file, "utf8") });
  const types = () => readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
  await retargetDuringRead(t, join(second, "new.dax"), extra, populated, update);
  assert.match(types(), /new\.dax\?interact/);
  assert.doesNotMatch(types(), /added\.dax\?interact/);
  await update();
  assert.match(types(), /added\.dax\?interact/);
});

test("retargeting the project root during compilation refreshes membership on the next edit", async t => {
  await t.test("after reading config", t => retargetProjectRoot(t, "dax-interact.config.json"));
  await t.test("after reading a shared query", t => retargetProjectRoot(t, join("nested", "count.dax")));
});

async function retargetProjectRoot(t, input) {
  const parent = mkdtempSync(join(tmpdir(), "dax-root-"));
  t.after(() => rmSync(parent, { recursive: true, force: true }));
  const root = join(parent, "project"), shared = join(parent, "shared");
  const first = join(parent, "first"), second = join(parent, "second");
  mkdirSync(shared);
  for (const dir of [first, second]) {
    mkdirSync(dir);
    const include = dir === first ? ["nested/*.dax"] : ["**/*.dax"];
    writeFileSync(join(dir, "dax-interact.config.json"), JSON.stringify({ include }));
    symlinkSync(shared, join(dir, "nested"), "junction");
  }
  symlinkSync(first, root, "junction");
  const file = join(root, "nested", "count.dax");
  writeFileSync(file, 'EVALUATE ROW("Count", 1)');
  writeFileSync(join(second, "new.dax"), 'EVALUATE ROW("New", 1)');
  const dev = await createServer({ root, resolve: { preserveSymlinks: true }, logLevel: "silent",
    server: { watch: null, fs: { allow: [parent] } } });
  t.after(() => dev.close());
  const plugin = daxPlugin();
  plugin.configResolved(dev.config);
  plugin.configureServer(dev);
  await retargetDuringRead(t, join(root, input), root, second,
    () => plugin.buildStart.call({ addWatchFile() {}, warn() {} }));
  const types = () => readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
  assert.doesNotMatch(types(), /new\.dax\?interact/);
  await plugin.hotUpdate.call({ environment: dev.environments.client },
    { server: dev, file, type: "update", read: async () => readFileSync(file, "utf8") });
  assert.match(types(), /new\.dax\?interact/);
}

test("query edits reuse selection and parse a shared model once, but retargeting refreshes membership", async t => {
  const { root } = buildProject(t, JSON.stringify({ include: ["selected/*.dax"], schema: "model.json" }), "");
  const selected = join(root, "selected"), first = join(root, "first"), second = join(root, "second");
  mkdirSync(first);
  mkdirSync(second);
  symlinkSync(first, selected, "junction");
  const model = JSON.stringify({ tables: [{ name: "T" }], columns: [], measures: [], relationships: [] });
  writeFileSync(join(root, "model.json"), model);
  for (const dir of [first, second]) {
    writeFileSync(join(dir, "count.dax"), 'EVALUATE ROW("Count", 1)');
    writeFileSync(join(dir, dir === first ? "old.dax" : "new.dax"), 'EVALUATE ROW("N", 2)');
  }
  const dev = await createServer({ root, logLevel: "silent", server: { watch: null } });
  t.after(() => dev.close());
  const plugin = daxPlugin();
  plugin.configResolved({ root });
  plugin.configureServer(dev);
  await plugin.buildStart.call({ addWatchFile() {}, warn() {} });
  const file = join(selected, "count.dax");
  const update = () => plugin.hotUpdate.call({ environment: dev.environments.client },
    { server: dev, file, type: "update", read: async () => readFileSync(file, "utf8") });
  writeFileSync(file, 'EVALUATE ROW("Count", 3)');
  const list = t.mock.method(fs, "readdirSync"), parse = t.mock.method(JSON, "parse");
  syncBuiltinESMExports();
  try {
    await update();
    assert.equal(list.mock.calls.filter(call => call.arguments[0] === root).length, 0);
    assert.equal(parse.mock.calls.filter(call => call.arguments[0] === model).length, 1);
  } finally {
    list.mock.restore();
    parse.mock.restore();
    syncBuiltinESMExports();
  }
  assert.match(await plugin.load.call({ environment: dev.environments.client }, file + "?interact"), /Count.*3/);
  fs.unlinkSync(selected);
  symlinkSync(second, selected, "junction");
  await update();
  const types = readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
  assert.match(types, /new\.dax\?interact/);
  assert.doesNotMatch(types, /old\.dax\?interact/);
});

test("a single HMR-off change event covers a truncate-then-write save", async t => {
  const root = mkdtempSync(join(tmpdir(), "dax-coalesced-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const config = join(root, "dax-interact.config.json");
  writeFileSync(join(root, "count.dax"), 'EVALUATE ROW("N", @Count)');
  const settings = value => JSON.stringify({ queries: {
    "count.dax": { parameters: { Count: { kind: "scalar", default: value } } },
  } });
  writeFileSync(config, settings(7));
  const dev = await (await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, hmr: false, watch: null } })).listen();
  try {
    await dev.transformRequest("/count.dax?interact");
    // Deliver just the truncate event, as when the watcher coalesces the second write.
    writeFileSync(config, "");
    const changed = dev.environments.client.pluginContainer.watchChange(normalizePath(config), { event: "update" });
    await delay(20);
    writeFileSync(config, settings(9));
    await changed;
    const result = await dev.transformRequest("/count.dax?interact");
    const mod = await import(`data:text/javascript;base64,${Buffer.from(result.code).toString("base64")}`);
    assert.equal(mod.default.parameters.Count.default, 9);
    writeFileSync(config, "");
    await dev.environments.client.pluginContainer.watchChange(normalizePath(config), { event: "update" });
    await assert.rejects(dev.transformRequest("/count.dax?interact"), /EOF while parsing a value/);
  } finally {
    await dev.close();
  }
});

test("flat external includes ignore nested queries and don't reload for excluded additions", { timeout: 10000 }, async t => {
  const project = mkdtempSync(join(tmpdir(), "dax-flat-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const root = join(project, "app"), queries = join(project, "queries");
  mkdirSync(root);
  mkdirSync(queries);
  writeFileSync(join(project, "dax-interact.config.json"), JSON.stringify({
    include: ["queries/*.dax"], exclude: ["queries/ignored.dax"],
  }));
  const dax = 'EVALUATE ROW("N", 1)';
  writeFileSync(join(queries, "seed.dax"), dax);
  const ignored = Promise.withResolvers(), selected = Promise.withResolvers();
  const observer = { name: "observe-additions", enforce: "post", hotUpdate({ file }) {
    if (this.environment.name !== "client") return;
    if (file.endsWith("/ignored.dax")) ignored.resolve();
    if (file.endsWith("/selected.dax")) selected.resolve();
  } };
  const dev = await (await createServer({ root, logLevel: "silent", plugins: [daxPlugin(), observer],
    server: { port: 0, fs: { allow: [project] } } })).listen();
  try {
    const send = t.mock.method(dev.ws, "send");
    const reloads = () => send.mock.calls.filter(call => call.arguments[0]?.type === "full-reload").length;
    const additions = [];
    dev.watcher.on("add", file => { if (file.endsWith(".dax")) additions.push(file); });
    mkdirSync(join(queries, "nested"));
    writeFileSync(join(queries, "nested", "child.dax"), dax);
    writeFileSync(join(queries, "ignored.dax"), dax);
    await ignored.promise;
    assert.equal(reloads(), 0);
    writeFileSync(join(queries, "selected.dax"), dax);
    await selected.promise;
    assert.equal(reloads(), 1);
    assert.ok(!additions.some(file => file.endsWith("child.dax")));
    const types = readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
    assert.match(types, /selected\.dax\?interact/);
    assert.doesNotMatch(types, /(?:ignored|child)\.dax\?interact/);
  } finally {
    await dev.close();
  }
});

function buildProject(t, config, entry) {
  const root = mkdtempSync(join(tmpdir(), "dax-project-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  writeFileSync(join(root, "dax-interact.config.json"), config);
  writeFileSync(join(root, "entry.js"), entry);
  return { root, async load(alias) {
    await build({ root, logLevel: "silent", plugins: [daxPlugin()], resolve: { alias },
      build: { lib: { entry: join(root, "entry.js"), formats: ["es"], fileName: () => "entry.mjs" } } });
    return import(pathToFileURL(join(root, "dist", "entry.mjs")));
  } };
}

test("unused parameter types follow Core binding identities, not DAXR2022 wording", async t => {
  const { root } = buildProject(t, JSON.stringify({ queries: { "count.dax": { parameters: {
    Count: { kind: "scalar" }, Extra: { kind: "scalar" }, Other: { kind: "scalar" },
  } } } }), "");
  writeFileSync(join(root, "count.dax"), 'EVALUATE ROW("N", @count)');
  const generate = async () => {
    const plugin = daxPlugin(), warnings = [];
    plugin.configResolved({ root });
    await plugin.buildStart.call({ addWatchFile() {}, warn(message) { warnings.push(message); } });
    return { warnings: warnings.join("\n"), types: readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8") };
  };
  const original = await generate();
  assert.match(original.warnings, /DAXR2022_UNUSED_PARAMETER: Unused binding @Extra\./);
  assert.match(original.types, /"Count": NonNullable/);
  assert.match(original.types, /"Extra"\?: never/);
  assert.match(original.types, /"Other"\?: never/);
  const prepare = WasmEngine.prototype.prepareQuery;
  t.mock.method(WasmEngine.prototype, "prepareQuery", function (...args) {
    const plan = JSON.parse(prepare.apply(this, args));
    for (const d of plan.analysis.diagnostics)
      if (d.code === "DAXR2022_UNUSED_PARAMETER") d.message = "Parameter not referenced.";
    return JSON.stringify(plan);
  });
  const changed = await generate();
  assert.match(changed.warnings, /DAXR2022_UNUSED_PARAMETER: Parameter not referenced\./);
  assert.equal(changed.types, original.types);
});

test("interactive imports reject lossy defaults but accept equivalent decimal notation", async t => {
  for (const token of ["1e400", "1e-400", "0.12345678901234567891", "9007199254740993", "1.20e+1", "0e-400"]) {
    const { root, load } = buildProject(t,
      `{"queries":{"count.dax":{"parameters":{"Count":{"kind":"scalar","default":${token}}}}}}`,
      'export { default } from "./count.dax?interact";');
    writeFileSync(join(root, "count.dax"), 'EVALUATE ROW("N", @Count)');
    if (token === "1.20e+1" || token === "0e-400") {
      assert.equal((await load()).default.parameters.Count.default, Number(token));
    } else await assert.rejects(load(), /count\.dax.*unsafe JavaScript/);
  }
});

test("Vite locates the first character while diagnostics keep one-based columns", async t => {
  const { root } = buildProject(t, "{}", "");
  const dax = 'EVALUATE ROW("N", [Missing])';
  const file = join(root, "query.dax");
  writeFileSync(file, dax);
  writeFileSync(join(root, "model.json"), JSON.stringify({ tables: [{ name: "T" }],
    columns: [{ table: "T", name: "Id" }], measures: [], relationships: [] }));
  const plugin = daxPlugin({ schema: "model.json", strict: true });
  plugin.configResolved({ root });
  await assert.rejects(plugin.buildStart.call({ addWatchFile() {} }), error => {
    assert.match(error.message, /query\.dax:1:19 error DAXR1002_UNKNOWN_REFERENCE/);
    assert.deepEqual(error.loc, { file, line: 1, column: dax.indexOf("[") });
    return true;
  });
});

test("dev diagnostic objects follow selected and real path policy; allowed errors keep their location", async t => {
  const { root } = buildProject(t, JSON.stringify({ include: ["selected/*.dax"] }), "");
  const selected = join(root, "selected"), target = join(root, "target");
  mkdirSync(target);
  symlinkSync(target, selected, "junction");
  const file = join(selected, "query.dax");
  writeFileSync(file, 'EVALUATE ROW("N", @Missing)');
  const context = { addWatchFile() {}, warn() {} };
  for (const deny of [["**/selected/*.dax"], ["**/target/*.dax"], []]) {
    const dev = await createServer({ root, logLevel: "silent", server: { watch: null, fs: { allow: [root], deny } } });
    try {
      const plugin = daxPlugin();
      plugin.configResolved({ root });
      plugin.configureServer(dev);
      const send = t.mock.method(dev.ws, "send", () => {});
      await plugin.buildStart.call(context);
      const startup = send.mock.calls[0].arguments[0].err;
      const check = error => {
        if (deny.length) {
          assert.match(error.message, /server\.fs.*CLI/);
          assert.doesNotMatch(error.stack, /@Missing|query\.dax/);
          assert.equal(error.id, undefined);
          assert.equal(error.loc, undefined);
        } else {
          assert.match(error.message, /DAXR2020_UNBOUND_REQUIRED_PARAMETER.*@Missing.*Add a matching/);
          assert.equal(error.id, file);
          assert.equal(error.loc.file, file);
        }
        return true;
      };
      check(startup);
      await assert.rejects(plugin.load("other.dax?interact"), check);
      const update = () => plugin.hotUpdate.call({ environment: { name: "client" } },
        { server: dev, file, type: "update", read: async () => readFileSync(file, "utf8") });
      await assert.rejects(update(), check);
      writeFileSync(file, 'EVALUATE ROW("N", 1)');
      await update();
      assert.equal(send.mock.calls.at(-1).arguments[0].type, "full-reload");
      writeFileSync(file, 'EVALUATE ROW("N", @Missing)');
    } finally {
      await dev.close();
    }
  }
});

test("dev declarations omit denied selected paths and real targets without changing build settings", async t => {
  const project = mkdtempSync(join(tmpdir(), "dax-declarations-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const root = join(project, "app"), sibling = join(project, "sibling");
  mkdirSync(root);
  mkdirSync(sibling);
  symlinkSync(sibling, join(root, "outside"), "junction");
  const queries = {};
  for (const [file, value] of [["app/ok.dax", "LOCAL_VALUE"], ["app/blocked.dax", "DENIED_NAME"],
    ["sibling/hidden.dax", "DENIED_PATH"], ["app/outside/link.dax", "DENIED_TARGET"]]) {
    writeFileSync(join(project, file), 'EVALUATE ROW("N", @P)');
    queries[file] = { parameters: { P: { kind: "scalar", default: value } } };
  }
  const config = join(project, "dax-interact.config.json");
  const settings = JSON.stringify({ include: Object.keys(queries), queries });
  writeFileSync(config, settings);
  const types = () => readFileSync(join(root, "dax-interact.generated.d.ts"), "utf8");
  const plugin = daxPlugin();
  plugin.configResolved({ root });
  await plugin.buildStart.call({ addWatchFile() {}, warn() {} });
  for (const query of Object.values(queries)) assert.ok(types().includes(query.parameters.P.default));
  const start = async () => (await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, fs: { allow: [root], deny: ["**/blocked.dax"] } } })).listen();
  writeFileSync(config, '{"unknownKey":true}');
  const invalid = await start();
  try {
    assert.doesNotMatch(types(), /DENIED_/);
  } finally {
    await invalid.close();
  }
  writeFileSync(config, settings);
  const dev = await start();
  try {
    assert.match(types(), /LOCAL_VALUE/);
    assert.doesNotMatch(types(), /DENIED_/);
  } finally {
    await dev.close();
  }
  writeFileSync(join(sibling, "ok.dax"), 'EVALUATE ROW("N", @P)');
  queries["sibling/ok.dax"] = queries["sibling/hidden.dax"];
  writeFileSync(config, JSON.stringify({ include: Object.keys(queries), queries }));
  const duplicate = await start();
  try {
    assert.match(types(), /declare module "\*\/ok\.dax\?interact" \{\s+type Settings = \{\};/);
    assert.doesNotMatch(types(), /LOCAL_VALUE|DENIED_/);
  } finally {
    await duplicate.close();
  }
});

test("SSR and browser imports of sibling queries share Vite's development file policy", async t => {
  const project = mkdtempSync(join(tmpdir(), "dax-sibling-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const root = join(project, "app"), queries = join(project, "queries");
  mkdirSync(root);
  mkdirSync(queries);
  writeFileSync(join(root, "package.json"), JSON.stringify({ workspaces: ["packages/*"] }));
  writeFileSync(join(project, "dax-interact.config.json"), JSON.stringify({ include: ["queries/*.dax"] }));
  const dax = 'EVALUATE ROW("N", 1)';
  writeFileSync(join(queries, "count.dax"), dax);
  writeFileSync(join(root, "index.html"), "<!doctype html>");
  writeFileSync(join(root, "entry.js"), 'export { default } from "../queries/count.dax?interact";');
  const browser = await chromium.launch({ channel: "chrome" });
  t.after(() => browser.close());
  const allow = [searchForWorkspaceRoot(root), queries];
  for (const fs of [undefined, { allow }, { allow, deny: ["**/count.dax"] }]) {
    const logger = createLogger("silent"), errors = [];
    logger.error = message => errors.push(message);
    const dev = await (await createServer({ root, customLogger: logger, plugins: [daxPlugin()],
      server: { port: 0, fs } })).listen();
    try {
      // Vite can mark files as safe when resolving an import from app code.
      // Check the default restriction on direct requests before resolving that entry.
      const url = `/@fs/${normalizePath(join(queries, "count.dax"))}`;
      const ssr = () => dev.ssrLoadModule(fs ? "/entry.js" : `${url}?interact`);
      const page = await browser.newPage();
      await page.goto(dev.resolvedUrls.local[0]);
      const client = () => page.evaluate(async id => (await import(id)).default, fs ? "/entry.js" : `${url}?import&interact`);
      if (fs && !fs.deny) {
        assert.equal((await ssr()).default.dax, dax);
        assert.equal((await client()).dax, dax);
      } else {
        await assert.rejects(ssr(), /server\.fs/);
        errors.length = 0;
        await assert.rejects(client());
        assert.match(errors.join("\n"), /server\.fs/);
      }
      await page.close();
    } finally {
      await dev.close();
    }
  }
});

test("dev imports respect Vite's file policy for both selected paths and real targets", async t => {
  const project = mkdtempSync(join(tmpdir(), "dax-policy-"));
  t.after(() => rmSync(project, { recursive: true, force: true }));
  const root = join(project, "app"), local = join(root, "local"), sibling = join(project, "sibling");
  mkdirSync(local, { recursive: true });
  mkdirSync(sibling);
  const dax = 'EVALUATE ROW("N", 1)';
  for (const file of ["app/local/ok.dax", "app/local/blocked.dax", "sibling/other.dax"])
    writeFileSync(join(project, file), dax);
  symlinkSync(sibling, join(root, "external"), "junction");
  symlinkSync(local, join(root, "internal"), "junction");
  symlinkSync(local, join(project, "alias"), "junction");
  writeFileSync(join(project, "dax-interact.config.json"), JSON.stringify({ include: ["**/*.dax"] }));
  const dev = await (await createServer({ root, logLevel: "silent", plugins: [daxPlugin()],
    server: { port: 0, fs: { allow: [root], deny: ["**/blocked.dax"] } } })).listen();
  try {
    const load = file => dev.environments.client.pluginContainer.load(normalizePath(join(project, file)) + "?interact");
    assert.match(await load("app/local/ok.dax"), /EVALUATE ROW/);
    assert.match(await load("app/internal/ok.dax"), /EVALUATE ROW/);
    for (const file of ["sibling/other.dax", "app/local/blocked.dax", "app/external/other.dax", "alias/ok.dax"])
      await assert.rejects(load(file), /server\.fs/, file);
    if (process.platform === "win32") {
      // Simulate a mapped drive's native UNC spelling without accessing a network share.
      const native = realpathSync.native;
      const mapped = t.mock.method(realpathSync, "native", (file, ...args) =>
        file === join(local, "ok.dax") ? "\\\\synthetic\\share\\local\\ok.dax" : native(file, ...args));
      try {
        assert.match(await load("app/local/ok.dax"), /EVALUATE ROW/);
      } finally {
        mapped.mock.restore();
      }
    }
  } finally {
    await dev.close();
  }
});

test("selected aliases of an excluded query retain distinct configurations", async t => {
  const settings = value => ({ parameters: { Count: { kind: "scalar", default: value } } });
  const { root, load } = buildProject(t, JSON.stringify({
    include: ["first/*.dax", "second/*.dax"],
    queries: { "first/count.dax": settings(7), "second/count.dax": settings(9) },
  }), `export { default as first } from "./first/count.dax?interact";
       export { default as second } from "./second/count.dax?interact";`);
  const target = join(root, "target");
  mkdirSync(target);
  writeFileSync(join(target, "count.dax"), 'EVALUATE ROW("N", @Count)');
  for (const name of ["first", "second"]) symlinkSync(target, join(root, name), "junction");
  const { first, second } = await load();
  assert.equal(first.parameters.Count.default, 7);
  assert.equal(second.parameters.Count.default, 9);
});

for (const selected of [true, false]) {
  test(`Vite alias keeps the symlink settings with a ${selected ? "selected" : "non-selected"} target`, async t => {
    const settings = value => ({ parameters: { Count: { kind: "scalar", default: value } } });
    const { root, load } = buildProject(t, JSON.stringify({
      include: selected ? ["first/*.dax", "target/*.dax"] : ["first/*.dax"],
      queries: { "first/count.dax": settings(7), ...(selected ? { "target/count.dax": settings(9) } : {}) },
    }), `export { default as alias } from "@q/count.dax?interact";
         export { default as relative } from "./first/count.dax?interact";
         export { default as rooted } from "/first/count.dax?interact";
         export { default as raw } from "@q/count.dax?raw";
         ${selected ? 'export { default as target } from "./target/count.dax?interact";' : ""}`);
    const target = join(root, "target"), link = join(root, "first");
    const dax = 'EVALUATE ROW("N", @Count)';
    mkdirSync(target);
    writeFileSync(join(target, "count.dax"), dax);
    symlinkSync(target, link, "junction");
    const result = await load({ "@q": link });
    assert.equal(result.alias.parameters.Count.default, 7);
    assert.deepEqual(result.relative, result.alias);
    assert.deepEqual(result.rooted, result.alias);
    assert.equal(result.raw, dax);
    if (selected) assert.equal(result.target.parameters.Count.default, 9);
  });
}

function fixture(t) {
  const root = mkdtempSync(join(tmpdir(), "dax-vite-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  cpSync(new URL("./vite/", import.meta.url), root, { recursive: true });
  installPacked(root);
  const result = execFileSync(process.execPath, ["--input-type=module", "-e",
    `import "dax-interact/target"; import { rewrite } from "./rewrite.js"; console.log(JSON.stringify(await rewrite()))`], { cwd: root });
  assertRewrite(JSON.parse(result));
  return root;
}

function assertRewrite(result) {
  assert.equal(result.dax, 'EVALUATE ROW("Count", 7)', JSON.stringify(result));
  assert.deepEqual(result.appliedStrategy.boundParameters, ["Count"]);
}

test("configured Vite imports follow CLI settings, live diagnostics and safe defaults", { timeout: 120000 }, async t => {
  const project = fixture(t);
  symlinkSync(dirname(fileURLToPath(import.meta.resolve("vite/package.json"))), join(project, "node_modules", "vite"), "junction");
  const { daxPlugin } = await import(pathToFileURL(join(project, "node_modules", "dax-interact", "dist", "build.js")));
  const root = join(project, "app");
  mkdirSync(root);
  const file = join(root, "count.dax"), config = join(project, "dax-interact.config.json");
  const schema = join(project, "model.json");
  const model = { tables: [{ name: "T" }], columns: [{ table: "T", name: "Id", dataType: "int64" },
    { table: "T", name: "Day", dataType: "date" }, { table: "T", name: "Mixed" }],
    measures: [{ table: "T", name: "Sales" }], relationships: [] };
  const dax = 'EVALUATE ROW("N", @Count)';
  const settings = value => ({ parameters: { Count: { kind: "scalar", column: { table: "T", column: "Id", dataType: "string" }, default: value } } });
  const bindings = { sales: { groupingKeys: [], highlightOutputs: [{ name: "N" }] } };
  const projectConfig = value => JSON.stringify({
    strict: true, include: ["app/*.dax"], models: { sales: { schema: "model.json" } },
    queries: {
      "app/*.dax": { model: "sales" },
      "app/count.dax": settings(value),
      "app/required.dax": { parameters: { Count: { kind: "scalar", onEmpty: "error" } } },
      "app/root.dax": { strict: false, parameters: { Ids: { kind: "filterValues", column: { table: "T", column: "Id" } } } },
      "app/preset.dax": { strict: false, parameters: { Ids: { kind: "filterValues", column: { table: "T", column: "Id" }, default: [1] } } },
      "app/slots.dax": { strict: false, parameters: {
        Slot: { kind: "filterSlot", column: { table: "T", column: "Id" }, onEmpty: "error" },
        Other: { kind: "filterTable", onEmpty: "error" },
        Preset: { kind: "filterSlot", column: { table: "T", column: "Id" }, default: [1] },
        Configured: { kind: "filterTable", default: { kind: "range", column: { table: "T", column: "Id" }, lower: 0 } },
        Empty: { kind: "filterTable", default: { kind: "set", column: { table: "T", column: "Id" }, values: [] } },
      } },
      "app/dates.dax": { strict: false, parameters: {
        Day: { kind: "scalar", column: { table: "T", column: "Day" }, onEmpty: "error" },
        Time: { kind: "scalar", column: { table: "T", column: "Mixed", dataType: "datetime" } },
      } },
      "app/pairs.dax": { strict: false, parameters: {
        Pair: { kind: "filterTable", onEmpty: "error", columns: [{ table: "T", column: "Day" }, { table: "T", column: "Id" }] },
      } },
      "app/inputs.dax": { strict: false, parameters: {
        Day: { kind: "scalar", column: { table: "T", column: "Day", dataType: "boolean" }, default: 45000 },
        Pair: { kind: "filterValues", columns: [{ table: "T", column: "Day" }, { table: "T", column: "Id" }] },
        Ids: { kind: "filterValues", column: { table: "T", column: "Id" }, onEmpty: "error" },
      } },
      "app/filters.dax": { strict: false, parameters: {
        Count: { kind: "scalar", default: 7, onEmpty: "elide" },
        Unused: { kind: "scalar" },
        Mixed: { kind: "filterValues", column: { table: "T", column: "Mixed" }, default: [1, "two"] },
        Ids: { kind: "filterValues", columns: [{ table: "T", column: "Id" }], default: [[1], [2]] },
        Keys: { kind: "filterValues", columns: [{ table: "t", column: "id" }] },
        Slot: { kind: "filterSlot" },
        Other: { kind: "filterTable" },
      } },
      "app/bound.dax": { bindings, parameters: { Count: { kind: "scalar", default: 7 } } },
    },
  });
  writeFileSync(config, '{"unknownKey":true}');
  writeFileSync(schema, JSON.stringify(model));
  writeFileSync(file, dax);
  writeFileSync(join(root, "plain.dax"), 'EVALUATE ROW("N", 1)');
  writeFileSync(join(root, "required.dax"), dax);
  for (const name of ["root", "preset"]) writeFileSync(join(root, `${name}.dax`), `EVALUATE TREATAS(@Ids, 'T'[Id])`);
  writeFileSync(join(root, "slots.dax"), 'EVALUATE SUMMARIZECOLUMNS(@Slot, @Other, @Preset, @Configured, @Empty, "N", 1)');
  writeFileSync(join(root, "dates.dax"), 'EVALUATE ROW("D", @Day, "T", @Time)');
  writeFileSync(join(root, "pairs.dax"), 'EVALUATE CALCULATETABLE(ROW("N", 1), @Pair)');
  writeFileSync(join(root, "inputs.dax"),
    `EVALUATE CALCULATETABLE(ROW("D", @Day), TREATAS(@Pair, 'T'[Day], 'T'[Id]), TREATAS(@Ids, 'T'[Id]))`);
  writeFileSync(join(root, "filters.dax"),
    `EVALUATE CALCULATETABLE(ROW("N", @Count), TREATAS(@Mixed, 'T'[Mixed]), TREATAS(@Ids, 'T'[Id]), TREATAS(@Keys, 'T'[Id]), @Slot, @Other)`);
  writeFileSync(join(root, "bound.dax"), 'EVALUATE ROW("N", [Sales]+@Count)');
  writeFileSync(join(root, "index.html"), `<script type="module">
    import query from "./count.dax?interact";
    import raw from "./count.dax?raw";
    import required from "./required.dax?interact";
    import bound from "./bound.dax?interact";
    window.queries = { query, raw, required, bound };
  </script>`);
  // Keep consecutive error/fix writes outside the file watcher's 50 ms coalescing window.
  const options = () => ({ root, logLevel: "silent", assetsInclude: ["**/*.dax"], plugins: [daxPlugin()],
    server: { port: 0, watch: { awaitWriteFinish: { stabilityThreshold: 100, pollInterval: 20 } } } });
  const browser = await chromium.launch({ channel: "chrome" });
  t.after(() => browser.close());
  const page = await browser.newPage();
  const client = new DaxClient({ schema: model });
  t.after(() => client.dispose());
  const expectDax = async expected => {
    await page.waitForFunction(dax => window.queries?.query.defaultDax === dax, expected, { timeout: 10000 });
    assert.equal(await page.locator("vite-error-overlay").count(), 0);
    return page.evaluate(() => window.queries);
  };
  const overlay = async code => {
    await page.waitForFunction(code => document.querySelector("vite-error-overlay")?.shadowRoot.textContent.includes(code),
      code, { timeout: 10000 });
    return page.locator("vite-error-overlay").evaluate(el => el.shadowRoot.textContent);
  };
  const warnings = [];
  const logger = createLogger("silent");
  logger.warn = message => warnings.push(message);
  const dev = await (await createServer({ ...options(), customLogger: logger })).listen();
  try {
    await page.goto(dev.resolvedUrls.local[0]);
    assert.match(await overlay("unknownKey"), /dax-interact\.config\.json/);
    writeFileSync(config, projectConfig(7));
    const { query, raw, required, bound } = await expectDax('EVALUATE ROW("N", 7)');
    assert.equal(raw, dax);
    assert.deepEqual(query, { dax, ...settings(7), defaultDax: (await client.rewrite({ dax, ...settings(7) })).dax });
    assert.deepEqual(bound.bindings, bindings);
    assert.ok(!("defaultDax" in bound));
    assert.ok(!("defaultDax" in required));
    assert.equal((await client.rewrite(required)).status, "refused");
    assert.equal((await client.rewrite(required, { parameters: { Count: 9 } })).dax, 'EVALUATE ROW("N", 9)');
    writeFileSync(join(root, "consumer.ts"), `
      import { daxPlugin } from "dax-interact/build";
      import query, { type Parameters } from "./count.dax?interact";
      import type { Parameters as Plain } from "./plain.dax?interact";
      import filters, { type Parameters as Filters } from "./filters.dax?interact";
      import type { Parameters as RequiredInput } from "./required.dax?interact";
      import type { Parameters as Root } from "./root.dax?interact";
      import type { Parameters as Preset } from "./preset.dax?interact";
      import type { Parameters as Dates } from "./dates.dax?interact";
      import type { Parameters as Slots } from "./slots.dax?interact";
      import type { Parameters as Pairs } from "./pairs.dax?interact";
      import inputs, { type Parameters as Inputs } from "./inputs.dax?interact";
      import bound from "./bound.dax?interact";
      const plugin = daxPlugin();
      const noParameters: Plain = {};
      // @ts-expect-error the parameterless query rejects every supplied key
      const unknown: Plain = { Count: 7 };
      const input: Parameters = { Count: 42 };
      const fromModel: Parameters = { Count: query.parameters.Count.default };
      const clear: Parameters = { Count: null };
      const mixed: Filters = { Count: 1, Mixed: filters.parameters.Mixed.default };
      const tuples: Filters = { Count: 1, Ids: filters.parameters.Ids.default };
      const selections: Filters = { Count: 1, Ids: [1, [2], null, [null]], Mixed: null };
      const singleton: Filters = { Count: 1, Mixed: [["two"], [1]] };
      const set = { kind: "set", column: { table: "T", column: "Id" }, values: [1] } as const;
      const root: Root = { Ids: [1] };
      const rootSet: Root = { Ids: set };
      const preset: Preset = {};
      const elidable: Filters = { Count: 1, Keys: [] };
      // @ts-expect-error a root TREATAS cannot be elided
      const omittedRoot: Root = {};
      // @ts-expect-error clearing the input would elide the root
      const clearedRoot: Root = { Ids: null };
      // @ts-expect-error an empty list would elide the root
      const emptyRoot: Root = { Ids: [] };
      // @ts-expect-error an empty set would elide the root
      const emptyRootSet: Root = { Ids: { ...set, values: [] } };
      const serials: Dates = { Day: 45000, Time: 45000.5 };
      const iso: Dates = { Day: "2025-01-01", Time: "2025-01-01T12:00:00" };
      // @ts-expect-error a date is not a boolean
      const badDate: Dates = { Day: true, Time: 1 };
      const freeText: Filters = { Count: "seven" };
      const freeBool: Filters = { Count: true };
      const range = { kind: "range", column: set.column, lower: 0 } as const;
      const slots: Slots = { Slot: [1], Other: range, Preset: { ...range, mode: "replace" },
        Configured: { ...set, mode: "replace" } };
      const nonempty: Slots = { Slot: { ...set, operator: "notIn" }, Other: set, Empty: { ...range, mode: "nonVisual" } };
      const optional: Filters = { Count: 1, Slot: { ...set, values: [] }, Other: range };
      // @ts-expect-error a required bound slot cannot be an empty list
      const noRows: Slots = { Slot: [], Other: range };
      // @ts-expect-error a required slot cannot be an empty set
      const noSlot: Slots = { Slot: { ...set, values: [] }, Other: range };
      // @ts-expect-error a required table cannot be an empty set
      const noTable: Slots = { Slot: [1], Other: { ...set, values: [] } };
      // @ts-expect-error a range cannot replace a missing default
      const replaceSlot: Slots = { Slot: { ...range, mode: "replace" }, Other: set };
      // @ts-expect-error a set cannot replace a missing default
      const replaceTable: Slots = { Slot: [1], Other: { ...set, mode: "replace" } };
      // @ts-expect-error an empty default set does not enable replacement
      const replaceEmpty: Slots = { Slot: [1], Other: set, Empty: { ...range, mode: "replace" } };
      const columns = [set.column, { table: "T", column: "Day" }] as const;
      const oneCell: Slots = { Slot: [[1]], Other: range };
      const twoCells: Pairs = { Pair: [["2025-01-01", 1]] };
      const reversed: Pairs = { Pair: { kind: "set", columns, values: [[1, "2025-01-01"]] } };
      // @ts-expect-error a single-column slot expects single-cell rows
      const wideSlot: Slots = { Slot: [[1, 2]], Other: range };
      // @ts-expect-error a bound pair needs two cells
      const shortTable: Pairs = { Pair: [1] };
      // @ts-expect-error set predicates also respect the bound width
      const wideTable: Pairs = { Pair: { kind: "set", columns, values: [[1, 2, 3]] } };
      const defaults: Inputs = { Day: inputs.parameters.Day.default, Ids: [1], Pair: [["2025-01-01", 1]] };
      const reordered: Inputs = { Day: "2025-01-01", Ids: set,
        Pair: { kind: "set", columns, values: [[1, "2025-01-01"]] } };
      const optionalEmpty: Inputs = { Ids: [[1], null], Pair: [] };
      // @ts-expect-error the known date type and numeric default do not admit the conflicting boolean hint
      const hint: Inputs = { Day: true, Ids: [1] };
      // @ts-expect-error a scalar is not a pair
      const narrow: Inputs = { Pair: [1], Ids: [1] };
      // @ts-expect-error wrong tuple width
      const triple: Inputs = { Pair: [[1, 2, 3]], Ids: [1] };
      // @ts-expect-error predicate rows must have the same width
      const shortSet: Inputs = { Pair: { kind: "set", columns, values: [[1]] }, Ids: [1] };
      // @ts-expect-error onEmpty:error requires values
      const emptyList: Inputs = { Ids: [] };
      // @ts-expect-error a set with no values is also empty
      const emptySet: Inputs = { Ids: { ...set, values: [] } };
      const predicates: Filters = { Count: 1, Ids: set, Slot: set, Other: set };
      const cleared: Filters = { Count: 1, Slot: [], Other: [] };
      // @ts-expect-error fieldless slots need a predicate for nonempty input
      const slot: Filters = { Count: 1, Slot: [1] };
      // @ts-expect-error fieldless filter tables need a predicate too
      const table: Filters = { Count: 1, Other: [1] };
      // @ts-expect-error TREATAS requires an included set
      const excluded: Filters = { Count: 1, Ids: { ...set, operator: "notIn" } };
      const configured: "scalar" = filters.parameters.Unused.kind;
      // @ts-expect-error unused configuration isn't a valid rewrite input
      const unused: Filters = { Count: 1, Unused: 2 };
      // @ts-expect-error elide ignores the scalar default
      const missing: Filters = {};
      // @ts-expect-error a required scalar cannot be cleared
      const empty: Filters = { Count: null };
      // @ts-expect-error an untyped required scalar cannot be cleared either
      const missingType: RequiredInput = { Count: null };
      // @ts-expect-error model identifiers match regardless of case
      const wrongCase: Filters = { Count: 1, Keys: [["2"]] };
      // @ts-expect-error a single-column row must have width one
      const wide: Filters = { Count: 1, Ids: [[1, 2]] };
      // @ts-expect-error respect the field's numeric type inside rows
      const text: Filters = { Count: 1, Ids: [["2"]] };
      const kind: "scalar" = query.parameters.Count.kind;
      const output: "N" = bound.bindings.sales.highlightOutputs[0].name;
      const ready: import("dax-interact").InteractiveQuery = bound;
      // @ts-expect-error the configured scalar is numeric
      const wrong: Parameters = { Count: "42" };
      // @ts-expect-error no result-row contract
      type Row = import("./count.dax?interact").Row;
    `);
    execFileSync(process.execPath, [fileURLToPath(import.meta.resolve("typescript/bin/tsc")),
      "--strict", "--noEmit", "--module", "nodenext", "consumer.ts", "dax-interact.generated.d.ts"], { cwd: root, stdio: "inherit" });

    const syntaxOnly = JSON.parse(projectConfig(7));
    delete syntaxOnly.queries["app/*.dax"];
    syntaxOnly.queries["app/bound.dax"].model = "sales";
    syntaxOnly.strict = false;
    writeFileSync(config, JSON.stringify(syntaxOnly));
    await page.waitForFunction(() => window.queries && !("defaultDax" in window.queries.query), null, { timeout: 10000 });
    assert.ok(warnings.some(message => message.includes("count.dax") && message.includes("DAXR3001_SCHEMA_UNAVAILABLE")));
    writeFileSync(config, projectConfig(8));
    await expectDax('EVALUATE ROW("N", 8)');
    writeFileSync(file, 'EVALUATE\n ROW("N", @Bad)');
    const diagnostic = await overlay("DAXR2020_UNBOUND_REQUIRED_PARAMETER");
    assert.match(diagnostic, /count\.dax:2:11/);
    assert.match(diagnostic, /Add a matching parameters entry/);
    writeFileSync(file, dax.replace('"N"', '"New"'));
    await expectDax('EVALUATE ROW("New", 8)');
    writeFileSync(schema, JSON.stringify({ ...model, columns: [] }));
    assert.match(await overlay("DAXR2021_BINDING"), /Check the binding against the model/);
    writeFileSync(schema, JSON.stringify(model));
    await page.locator("vite-error-overlay").waitFor({ state: "detached", timeout: 10000 });
    await expectDax('EVALUATE ROW("New", 8)');
  } finally {
    await dev.close();
  }

  const unused = join(root, "unused.dax");
  writeFileSync(unused, "EVALUATE @Missing");
  await assert.rejects(build(options()), /DAXR2020_UNBOUND_REQUIRED_PARAMETER/);
  writeFileSync(unused, "EVALUATE ROW(\"N\", 1)");
  const custom = { parameters: { ...settings(10).parameters, Extra: { kind: "scalar", default: 1 } } };
  writeFileSync(join(root, "override.json"), JSON.stringify(model));
  writeFileSync(schema, JSON.stringify({ ...model, columns: [] }));
  const overrides = { configs: { "count.dax": custom }, schema: "override.json" };
  await assert.rejects(build({ ...options(), plugins: [daxPlugin(overrides)] }), /DAXR2022_UNUSED_PARAMETER/);
  await build({ ...options(), plugins: [daxPlugin({ ...overrides, strict: false })] });
  const prod = await preview({ root, preview: { port: 0 }, logLevel: "silent" });
  try {
    await page.goto(prod.resolvedUrls.local[0]);
    const { query, raw } = await expectDax('EVALUATE ROW("New", 10)');
    assert.equal(query.dax, raw);
    assert.equal(raw, readFileSync(file, "utf8"));
    assert.equal(readFileSync(config, "utf8"), projectConfig(8));
  } finally {
    await prod.close();
  }
});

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
    for (const name of ["react", "react-dom"]) {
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
  // Supply the host's peers only after the isolated Node and browser checks have passed.
  symlinkSync(join(process.cwd(), "node_modules", "@microsoft"), join(root, "node_modules", "@microsoft"), "junction");
  await t.test("packed Rayfin examples run with the host's Interaction Manager", () => {
    cpSync(new URL("./rayfin.test.mjs", import.meta.url), join(root, "rayfin.test.mjs"));
    execFileSync(process.execPath, ["--test", "rayfin.test.mjs"], {
      cwd: root, env: { ...process.env, NODE_TEST_CONTEXT: undefined }, stdio: "inherit",
    });
  });
  await t.test("packed React target follows template and model replacements in Chrome", checkTarget);
});
