// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { Highlights } from "./Highlights";

test("Highlights opens with baseline-only Sales", async () => {
  render(<Highlights />);
  await screen.findByRole("button", { name: "Orbit" });
  expect(screen.getByText("Macrohard Systems: 950")).toBeDefined();
  expect(screen.getByText("Engine: 1100")).toBeDefined();
  expect(screen.getByText("2022-06: 750")).toBeDefined();
});
