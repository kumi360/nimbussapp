---
name: after-change
description: Review, fix, clean up, and end-to-end test a finished Nimbus code change before commit. Use after affected tests pass or when explicitly asked to run the after-change workflow.
---

# After change (Nimbus)

Run Nimbus's review → fix → E2E → docs workflow using any harness's available subagents and headless testing tools. This is an instruction-driven skill; it does not require Claude Code.

## Scope and inputs

Resolve the repository root from the current working directory. Read `AGENTS.md`, `docs/nimbus/START-HERE.md`, and `docs/guides/clean-code.md#after-every-change-review-e2e-cleanup`, plus instructions for the affected directories. Resolve all repository paths against that root.

Accept ordinary language or an object with:

- `change`: what changed and which flows to walk; default to this task's committed and uncommitted work.
- `base`: comparison ref, default `origin/main`.
- `tier`: `light`, `standard`, or `full` (may raise a lower tier; `plan.mjs` never lowers a computed tier); `atLeast` raises a lower tier.

Record the absolute worktree path, base commit, owned files/hunks, relevant tests already run, and changed user flows. Inspect `git diff <base>` and `git status --short`, including new files. The diff is candidate scope, not permission to change other agents' work. Do not reset or stash work to obtain a clean diff.

## Plan

Run `timeout 120 node tools/after-change/plan.mjs --base <base>` (plus `--tier <tier>` or `--at-least <tier>` when given) from the worktree and follow the JSON it prints: the tier, the review shape (`single` or `panel`), and the e2e plan (`walk`, `platforms`, `wholeSuite`, `specs`, `maestro`). If the script fails, use the `full` tier. When `walk` is false (docs, policy, tools, `private-relay/`), report E2E as `not_run` with the plan's reason and launch no app. Finish prerequisite tests before reviewing code, or explicitly report why they cannot run.

Every step and shell command has a time limit (`timeout <seconds>` around builds/tests). Stop processes only by port or PID (`node tools/stop-port.mjs <port>`, `--sandbox` for the worktree's `npm run dev`, or `kill <pid>`), never `pkill -f`.

## Review

In the light tier (`review: single`) one independent read-only reviewer covers all three focuses below. Otherwise use three read-only subagents in parallel when delegation is available; otherwise perform the three reviews yourself and disclose the fallback. A builder never approves its own change.

Give every reviewer the same absolute worktree, base commit, owned scope, change description, and relevant repository instructions. They must not edit, commit, start apps, or spawn further agents.

| Reviewer | Focus |
| --- | --- |
| Correctness | Concrete bugs, regressions, error handling, security, server-only bot invariant (zero local client bots/agents on client Macs), single-app `Nimbus` TCC, zero PostHog/Clerk/`codync.dev` leakage, and compatibility with older hosts/clients (`docs/reference/compatibility.md`). |
| Completeness | All in-scope Nimbus surfaces (`host/`, macOS desktop, iOS/iPadOS, Android, `cloud/`, `relay/`, `private-relay/` — never demand Windows/Linux desktop, PostHog, or Clerk parity), missing behavioral tests, and unapproved lint exceptions. Stale docs and the user manual are the Docs step's (except in a docs-only diff). |
| Refactor | Responsibility splits, large files that split cleanly, long functions, layer leaks (*Host owns the logic*), missed reuse (`docs/nimbus/REUSE-MAP.md`), and Swift 6 / Rust 2024 / strict TypeScript conventions. Only suggestions worth their diff. |

Each finding includes file, line when available, severity (`high`, `medium`, `low`), summary, concrete failure scenario (or cost of leaving a refactor), and suggested fix. Empty results are valid. Style preferences alone are not defects.

After all reviews finish, have a read-only **Verifier** try to refute each correctness/completeness finding against the code. Deduplicate findings; return `confirmed` and `refuted`, with evidence or reasons. Unsupported claims are refuted rather than silently promoted to bugs. Keep refactor suggestions separate.

## Fix and cleanup

Assign one editor ownership of the scoped files/hunks, or do the editing yourself. Preserve other agents' edits. Reviewers remain read-only, and subagents never commit or merge.

In the light tier, run this pass only for a confirmed finding. In one pass, fix confirmed findings at their root cause, apply worthwhile refactors, and clean up the change's own dead code, duplication, unclear names/comments, and unused imports. Run the affected builds/tests after the edits. Do not proceed to app E2E with an unresolved build/test failure.

## E2E

Give one independent tester (or yourself) the final change, exact flows, and the plan's e2e part.

- Stop only this task's old app/host processes before rebuilding or installing. Never stop production Nimbus, Nimbus Dev, or another session's sandbox.
- Prefer isolated headless `npm run dev -- --cdp` in `apps/desktop` in the change's worktree (without Clerk or Codync Cloud). When `host/` is unchanged, reuse a compatible built host through `CODYNC_HOST_BIN`. Keep Apple build output in this checkout's `build/dd` via `tools/xcodebuild.sh`.
- Walk changed flows on real apps:
  - **macOS Desktop**: Playwright (`timeout 1200 npm run e2e -- <specs>` against `npm run dev -- --cdp`, or `timeout 3000 npm run e2e` when `wholeSuite` is true). Native macOS GUI steps use headless brass-cursor `agent-desktop` only (never move the user's real cursor, steal keyboard focus, or raise windows).
  - **iOS**: pair the worktree's iOS Simulator locally with the sandbox and run `timeout 1800 node tools/maestro-run.mjs --tags <tags>` under the Maestro lock. Use the designated emulator host for Android.
  - **Workers**: in each affected `cloud/` or `relay/` directory run `npm ci && npm run typecheck && npm test` locally without production credentials.
  - **Host & `private-relay/`**: run host tests one at a time (`cargo test`/`cargo nextest`), and `cd private-relay && npm run typecheck && npm test`.
- Add or update only the spec or flow each changed flow needs. Edit an existing test only when it matches an intentional behavior change (and cite why); otherwise a failing test is a regression.
- Record `platform`, `flow`, `result` (`pass`, `fail`, `preexisting`, `not_run`), tested SHA, role (`server` vs `node`), and observed evidence. Use `preexisting` only with one piece of evidence (same spec failing on latest `main` run or a single rerun). Missing or skipped required proof fails the gate.

Fix change-caused E2E failures in at most one fix/retest round and walk only the failed flows again.

## Docs

Last, on the final code, one docs editor (or yourself) reads the diff and updates what it made stale: `docs/` (update evergreen pages in place; mark shipped `docs/plans/nimbus-*.md` parts `**Status: built**`; delete superseded bullets from `docs/nimbus/ARCHITECTURE-DELTA.md`), `web/content/docs/*.mdx` for user-visible changes (`docs/guides/user-docs.md`), and `AGENTS.md` only if a pointer or rule changed (keeping it ≤ 100 lines). Check every sentence against the final code. Commit only doc files as one `docs: …` commit (never `--no-verify`), or report `none` and which docs were checked. Skip when `docsOnly` is true, after an unfinished fix pass, or with an E2E failure left.

## Report and handoff

Report:
- **Review**: confirmed findings and disposition; refuted findings and why; incomplete review work.
- **Fix**: fixes/cleanup/refactors applied, suggestions skipped and why, builds/tests and results.
- **E2E**: each check's platform, flow, role, result, and evidence; checks not run and why.
- **Docs**: the docs commit and files, or why no doc changed or the step was skipped.
- **Next**: readiness to commit/PR into `main`, any unresolved failures, and any task-owned processes still running.

Only after the branch is pushed/merged: stop this worktree's sandbox (`node tools/stop-port.mjs --sandbox`), verify nothing remains, leave the worktree, and clean up the worktree and branch from the main checkout.
