import { mkdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname } from "node:path";
import { runtimeFiles } from "./src/runtime-files.js";

const source = "obj/publish/wwwroot/_framework";
const { files, integrity } = runtimeFiles(source);
rmSync("dist/_framework", { recursive: true, force: true });
for (const [file, bytes] of files) {
  const target = `dist/_framework/${file}`;
  mkdirSync(dirname(target), { recursive: true });
  writeFileSync(target, bytes);
}
writeFileSync("dist/runtime-integrity.json", JSON.stringify(integrity));
