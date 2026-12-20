import type { InteractionRequest, InteractiveQuery, ModelSchema, PreparedQuery, RewriteResult } from "./contracts.js";
import { DaxInputError } from "./runtime.js";
import type { Command, Reply } from "./worker-protocol.js";

export interface WorkerClientOptions {
  /** URL of the hosted worker-entry.js module. */
  workerUrl: string | URL;
  /** Absolute URL of the hosted _framework/dotnet.js. */
  runtimeUrl: string;
  schema?: ModelSchema;
  /** Deadline per dispatched command, including startup (default: 60 seconds). */
  responseTimeoutMs?: number;
}

const owner = Symbol("worker");
export type WorkerHandle = { readonly [owner]: symbol; readonly id: number };
export type WorkerPreparedQuery = Omit<PreparedQuery, "handle"> & { handle: WorkerHandle };

interface Pending {
  id: number;
  command: Command;
  targetId?: string;
  resolve: (reply: Reply) => void;
  reject: (error: Error) => void;
}

export class DaxWorkerClient {
  private readonly identity = Symbol();
  private worker?: Worker;
  private boot?: Promise<void>;
  private closed?: Error;
  private nextId = 0;
  private active?: Pending;
  private timer?: ReturnType<typeof setTimeout>;
  private queue: Pending[] = [];

  constructor(private readonly options: WorkerClientOptions) {}

  preload(): Promise<void> {
    if (this.closed) return Promise.reject(this.closed);
    return this.boot ??= this.start();
  }

  private async start() {
    const { workerUrl, runtimeUrl, schema } = this.options;
    try {
      const worker = new Worker(workerUrl, { type: "module" });
      this.worker = worker;
      worker.onerror = event => this.stop(new Error(event.message || "DAX worker failed."));
      worker.onmessageerror = () => this.stop(new Error("Cannot deserialize worker response."));
      worker.onmessage = ({ data }: MessageEvent<{ id: number; reply: Reply }>) => {
        const job = this.active;
        if (!job || data?.id !== job.id || !data.reply ||
            (data.reply.kind !== "error" && data.reply.kind !== job.command.kind)) {
          this.stop(new Error("Unexpected DAX worker response."));
          return;
        }
        const { reply } = data;
        if (reply.kind === "error" && job.command.kind === "preload") {
          this.stop(new Error(reply.message));
          return;
        }
        clearTimeout(this.timer);
        this.active = undefined;
        if (reply.kind === "error")
          job.reject(reply.refusal ? new DaxInputError(reply.refusal) : new Error(reply.message));
        else job.resolve(reply);
        this.dispatch();
      };
      await this.send({ kind: "preload", runtimeUrl, schema });
    } catch (error) {
      this.stop(error instanceof Error ? error : new Error(String(error)));
      throw error;
    }
  }

  async prepare(query: string | InteractiveQuery): Promise<WorkerPreparedQuery> {
    const [, reply] = await Promise.all([this.preload(), this.send({ kind: "prepare", query })]);
    if (reply.kind !== "prepare") throw new Error("Expected a prepared query.");
    return { ...reply.value, handle: Object.freeze({ [owner]: this.identity, id: reply.value.handle }) };
  }

  /** A newer rewrite for the same target rejects the previous call with AbortError. */
  async rewrite(handle: WorkerHandle, request: InteractionRequest = {}, targetId?: string): Promise<RewriteResult> {
    const reply = await this.send({ kind: "rewrite", handle: this.id(handle), request }, targetId);
    if (reply.kind !== "rewrite") throw new Error("Expected a rewrite result.");
    return reply.value;
  }

  async release(handle: WorkerHandle): Promise<boolean> {
    const reply = await this.send({ kind: "release", handle: this.id(handle) });
    if (reply.kind !== "release") throw new Error("Expected a release result.");
    return reply.value;
  }

  private id(handle: WorkerHandle) {
    if (handle?.[owner] !== this.identity) throw new Error("Handle belongs to a different runtime.");
    return handle.id;
  }

  private send(command: Command, targetId?: string): Promise<Reply> {
    if (this.closed) return Promise.reject(this.closed);
    return new Promise((resolve, reject) => {
      // Snapshot queued inputs just as postMessage does for immediately dispatched calls.
      if (this.active) command = structuredClone(command);
      if (targetId !== undefined) {
        // WASM is synchronous. Settle the caller now but drain the in-flight reply before dispatching.
        if (this.active?.targetId === targetId) this.active.reject(new DOMException("Rewrite superseded.", "AbortError"));
        const queued = this.queue.findIndex(job => job.targetId === targetId);
        if (queued >= 0) this.queue.splice(queued, 1)[0].reject(new DOMException("Rewrite superseded.", "AbortError"));
      }
      this.queue.push({ id: ++this.nextId, command, targetId, resolve, reject });
      this.dispatch();
    });
  }

  private dispatch() {
    while (!this.active && this.queue.length) {
      const job = this.queue.shift()!;
      this.active = job;
      try {
        this.worker!.postMessage({ id: job.id, command: job.command });
        this.timer = setTimeout(() => this.stop(new Error(`DAX worker ${job.command.kind} timed out.`)),
          this.options.responseTimeoutMs ?? 60000);
      } catch (error) {
        const failure = error instanceof Error ? error : new Error(String(error));
        if (job.command.kind === "preload") return this.stop(failure);
        this.active = undefined;
        job.reject(failure);
      }
    }
  }

  private stop(error: Error) {
    if (this.closed) return;
    this.closed = error;
    clearTimeout(this.timer);
    this.worker?.terminate();
    this.active?.reject(error);
    this.active = undefined;
    for (const job of this.queue) job.reject(error);
    this.queue = [];
  }

  dispose() { this.stop(new Error("DaxWorkerClient is disposed.")); }
}
