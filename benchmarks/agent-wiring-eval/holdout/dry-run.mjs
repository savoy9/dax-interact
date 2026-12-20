import { copyFileSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";

// Substitute for the coding agent only. Both variants use the actual manager and rewriters.
export function wire(app, arm) {
  const src = join(app, "src");
  if (arm === "A") {
    for (const file of ["accounts", "kpis-budget", "product-types", "trend", "invoice-lines", "invoice-kpis"]) {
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
  copyFileSync(new URL(`./${arm}.ts`, import.meta.url), join(src, "rewrite.ts"));
  copyFileSync(new URL("./manager.ts", import.meta.url), join(src, "manager.ts"));
  const report = join(src, "report.ts");
  const source = readFileSync(report, "utf8");
  writeFileSync(report, `import { resolveQueries } from "./manager";\n` + source.replace(
    "loadReport(controls: Controls) {",
    "loadReport(controls: Controls) {\n  const queries = await resolveQueries(controls);"));
}
