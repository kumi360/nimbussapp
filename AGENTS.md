# Repository Guidelines (Nimbus)

## Nimbus Scope & Hard Invariants (MANDATORY — Every Harness)

- **Read first**: [docs/nimbus/START-HERE.md](docs/nimbus/START-HERE.md), [docs/nimbus/REUSE-MAP.md](docs/nimbus/REUSE-MAP.md), and [docs/nimbus/ARCHITECTURE-DELTA.md](docs/nimbus/ARCHITECTURE-DELTA.md). Both contributor docs (`docs/`) and the full user manual (`web/content/docs/*.mdx`, same source as `codync.dev/docs`) are already in this repo.
- **Active scope (Marginal-on-Cody commercial pilot)**: `host/` (Rust, macOS + Linux server/Fly.io), clients for macOS (`apps/desktop/`), iOS/iPadOS (`apps/ios/`), and Android (`apps/android/`), self-operated Marginal-on-Cody Cloudflare Workers (`cloud/`, `relay/` — separate from `private-relay/`), and `private-relay/` (self-hosted E2EE WebSocket relay). Out of scope unless explicitly requested: Windows/Linux desktop feature work, builds, packaging, VMs, parity checks, and release gates (keep Linux server, relay, build, and CI infrastructure available); `web/` marketing parity; PostHog analytics; upstream Codync Cloud/`codync.dev` deploys; and `cua-driver`.
- **Hard Rule #1 — Remote/Server Agents ONLY**: All bots and coding agents run exclusively on the central server brain (Fly.io for customers, local servers for development, or an explicitly provisioned dev/E2E server fixture). Client Macs run in `node` mode only: decide the role before opening agent state or starting services — zero local starter bots, zero `lead::ensure`, zero local routines/workflows, zero provider credential reads on client Macs, and omit `host.local` from the sidebar.
- **Hard Rule #2 — Single-App `Nimbus` TCC & Headless `agent-desktop`**: macOS Privacy & Security must show only one app (`Nimbus`, `app.nimbus.mac`), never a separate `NimbusScreen` entry. All native GUI automation uses bundled headless brass-cursor `agent-desktop` (never `cua-driver`, `osascript` mouse/key events, or anything that moves the user's real cursor or steals focus).
- **Hard Rule #3 — Zero Upstream Leakage**: Never add or re-enable PostHog telemetry/dSYM uploads, upstream Clerk/Codync Cloud sign-in, `codync.dev` endpoints/domains/databases, or upstream auto-update/release triggers; self-operated `cloud/` and `relay/` Workers use only self-owned bindings and never deploy to upstream Codync.

## Pre-Code Plan, Ponytail Ultra & Reuse-First Gate (MANDATORY)

- **Ponytail workflow (zero bypasses for all phases)**: Every change runs `Ponytail Mode: ultra` through `Planning` → `Coding` → `Testing` → `/ponytail-review` → `Verdict: Ship.` with zero bypasses for any phase, an independent test role (builders never write or run their own tests; an equal-or-stronger independent tester owns all verification), and max two rounds total per release across all agents (UI/UX requires both review rounds by the latest Astra model; fixes/rebuilds never reset the count).
- **5-line gate (Ponytail Cody-Reuse Gate)**: Record in every plan/PR before coding: `Ponytail Mode: ultra`, `Cody files inspected`, `YAGNI cuts`, `Diff/dep budget`, and `Shortcuts`. Any intentional shortcut with a known limit requires an inline `shortcut: <ceiling>, <upgrade>` comment.
- **One-time Ponytail install (pinned outside repo, no vendoring)**: Pin `DietrichGebert/ponytail` `v5.4.0` (MIT) outside this repo — never vendor it here:
  - Codex: `codex plugin marketplace add DietrichGebert/ponytail` then `codex plugin add ponytail@ponytail` (from `DietrichGebert/ponytail` `v5.4.0`).
  - Claude Code: `claude plugin marketplace add DietrichGebert/ponytail` then `claude plugin install ponytail@ponytail` (from `DietrichGebert/ponytail` `v5.4.0`).
  - Antigravity: `agy plugin install <local directory>` (external `v5.4.0` checkout); global skills: `npx skills add DietrichGebert/ponytail --skill '*' --global`.
  - Config: `~/.config/ponytail/config.json` with `{"defaultMode":"ultra"}` and `export PONYTAIL_MAP_CHARS=6000`.

- For any non-trivial change (>40 lines or new behavior), write a compact Codync-pattern plan in `docs/plans/nimbus-<id>-<slug>.md` before coding (`Sources of truth`, `Decided`, `| Need | Already there | Gap |`, `Traps`, and pass/fail checks). Mark it `**Status: built**` in the same change that ships it.
- Start with the actual Codync implementation. Reuse it wherever it works, extend only the demonstrated gap, and remove redundant parallel implementations. Before coding, record a **4-line Reuse Receipt** in the plan or PR description:
  1. **Docs checked**: exact `docs/` and `web/content/docs/*.mdx` pages read.
  2. **Existing code surveyed**: exact `host/` (*Host owns the logic*) and `apps/` modules/RPCs inspected.
  3. **Disposition**: `Reuse as-is` | `Flip default/config` | `Extend existing module` | `New code (prove why existing code cannot satisfy it)`.
  4. **Scope & proof**: user action, client/server role, single-app TCC & zero-leakage check, automated tests + real UI verification planned.

## Host Owns the Logic & Module Layout

- `host/` (Rust) owns bot management, sessions, agent processes, MCP servers/connectors, routing, routines, memory, work/threads, validation, and remote node dispatch. `apps/desktop/` (macOS Electron/React/TS), `apps/ios/` (iOS/iPadOS SwiftUI, `CodyncKit`/`CodyncUI`), and `apps/android/` (Android) render state and send intents only — never duplicate host logic in clients ([ownership rules](docs/architecture/overview.md#host-owns-the-logic)).
- `cloud/` and `relay/`: self-operated Marginal-on-Cody Cloudflare Workers (self-owned bindings only; separate from `private-relay/`). `private-relay/`: self-hosted single-process E2EE WebSocket relay (`node:sqlite`, tests in `private-relay/test/`).
- `docs/`: evergreen technical truth + `docs/nimbus/` (3-file overlay cap) + `docs/plans/`. `web/content/docs/`: evergreen user manual. Never commit todo/checklist/worklog files.

## Build, Test, and End-to-End Commands

Run from the task worktree root (unless changing directory); builders never write or run tests — the independent tester runs verification commands:

- **Xcode project**: `xcodegen generate --spec apps/project.yml` after editing `apps/project.yml`; never hand-edit `project.pbxproj`. Keep Apple builds in `build/dd` via `tools/xcodebuild.sh` ([build cache](docs/guides/xcode-build-cache.md)).
- **Rust host**: `cd host && cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace` (or `cargo nextest run --workspace`).
- **Desktop (macOS)**: `cd apps/desktop && npm ci && npm run typecheck && npm run lint && npm test`. Run isolated headless sandbox with `npm run dev -- --cdp` (`node tools/native-host.mjs dev` first after host changes) and Playwright `npm run e2e -- <specs>`.
- **iOS / iPadOS**: `cd apps/ios && swiftlint lint --strict` and `cd apps/ios/Kit && ../../../tools/xcodebuild.sh test -scheme CodyncKit-Package -destination 'platform=iOS Simulator,name=<iPhone>' -derivedDataPath ../../../build/dd`.
- **Android & Workers (`cloud/`, `relay/`)**: run Android emulators on the designated emulator host; run both local Worker typecheck and test suites without deploying upstream.
- **Private relay**: `cd private-relay && npm ci && npm run typecheck && npm test`.
- **Repository gates**: `node tools/repo-lint.mjs` and `node tools/after-change/plan.mjs --base origin/main`.

## Language, UI & Clean Code Rules

- **Indentation & naming**: 4 spaces for Swift (`UpperCamelCase`) and Rust (`snake_case.rs`), 2 spaces for TypeScript (`kebab-case.ts`). See [file structure](docs/architecture/file-structure.md).
- **Swift 6**: strict concurrency (`@Observable`, structured `async/await`, no Combine/`ObservableObject`/`@unchecked Sendable`).
- **Rust 2024**: `rustfmt`, Clippy pedantic (`-D warnings`), no `unwrap()` outside tests, log errors as `error = format!("{e:#}")`, use `LockExt::locked()`.
- **TypeScript & UI**: strict types, zero `any`, reuse shared components (`CodyncUI`/`CodyncKit`, `apps/desktop/src/renderer/components/`), follow [ui-conventions.md](docs/design/ui-conventions.md) and [visual-language.md](docs/design/visual-language.md). Keep macOS, iOS, iPadOS, and Android shared features consistent; note platform-only changes.
- **Clean code**: reuse before writing, one responsibility per module, short single-purpose functions, enums over flags, no dead code or swallowed errors, delete legacy paths instead of carrying shims ([clean code](docs/guides/clean-code.md)).

## Worktrees, Pre-Commit `after-change` Loop & Contracts

- Make every change (including docs) in its own branch and separate git worktree branched from `main`; never edit in a shared checkout or discard/reformat others' hunks. Stop processes only by port/PID (`node tools/stop-port.mjs <port>` / `--sandbox`), never `pkill -f`.
- Before committing code, run Nimbus's adapted **`after-change`** loop (`.agents/skills/after-change/SKILL.md` or `.claude/workflows/after-change.js`) under `Ponytail Mode: ultra` (zero bypasses, max two rounds): deterministic tier/test selection (`tools/after-change/plan.mjs --base origin/main`) → independent read-only Review + adversarial Refutation Verifier (`/ponytail-review` → `Verdict: Ship.`) → 1-pass Fix & rebuild → independent real E2E (headless Desktop Playwright, iOS/iPadOS Simulator, Android emulator on the designated emulator host, headless `agent-desktop`, local `cloud/` + `relay/` Worker suites) → final code-checked Docs commit. Full Coding/Review/Testing contracts live in [docs/nimbus/START-HERE.md](docs/nimbus/START-HERE.md).
- **Honesty & proofs**: builds and unit tests never substitute for real UI E2E; builders never write/run their own tests or approve their own changes; missing or skipped required proof fails the gate. Never run `git commit --no-verify`.

## Commits & Documentation Discipline

- **Conventional Commits** (`.githooks/commit-msg`): `type(scope): subject`, types `feat|fix|refactor|perf|docs|test|build|ci|chore|merge`, scopes `nimbus|ios|desktop|host|relay|docs|ci|tools`, imperative lowercase subject ≤ 72 chars, no trailing period, blank line before body, English only.
- **One fact, one home**: update existing pages in `docs/` and `web/content/docs/*.mdx` in place when behavior changes, and remove superseded bullets from `docs/nimbus/ARCHITECTURE-DELTA.md`. Keep `AGENTS.md` under 100 lines (`tools/repo-lint.mjs` fails past 110); `CLAUDE.md` and `GEMINI.md` are symlinks to `AGENTS.md`.
