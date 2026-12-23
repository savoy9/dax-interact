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
  version = Symbol();

  constructor(public json: string | null = null, private readonly settled?: (success: boolean) => void) {}

  load(fetch: (signal: AbortSignal) => Promise<string>) {
    // Publish the flight before invoking a possibly reentrant host connector.
    return this.pending ??= Promise.resolve().then(async () => {
      const { signal } = this.controller;
      let success = false;
      try {
        signal.throwIfAborted();
        const json = await fetch(signal);
        signal.throwIfAborted();
        if (this.json !== json) this.version = Symbol();
        this.json = json;
        success = true;
      } finally {
        this.pending = undefined;
        if (!signal.aborted) this.settled?.(success);
      }
    });
  }

  invalidate() {
    this.json = null;
    this.version = Symbol();
    this.controller.abort(new SchemaInvalidatedError());
  }
}

// Only the SDK can publish validated metadata. The package exports the provider, not these keys.
export const acquire = Symbol(), release = Symbol(), peek = Symbol();

export class SharedSchemaProvider {
  private readonly entries = new Map<string, SchemaEntry>();
  private readonly retained = new Set<string>();

  constructor(private readonly maxEntries = 16) {
    if (!Number.isSafeInteger(maxEntries) || maxEntries < 1)
      throw new RangeError("maxEntries must be a positive safe integer.");
  }

  get size() { return this.retained.size; }

  invalidate(scope: string) {
    const entry = this.entries.get(scope);
    this.entries.delete(scope);
    this.retained.delete(scope);
    entry?.invalidate();
  }

  clear() {
    for (const scope of this.entries.keys()) this.invalidate(scope);
  }

  [peek](scope: string) {
    return this.retained.has(scope) ? this.entries.get(scope)!.json : null;
  }

  [acquire](scope: string) {
    let entry = this.entries.get(scope);
    if (!entry) {
      entry = new SchemaEntry(null, success => success ? this.retain(scope) : this.dropIdle(scope));
      this.entries.set(scope, entry);
    } else if (this.retained.has(scope)) {
      this.retain(scope);
    }
    entry.readers++;
    return entry;
  }

  [release](scope: string, entry: SchemaEntry) {
    entry.readers--;
    if (this.entries.get(scope) === entry) this.dropIdle(scope);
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
