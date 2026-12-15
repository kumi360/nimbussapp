# Nimbus — Start Here (Mandatory Agent Onboarding)

Read this file, [REUSE-MAP.md](REUSE-MAP.md), and [ARCHITECTURE-DELTA.md](ARCHITECTURE-DELTA.md) **before writing any code or creating a plan** in `kumi360/nimbussapp`. These rules apply identically to every coding, review, and testing agent — whether launched from OpenBot or directly inside Nimbus (Claude Code, Codex, Gemini/Antigravity, Cursor, Grok, Kimi).

Nimbus is forked from Codync `v2.59.1` (`upstream-v2.59.1`). This repository **already contains** both the complete contributor docs (`docs/`, 146 Markdown files) and the complete `codync.dev/docs` user manual (`web/content/docs/*.mdx`, 25 MDX pages + `web/app/docs/pages.ts`). Do not rewrite docs from scratch or build features that already exist in `host/` or `apps/`.

## 1. Nimbus Scope, Identity & Non-Negotiable Boundaries

- **Active platforms**: `host/` (Rust daemon, macOS + Linux for Fly.io), `apps/desktop/` (macOS Electron), `apps/ios/` (iOS SwiftUI), and `private-relay/` (self-hosted E2EE WebSocket relay).
- **Explicitly out of scope** (never update or keep in parity unless explicitly asked): `apps/android/`, Windows/Linux desktop packaging, `cloud/` (Cloudflare Workers / Clerk), `web/` marketing screenshots, PostHog analytics, and `cua-driver`.
- **Hard Rule #1 — Remote/Server Agents ONLY (Zero Local Client Bots)**: All bots, coding agents, routines, workflows, memories, and AI provider credentials live exclusively on the central server brain (Mac Mini now → Fly.io later, plus explicitly provisioned isolated server fixtures for tests). Client Macs run in `node` mode only: the role is decided **before** opening agent state or starting services (`lead::ensure`, agent shim, saved bot actors, routines, workflows, usage polls, and provider credential reads are all disabled on client Macs; `host.local` is omitted from the sidebar).
- **Hard Rule #2 — Single-App macOS Permissions (`Nimbus`)**: Users must only ever see and grant macOS Privacy & Security permissions to **one** app (`Nimbus`, `app.nimbus.mac`), never a separate `NimbusScreen` entry.
- **Hard Rule #3 — Headless Brass-Cursor Computer Use**: Replace `cua-driver` with bundled `agent-desktop` in strict headless mode (never move the user's real pointer, steal keyboard focus, or raise windows; no `osascript` mouse/key events).
- **Hard Rule #4 — Zero Upstream Leakage**: No PostHog telemetry or dSYM uploads, no Clerk/Codync Cloud sign-in, no `codync.dev` endpoints, no upstream auto-update or crate-publish triggers.
- **Runtime & Signing Identity** (source of truth: `apps/project.yml` & `apps/desktop/electron-builder.yml`):
  - **Team**: `J4BRDG56S5`
  - **macOS prod / dev**: `app.nimbus.mac` (`Nimbus`, `userData: Nimbus Desktop`, `~/.nimbus-host`, port `19422`, LaunchAgent `app.nimbus.mac.host`, schemes `nimbus`, `app.nimbus.mac`) / `app.nimbus.mac.dev` (`Nimbus Dev`, `userData: Nimbus Desktop Dev`, `~/.nimbus-host-dev`, port `19423`).
  - **iOS prod / dev**: `app.nimbus.client` (display name `Nimbus 2`, App Group `group.app.nimbus.client`, Keychain `app.nimbus.client`, extensions `.LiveActivity`, `.Share`, `.NotificationService`) / `app.nimbus.client.dev` (`Nimbus 2 Dev`, App Group `group.app.nimbus.client.dev`).
- **Host owns the logic**: All bot management, sessions, agent processes, MCP servers, routines, memory, work/threads, and remote node dispatch belong in `host/` (Rust). Desktop and iOS stay thin views + device-only glue.

## 2. Adopted Codync Build & Planning Process (Adapted for Nimbus)

Nimbus adopts Codync's proven engineering loop and strips only the public-OSS, Clerk/Cloudflare, and Android/Win/Linux parts:

1. **Plan First (`docs/plans/nimbus-<id>-<slug>.md`)**: Before coding any non-trivial feature (>40 lines), research `docs/` + real modules and write a compact plan containing: (a) *Sources of truth this builds on* (links only), (b) *Decided* (numbered product invariants), (c) *What the research found* (`| Need | Already there | Gap |` + *Traps*), and (d) *Wire / Host / Client changes + exact pass/fail checks*. Record the 4-line Reuse Receipt in the plan.
2. **Isolated Worktree Sandbox**: Branch every change from `main` in a dedicated git worktree (`git worktree add`). Never edit in a shared checkout. Run headless `npm run dev -- --cdp` (`CODYNC_HEADLESS=1`) and `tools/xcodebuild.sh` into `build/dd`.
3. **Pre-Commit `after-change` Loop** (`.agents/skills/after-change/SKILL.md` / `.claude/workflows/after-change.js`):
   - **Plan**: `node tools/after-change/plan.mjs --base origin/main` deterministically picks `light` / `standard` / `full` tier and exact Playwright/Maestro tests (tier may only be raised, never lowered).
   - **Review + Refutation Verifier**: Independent read-only review (1 reviewer on `light`; 3 parallel lenses *Correctness*, *Completeness*, *Refactor* on `standard`/`full`) followed by a read-only **Verifier** whose job is to refute false positives against the real code.
   - **Fix & Cleanup**: One editor fixes confirmed findings at root cause, applies worthwhile refactors, removes dead code, and rebuilds once.
   - **Real E2E**: Walk changed flows on real apps (headless Playwright + iOS Simulator + headless `agent-desktop` for native macOS UI).
   - **Docs Sync**: Last step on final code — verify every sentence against the diff, mark plan items `**Status: built**`, update `docs/` and `web/content/docs/*.mdx` in place, and commit cleanly.

*Reading upstream guides (`docs/guides/dev-app.md`, `docs/guides/test-stack.md`, `docs/guides/development.md`)*: ignore instructions for Clerk `--cloud` / `npm run phone-account`, `cua-driver`, `codync_worktree` Android emulator, Lima Linux / UTM Windows VMs, and `origin/dev`; use `origin/main`, local pairing, macOS + iOS Simulator, and headless `agent-desktop`.

## 3. Universal Coding, Review & Testing Contracts

- **Coding Agent**:
  - Work in a clean task worktree branched from `main`.
  - Before writing code, record the 4-line **Reuse Receipt**: (1) `Docs checked`, (2) `Existing code surveyed` (host module, client caller, RPC), (3) `Disposition` (`Reuse as-is` | `Flip default/config` | `Extend existing module` | `New code` + proof), (4) `Scope & proof` (user action, client/server role, affected platforms, pass condition, test).
  - Keep product logic and validation in `host/`; never weaken existing tests to make a regression pass; never run `git commit --no-verify` or `pkill -f`.
- **Review Agent** (independent — a builder never approves its own change):
  - Read the cited modules and the exact diff at the candidate SHA. Trace one normal path plus restart/error handling.
  - Check host ownership, server-only bot invariant (zero local client brain), single-app TCC, zero PostHog/Clerk/upstream endpoints, generated files (`project.pbxproj` regenerated via `xcodegen`), deleted legacy callers/shims, test assertion changes, wire compatibility, and affected docs.
  - **PASS** requires all applicable assertions and independent proof. **FAIL** names exact `file:line`, user consequence, and smallest discriminating check. Missing or skipped required proof fails the gate.
- **Testing Agent** (independent):
  - Record tested SHA, OS/device role (`server` vs `node`), artifact digest (for packaged tests), selected checks, exit results, retries, and short recording/step log for changed native UI.
  - Exercise both a **fresh profile** and **restart of the same profile** for persistence, using fixture agents on a distinct server (never claim client-role isolation from a local-only test helper).
- **Rollout relaunch**: after any install, upgrade, quit or recovery of a Mac's Nimbus.app, reopen it only with `tools/nimbus-relaunch.sh --role server|device`, run from a gui-domain launchd job on that Mac. A deployment succeeds only when it exits 0, which means a usable on-screen main window plus a usable connection. A process, host health or tray alone never counts. On exit 1, roll back or hand off to an operator; never loop.

| Minimum Tier | Required Proof |
| --- | --- |
| **Light** | Docs-only: `repo-lint.mjs` + link/path checks. Executable policy/tool changes: all self-tests pass. Small code fix (≤40 lines, ≤3 files, 1 area): affected stack build/unit tests + named behavioral test + changed user journey. Small line count never waives role, packaging, or privacy proof. |
| **Standard** | Light + all affected stacks (`host`, `desktop`, `ios`, `private-relay`) + mapped E2E journeys on affected clients + failure & restart/reconnect. Bug fixes require a regression test that fails on old behavior. |
| **Full** | Standard + full applicable desktop Playwright suite + iOS smoke & affected Simulator flows + wire compatibility checks + real signed fresh-install, upgrade, and relaunch evidence for role, packaging, or macOS permission changes. |

## 4. Documentation Ownership Rules (Zero Mess, Zero Drift)

1. **Zero todo, checklist, or worklog files in git**: Live task tracking stays in the app; git holds only current truth (`docs/`, `web/content/docs/`) and feature plans (`docs/plans/nimbus-*.md`).
2. **One fact, one home**:
   - `AGENTS.md` (with `CLAUDE.md` and `GEMINI.md` symlinks + `.cursor/rules/nimbus.mdc`): Always-on contract (≤100 lines, hard cap 110).
   - `docs/nimbus/{START-HERE,REUSE-MAP,ARCHITECTURE-DELTA}.md`: **3 files maximum.** Holds Nimbus invariants, reuse lookup index, and *unshipped* deltas from upstream Codync.
   - `docs/plans/nimbus-<id>-<slug>.md`: Compact pre-code plan per feature; mark `**Status: built**` when shipped.
   - `docs/{architecture,features,design,guides,reference}/`: Evergreen technical truth. When a Nimbus feature ships, update the existing doc **in place** in present tense and delete the obsolete delta bullet from `ARCHITECTURE-DELTA.md`. Never create duplicate pages under `docs/nimbus/`.
   - `web/content/docs/*.mdx`: Evergreen user manual (index in [docs/guides/user-docs.md](../guides/user-docs.md)). Update in the `after-change` `Docs` step for any user-visible change.
