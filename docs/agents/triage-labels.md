# Triage Labels

The engineering skills speak in terms of five canonical triage roles. This file maps those roles to the GitHub label strings used in `savoy9/dax-interact`, along with the repository's auto-merge review label and human-only holdout rules.

## Canonical triage role mapping

| Label in mattpocock/skills | Label in our tracker | Color     | Meaning                                             |
| -------------------------- | -------------------- | --------- | --------------------------------------------------- |
| `needs-triage`             | `needs-triage`       | `#d4c5f9` | New issue awaiting triage                           |
| `needs-info`               | `needs-info`         | `#fbca04` | Waiting on clarification or reproduction details    |
| `ready-for-agent`          | `ready-for-agent`    | `#0e8a16` | Scoped and ready for autonomous implementation      |
| `ready-for-human`          | `ready-for-human`    | `#1d76db` | Human decision or action needed before work starts |
| `wontfix`                  | `wontfix`            | `#ffffff` | Will not be worked on                               |

When a skill mentions a role (e.g. "apply the AFK-ready triage label"), use the corresponding label string from this table.

## Independent review and ownership labels

| Label                | Color     | Meaning                                                           |
| -------------------- | --------- | ----------------------------------------------------------------- |
| `human-review-required` | `#b60205` | Issue and PR: human review and manual merge, not a block on coding |
| `automerge:approved` | `#5319e7` | Approved by automated review for auto-merge (non-holdout PRs)     |
| `factory`            | `#0b7285` | PR is owned by the software factory: it may finish, review and merge it |

## Before implementation: can an agent open a PR?

Triage leaves claimed (assigned) issues alone; see [Claiming work](issue-tracker.md#claiming-work).

Every newly filed or unlabelled issue starts in `needs-triage` and is routed to one mutually exclusive outcome:

1. **`needs-triage` → `needs-info`**: Required context is missing (for example, no reproducing `.dax` query or schema fixture, ambiguous expected rewrite/diagnostic behavior, or an unsettled product question). Leave a concise comment asking for the missing details.
2. **`needs-triage` → `ready-for-agent`**: Scope and acceptance criteria are clear, decisions are settled and no blockers remain (including native dependencies and `Blocked by #N`). An agent may implement and open a PR even when human PR review is mandatory.
3. **`needs-triage` → `ready-for-human`**: Identify the decision or action an agent cannot take, such as choosing semantics or resolving a boundary question. A future PR review alone is not a reason to use this label.
4. **`needs-triage` → `wontfix`**: Out of scope (for example, explicitly deferred v2 scope or unsupported request) or declined. Close with a brief explanation.

When transitioning out of `needs-triage`, remove `needs-triage` and apply the destination label. If a `needs-info` issue receives the requested details, return it to `needs-triage` (or directly to `ready-for-agent` / `ready-for-human` once evaluated).

Record decisions from a design discussion on the issue. If work is now scoped and unblocked, replace `ready-for-human` with `ready-for-agent` and release the claim for handoff. Apply `human-review-required` **before** making work eligible if a holdout is expected or a maintainer requests review. Preserve it across triage changes.

For example, a specified breaking parser upgrade can be `ready-for-agent` + `human-review-required`. An undecided change to strict-mode exit behavior is `ready-for-human` + `human-review-required` until the semantics are settled.

## Before merge: who reviews the implementation?

Copy `human-review-required` from any linked issue to the PR at creation, before handing it to automation. Check the PR, linked issues and current diff again before automated approval or merge. If any carries the flag or the diff touches a holdout below, keep the flag on the PR, remove any stale `automerge:approved`, disable auto-merge and leave review and merge to a human. Never grant `automerge:approved` on these PRs. If the checks cannot be completed, stop automated approval and merge.

The following are mandatory human-review holdouts even if triage missed the label:

- **CI, workflows, and repo automation**: `.github/**`
- **Package sources and feed config**: Cargo registries, git dependency sources, `.cargo/config.toml`, `.npmrc`, or other package source configuration
- **Breaking Rust ↔ TypeScript contracts**: breaking changes to the canonical JSON Interaction IR, diagnostic codes/severities/spans/fix hints, wasm-bindgen exports, or the SDK API and `src/contracts.ts` in `packages/dax-interact`
- **Test deletions**: removing existing test files or test cases without an explicit human-approved replacement
- **Public CLI interface**: adding, removing, or changing public flags, subcommands, JSON output or exit codes in the native Rust CLI or Node `bin`
- **Major dependency bumps**: major-version upgrades to Cargo (including `dax-core` and wasm-bindgen) or npm dependencies, including breaking pre-1.0 minor upgrades
