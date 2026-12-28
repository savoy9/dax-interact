# Issue tracker: GitHub

Issues and specs for `savoy9/dax-interact` live as GitHub Issues. Use the `gh` CLI for all operations.

## Issue sources

Issues in this repository enter the tracker from two paths:

- **Vertical-slice tickets (`/to-tickets`)**: Scoped implementation slices created from a spec or PRD, with explicit dependency edges using GitHub's native issue dependencies or `Blocked by #N` lines in the issue body.
- **Direct bug & enhancement reports**: Filed directly on GitHub Issues and triaged into the label workflow defined in `docs/agents/triage-labels.md`.

## Conventions

- **Create an issue**: `gh issue create --title "..." --body "..."`. Use `--body-file` (or a heredoc in POSIX shells) for multi-line bodies.
- **Read an issue**: `gh issue view <number> --comments`, inspecting labels and comments (or `--json number,title,body,labels,comments`).
- **List issues**: `gh issue list --state open --json number,title,body,labels,comments --jq '[.[] | {number, title, body, labels: [.labels[].name], comments: [.comments[].body]}]'` with appropriate `--label` and `--state` filters.
- **Comment on an issue**: `gh issue comment <number> --body "..."`
- **Apply / remove labels**: `gh issue edit <number> --add-label "..."` / `--remove-label "..."`
- **Close**: `gh issue close <number> --comment "..."`

Infer the repo from `git remote -v` (`savoy9/dax-interact`); `gh` does this automatically when run inside a clone, or pass `--repo savoy9/dax-interact`.

## Claiming work

These rules apply to every session, including ones the user starts by hand.

- **An assignee means claimed.** Claim before any work on an issue, including implementing, design or grilling discussion, or queuing it behind other work: `gh issue edit <n> --add-assignee @me`. All sessions run as `@savoy9`, so also comment with the session name (and branch, if any); the comment says who holds the claim.
- **Another session's claim**: don't start work on the issue; ask the user.
- **Release** when you stop without finishing or want to hand the issue to the software factory: `gh issue edit <n> --remove-assignee @me`, with a short comment. The factory skips assigned issues for both triage and building.
- **PRs**: `factory` marks automation ownership, not merge permission. Its own PRs get the label; add it to another PR only to hand that PR to automation. Link the issue with `Fixes #N` (`Part of #N` for partial work) rather than copying `human-review-required` at creation. Follow the [pre-merge gate](triage-labels.md#before-merge-who-reviews-the-implementation): the PR label signals readiness and always blocks automated approval and merge. Its absence never clears a hold.
- **Stale claims** (no activity for 3 days) are reported by the factory's weekly retro and never released automatically.

## Dependent issues

Build dependent `ready-for-agent` slices as one linear GitHub-native PR stack, prerequisites first even when dependencies branch. Respect [claims and ownership](#claiming-work) and explicit stops throughout.

### Ready to start

Every open blocker must be implemented by a pushed `factory` PR lower in the same stack. The current top must also be a `factory` PR. Base the next slice on its latest pushed head. Assess the top and each prerequisite against what the slice needs:

- **Tightly coupled:** Normally wait for [CI and independent review](#ci-and-independent-review) to pass on the current heads, with no conflicts or unresolved threads.
- **Loosely coupled:** Work such as skills, docs or examples can start before those checks settle if the pushed parent already provides the needed behavior and the work does not depend on an open design decision.

Record the parent SHA and any provisional assumptions on the issue or PR. Human review alone need not delay the start.

### Final validation

Before declaring a layer ready for review:

1. Verify that each parent's current pushed head is an ancestor of its child's pushed head. If needed, sync bottom-up through that layer and recheck ancestry.
2. Resolve provisional assumptions against the final lower-layer contracts. Rerun all affected checks, examples and packaging tests against those contracts and require them to pass.
3. Record the results on the PR with the exact parent and child head SHAs.

Repeat validation for affected layers whenever a relevant lower contract changes, even if the child diff is unchanged.

Apply the [review gate](triage-labels.md#before-merge-who-reviews-the-implementation) as each layer becomes ready. Merge only the approved, ready prefix manually, bottom-up, using GitHub's native stack merge. If it cannot land just those layers, stop. Never use `gh pr merge` or auto-merge for a stack.

## CI and independent review

Run full GitHub CI (`rust` and `sdk`) on **every pushed head**, including repairs and restacks. Require green results for that exact head. Local checks and prior runs cannot substitute for them.

Get one comprehensive independent automated review per layer. On subsequent heads, independently review only the delta since the last verified review and affected contracts, including interactions with changes in the base. For each review, record the base and head SHAs, coverage, findings and dispositions on the PR.

For a mechanical restack, run `git range-diff oldBase..oldHead newBase..newHead`. Record all four SHAs, the comparison and the changed-base interaction checks on the PR. Reuse review evidence only for changes verified equivalent in the new context. Review any changed or uncertain portions and revalidate affected contracts. Equivalence never carries over CI or formal approvals; verify all required approvals against the current head.

## Factory repairs

On `factory` PRs, automatically investigate new findings and repair reproducible, in-scope defects unless an explicit stop applies. A finding blocks review only if it demonstrates a defect, regression or unmet acceptance criterion. For each actionable nonblocking root cause, search open and closed GitHub issues, reuse a matching issue or file one scoped follow-up, and link that issue in each related thread's disposition. Reply to each thread with evidence and a disposition (fixed, duplicate, deferred or not applicable), linking duplicates to the original. Resolve threads when addressed and authorized; all mandatory gates still apply.

Batch fixes locally. Validate the settled batch, push it once, then sync affected dependents once in bottom-up order. Each new head follows the [CI and independent review](#ci-and-independent-review) rules.

Record failed repairs on the PR by root cause, not as a PR-wide count. Reviews, syncs and repairs for unrelated defects do not consume a defect's attempts. Stop and escalate to the maintainer after two failed repairs of the same defect, or sooner if semantics are ambiguous, scope would expand materially or cumulative cost is excessive. Include the reproduction, attempted fixes and remaining blocker.

## Pull requests as a triage surface

**PRs as a request surface: no.** _(Set to `yes` if this repo treats external PRs as feature requests; `/triage` reads this flag.)_

When set to `yes`, PRs run through the same labels and states as issues, using the `gh pr` equivalents:

- **Read a PR**: `gh pr view <number> --comments` and `gh pr diff <number>` for the diff.
- **List external PRs for triage**: `gh pr list --state open --json number,title,body,labels,author,authorAssociation,comments` then keep only `authorAssociation` of `CONTRIBUTOR`, `FIRST_TIME_CONTRIBUTOR`, or `NONE` (drop `OWNER`/`MEMBER`/`COLLABORATOR`).
- **Comment / label / close**: `gh pr comment`, `gh pr edit --add-label`/`--remove-label`, `gh pr close`.

GitHub shares one number space across issues and PRs, so a bare `#42` may be either: resolve with `gh pr view 42` and fall back to `gh issue view 42`.

## When a skill says "publish to the issue tracker"

Create a GitHub issue in `savoy9/dax-interact`.

## When a skill says "fetch the relevant ticket"

Run `gh issue view <number> --comments`.

## Wayfinding operations

Used by `/wayfinder`. The **map** is a single issue with **child** issues as tickets.

- **Map**: a single issue labelled `wayfinder:map`, holding the Notes / Decisions-so-far / Fog body. `gh issue create --label wayfinder:map`.
- **Child ticket**: an issue linked to the map as a GitHub sub-issue (`gh api` on the sub-issues endpoint). Where sub-issues aren't enabled, add the child to a task list in the map body and put `Part of #<map>` at the top of the child body. Labels: `wayfinder:<type>` (`research`/`prototype`/`grilling`/`task`). Once claimed, the ticket is assigned to the driving dev.
- **Blocking**: GitHub's **native issue dependencies**, the canonical, UI-visible representation. Add an edge with `gh api --method POST repos/savoy9/dax-interact/issues/<child>/dependencies/blocked_by -F issue_id=<blocker-db-id>`, where `<blocker-db-id>` is the blocker's numeric **database id** (`gh api repos/savoy9/dax-interact/issues/<n> --jq .id`, _not_ the `#number` or `node_id`). GitHub reports `issue_dependencies_summary.blocked_by` (open blockers only). Where dependencies aren't available, fall back to a `Blocked by #N` line at the top of the child body.
- **Frontier query**: list the map's open children (`gh issue list --state open`, scoped to the map's sub-issues / task list). Skip assigned children and any whose open blockers do not all meet the [stack prerequisites](#dependent-issues). First in map order wins.
- **Claim**: `gh issue edit <n> --add-assignee @me`, the session's first write, followed by the claim comment (see [Claiming work](#claiming-work)).
- **Resolve**: `gh issue comment <n> --body "<answer>"`, then `gh issue close <n>`, then append a context pointer (gist + link) to the map's Decisions-so-far.
