import { createHash } from "node:crypto";
import { existsSync, realpathSync } from "node:fs";
import type { IncomingMessage } from "node:http";
import { isAbsolute } from "node:path";
import { fileURLToPath } from "node:url";
import type { Plugin } from "vite";
import { runtimeFiles } from "./runtime-files.js";

const directory = fileURLToPath(new URL("./_framework/", import.meta.url));
const integrityPath = fileURLToPath(new URL("./runtime-integrity.json", import.meta.url));
const urlModule = realpathSync.native(new URL("./runtime-url.js", import.meta.url));

function readRuntime() {
  try {
    const { files: assets, integrity } = runtimeFiles(directory, integrityPath);
    // Boot metadata already contains integrity hashes for every referenced file.
    const hash = createHash("sha256").update(JSON.stringify(integrity));
    return { assets, prefix: `dax-interact-${hash.digest("hex").slice(0, 16)}/_framework/` };
  } catch (error) {
    throw new Error(`Incomplete dax-interact runtime in ${directory}. Reinstall dax-interact or run npm run build in the SDK. ${error}`, { cause: error });
  }
}

/** Serve the installed SDK's runtime in development and emit it in client builds. */
export function daxRuntime(): Plugin {
  let url: string;
  return {
    name: "dax-interact:runtime",
    enforce: "pre",
    // Keep the SDK's URL module visible to load() even for optimized dependencies.
    config: () => ({ optimizeDeps: { exclude: ["dax-interact"] } }),
    configureServer(server) {
      const { assets, prefix } = readRuntime();
      const path = server.config.base + prefix;
      url = JSON.stringify(path + "dotnet.js");
      // Capture Vite's path before base stripping or SPA fallback; originalUrl can include a parent mount.
      const requests = new WeakMap<IncomingMessage, string>();
      server.middlewares.use((req, _res, next) => {
        const pathname = req.url?.split("?")[0];
        if (pathname?.startsWith(path)) requests.set(req, pathname.slice(path.length));
        next();
      });
      // Let Vite apply server.cors (including preflight) before serving the captured asset.
      return () => server.middlewares.use((req, res, next) => {
        const name = requests.get(req);
        if (name === undefined) return next();
        const bytes = assets.get(name);
        if (!bytes) {
          res.statusCode = 404;
          return res.end();
        }
        const type = name.endsWith(".wasm") ? "application/wasm" : name.endsWith(".js") ? "text/javascript"
          : name.endsWith(".json") ? "application/json" : "application/octet-stream";
        res.setHeader("Content-Type", type);
        res.end(bytes);
      });
    },
    buildStart() {
      if (this.environment.mode !== "build" || this.environment.config.consumer !== "client") return;
      const { assets, prefix } = readRuntime();
      for (const [name, source] of assets) {
        const ref = this.emitFile({ type: "asset", fileName: prefix + name, source });
        if (name === "dotnet.js") url = `import.meta.ROLLUP_FILE_URL_${ref}`;
      }
    },
    load(id, options) {
      const path = id.split("?")[0];
      if (options?.ssr || !path.endsWith("/runtime-url.js") || !isAbsolute(path)) return;
      // Match Node's SDK even when Vite preserves a symlink or uses different Windows drive casing.
      if (existsSync(path) && realpathSync.native(path) === urlModule) return `export const defaultRuntimeUrl = () => ${url};`;
    },
  };
}
