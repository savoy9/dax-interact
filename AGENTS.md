# AGENTS.md

`dax-interact` is a standalone, model-aware DAX AST query rewriter, composer, and dev-time linter built on `Semanticus.Dax`. It ships a NativeAOT-compatible C# core (`DaxInteract.Core`), CLI (`DaxInteract.Cli`), Browser WASM bridge (`DaxInteract.Wasm`), and TypeScript ESM package (`packages/dax-interact`). It does not execute DAX queries and is not an authorization boundary.

## Agent skills

### Issue tracker

GitHub Issues on `savoy9/dax-interact` via the `gh` CLI. See `docs/agents/issue-tracker.md`.

### Triage labels

Canonical five-role triage vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`) plus `automerge:approved` for automated PR review gating. See `docs/agents/triage-labels.md`.

### Domain docs

Single-context layout (`GLOSSARY.md` and `docs/adr/` at the repo root). See `docs/agents/domain.md`.

## Package feed guardrail

Local corporate developer machines often block public npm and configure private NuGet feeds in user-level configuration. Repository-committed `NuGet.Config` and `.npmrc` files must **never** contain corporate or internal feed URLs (such as `packagefeedproxy.microsoft.io`). Keep repository package configuration limited to `./nupkgs` (for vendored local packages such as `Semanticus.Dax`) and standard public/default package resolution, letting each developer's user-level NuGet/npm config supply any private mirror.

## Build & test quick reference

- .NET solution: `dotnet build -c Release` and `dotnet test -c Release`
- TypeScript / WASM package (`packages/dax-interact`): `npm ci`, `npm run typecheck`, `npm run build`, `npm test`
- Do not modify `NuGet.Config`, `.github/**`, public CLI flags/exit codes, or C#↔TS JSON IR contracts without human review (see holdout rules in `docs/agents/triage-labels.md`).
