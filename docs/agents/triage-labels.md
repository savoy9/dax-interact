# Triage Labels

The engineering skills speak in terms of five canonical triage roles. This file maps those roles to the GitHub label strings used in `savoy9/dax-interact`, along with the repository's auto-merge review label and human-only holdout rules.

## Canonical triage role mapping

| Label in mattpocock/skills | Label in our tracker | Color     | Meaning                                             |
| -------------------------- | -------------------- | --------- | --------------------------------------------------- |
| `needs-triage`             | `needs-triage`       | `#d4c5f9` | New issue awaiting triage                           |
| `needs-info`               | `needs-info`         | `#fbca04` | Waiting on clarification or reproduction details    |
| `ready-for-agent`          | `ready-for-agent`    | `#0e8a16` | Scoped and ready for autonomous implementation      |
| `ready-for-human`          | `ready-for-human`    | `#1d76db` | Requires human design, review, or implementation    |
| `wontfix`                  | `wontfix`            | `#ffffff` | Will not be worked on                               |

When a skill mentions a role (e.g. "apply the AFK-ready triage label"), use the corresponding label string from this table.

## Automated PR labels

| Label                | Color     | Meaning                                                           |
| -------------------- | --------- | ----------------------------------------------------------------- |
| `automerge:approved` | `#5319e7` | Approved by automated review for auto-merge (non-holdout PRs)     |
| `factory`            | `#0b7285` | PR is owned by the software factory: it may finish, review and merge it |

## Triage decision flow (`needs-triage` fork)

Triage leaves claimed (assigned) issues alone; see [Claiming work](issue-tracker.md#claiming-work).

Every newly filed or unlabelled issue starts in `needs-triage` and is routed to one mutually exclusive outcome:

1. **`needs-triage` → `needs-info`**: Required context is missing (for example, no reproducing `.dax` query or schema fixture, ambiguous expected rewrite/diagnostic behavior, or an unsettled product question). Leave a concise comment asking for the missing details.
2. **`needs-triage` → `ready-for-agent`**: The issue is tightly scoped with unambiguous acceptance criteria, has no open architectural decisions or unresolved blockers (`Blocked by #N`), and does **not** touch any human-only holdout surface below.
3. **`needs-triage` → `ready-for-human`**: The issue requires human design, semantic-model trade-offs, security/boundary judgment, or modifies any human-only holdout surface below.
4. **`needs-triage` → `wontfix`**: Out of scope (for example, explicitly deferred v2 scope or unsupported request) or declined. Close with a brief explanation.

When transitioning out of `needs-triage`, remove `needs-triage` and apply the destination label. If a `needs-info` issue receives the requested details, return it to `needs-triage` (or directly to `ready-for-agent` / `ready-for-human` once evaluated).

## Human-only holdout surfaces

Pull requests touching any of the following surfaces are **human-only holdouts** — they require human review and must **never** receive `automerge:approved`. Issues whose implementation requires modifying these surfaces should be triaged to `ready-for-human` rather than `ready-for-agent`:

- **CI, workflows, and repo automation**: `.github/**`
- **Package sources and feed config**: Cargo registries, git dependency sources, `.cargo/config.toml`, `.npmrc`, or other package source configuration
- **Breaking Rust ↔ TypeScript contracts**: breaking changes to the canonical JSON Interaction IR, diagnostic codes/severities/spans/fix hints, wasm-bindgen exports, or the SDK API and `src/contracts.ts` in `packages/dax-interact`
- **Test deletions**: removing existing test files or test cases without an explicit human-approved replacement
- **Public CLI interface**: adding, removing, or changing public flags, subcommands, JSON output or exit codes in the native Rust CLI or Node `bin`
- **Major dependency bumps**: major-version upgrades to Cargo (including `dax-core` and wasm-bindgen) or npm dependencies
