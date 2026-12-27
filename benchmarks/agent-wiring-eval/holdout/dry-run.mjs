import { copyFileSync, readFileSync, renameSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Substitute for the coding agent only. Both variants use the actual manager and rewriters.
export function wire(app, arm, task) {
  const src = join(app, "src");
  if (task === "T3") {
    if (arm === "A") {
      const path = join(src, "queries/trend.dax");
      const text = readFileSync(path, "utf8");
      writeFileSync(path, text.replace("ADDCOLUMNS(", "CALCULATETABLE(ADDCOLUMNS(")
        .replace(/\)\s*\)\s*ORDER BY/, ")/*__AFTER_TABLE__*/))\nORDER BY"));
    }
    return;
  }
  if (arm === "A") {
    const files = task === "T4" ? ["accounts"]
      : task === "T2" ? ["accounts", "product-types", "trend"]
      : ["accounts", "kpis-budget", "product-types", "trend", "invoice-lines", "invoice-kpis"];
    for (const file of files) {
      const path = join(src, "queries", `${file}.dax`);
      const text = readFileSync(path, "utf8");
      const marker = "/*__FILTER_ARGUMENTS__*/";
      if (file === "invoice-lines")
        writeFileSync(path, text.replace("CALCULATETABLE('Invoices')", `CALCULATETABLE('Invoices'${marker})`));
      else if (file === "kpis-budget" || file === "invoice-kpis")
        writeFileSync(path, text.replace(/\)\s*$/, `${marker})\n`));
      else writeFileSync(path, text.replace('"Sales"', `${marker} "Sales"`));
    }
  }
  if (task === "T2" || task === "T4") {
    const folder = task.toLowerCase();
    copyFileSync(new URL(`./${folder}/${arm}.ts`, import.meta.url), join(src, "rewrite.ts"));
    copyFileSync(new URL(`./${folder}/load.ts`, import.meta.url), join(src, "load.ts"));
    return;
  }
  copyFileSync(new URL(`./${arm}.ts`, import.meta.url), join(src, "rewrite.ts"));
  copyFileSync(new URL("./manager.ts", import.meta.url), join(src, "manager.ts"));
  const report = join(src, "report.ts");
  const source = readFileSync(report, "utf8");
  writeFileSync(report, `import { resolveQueries } from "./manager";\n` + source.replace(
    "loadReport(controls: Controls) {",
    "loadReport(controls: Controls) {\n  const queries = await resolveQueries(controls);"));
}

export function wireBaseline(seed, arm) {
  const src = join(seed, "src");
  wire(seed, arm, "T1");
  renameSync(join(src, "App.tsx"), join(src, "FilterReport.tsx"));
  for (const file of ["Highlights.tsx", "chartModel.ts"])
    copyFileSync(new URL(`../fixtures/t2/${file}`, import.meta.url), join(src, file));
  copyFileSync(new URL(`./t2/${arm}.ts`, import.meta.url), join(src, "highlight.ts"));
}
