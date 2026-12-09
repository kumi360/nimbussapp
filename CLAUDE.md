# Nimbus

Bot-based AI teammate platform forked from Codync `v2.59.1`: persistent named bots on a central server (Mac Mini now, Fly.io later) with deep access to connected Macs and an iPhone companion app.

## Nimbus Scope & Reuse-First Gate (MANDATORY)

- **Read first**: [docs/nimbus/START-HERE.md](docs/nimbus/START-HERE.md), [docs/nimbus/REUSE-MAP.md](docs/nimbus/REUSE-MAP.md), and [docs/nimbus/ARCHITECTURE-DELTA.md](docs/nimbus/ARCHITECTURE-DELTA.md). Upstream contributor docs (`docs/`) and the complete user manual (`web/content/docs/*.mdx`, same source as `codync.dev/docs`) are already in this repo.
- **Active scope**: `host/` (Rust), `apps/desktop/` (macOS Electron), `apps/ios/` (iOS SwiftUI), and `private-relay/`. Do **not** add PostHog telemetry, Codync Cloud/Clerk flows, `cua-driver` usage (use headless brass-cursor `agent-desktop`), or Android/Windows/Linux/`web/` parity updates unless explicitly asked.
- **Before writing any code**, record a 4-line **Reuse Receipt** in your plan or task update:
  1. **Docs checked**: exact `docs/features/*.md`, `docs/architecture/*.md`, and `web/content/docs/*.mdx` pages read.
  2. **Existing code surveyed**: exact `host/` (*Host owns the logic*) and `apps/` modules/RPCs inspected.
  3. **Disposition**: `Reuse as-is` | `Flip default/config` | `Extend existing module` | `New code (prove why existing code cannot satisfy it)`.
  4. **Scope check**: single-app `Nimbus.app` TCC preserved, zero telemetry/upstream endpoints, automated tests + real UI verification planned.

## Language & Syntax

- **Swift 6** strict concurrency (`@Observable`, `@State`, `@Environment`, structured `async/await`, `sending`/`nonisolated`/`@MainActor`).
- **Desktop (`apps/desktop/`)**: Electron + React + strict TypeScript; state in `Observable` models (`src/renderer/store/`), host calls through `window.codync` (`src/shared/ipc.ts`), main process in `src/main/`; style via `Text`, `HStack`/`VStack`, and theme tokens with no static inline styles ([desktop styles](docs/guides/desktop-styles.md)).
- **Host (`host/`)**: Rust 2024 edition (`host/Cargo.toml` pedantic + `unwrap_used` lints). Use `expect("why this can't fail")` for true invariants, enums over strings for states/modes, `tracing` with `error = format!("{e:#}")` (checked by `tools/repo-lint.mjs`), and `spawn_blocking` for blocking fs/process work.

## Clean Code

- Reuse before writing (existing repo modules first, mature libraries second), one responsibility per file/type, views/components hold no I/O or logic, short single-purpose functions, enums over flags, no dead code, no swallowed errors: [docs/guides/clean-code.md](docs/guides/clean-code.md).
- **Lint before prose**: repeated mistakes become lint rules (Clippy, ESLint, SwiftLint, `tools/repo-lint.mjs`). Never carry legacy shims; rename or delete dead paths outright.

## Architecture

- **Host owns the logic**: bot management, sessions, agent processes, MCP servers/connectors, routing, routines, memory, work/threads, validation, and remote node dispatch run once in `host/` (Rust). Desktop and iOS stay thin views + device-only glue ([ownership rules](docs/architecture/overview.md#host-owns-the-logic)).
- **iOS (`apps/ios/Kit/`)**: `CodyncKit` (models, client, theme, avatars; shared with widgets and notification extension) + `CodyncUI` (`BotStore` + screens). Follow [ui-conventions.md](docs/design/ui-conventions.md) and [visual-language.md](docs/design/visual-language.md); use native iOS menus (`DropdownMenu`/`ChoicePicker`/`.contextActions`) and `.codyncSheet` / `ModalHeader`.
- **Host internals (`host/`)**: `crates/agent/` (`codync-agent`) owns harness detection, ACP JSON-RPC (`acp.rs`), and native Claude/Codex adapters (`native/`, [native adapters](docs/architecture/native-adapters.md)). One actor per bot (`agent/bot/`) builds transcript entries; every mutation stamps a global `rev` emitted in order over `GET /events?since=<rev>`. See [conversation runtime](docs/architecture/conversation-runtime.md) and [agent shim](docs/architecture/agent-shim.md).
- **Transport & Nimbus delta**: Loopback HTTP/SSE (`127.0.0.1:19422`, `~/.nimbus-host/token`) serves local desktop/SSH; E2EE `/channel` + self-hosted `private-relay/` ([remote protocol](docs/reference/remote-relay.md)) serves iOS and Nimbus's planned single-server + client `node` architecture ([ARCHITECTURE-DELTA.md](docs/nimbus/ARCHITECTURE-DELTA.md)).
- **Computer use & permissions**: Target architecture embeds `agent-desktop` (headless brass cursor, never `cua-driver`) and unbundled screen capture directly inside `Nimbus.app/Contents/Helpers/` so macOS attributes all TCC grants to one app (`Nimbus`), keeping `host/src/screen/lock.rs` takeover safety.
- **Usage & voice**: Usage limits read local harness state ([usage limits](docs/features/usage-limits.md)); voice calls use `codync-speech` or user-provided OpenAI/Gemini realtime keys ([voice calls](docs/features/voice-call.md)).

## Builds, Layout & End-to-End Verification

- Build targets and folder layout: [docs/architecture/file-structure.md](docs/architecture/file-structure.md). Edit `apps/project.yml` and run `xcodegen generate --spec apps/project.yml`; never hand-edit `project.pbxproj`.
- Stop the old desktop app, host, and iPhone process before testing a new build ([development guide](docs/guides/development.md)). Route Apple builds through `tools/xcodebuild.sh` to `build/dd` only.
- Develop desktop with `cd apps/desktop && npm run dev` (worktree [sandbox](docs/guides/dev-app.md#worktree-sandboxes); run `node tools/native-host.mjs dev` first after host changes). Package `npm run dist:mac:dev` / `dist:mac:main` only when testing bundled host, permissions, or signing.
- Validate every change end to end on real apps (Playwright `npm run e2e` or headless `agent-desktop` on macOS, iOS Simulator on iOS) plus `cargo fmt --check`, `cargo clippy`, `cargo test`, `npm run typecheck`, `npm run lint`, `npm test`, and `node tools/repo-lint.mjs`. Report anything not verified.

## Worktrees, Commits & Keeping This File Short

- Every change (docs and one-line fixes included) runs in its own branch and git worktree branched from `main`. Never touch another agent's uncommitted hunks.
- Coordinating agents read `docs/nimbus/` and the relevant `docs/` pages first and cite them in worker briefs.
- Follow Conventional Commits (`AGENTS.md#commit--documentation-guidelines`, checked by `.githooks/commit-msg`). Keep `CLAUDE.md` and `AGENTS.md` under 100 lines (`tools/repo-lint.mjs` fails past 110) and keep `docs/` and `web/content/docs/` in step with every behavior change.
