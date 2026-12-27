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

Build dependent `ready-for-agent` slices as one linear GitHub-native PR stack, prerequisites first even when dependencies branch. A layer is ready to build on when its current head has a clean automated review, green `rust` and `sdk` checks, and no conflicts or unresolved threads.

An open blocker is satisfied only if a lower PR in the same stack implements it and is ready to build on. Once every blocker is satisfied and the current top is ready to build on, base the next PR on that top without waiting for human review.

Apply the [review gate](triage-labels.md#before-merge-who-reviews-the-implementation) to each layer and batch human review requests across the stack. Land bottom-up using only GitHub's stack merge, never `gh pr merge` or auto-merge.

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
