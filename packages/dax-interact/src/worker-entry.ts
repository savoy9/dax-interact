import { DaxClient, DaxInputError } from "./runtime.js";
import type { Command, Reply } from "./worker-protocol.js";

let client: DaxClient | undefined;

async function run(command: Command): Promise<Reply> {
  if (command.kind === "preload") {
    client = new DaxClient({ runtimeUrl: command.runtimeUrl, schema: command.schema });
    await client.preload();
    return { kind: "preload" };
  }
  if (!client) throw new Error("Worker not initialized.");
  switch (command.kind) {
    case "prepare": return { kind: "prepare", value: await client.prepare(command.query) };
    case "rewrite": return { kind: "rewrite", value: await client.rewrite(command.handle, command.request) };
    case "release": return { kind: "release", value: client.release(command.handle) };
  }
}

// dotnet.js detects a standalone worker at import time only if onmessage is unset.
globalThis.addEventListener("message", async ({ data }: MessageEvent<{ id: number; command: Command }>) => {
  const { id, command } = data;
  try {
    globalThis.postMessage({ id, reply: await run(command) });
  } catch (error) {
    const reply: Reply = { kind: "error", message: error instanceof Error ? error.message : String(error),
      refusal: error instanceof DaxInputError ? error.result : undefined };
    globalThis.postMessage({ id, reply });
  }
});
globalThis.onmessageerror = () => { throw new Error("Cannot deserialize worker command."); };
