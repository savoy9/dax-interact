import { expect, test, vi } from "vitest";

vi.mock("./src/rewrite", () => ({ rewrite: vi.fn(async (_id, dax) => dax) }));

import { resolveQueries } from "./src/manager";
import { rewrite } from "./src/rewrite";

const selections = {
  month: "2022-06", systems: ["East", "West"], productTypes: ["Engine"],
  bar: { field: "KeyAccount" as const, value: "Macrohard Systems" },
};

test("overlapping query batches retain their own target selections", async () => {
  const rewriteMock = vi.mocked(rewrite);
  await resolveQueries(selections);
  const baseline = new Map(rewriteMock.mock.calls.map(([id, , configuration, state]) => [id, {
    configuration: structuredClone(configuration),
    state: structuredClone(state),
  }]));

  rewriteMock.mockClear();
  let releaseFirst!: () => void;
  let signalFirst!: () => void;
  const firstStarted = new Promise<void>(resolve => { signalFirst = resolve; });
  rewriteMock.mockImplementation(async (_id, dax) => {
    if (rewriteMock.mock.calls.length === 1) {
      signalFirst();
      await new Promise<void>(resolve => { releaseFirst = resolve; });
    }
    return dax;
  });

  const firstBatch = resolveQueries(selections);
  await firstStarted;
  await resolveQueries({ month: "2022-07", systems: [], productTypes: [], bar: { field: "KeyAccount", value: "Orbit" } });
  releaseFirst();
  await firstBatch;

  const calls = rewriteMock.mock.calls;
  const firstBatchCalls = [calls[0], ...calls.slice(1 + baseline.size)];
  expect(firstBatchCalls).toHaveLength(baseline.size);
  for (const [id, , configuration, state] of firstBatchCalls) {
    expect(configuration).toEqual(baseline.get(id)?.configuration);
    expect(state).toEqual(baseline.get(id)?.state);
  }
});
