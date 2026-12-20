import { createHash } from "node:crypto";
import { fileURLToPath } from "node:url";
import { normalizePath, type Plugin } from "vite";
import { runtimeFiles } from "./runtime-files.js";

const directory = fileURLToPath(new URL("./_framework/", import.meta.url));
const urlModule = normalizePath(fileURLToPath(new URL("./runtime-url.js", import.meta.url)));

function readRuntime() {
  try {
    const assets = runtimeFiles(directory);
    // Boot metadata already contains integrity hashes for every referenced file.
    const hash = createHash("sha256").update(assets.get("dotnet.js")!).update(assets.get("blazor.boot.json")!);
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
      server.middlewares.use((req, res, next) => {
        const pathname = req.url?.split("?")[0];
        if (!pathname?.startsWith(path)) return next();
        const name = pathname.slice(path.length);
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
      if (id.split("?")[0] === urlModule && !options?.ssr) return `export const defaultRuntimeUrl = () => ${url};`;
    },
  };
}
