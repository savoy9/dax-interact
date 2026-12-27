export class SchemaInvalidatedError extends Error {
  constructor() {
    super("Schema hydration was invalidated.");
    this.name = "SchemaInvalidatedError";
  }
}

export class SchemaEntry {
  readonly controller = new AbortController();
  readers = 0;
  pending?: Promise<void>;
  version?: symbol;

  constructor(public json: string | null = null, private readonly settled?: (cold: boolean) => void) {
    if (json !== null) this.version = Symbol();
  }

  load(fetch: (signal: AbortSignal) => Promise<string>) {
    // Publish the flight before invoking a possibly reentrant host connector.
    return this.pending ??= Promise.resolve().then(async () => {
      const { signal } = this.controller;
      const cold = this.json === null;
      try {
        signal.throwIfAborted();
        const json = await fetch(signal);
        signal.throwIfAborted();
        if (this.json !== json) this.version = Symbol();
        this.json = json;
      } finally {
        this.pending = undefined;
        if (!signal.aborted) this.settled?.(cold);
      }
    });
  }

  invalidate() {
    this.json = null;
    this.version = undefined;
    this.controller.abort(new SchemaInvalidatedError());
  }
}

// Only the SDK can publish validated metadata. The package exports the provider, not these keys.
export const acquire = Symbol(), release = Symbol(), peek = Symbol(), coolingDown = Symbol();

export class SharedSchemaProvider {
  private readonly entries = new Map<string, SchemaEntry>();
  private readonly retained = new Set<string>();
  private readonly retryAfter = new Map<string, number>();

  constructor(private readonly maxEntries = 16) {
    if (!Number.isSafeInteger(maxEntries) || maxEntries < 1)
      throw new RangeError("maxEntries must be a positive safe integer.");
  }

  get size() { return this.retained.size; }

  invalidate(scope: string) {
    const entry = this.entries.get(scope);
    this.entries.delete(scope);
    this.retained.delete(scope);
    this.retryAfter.delete(scope);
    entry?.invalidate();
  }

  clear() {
    const entries = [...this.entries.values()];
    this.entries.clear();
    this.retained.clear();
    this.retryAfter.clear();
    for (const entry of entries) entry.invalidate();
  }

  [coolingDown](scope: string) {
    return Date.now() < (this.retryAfter.get(scope) ?? 0);
  }

  [peek](scope: string) {
    return this.retained.has(scope) ? this.entries.get(scope)!.json : null;
  }

  [acquire](scope: string) {
    let entry = this.entries.get(scope);
    if (!entry) {
      entry = new SchemaEntry(null, cold => this.settled(scope, cold));
      this.entries.set(scope, entry);
    } else if (entry.json !== null) {
      this.retain(scope);
    }
    entry.readers++;
    return entry;
  }

  [release](scope: string, entry: SchemaEntry) {
    entry.readers--;
    if (this.entries.get(scope) === entry) this.dropIdle(scope);
  }

  private settled(scope: string, cold: boolean) {
    // A refresh already counted as a use on acquisition. Completion must not undo eviction.
    if (cold) {
      this.retryAfter.delete(scope);
      if (this.entries.get(scope)!.json !== null) {
        this.retain(scope);
      } else {
        this.retryAfter.set(scope, Date.now() + 30_000);
        if (this.retryAfter.size > this.maxEntries) this.retryAfter.delete(this.retryAfter.keys().next().value!);
      }
    }
    this.dropIdle(scope);
  }

  private dropIdle(scope: string) {
    const entry = this.entries.get(scope)!;
    if (!entry.readers && !entry.pending && !this.retained.has(scope)) this.entries.delete(scope);
  }

  private retain(scope: string) {
    this.retained.delete(scope);
    this.retained.add(scope);
    if (this.retained.size > this.maxEntries) {
      const oldest = this.retained.values().next().value!;
      this.retained.delete(oldest);
      // Eviction is not invalidation: active readers can finish without promoting the victim.
      this.dropIdle(oldest);
    }
  }
}
