# AGENTS.md

`dax-interact` is a model-aware DAX query rewriter, composer, and dev-time linter. The Rust workspace contains `dax-interact-core` (built on `dax-core`), `dax-interact-cli` (native), and `dax-interact-wasm` (wasm-bindgen). The TypeScript SDK and Node CLI in `packages/dax-interact` use that WASM bridge. It does not execute DAX queries and is not an authorization boundary.

## Agent skills

### Issue tracker

GitHub Issues on `savoy9/dax-interact` via the `gh` CLI. See `docs/agents/issue-tracker.md`. Claim an issue before doing any work on it (see "Claiming work" there).

### Triage labels

`ready-for-human` blocks autonomous implementation. `ready-for-agent` permits implementation and PR creation, not merge. `human-review-required` on an issue or PR always holds the PR for human review. On PRs it also signals readiness. Follow `docs/agents/triage-labels.md` before adding or removing the PR label or automating approval or merge. Never auto-approve or auto-merge a held PR, even when unlabelled.

### Domain docs

Single-context layout (`GLOSSARY.md` and `docs/adr/` at the repo root). See `docs/agents/domain.md`.

## Package feed guardrail

Keep Cargo and npm sources public in the repository, including lockfiles. Configure private mirrors only in user-level settings.

## Build & test quick reference

- Rust stable: `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`, `cargo build --release --locked -p dax-interact-cli`.
- SDK (Node 22.3+, Chrome): follow `README.md` for the WASM target, matching wasm-bindgen CLI and `DAX_INTERACT_CLI` path. In `packages/dax-interact`, run `npm install`, `npm run build` (generates WASM types), `npm run typecheck`, `npm test`.
- Check `docs/agents/triage-labels.md` when scoping work and again against the actual diff for mandatory human review before merge.
