// @vitest-environment jsdom
import { writeFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { executeQuery } from "./src/chartModel";
import { executeQuery as originalQuery } from "./src/salesModel";
import { baseline, cases, narrowed, resetHighlights, retainedHighlights, slicers } from "./cases.mjs";

vi.mock("./src/chartModel", { spy: true });
vi.mock("./src/salesModel", { spy: true });
vi.mock("./src/load", { spy: true });

test("SpaceParts cross-highlights", async () => {
  const combined = process.env.SPACEPARTS_T3 && JSON.parse(process.env.SPACEPARTS_T3);
  const switches = combined?.mode === "switch";
  const steps = [];
  const requests: { query: string; ttq: number; highlight?: boolean }[] = [];
  let spec = cases[0];
  let start = performance.now();
  const model = await vi.importActual<typeof import("./src/salesModel")>("./src/salesModel");
  vi.mocked(originalQuery).mockImplementation(async input => {
    const { query } = input;
    requests.push({ query, ttq: performance.now() - start });
    if (switches) return model.executeQuery(input);
    throw new Error("Use the T2 chartModel connector, not the T1 display model.");
  });
  vi.mocked(executeQuery).mockImplementation(async ({ query, highlight }) => {
    const ttq = performance.now() - start;
    const paired = query.includes('"__hl_Sales"');
    // Without slicers, a literal set (unlike MonthFilter) can only be a bar selection.
    const overlay = !paired && (highlight ?? (!switches && /TREATAS\s*\(\s*\{/i.test(query)));
    requests.push({ query, ttq, highlight: overlay });
    const id = query.includes("[Trend Net sales EUR]") ? "trend"
      : /\[Type\]\s+ASC/i.test(query) ? "product-types" : "accounts";
    const rows = structuredClone(combined && id === "trend" ? combined.trendRows : baseline[id]);
    const subset = spec.subset?.[id] ?? {};
    const columns = [{ name: "Group" }, { name: "Sales" }];
    if (paired) return {
      columns: [...columns, { name: "__hl_Sales" }],
      rows: rows.map(([group, sales]) => [group, sales, subset[group] ?? null]),
    };
    return { columns, rows: overlay ? Object.entries(subset) : rows };
  });

  const busy = () => screen.getByRole("main").getAttribute("aria-busy");
  async function settle() {
    expect(busy()).toBe("true");
    await waitFor(() => expect(busy()).toBe("false"), { timeout: 15000 });
    expect(screen.queryByRole("alert")?.textContent).toBeUndefined();
  }
  const toggle = () => fireEvent.click(screen.getByRole("checkbox", { name: "Highlight" }));
  async function filter(name: string, state: object, act: () => void) {
    start = performance.now();
    try {
      act();
      await settle();
      expect(screen.queryAllByRole("region")).toHaveLength(0);
      expect(screen.queryByText(/ \/ /)).toBeNull();
      const active = screen.queryAllByRole("button", { pressed: true });
      expect(active.map(b => b.getAttribute("aria-label"))).toEqual(name === "select Orbit" ? ["Orbit"] : []);
    } finally {
      steps.push({ name, ...state, mode: "filter", queries: requests.map(r => r.query),
        clientTtqMs: requests.map(r => r.ttq) });
      requests.length = 0;
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }
  if (combined && !switches) location.hash = "highlight";
  // Include loader module prefetches in the initial dispatch count.
  const { load } = await import("./src/load");
  const loader = vi.mocked(load).mock;
  async function highlight(next: typeof spec, enter = false) {
    spec = next;
    const index = loader.calls.length;
    try {
      if (enter) {
        start = performance.now();
        toggle();
      } else if (!steps.length && combined) {
        const { App } = await import("./src/App");
        render(<App />);
      } else if (!steps.length) {
        const { Highlights } = await import("./src/Highlights");
        render(<Highlights />);
      } else {
        start = performance.now();
        fireEvent.click(screen.getByRole("button", { name: spec.click ?? spec.account ?? spec.type }));
      }
      await settle();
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
      const { name, month, systems, productTypes } = spec;
      steps.push({ name, month, systems, productTypes, queries: requests.map(r => r.query),
        requestHighlights: requests.map(r => r.highlight), clientTtqMs: requests.map(r => r.ttq),
        charts: settled?.type === "fulfilled" ? structuredClone(settled.value) : undefined });
      requests.length = 0;
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }
  if (!switches) {
    for (const step of cases) await highlight(step);
    return;
  }
  const choose = (name: string, values: string[]) => () => {
    const select = screen.getByRole<HTMLSelectElement>("listbox", { name });
    for (const option of Array.from(select.options)) option.selected = values.includes(option.value);
    fireEvent.change(select);
  };
  function checkControls({ month, systems, productTypes }: typeof slicers) {
    expect(screen.getByRole<HTMLSelectElement>("combobox", { name: "Month" }).value).toBe(month);
    for (const [name, expected] of [["System", systems], ["Product Type", productTypes]] as const) {
      const select = screen.getByRole<HTMLSelectElement>("listbox", { name });
      expect(Array.from(select.selectedOptions, option => option.value)).toEqual(expected);
    }
  }
  const { App } = await import("./src/App");
  await filter("open filter", {}, () => render(<App />));
  const month = { month: slicers.month };
  await filter("choose month", month, () => fireEvent.change(screen.getByLabelText("Month"), {
    target: { value: month.month },
  }));
  await filter("choose system", { ...month, systems: slicers.systems }, choose("System", slicers.systems));
  await filter("choose types", slicers, choose("Product Type", slicers.productTypes));
  await filter("select Orbit", { ...slicers, account: "Orbit" },
    () => fireEvent.click(screen.getByRole("button", { name: "Orbit" })));
  for (const [i, step] of retainedHighlights.entries()) await highlight(step, i === 0);
  await filter("return to filter", slicers, toggle);
  checkControls(slicers);
  await filter("narrow types", narrowed, choose("Product Type", narrowed.productTypes));
  for (const [i, step] of resetHighlights.entries()) await highlight(step, i === 0);
  await filter("return after reset", {}, toggle);
  checkControls({ month: "", systems: [], productTypes: [] });
}, 60000);
