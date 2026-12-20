// @ts-check
import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { join } from "node:path";

/** @param {Buffer} bytes */
function digest(bytes) {
  return `sha256-${createHash("sha256").update(bytes).digest("base64")}`;
}

/**
 * @param {string} directory
 * @param {string} [integrityPath] Omitted only when packaging a fresh SDK publish.
 */
export function runtimeFiles(directory, integrityPath) {
  const boot = readFileSync(join(directory, "blazor.boot.json"));
  const loader = readFileSync(join(directory, "dotnet.js"));
  if (!loader.length) throw new Error("Empty dotnet.js");
  const integrity = { "dotnet.js": digest(loader), "blazor.boot.json": digest(boot) };
  if (integrityPath) {
    const expected = JSON.parse(readFileSync(integrityPath, "utf8"));
    for (const [name, hash] of Object.entries(integrity)) {
      if (expected?.[name] !== hash) throw new Error(`Runtime file does not match packaged SDK: ${name}`);
    }
  }
  const { mainAssemblyName, resources } = JSON.parse(boot.toString("utf8"));
  const files = new Map([["dotnet.js", loader], ["blazor.boot.json", boot]]);
  for (const group of ["jsModuleNative", "jsModuleRuntime", "wasmNative", "coreAssembly", "assembly"]) {
    const names = Object.keys(resources?.[group] ?? {});
    if (!names.length) throw new Error(`Missing ${group} resources in blazor.boot.json`);
    for (const name of names) {
      if (name.split("/").some(part => !part || part === "." || part === ".." || /[\\:?#]/.test(part)))
        throw new Error(`Invalid runtime path in blazor.boot.json: ${name}`);
      const bytes = readFileSync(join(directory, name));
      if (digest(bytes) !== resources[group][name])
        throw new Error(`Runtime file does not match blazor.boot.json: ${name}`);
      files.set(name, bytes);
    }
  }
  if (mainAssemblyName !== "DaxInteract.Wasm" || !files.has("DaxInteract.Wasm.wasm"))
    throw new Error("Missing DaxInteract.Wasm assembly in blazor.boot.json");
  return { files, integrity };
}
