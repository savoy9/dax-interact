export class SchemaInvalidatedError extends Error {
  constructor() {
    super("Schema hydration was invalidated.");
    this.name = "SchemaInvalidatedError";
  }
}

type LoadOutcome = "cold" | "refresh" | "failed";

export class SchemaEntry {
  readonly controller = new AbortController();
  private reason?: SchemaInvalidatedError;
  readers = 0;
  pending?: Promise<void>;
  requireSnapshot = false;
  version?: symbol;

  constructor(public json: string | null = null, private readonly settled?: (outcome: LoadOutcome) => void) {
    if (json !== null) this.version = Symbol();
  }

  // Older AbortSignals do not retain the abort reason.
  get invalidation() { return this.reason ??= new SchemaInvalidatedError(); }

  load(fetch: () => Promise<string | (() => string)>) {
    // Publish the flight before invoking a possibly reentrant host connector.
    return this.pending ??= Promise.resolve().then(async () => {
      const { signal } = this.controller;
      let outcome: LoadOutcome = "failed";
      try {
        if (signal.aborted) throw this.invalidation;
        const result = await fetch();
        if (signal.aborted) throw this.invalidation;
        // A refresh can upgrade a pending local load right up to publication.
        const json = typeof result === "string" ? result : result();
        if (signal.aborted) throw this.invalidation;
        outcome = this.json === null ? "cold" : "refresh";
        if (this.json !== json) this.version = Symbol();
        this.json = json;
      } finally {
        this.pending = undefined;
        this.requireSnapshot = false;
        if (!signal.aborted) this.settled?.(outcome);
      }
    });
  }

  invalidate() {
    this.json = null;
    this.version = undefined;
    this.controller.abort(this.invalidation);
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
    return performance.now() < (this.retryAfter.get(scope) ?? 0);
  }

  [peek](scope: string) {
    return this.retained.has(scope) ? this.entries.get(scope)!.json : null;
  }

  [acquire](scope: string) {
    let entry = this.entries.get(scope);
    if (!entry) {
      entry = new SchemaEntry(null, outcome => this.settled(scope, outcome));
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

  private settled(scope: string, outcome: LoadOutcome) {
    this.retryAfter.delete(scope);
    if (outcome === "failed") {
      this.retryAfter.set(scope, performance.now() + 30_000);
      if (this.retryAfter.size > this.maxEntries) this.retryAfter.delete(this.retryAfter.keys().next().value!);
    } else if (outcome === "cold") {
      // A refresh already counted as a use on acquisition. Completion must not undo eviction.
      this.retain(scope);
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
