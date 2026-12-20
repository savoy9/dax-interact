import { copyFileSync, mkdirSync, readFileSync, rmSync } from "node:fs";

const source = "obj/publish/wwwroot/_framework";
const { resources } = JSON.parse(readFileSync(`${source}/blazor.boot.json`, "utf8"));
const files = ["dotnet.js", "blazor.boot.json"];
for (const group of ["jsModuleNative", "jsModuleRuntime", "wasmNative", "coreAssembly", "assembly"]) {
  files.push(...Object.keys(resources[group]));
}
rmSync("dist/_framework", { recursive: true, force: true });
mkdirSync("dist/_framework", { recursive: true });
for (const file of files) copyFileSync(`${source}/${file}`, `dist/_framework/${file}`);
