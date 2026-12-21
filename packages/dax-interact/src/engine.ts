import init, { WasmEngine } from "../dist/dax_interact_wasm.js";

async function load() {
  const url = new URL("./dax_interact_wasm_bg.wasm", import.meta.url);
  if (url.protocol === "file:" && typeof process !== "undefined") {
    const { readFile } = process.getBuiltinModule("node:fs/promises");
    return init({ module_or_path: await readFile(url) });
  }
  // Vite 6/7 prebundle dependencies into a cache without their adjacent assets.
  if (import.meta.env && import.meta.env.DEV) {
    const { default: asset } = await import("./dax_interact_wasm_bg.wasm?url");
    return init({ module_or_path: asset });
  }
  return init({ module_or_path: url });
}

let loading: ReturnType<typeof load> | undefined;
export async function createEngine() {
  await (loading ??= load().catch(error => {
    loading = undefined;
    throw error;
  }));
  return new WasmEngine();
}
