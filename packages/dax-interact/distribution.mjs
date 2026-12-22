import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { sourceRoots } from "./cargo.mjs";

function wasmDependencies(cargo) {
  const nodes = new Map(cargo.resolve.nodes.map(node => [node.id, node]));
  const ids = new Set([cargo.packages.find(pkg => pkg.name === "dax-interact-wasm").id]);
  for (const id of ids) {
    for (const dep of nodes.get(id).deps)
      if (dep.dep_kinds.some(edge => edge.kind === null)) ids.add(dep.pkg);
  }
  return cargo.packages.filter(pkg => ids.has(pkg.id) && !cargo.workspace_members.includes(pkg.id));
}

function crateNotice(pkg) {
  const root = dirname(pkg.manifest_path);
  const files = [];
  // Choose the MIT alternative where offered. Keep combined and additional terms intact.
  switch (pkg.license) {
    case "MIT":
    case "MIT OR Apache-2.0":
    case "Apache-2.0 OR MIT":
    case "MIT/Apache-2.0":
    case "Unlicense OR MIT":
    case "(MIT OR Apache-2.0) AND Unicode-3.0":
      if (pkg.name === "dax-core") files.push("../../LICENSE");
      else if (pkg.name === "chrono") files.push("LICENSE.txt");
      else files.push(existsSync(join(root, "LICENSE-MIT")) ? "LICENSE-MIT" : "LICENSE");
      if (pkg.license.includes("Unicode-3.0")) files.push("LICENSE-UNICODE");
      break;
    case "Zlib":
      files.push("LICENSE");
      break;
    default:
      throw new Error(`Review license for ${pkg.name} ${pkg.version}: ${pkg.license}`);
  }
  for (const file of ["NOTICE", "NOTICE.txt", "COPYRIGHT"])
    if (existsSync(join(root, file))) files.push(file);
  const texts = files.map(file => readFileSync(join(root, file), "utf8").trim());
  if (texts.some(text => !text)) throw new Error(`Empty license or notice for ${pkg.name}`);
  const authors = pkg.authors.map(author => author.split("<")[0].trim()).filter(Boolean);
  return [`${pkg.name} ${pkg.version} (${pkg.license})`, authors.join(", "), pkg.repository, ...texts]
    .filter(Boolean).join("\n\n");
}

function notices(cargo) {
  const rustc = process.env.RUSTC || process.env.CARGO_BUILD_RUSTC || "rustc";
  const sysroot = execFileSync(rustc, ["--print", "sysroot"], { encoding: "utf8" }).trim();
  const docs = join(sysroot, "share/doc/rust");
  const licenses = ["MIT", "Apache-2.0", "LLVM-exception", "Unicode-3.0", "BSD-2-Clause"];
  const text = [
    "Rust standard library - see COPYRIGHT-library.html for copyright notices and third-party terms.",
    ...licenses.map(id => readFileSync(join(docs, "licenses", `${id}.txt`), "utf8")),
    ...wasmDependencies(cargo).map(crateNotice),
  ].join("\n\n");
  return {
    "THIRD-PARTY-NOTICES.txt": text,
    "COPYRIGHT-library.html": readFileSync(join(docs, "COPYRIGHT-library.html"), "utf8"),
  };
}

export function writeNotices(cargo) {
  for (const [file, text] of Object.entries(notices(cargo))) writeFileSync(join("dist", file), text);
}

export function verifyDistribution(root, cargo) {
  const paths = sourceRoots(cargo);
  paths.add(resolve(process.env.CARGO_HOME || join(homedir(), ".cargo")));
  const normalize = text => process.platform === "win32" ? text.replace(/\\{1,2}/g, "/").toLowerCase() : text;
  const needles = [...paths].map(normalize);
  for (const file of readdirSync(root, { recursive: true, withFileTypes: true })) {
    if (!file.isFile()) continue;
    const data = normalize(readFileSync(join(file.parentPath, file.name), "utf8"));
    if (needles.some(path => data.includes(path))) throw new Error(`Packed ${file.name} embeds a local source path`);
  }
  for (const [file, expected] of Object.entries(notices(cargo)))
    if (readFileSync(join(root, "dist", file), "utf8") !== expected)
      throw new Error(`Packed third-party notices are incomplete: ${file}`);
}
