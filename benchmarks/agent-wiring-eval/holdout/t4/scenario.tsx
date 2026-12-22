// @vitest-environment jsdom
import { writeFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { load } from "./src/load";
import { executeQuery } from "./src/salesModel";
import { cases } from "./cases.mjs";

const queries = vi.hoisted(() => [] as string[]);
vi.mock(import("./src/salesModel"), async importOriginal => {
  const model = await importOriginal();
  return { executeQuery: vi.fn<typeof executeQuery>(async input => {
    const offset = queries.push(input.query) - 1;
    const result = await model.executeQuery(input);
    if (result.status === "error") return result;
    // Expose stale measures without changing account labels or Detail cursor keys.
    const rows = result.table.rows.map(([key, value]) => [key, Number(value) + offset]);
    return { ...result, table: { ...result.table, rows } };
  }) };
});
vi.mock("./src/load", { spy: true });

test("advanced interactions and packet safety", async () => {
  const loader = vi.mocked(load).mock;
  const steps = [];
  const { Advanced } = await import("./src/Advanced");
  render(<Advanced />);
  let start = 0;
  for (const { name, button, term, month, count } of cases) {
    const index = loader.calls.length;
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
        const response = vi.mocked(executeQuery).mock.settledResults[start];
        const loaded = loader.settledResults[index];
        const rows = response?.type === "fulfilled" && response.value.status === "success"
          ? response.value.table.rows : undefined;
        expect.soft(rows, `${name}: connector response`).toBeDefined();
        if (rows && loaded?.type === "fulfilled" && loaded.value?.status === "ok")
          expect.soft(loaded.value.rows, `${name}: loaded rows`).toEqual(
            loader.calls[index][1].target === "detail" ? rows.slice(0, 2) : rows);
      }
    } finally {
      const settled = loader.settledResults[index];
      const request = loader.calls[index]?.[1];
      steps.push({
        name, queries: queries.slice(start),
        cursor: request?.target === "detail" ? request.cursor ?? null : undefined,
        result: settled?.type === "fulfilled" ? settled.value : undefined,
        alert: screen.queryByRole("alert")?.textContent,
        output: screen.queryByRole("status")?.textContent,
      });
      start = queries.length;
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }
}, 60000);
