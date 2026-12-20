// @vitest-environment jsdom
import { render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { App } from "./App";

test("the offline Overview loads all five tables", async () => {
  render(<App />);
  await screen.findByRole("option", { name: "2022-07" });
  expect(screen.getByRole("button", { name: "Orbit" }).getAttribute("aria-pressed")).toBe("false");
  expect(screen.getByText("1650")).toBeDefined();
  expect(screen.getByText("Engine: 1100")).toBeDefined();
  expect(screen.getByText("2022-06: 750")).toBeDefined();
});
