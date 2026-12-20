import { parentPort, workerData } from "node:worker_threads";
import assert from "node:assert/strict";

// Adapt the dedicated worker globals without changing the shipped module or WASM loader.
globalThis.postMessage = data => parentPort.postMessage(data);
globalThis.addEventListener = parentPort.addEventListener.bind(parentPort);
await import(workerData);
assert.ok(!globalThis.onmessage, "Browser dotnet.js needs onmessage unset to start a standalone worker runtime");
parentPort.start();
