// @vitest-environment jsdom
import { writeFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import type { Request, Result } from "./src/controls";
import { load } from "./src/load";
import { cases } from "./cases.mjs";

// Snapshot both boundaries before the loader can mutate rows or reuse a cursor.
type Rows = Extract<Result, { status: "ok" }>["rows"];
const responses = vi.hoisted(() => [] as { query: string; dispatched: number; rows?: Rows }[]);
const requests = vi.hoisted(() => [] as Request[]);
vi.mock(import("./src/salesModel"), async importOriginal => {
  const model = await importOriginal();
  return { executeQuery: async input => {
    const offset = responses.push({ query: input.query, dispatched: performance.now() }) - 1;
    const result = await model.executeQuery(input);
    if (result.status === "error") return result;
    // Expose stale measures without changing account labels or Detail cursor keys.
    const rows = result.table.rows.map(([key, value]) => [key, Number(value) + offset]);
    responses[offset].rows = structuredClone(rows);
    return { ...result, table: { ...result.table, rows } };
  } };
});
vi.mock(import("./src/load"), async importOriginal => {
  const original = await importOriginal();
  return { load: vi.fn<typeof load>((dax, request) => {
    requests.push(structuredClone(request));
    return original.load(dax, request);
  }) };
});

test("advanced interactions and packet safety", async () => {
  const loader = vi.mocked(load).mock;
  const steps = [];
  const { Advanced } = await import("./src/Advanced");
  render(<Advanced />);
  let start = 0;
  for (const { name, button, term, month, count } of cases) {
    const index = loader.calls.length;
    const started = performance.now();
    try {
      if (term) fireEvent.change(screen.getByLabelText("Search"), { target: { value: term } });
      if (month) {
        fireEvent.change(screen.getByLabelText("Ranking month"), { target: { value: month } });
        fireEvent.change(screen.getByLabelText("Count"), { target: { value: count } });
      }
      fireEvent.click(screen.getByRole("button", { name: button }));
      await waitFor(() => expect(screen.getByRole("group").getAttribute("aria-busy")).toBe("false"),
        { timeout: 15000 });
      expect.soft(loader.calls).toHaveLength(index + 1);
      if (name === "packet") {
        expect.soft(loader.calls[index]?.[0]).toMatch(/\bUNION\s*\(/i);
      } else {
        const loaded = loader.settledResults[index];
        const rows = responses[start]?.rows;
        expect.soft(rows, `${name}: connector response`).toBeDefined();
        if (rows && loaded?.type === "fulfilled" && loaded.value?.status === "ok")
          expect.soft(loaded.value.rows, `${name}: loaded rows`).toEqual(
            requests[index].target === "detail" ? rows.slice(0, 2) : rows);
      }
    } finally {
      const settled = loader.settledResults[index];
      const request = requests[index];
      steps.push({
        name, queries: responses.slice(start).map(response => response.query),
        clientTtqMs: responses.slice(start).map(response => response.dispatched - started),
        cursor: request?.target === "detail" ? request.cursor ?? null : undefined,
        result: settled?.type === "fulfilled" ? structuredClone(settled.value) : undefined,
        alert: screen.queryByRole("alert")?.textContent,
        output: screen.queryByRole("status")?.textContent,
      });
      start = responses.length;
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }
}, 60000);
