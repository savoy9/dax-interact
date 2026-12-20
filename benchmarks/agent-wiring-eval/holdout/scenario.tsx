// @vitest-environment jsdom
import { writeFileSync } from "node:fs";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { App } from "./src/App";
import { executeQuery } from "./src/salesModel";

vi.mock("./src/salesModel", { spy: true });

test("SpaceParts Overview interactions", async () => {
  const steps: { name: string; month: string; account: string; queries: string[] }[] = [];
  const calls = vi.mocked(executeQuery).mock.calls;
  const bar = () => screen.getByRole("button", { name: "Macrohard Systems" });
  const month = () => screen.getByRole("combobox", { name: "Month" });

  async function step(name: string, selectedMonth: string, account: string, act: () => void) {
    const start = calls.length;
    try {
      act();
      await waitFor(() => expect(screen.getByRole("main").getAttribute("aria-busy")).toBe("false"),
        { timeout: 15000 });
      expect(screen.queryByRole("alert")?.textContent).toBeUndefined();
      expect(month()).toHaveProperty("value", selectedMonth);
      expect(bar().getAttribute("aria-pressed")).toBe(String(Boolean(account)));
    } finally {
      steps.push({ name, month: selectedMonth, account, queries: calls.slice(start).map(([input]) => input.query) });
      writeFileSync("capture.json", JSON.stringify(steps));
    }
  }

  await step("initial", "", "", () => render(<App />));
  await step("month", "2022-06", "", () => fireEvent.change(month(), { target: { value: "2022-06" } }));
  await step("combined", "2022-06", "Macrohard Systems", () => fireEvent.click(bar()));
  await step("toggle off", "2022-06", "", () => fireEvent.click(bar()));
  await step("reselect", "2022-06", "Macrohard Systems", () => fireEvent.click(bar()));
  await step("reset", "", "", () => fireEvent.click(screen.getByRole("button", { name: "Reset" })));
}, 60000);
