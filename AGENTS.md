# Repository Guidelines (Nimbus)

## Nimbus Scope & Reuse-First Gate (MANDATORY)

- **Read first**: [docs/nimbus/START-HERE.md](docs/nimbus/START-HERE.md), [docs/nimbus/REUSE-MAP.md](docs/nimbus/REUSE-MAP.md), and [docs/nimbus/ARCHITECTURE-DELTA.md](docs/nimbus/ARCHITECTURE-DELTA.md). Both the contributor docs (`docs/`) and the full user manual (`web/content/docs/*.mdx`, same source as `codync.dev/docs`) are already in this repo.
- **Active scope**: `host/` (Rust), `apps/desktop/` (macOS Electron), `apps/ios/` (iOS SwiftUI), and `private-relay/`. Do **not** add PostHog telemetry, Codync Cloud/Clerk flows, `cua-driver` usage (use headless brass-cursor `agent-desktop`), or Android/Windows/Linux/`web/` parity updates unless explicitly asked.
- **Before writing any code**, record a 4-line **Reuse Receipt** in your plan or task update:
  1. **Docs checked**: exact `docs/features/*.md`, `docs/architecture/*.md`, and `web/content/docs/*.mdx` pages read.
  2. **Existing code surveyed**: exact `host/` (*Host owns the logic*) and `apps/` modules/RPCs inspected.
  3. **Disposition**: `Reuse as-is` | `Flip default/config` | `Extend existing module` | `New code (prove why existing code cannot satisfy it)`.
  4. **Scope check**: single-app `Nimbus.app` TCC preserved, zero telemetry/upstream endpoints, automated tests + real UI verification planned.

## Project Structure & Module Organization

- `host/`: Rust daemon, ACP integration, SQLite storage, HTTP/SSE API, E2EE channel/relay client, and terminal UI; unit tests live alongside modules in `src/`.
- `apps/ios/`: iPhone app (SwiftUI); widgets in `apps/ios/Widgets/`. `apps/ios/Kit/` holds `CodyncKit` (models, clients, design primitives) and `CodyncUI` (screens and stores); tests in `apps/ios/Kit/Tests/CodyncKitTests/`.
- `apps/desktop/`: macOS desktop app (Electron, React, TypeScript): [docs/architecture/desktop-app.md](docs/architecture/desktop-app.md); styling: [docs/guides/desktop-styles.md](docs/guides/desktop-styles.md).
- `apps/screen-macos`: macOS remote screen helper (being folded into single-bundle `Nimbus.app` per `NB-002`).
- `private-relay/`: self-hosted single-process E2EE WebSocket relay (Node, `node:sqlite`), tests in `private-relay/test/`.
- `docs/`: architecture, feature docs, guides, wire protocol reference, and Nimbus overlay (`docs/nimbus/`). `web/content/docs/`: user manual MDX pages.

## Host Owns the Logic

- Bot management, sessions, agent processes, MCP servers/connectors, routing, routines, memory, work/threads, validation, and anything heavy or shared across clients run in the Rust host (`host/`). Desktop and iOS render host state and send intents through the host API, keeping only UI state and device-only glue. Never duplicate host logic inside a client: [ownership rules](docs/architecture/overview.md#host-owns-the-logic).

## Build, Test, and Development Commands

Run from the repository root (or your task worktree) unless a command changes directories:

- `xcodegen generate --spec apps/project.yml`: regenerate `apps/Codync.xcodeproj` after editing `apps/project.yml`; never edit `project.pbxproj` directly.
- `cd host && cargo build && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`: build and validate the Rust host.
- `cd apps/desktop && npm ci && npm run dev`: run the desktop app in a worktree [sandbox](docs/guides/dev-app.md#worktree-sandboxes); run `node tools/native-host.mjs dev` first after host changes. Validate with `npm run typecheck && npm run lint && npm test`. Package `npm run dist:mac:dev` (or `dist:mac:main`) only when testing bundled host/permissions/signing.
- `cd apps/ios/Kit && ../../../tools/xcodebuild.sh test -scheme CodyncKit-Package -destination 'platform=iOS Simulator,name=<any iPhone>'` and `cd apps/ios && swiftlint lint --strict`: validate iOS.
- `cd private-relay && npm test`: validate the self-hosted relay.
- `node tools/repo-lint.mjs`: run repository lint checks before committing.

## Installing a New Build & End-to-End Verification

- Always stop the old desktop app, host, and iPhone process for the variant being rebuilt before testing a new build: [development guide](docs/guides/development.md#desktop-app). Keep Apple builds in `build/dd` via `tools/xcodebuild.sh` ([Xcode build cache](docs/guides/xcode-build-cache.md)).
- Test every change end to end on the real apps — never stop at unit tests. Drive desktop UI with Playwright (`npm run e2e`) or headless `agent-desktop` (brass cursor; never move the user's real cursor or steal focus) and iOS with iOS Simulator. Report any check that could not run and why.

## Coding Style, UI Conventions & Clean Code

- Indentation: 4 spaces for Swift and Rust, 2 spaces for TypeScript. Follow Swift 6 strict concurrency (`@Observable`, structured `async/await`) and Rust 2024 (`rustfmt`, Clippy, no `unwrap()` outside tests).
- Naming: `UpperCamelCase` for Swift types/files, `snake_case.rs` for Rust, `kebab-case.ts` for TypeScript. See [file structure](docs/architecture/file-structure.md) and [CLAUDE.md](CLAUDE.md).
- UI controls: use the shared custom components (`CodyncUI`/`CodyncKit` on iOS, `apps/desktop/src/renderer/components/` on desktop) and follow [ui-conventions.md](docs/design/ui-conventions.md) and [visual-language.md](docs/design/visual-language.md). Keep macOS/iOS shared features, states, and terminology consistent; note when a change is macOS-only or iOS-only.
- Clean code: reuse before writing (existing repo code first, mature libraries second), one responsibility per module, short single-purpose functions, enums over flags, no dead code, no swallowed errors, delete legacy paths outright instead of carrying shims: [clean code](docs/guides/clean-code.md).

## Worktrees & Multi-Agent Rules

- Make every change (including docs and one-line fixes) in its own branch and separate git worktree branched from `main`; never edit in a shared checkout with dirty state. After creating a worktree, `cd` into it and verify `pwd` and `git branch --show-current`.
- Never discard, revert, or reformat hunks that are not yours. Keep `apps/` and `host/` compatibility additive where possible ([compatibility](docs/reference/compatibility.md)).
- A coordinating agent reads `docs/nimbus/` and the relevant `docs/` pages before briefing any worker, and names those exact pages and modules in the brief.

## Commit & Documentation Guidelines

- Conventional Commits: `type(scope): subject` (`.githooks/commit-msg` validates format). Types: `feat`, `fix`, `refactor`, `perf`, `docs`, `test`, `build`, `ci`, `chore`, `merge`. Scopes: `nimbus`, `ios`, `desktop`, `host`, `relay`, `docs`. Imperative lowercase subject, ≤ 72 chars, no trailing period, blank line before body, English only.
- One logical change per commit. Update affected docs in `docs/nimbus/`, `docs/`, or `web/content/docs/` in the same change so documentation never drifts.
- Keep `AGENTS.md` and `CLAUDE.md` under 100 lines (`tools/repo-lint.mjs` fails past 110): put reference detail in `docs/` with a one-line pointer here.
