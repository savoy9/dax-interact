// @vitest-environment jsdom
import { writeFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { executeQuery } from "./src/chartModel";
import { executeQuery as originalQuery } from "./src/salesModel";
import { baseline, cases } from "./cases.mjs";

vi.mock("./src/chartModel", { spy: true });
vi.mock("./src/salesModel", { spy: true });
vi.mock("./src/load", { spy: true });

test("SpaceParts cross-highlights", async () => {
  const steps = [];
  const requests: { query: string; ttq: number }[] = [];
  let spec = cases[0];
  let start = performance.now();
  vi.mocked(originalQuery).mockImplementation(async ({ query }) => {
    requests.push({ query, ttq: performance.now() - start });
    throw new Error("Use the T2 chartModel connector, not the T1 display model.");
  });
  vi.mocked(executeQuery).mockImplementation(async ({ query }) => {
    requests.push({ query, ttq: performance.now() - start });
    const id = query.includes("[Trend Net sales EUR]") ? "trend"
      : /\[Type\]\s+ASC/i.test(query) ? "product-types" : "accounts";
    const rows = structuredClone(baseline[id]);
    const subset = spec.subset?.[id] ?? {};
    const columns = [{ name: "Group" }, { name: "Sales" }];
    if (query.includes('"__hl_Sales"')) return {
      columns: [...columns, { name: "__hl_Sales" }],
      rows: rows.map(([group, sales]) => [group, sales, subset[group] ?? null]),
    };
    return { columns, rows: /TREATAS\s*\(/i.test(query) ? Object.entries(subset) : rows };
  });

  // Include loader module prefetches in the initial dispatch count.
  const { load } = await import("./src/load");
  const loader = vi.mocked(load).mock;
  for (spec of cases) {
    const index = loader.calls.length;
    try {
      if (!steps.length) {
        const { Highlights } = await import("./src/Highlights");
        render(<Highlights />);
      } else {
        start = performance.now();
        fireEvent.click(screen.getByRole("button", { name: spec.click ?? spec.account ?? spec.type }));
      }
      const busy = () => screen.getByRole("main").getAttribute("aria-busy");
      expect(busy()).toBe("true");
      await waitFor(() => expect(busy()).toBe("false"), { timeout: 15000 });
      expect(screen.queryByRole("alert")?.textContent).toBeUndefined();
      expect(loader.calls).toHaveLength(index + 1);
      const charts = await loader.results[index].value;
      for (const [id, name] of [["accounts", "Key Accounts"], ["types", "Product Types"], ["trend", "Trend"]] as const) {
        const { all, highlighted } = charts[id];
        const region = screen.getByRole("region", { name });
        expect.soft(Array.from(region.children).slice(1).map(row => row.textContent)).toEqual(
          all.rows.map(([key, sales], i) => `${key}: ${sales}` + (highlighted ? ` / ${highlighted.rows[i]?.[1] ?? ""}` : "")));
        if (id !== "trend") {
          const selected = within(region).queryAllByRole("button", { pressed: true });
          const active = id === "accounts" ? spec.account : spec.type;
          expect.soft(selected.map(button => button.getAttribute("aria-label"))).toEqual(active ? [active] : []);
        }
      }
    } finally {
      const settled = loader.settledResults[index];
      steps.push({ name: spec.name, queries: requests.map(r => r.query), clientTtqMs: requests.map(r => r.ttq),
        charts: settled?.type === "fulfilled" ? structuredClone(settled.value) : undefined });
      requests.length = 0;
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }
}, 60000);
