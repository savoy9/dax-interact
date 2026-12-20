# Domain Docs

How the engineering skills should consume `savoy9/dax-interact`'s domain documentation when exploring the codebase.

## Bounded context

`savoy9/dax-interact` uses a **single-context** layout for one bounded context: **`dax-interact`** — a model-aware DAX AST query rewriter, composer, and dev-time linter built on `Semanticus.Dax` with a NativeAOT-compatible C# core and CLI (`DaxInteract.Core`, `DaxInteract.Cli`), a Browser WASM bridge (`DaxInteract.Wasm`), and a TypeScript ESM wrapper (`packages/dax-interact`).

## Before exploring, read these

- **`GLOSSARY.md`** at the repo root.
- **`docs/adr/`** at the repo root: read ADRs that touch the area you're about to work in.

If an expected ADR or term doesn't exist yet, **proceed silently**. Don't flag missing files or create speculative ADRs upfront. The `/domain-modeling` skill (reached via `/grill-with-docs` and `/improve-codebase-architecture`) updates `GLOSSARY.md` and adds ADRs lazily when terms or decisions actually get resolved.

## File structure

Single-context repo layout:

```
/
├── GLOSSARY.md
├── docs/
│   ├── adr/
│   │   ├── README.md
│   │   └── NNNN-decision-title.md
│   └── agents/
│       ├── domain.md
│       ├── issue-tracker.md
│       └── triage-labels.md
├── src/
├── packages/
└── tests/
```

## Use the glossary's vocabulary

When your output names a domain concept (in an issue title, a refactor proposal, a hypothesis, a test name), use the term as defined in `GLOSSARY.md`. Don't drift to synonyms the glossary explicitly avoids.

If the concept you need isn't in the glossary yet, that's a signal: either you're inventing language the project doesn't use (reconsider) or there's a real gap (note it for `/domain-modeling`).

## Flag ADR conflicts

If your output contradicts an existing ADR, surface it explicitly rather than silently overriding:

> _Contradicts ADR-0001 (<title>), but worth reopening because…_
