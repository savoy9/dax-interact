// @vitest-environment jsdom
import { writeFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { executeQuery } from "./src/salesModel";

vi.mock("./src/salesModel", { spy: true });

type State = {
  month?: string; systems?: string[]; productTypes?: string[]; account?: string; type?: string;
  drill?: { field: "KeyAccount" | "Type"; value: string };
};

test("SpaceParts Overview and Detail interactions", async () => {
  const trendRows: [string, number][] | undefined = process.env.SPACEPARTS_T3 &&
    JSON.parse(process.env.SPACEPARTS_T3).trendRows;
  const steps: (State & { name: string; queries: string[]; clientTtqMs: number[] })[] = [];
  const connector = vi.mocked(executeQuery);
  const model = await vi.importActual<typeof import("./src/salesModel")>("./src/salesModel");
  const requests: string[] = [];
  const timings: number[] = [];
  let started = performance.now();
  // Make fresh loader results observable even though the offline model doesn't evaluate DAX.
  const latest = new Map<string, number>();
  connector.mockImplementation(async input => {
    requests.push(input.query);
    timings.push(performance.now() - started);
    const result = await model.executeQuery(input);
    if (result.status === "error") return result;
    const display = result.requestId === "Trend" && trendRows ? trendRows : result.table.rows;
    const rows = display.map(([label, value]) => {
      const updated = Number(value) + steps.length;
      latest.set(`${result.requestId}:${label}`, updated);
      return [label, updated];
    });
    return { ...result, table: { ...result.table, rows } };
  });
  const button = (name: string) => screen.getByRole("button", { name });
  const click = (name: string) => () => fireEvent.click(button(name));
  const month = () => screen.getByRole<HTMLSelectElement>("combobox", { name: "Month" });
  const changeMonth = (value: string) => () => fireEvent.change(month(), { target: { value } });
  const list = (name: string) => screen.getByRole<HTMLSelectElement>("listbox", { name });
  const choose = (name: string, ...values: string[]) => () => {
    const select = list(name);
    for (const option of Array.from(select.options)) option.selected = values.includes(option.value);
    fireEvent.change(select);
  };
  function checkSlicer(select: HTMLSelectElement, values: string[], selected: string[]) {
    expect(Array.from(select.options, option => [option.value, option.label]))
      .toEqual(values.map(value => [value, value || "All months"]));
    expect(Array.from(select.selectedOptions, option => option.value)).toEqual(selected);
  }
  const busy = () => screen.getByRole("main").getAttribute("aria-busy");
  function checkRows(name: string, expected: string[], pattern: RegExp) {
    const groups = screen.queryAllByRole("group", { name });
    expect(groups).toHaveLength(expected.length ? 1 : 0);
    const [group] = groups;
    if (group) expect(Array.from(group.children, row => row.textContent)).toEqual(expected);
    // Catch orphan rows left outside their group after navigation.
    expect(screen.queryAllByText(pattern).filter(row => !group?.contains(row))).toHaveLength(0);
  }
  const output = (name: string, key: string) =>
    expect(screen.getByLabelText(name).textContent).toBe(String(latest.get(key)));

  async function step(name: string, state: State, act?: () => void) {
    const start = requests.length;
    started = performance.now();
    const { month: period = "", systems = [], productTypes = [], account = "", type = "", drill } = state;
    try {
      if (act) act();
      else {
        // Module-level prefetches belong to the initial step, before render.
        const { App } = await import("./src/App");
        render(<App />);
      }
      expect(busy(), name).toBe("true");
      await waitFor(() => expect(busy(), name).toBe("false"), { timeout: 15000 });
      expect(screen.queryByRole("alert")?.textContent).toBeUndefined();
      checkRows("Invoice rows", drill
        ? ["INV-101", "INV-102"].map(id => `${id}: ${latest.get(`Invoice:${id}`)}`)
        : [], /^INV-[^:]+:/);
      checkRows("Trend", drill
        ? []
        : (trendRows?.map(([month]) => month) ?? ["2022-06", "2022-07"])
          .map(month => `${month}: ${latest.get(`Trend:${month}`)}`), /^\d{4}-\d{2}:/);
      if (drill) {
        screen.getByRole("heading", { name: `Detail: ${drill.value}` });
        expect(screen.queryByRole("combobox")).toBeNull();
        expect(screen.queryAllByRole("listbox")).toHaveLength(0);
        expect(screen.getAllByRole("button")).toHaveLength(2);
        button("Reset");
        button("Back to Overview");
        expect(screen.queryAllByRole("group", { name: /^(Key Accounts|Product Types)$/ })).toHaveLength(0);
        expect(screen.queryAllByRole("meter")).toHaveLength(0);
        expect(screen.queryAllByRole("heading", {
          name: /^(Key Accounts|Product Types|Trend|Sales \(EUR\)|Budget \(EUR\))$/,
        })).toHaveLength(0);
        expect(screen.queryByLabelText("Sales")).toBeNull();
        expect(screen.queryByLabelText("Budget")).toBeNull();
        output("Detail total", "Total:Sales");
      } else {
        expect(screen.queryByLabelText("Detail total")).toBeNull();
        checkSlicer(month(), ["", "2022-06", "2022-07"], [period]);
        checkSlicer(list("System"), ["East", "West"], systems);
        checkSlicer(list("Product Type"), ["Engine", "Other"], productTypes);
        for (const [group, labels, active] of [
          ["Key Account", ["Macrohard Systems", "Orbit"], account],
          ["Product Type", ["Engine", "Other"], type],
        ] as const) {
          const chart = within(screen.getByRole("group", { name: `${group}s` }));
          expect(chart.getAllByRole("button").map(bar => bar.getAttribute("aria-label") ?? bar.textContent))
            .toEqual(labels.flatMap(label => [label, `Detail: ${label}`]));
          for (const label of labels) {
            const bar = button(label);
            const value = latest.get(`${group}:${label}`);
            expect(bar.getAttribute("aria-pressed")).toBe(String(label === active));
            expect(bar.textContent?.trim()).toBe(`${label}: ${value}`);
            expect(bar.querySelector("meter")?.value).toBe(value);
          }
        }
        output("Sales", "KPI:Sales");
        output("Budget", "KPI:Budget");
      }
    } finally {
      const queries = requests.slice(start);
      steps.push({ name, month: period, systems, productTypes, account, type, drill, queries,
        clientTtqMs: timings.slice(start) });
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }

  const account = "Macrohard Systems";
  const june = { month: "2022-06" };
  await step("initial", {});
  await step("month", june, changeMonth(june.month));
  await step("combined", { ...june, account }, click(account));
  await step("toggle off", june, click(account));
  await step("reselect", { ...june, account }, click(account));
  await step("switch account", { ...june, account: "Orbit" }, click("Orbit"));
  await step("reset", {}, click("Reset"));

  const systems = ["East", "West"];
  const productTypes = ["Engine", "Other"];
  await step("system", { systems: ["West"] }, choose("System", "West"));
  await step("multiple systems", { systems }, choose("System", ...systems));
  await step("clear systems", {}, choose("System"));
  await step("product type", { productTypes: ["Other"] }, choose("Product Type", "Other"));
  await step("multiple types", { productTypes }, choose("Product Type", ...productTypes));
  await step("clear types", {}, choose("Product Type"));
  await step("product bar", { type: "Other" }, click("Other"));
  await step("switch product", { type: "Engine" }, click("Engine"));
  await step("toggle product off", {}, click("Engine"));

  const slicers = { ...june, systems, productTypes };
  const combined = { ...slicers, account };
  await step("restore systems", { systems }, choose("System", ...systems));
  await step("both dimensions", { systems, productTypes }, choose("Product Type", ...productTypes));
  await step("all slicers", slicers, changeMonth(june.month));
  await step("account with slicers", combined, click(account));
  await step("clear only systems", { ...combined, systems: [] }, choose("System"));
  await step("restore systems with account", combined, choose("System", ...systems));
  await step("clear only types", { ...combined, productTypes: [] }, choose("Product Type"));
  await step("restore types with account", combined, choose("Product Type", ...productTypes));
  await step("drill product", { ...combined, drill: { field: "Type", value: "Engine" } }, click("Detail: Engine"));
  await step("back to account", combined, click("Back to Overview"));
  await step("drill other account", { ...combined, drill: { field: "KeyAccount", value: "Orbit" } },
    click("Detail: Orbit"));
  await step("back from account", combined, click("Back to Overview"));
  const product = { ...slicers, type: "Engine" };
  await step("switch to product bar", product, click("Engine"));
  await step("clear month", { ...product, month: "" }, changeMonth(""));
  const july = { ...product, month: "2022-07" };
  await step("change month", july, changeMonth(july.month));
  await step("drill account", { ...july, drill: { field: "KeyAccount", value: account } }, click(`Detail: ${account}`));
  await step("reset detail", {}, click("Reset"));
  await step("drill after reset", { drill: { field: "Type", value: "Other" } }, click("Detail: Other"));
  await step("back after reset", {}, click("Back to Overview"));

  const resetContext = { ...june, systems, productTypes: ["Other"] };
  await step("month before overview reset", june, changeMonth(june.month));
  await step("systems before overview reset", { ...june, systems }, choose("System", ...systems));
  await step("restrict to Other", resetContext, choose("Product Type", "Other"));
  await step("disjoint product bar", { ...resetContext, type: "Engine" }, click("Engine"));
  await step("switch to account bar", { ...resetContext, account }, click(account));
  await step("reset populated overview", {}, click("Reset"));
}, 60000);
