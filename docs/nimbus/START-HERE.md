# Nimbus — Start Here (Mandatory Agent Onboarding)

Read this file, [REUSE-MAP.md](REUSE-MAP.md), and [ARCHITECTURE-DELTA.md](ARCHITECTURE-DELTA.md) **before writing any code or creating a plan** in `kumi360/nimbussapp`. These rules apply identically to every coding, review, and testing agent — whether launched from OpenBot or directly inside Nimbus (Claude Code, Codex, Gemini/Antigravity, Cursor, Grok, Kimi).

Nimbus is forked from Codync `v2.59.1` (`upstream-v2.59.1`). This repository **already contains** both the complete contributor docs (`docs/`, 146 Markdown files) and the complete `codync.dev/docs` user manual (`web/content/docs/*.mdx`, 25 MDX pages + `web/app/docs/pages.ts`). Do not rewrite docs from scratch or build features that already exist in `host/` or `apps/`.

## 1. Nimbus Scope, Identity & Non-Negotiable Boundaries

- **Active scope (Marginal-on-Cody commercial pilot)**: `host/` (Rust daemon, macOS + Linux server/Fly.io), clients for macOS (`apps/desktop/`), iOS/iPadOS (`apps/ios/`), and Android (`apps/android/`), self-operated Marginal-on-Cody Cloudflare Workers (`cloud/`, `relay/` — separate from `private-relay/`), and `private-relay/` (self-hosted E2EE WebSocket relay).
- **Explicitly out of scope** (unless explicitly requested): Windows/Linux desktop feature work, builds, packaging, VMs, parity checks, and release gates (keep Linux server, relay, build, and CI infrastructure available); `web/` marketing screenshots; PostHog analytics; upstream Codync Cloud/`codync.dev` deployments; and `cua-driver`.
- **Hard Rule #1 — Remote/Server Agents ONLY (Zero Local Client Bots)**: All bots, coding agents, routines, workflows, memories, and AI provider credentials live exclusively on the central server brain (Fly.io for customers, local servers for development, plus explicitly provisioned isolated server fixtures for tests). Client Macs run in `node` mode only: the role is decided **before** opening agent state or starting services (`lead::ensure`, agent shim, saved bot actors, routines, workflows, usage polls, and provider credential reads are all disabled on client Macs; `host.local` is omitted from the sidebar).
- **Hard Rule #2 — Single-App macOS Permissions (`Nimbus`)**: Users must only ever see and grant macOS Privacy & Security permissions to **one** app (`Nimbus`, `app.nimbus.mac`), never a separate `NimbusScreen` entry. Replace `cua-driver` with bundled `agent-desktop` in strict headless mode (never move the user's real pointer, steal keyboard focus, or raise windows; no `osascript` mouse/key events).
- **Hard Rule #3 — Zero Upstream Leakage**: No PostHog telemetry or dSYM uploads, no upstream Clerk/Codync Cloud sign-in, no `codync.dev` endpoints/domains/databases, and no upstream auto-update, deploy, or crate-publish triggers. Self-operated Marginal-on-Cody Workers (`cloud/`, `relay/`) use only self-owned bindings and domains.
- **Runtime & Signing Identity** (source of truth: `apps/project.yml` & `apps/desktop/electron-builder.yml`):
  - **Team**: `J4BRDG56S5`
  - **macOS prod / dev**: `app.nimbus.mac` (`Nimbus`, `userData: Nimbus Desktop`, `~/.nimbus-host`, port `19422`, LaunchAgent `app.nimbus.mac.host`, schemes `nimbus`, `app.nimbus.mac`) / `app.nimbus.mac.dev` (`Nimbus Dev`, `userData: Nimbus Desktop Dev`, `~/.nimbus-host-dev`, port `19423`).
  - **iOS prod / dev**: `app.nimbus.client` (display name `Nimbus 2`, App Group `group.app.nimbus.client`, Keychain `app.nimbus.client`, extensions `.LiveActivity`, `.Share`, `.NotificationService`) / `app.nimbus.client.dev` (`Nimbus 2 Dev`, App Group `group.app.nimbus.client.dev`).
- **Host owns the logic**: All bot management, sessions, agent processes, MCP servers, routines, memory, work/threads, and remote node dispatch belong in `host/` (Rust). Desktop, iOS/iPadOS, and Android stay thin views + device-only glue.

## 2. Adopted Codync Build & Planning Process (Adapted for Nimbus)

Nimbus adopts Codync's proven engineering loop for the Marginal-on-Cody commercial pilot under `Ponytail Mode: ultra` (zero bypasses across `Planning` → `Coding` → `Testing` → `/ponytail-review` → `Verdict: Ship.`, max two rounds total per release), stripping only public-OSS, upstream Codync Cloud/`codync.dev`, and Windows/Linux desktop parts:

0. **One-Time Ponytail Setup (outside repo, no vendoring)**: Install pinned `DietrichGebert/ponytail` `v5.4.0` (MIT) once outside this repo per `AGENTS.md` (Codex/Claude marketplace + `ponytail@ponytail`, `agy plugin install <local directory>`, global skills, `~/.config/ponytail/config.json` `{"defaultMode":"ultra"}`, `PONYTAIL_MAP_CHARS=6000`).
   The staged hook runs `npm ci && npm run typecheck && npm test` in each affected Worker. CI runs both Workers. Local bindings only. Legacy release and npm deploy commands refuse all targets.
   Net growth above 300 lines warns. Above 600, split the change or justify the size in a `ponytail-size-override:` line in the PR body and merge message. Use that full line as `PONYTAIL_SIZE_OVERRIDE` for staged checks.
1. **Plan First (`docs/plans/nimbus-<id>-<slug>.md`)**: Before coding any non-trivial feature (>40 lines), research `docs/` + real modules and write a compact plan containing: (a) *Sources of truth this builds on* (links only), (b) *Decided* (numbered product invariants), (c) *What the research found* (`| Need | Already there | Gap |` + *Traps*), and (d) *Wire / Host / Client changes + exact pass/fail checks*. Record both the 4-line Reuse Receipt and the **5-line gate** (`Ponytail Mode: ultra`, `Cody files inspected`, `YAGNI cuts`, `Diff/dep budget`, `Shortcuts`) in the plan.
2. **Isolated Worktree Sandbox**: Branch every change from `main` in a dedicated git worktree (`git worktree add`). Never edit in a shared checkout. Run headless `npm run dev -- --cdp` (`CODYNC_HEADLESS=1`) and `tools/xcodebuild.sh` into `build/dd`.
3. **Pre-Commit `after-change` Loop** (`.agents/skills/after-change/SKILL.md` / `.claude/workflows/after-change.js`):
   - **Plan**: `node tools/after-change/plan.mjs --base origin/main` deterministically picks `light` / `standard` / `full` tier and exact Playwright/Maestro tests (tier may only be raised, never lowered).
   - **Review + Refutation Verifier (`/ponytail-review` → `Verdict: Ship.`)**: Independent read-only review (1 reviewer on `light`; 3 parallel lenses *Correctness*, *Completeness*, *Refactor* on `standard`/`full`) followed by a read-only **Verifier** whose job is to refute false positives against the real code. Max two rounds total per release across all agents (UI/UX requires both rounds by the latest Astra model; fixes/rebuilds never reset the count).
   - **Fix & Cleanup**: One editor fixes confirmed findings at root cause, applies worthwhile refactors, removes dead code, and rebuilds once.
   - **Real E2E (independent tester)**: Walk changed flows on real apps across affected device families (headless Playwright + headless `agent-desktop` on macOS, iOS/iPadOS Simulator + physical devices, Android emulators on the designated emulator host) and local `cloud/` + `relay/` Worker suites.
   - **Docs Sync**: Last step on final code — verify every sentence against the diff, mark plan items `**Status: built**`, update `docs/` and `web/content/docs/*.mdx` in place, and commit cleanly.

*Reading upstream guides (`docs/guides/dev-app.md`, `docs/guides/test-stack.md`, `docs/guides/development.md`)*: ignore upstream Codync Cloud/`codync.dev` targets, `cua-driver`, Lima Linux / UTM Windows desktop VMs, and `origin/dev`; use `origin/main`, self-operated `cloud/` + `relay/` Workers or `private-relay/`, macOS + iOS/iPadOS + Android (emulators on the designated emulator host), and headless `agent-desktop`.

## 3. Universal Coding, Review & Testing Contracts

- **Coding Agent**:
  - Work in a clean task worktree branched from `main`.
  - Before writing code, record the 4-line **Reuse Receipt** and the **5-line gate** (`Ponytail Mode: ultra`, `Cody files inspected`, `YAGNI cuts`, `Diff/dep budget`, `Shortcuts`); annotate any intentional shortcut with `shortcut: <ceiling>, <upgrade>`.
  - Keep product logic and validation in `host/`; never write or run your own tests (independent test role owns all verification), never bypass any phase, never weaken existing tests, and never run `git commit --no-verify` or `pkill -f`.
- **Review Agent** (independent — a builder never approves its own change; max two rounds total per release, both Astra for UI/UX):
  - Read the cited modules and the exact diff at the candidate SHA. Trace one normal path plus restart/error handling.
  - Check host ownership, server-only bot invariant (zero local client brain), single-app TCC, zero PostHog or upstream Codync Cloud/`codync.dev` endpoints/bindings/deploys (and separation of self-operated `cloud/` + `relay/` Workers from `private-relay/`), generated files (`project.pbxproj` regenerated via `xcodegen`), deleted legacy callers/shims, test assertion changes, wire compatibility, and affected docs.
  - **PASS (`Verdict: Ship.`)** requires all applicable assertions and independent proof. **FAIL** names exact `file:line`, user consequence, and smallest discriminating check. Missing or skipped required proof fails the gate.
- **Testing Agent** (independent — equal or higher capability; owns all test design, writing, and execution):
  - Record tested SHA, OS/device role (`server` vs `node`), affected device families (macOS, iOS, iPadOS, Android — report untested devices/gaps), artifact digest (for packaged tests), selected checks (including local `cloud/` + `relay/` Worker suites when touched), exit results, retries, and short recording/step log for changed native UI.
  - Exercise both a **fresh profile** and **restart of the same profile** for persistence, using fixture agents on a distinct server (never claim client-role isolation from a local-only test helper).
- **Rollout relaunch**: after any install, upgrade, quit or recovery of a Mac's Nimbus.app, reopen it only with `tools/nimbus-relaunch.sh --role server|device`, run from a gui-domain launchd job on that Mac. A deployment succeeds only when it exits 0, which means a usable on-screen main window plus a usable connection. A process, host health or tray alone never counts. On exit 1, roll back or hand off to an operator; never loop.

| Minimum Tier | Required Proof |
| --- | --- |
| **Light** | Docs-only: `repo-lint.mjs` + link/path checks. Executable policy/tool changes: all self-tests pass. Small code fix (≤40 lines, ≤3 files, 1 area): affected stack build/unit tests + named behavioral test + changed user journey. Small line count never waives role, packaging, or privacy proof. |
| **Standard** | Light + all affected stacks (`host`, `desktop`, `ios`, `android`, `cloud`, `relay`, `private-relay`) + mapped E2E journeys on affected clients + failure & restart/reconnect. Bug fixes require a regression test that fails on old behavior. |
| **Full** | Standard + full applicable desktop Playwright suite + iOS/iPadOS smoke & affected Simulator flows + Android emulator checks on the designated emulator host + local `cloud/` + `relay/` Worker suites + wire compatibility checks + real signed fresh-install, upgrade, and relaunch evidence for role, packaging, or macOS permission changes. |

## 4. Documentation Ownership Rules (Zero Mess, Zero Drift)

1. **Zero todo, checklist, or worklog files in git**: Live task tracking stays in the app; git holds only current truth (`docs/`, `web/content/docs/`) and feature plans (`docs/plans/nimbus-*.md`).
2. **One fact, one home**:
   - `AGENTS.md` (with `CLAUDE.md` and `GEMINI.md` symlinks + `.cursor/rules/nimbus.mdc`): Always-on contract (≤100 lines, hard cap 110).
   - `docs/nimbus/{START-HERE,REUSE-MAP,ARCHITECTURE-DELTA}.md`: **3 files maximum.** Holds Nimbus invariants, reuse lookup index, and *unshipped* deltas from upstream Codync.
   - `docs/plans/nimbus-<id>-<slug>.md`: Compact pre-code plan per feature; mark `**Status: built**` when shipped.
   - `docs/{architecture,features,design,guides,reference}/`: Evergreen technical truth. When a Nimbus feature ships, update the existing doc **in place** in present tense and delete the obsolete delta bullet from `ARCHITECTURE-DELTA.md`. Never create duplicate pages under `docs/nimbus/`.
   - `web/content/docs/*.mdx`: Evergreen user manual (index in [docs/guides/user-docs.md](../guides/user-docs.md)). Update in the `after-change` `Docs` step for any user-visible change.
