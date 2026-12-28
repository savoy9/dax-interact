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
| `human-review-required` | `#b60205` | Human review and manual merge required. On PRs, also ready for maintainer review now. |
| `automerge:approved` | `#5319e7` | Approved by automated review for auto-merge (non-holdout PRs)     |
| `factory`            | `#0b7285` | Software factory owns the PR; review and merge gates still apply |

## Before implementation: can an agent open a PR?

Triage leaves claimed (assigned) issues alone; see [Claiming work](issue-tracker.md#claiming-work).

Every newly filed or unlabelled issue starts in `needs-triage` and is routed to one mutually exclusive outcome:

1. **`needs-triage` → `needs-info`**: Required context is missing (for example, no reproducing `.dax` query or schema fixture, ambiguous expected rewrite/diagnostic behavior, or an unsettled product question). Leave a concise comment asking for the missing details.
2. **`needs-triage` → `ready-for-agent`**: Scope and acceptance criteria are clear, decisions are settled and no blockers remain except unfinished prerequisite issues. These determine [build order](issue-tracker.md#dependent-issues), not triage eligibility. Mandatory human PR review does not block implementation.
3. **`needs-triage` → `ready-for-human`**: Identify the decision or action an agent cannot take, such as choosing semantics or resolving a boundary question. A future PR review alone is not a reason to use this label.
4. **`needs-triage` → `wontfix`**: Out of scope (for example, explicitly deferred v2 scope or unsupported request) or declined. Close with a brief explanation.

When transitioning out of `needs-triage`, remove `needs-triage` and apply the destination label. If a `needs-info` issue receives the requested details, return it to `needs-triage` (or directly to `ready-for-agent` / `ready-for-human` once evaluated).

Record decisions from a design discussion on the issue. Once the issue meets the criteria above, replace `ready-for-human` with `ready-for-agent` and release the claim for handoff. At triage, apply `human-review-required` **before** making work eligible if a holdout is expected or a maintainer requests review. A maintainer may also set it directly. It does not block coding. Agents must never remove it from an issue.

For example, a specified breaking parser upgrade can be `ready-for-agent` + `human-review-required`. An undecided change to strict-mode exit behavior is `ready-for-human` + `human-review-required` until the semantics are settled.

## Before merge: who reviews the implementation?

**Review requirement.** Before any automated approval or merge, check the PR and every linked issue (including non-closing references) for `human-review-required`, check for explicit maintainer requests and `Held for human review: <reason>` comments, and compare the current diff with the holdouts below. Each is an independent hold. A present PR label always holds the PR; a missing label never clears a hold. If any check cannot be completed, stop automated approval and merge. If any hold applies, remove any stale `automerge:approved`, disable auto-merge and leave review and merge to a human. Never grant `automerge:approved` or auto-merge a held PR.

Link the issue in the PR description with `Fixes #N` for completed work or `Part of #N` for partial work. Check both in the body even when GitHub reports no closing references, as on stacked PRs. You may also note the review reason there.

**Review readiness.** Do not copy `human-review-required` to the PR at creation. The factory (or the owning session outside the factory) adds it only to held PRs ready for human review. The current head must pass [CI and independent review](issue-tracker.md#ci-and-independent-review) with no blocking findings, conflicts or unresolved threads. Readiness is not approval: require explicit human approval for each held PR before merge and respect all explicit stops.

**Stacked PRs.** Starting at the bottom, check each layer independently for [final validation](issue-tracker.md#final-validation) and review readiness. Stop at the first unready layer. Immediately label every held PR in this contiguous ready prefix for human review and manual bottom-up merge. Never wait for upper layers or drafts.

Record any hold not covered by a linked issue label or a diff holdout in a `Held for human review: <reason>` PR comment. If readiness lapses, including when fixes are needed or new substantive commits land, remove the PR label **only after** confirming a linked issue carries the label, the diff touches a holdout, or that comment exists. If none applies, post the comment first. A clean merge of `main` or a verified equivalent restack alone does not remove the label or waive current-head checks and approvals.

The following are mandatory human-review holdouts even if triage missed the label:

- **CI, workflows, and repo automation**: `.github/**`
- **Package sources and feed config**: Cargo registries, git dependency sources, `.cargo/config.toml`, `.npmrc`, or other package source configuration
- **Breaking Rust ↔ TypeScript contracts**: breaking changes to the canonical JSON Interaction IR, diagnostic codes/severities/spans/fix hints, wasm-bindgen exports, or the SDK API and `src/contracts.ts` in `packages/dax-interact`
- **Test deletions**: removing existing test files or test cases without an explicit human-approved replacement
- **Public CLI interface**: adding, removing, or changing public flags, subcommands, JSON output or exit codes in the native Rust CLI or Node `bin`
- **Major dependency bumps**: major-version upgrades to Cargo (including `dax-core` and wasm-bindgen) or npm dependencies, including breaking pre-1.0 minor upgrades
