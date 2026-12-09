# Nimbus — Start Here (Mandatory Agent Onboarding)

Read this file and [REUSE-MAP.md](REUSE-MAP.md) **before writing any code or creating a plan** in `kumi360/nimbussapp`.

Nimbus is forked from Codync `v2.59.1` (`upstream-v2.59.1`). This repository **already contains** both the complete contributor architecture/feature docs (`docs/`, 146 Markdown files) and the complete `codync.dev/docs` user manual (`web/content/docs/*.mdx`, 25 MDX pages + `web/app/docs/pages.ts`). Do not rewrite docs from scratch or build features that already exist in `host/` or `apps/`.

## 1. Nimbus Scope & Non-Negotiable Boundaries

- **Active platforms**: `host/` (Rust daemon, macOS + Linux for Fly.io), `apps/desktop/` (macOS Electron), `apps/ios/` (iOS SwiftUI), and `private-relay/` (self-hosted E2EE WebSocket relay).
- **Explicitly out of scope** (do not update or keep in parity unless asked): `apps/android/`, Windows/Linux desktop packaging, `cloud/` (Cloudflare Workers / Clerk), `web/` marketing screenshots, and PostHog analytics.
- **Zero upstream leakage**: No PostHog telemetry, no Clerk/Codync Cloud sign-in, no upstream auto-update checks (`codync.dev` endpoints are severed).
- **Single-app macOS permissions**: Users must only ever see and grant macOS permissions to **one** app (`Nimbus`, `app.nimbus.mac`), never a separate `NimbusScreen` entry.
- **Headless brass-cursor computer use**: Replace `cua-driver` with bundled `agent-desktop` in strict headless mode (never move the user's real pointer, steal keyboard focus, or raise windows).
- **Runtime isolation**: Production Nimbus uses `~/.nimbus-host`, port `19422`, LaunchAgent `app.nimbus.mac.host`, bundle ID `app.nimbus.mac` (macOS) / `app.nimbus.ios` (iOS), Team `J4BRDG56S5`.
- **Host owns the logic**: All bot management, sessions, agent processes, MCP servers, routines, memory, work/threads, and remote node dispatch belong in `host/` (Rust). Desktop and iOS stay thin views + device-only glue.

## 2. Mandatory Reuse-First Protocol

Before writing any code, every coding agent must post a **4-line Reuse Receipt** in its plan or task update:

1. **Docs checked**: exact `docs/features/*.md`, `docs/architecture/*.md`, and `web/content/docs/*.mdx` pages read.
2. **Existing code surveyed**: exact `host/` and `apps/` modules, RPCs, and stores inspected.
3. **Disposition**: `Reuse as-is` | `Flip default/config` | `Extend existing module` | `New code (explicit reason existing code cannot satisfy the need)`.
4. **Scope & proof check**: single-app `Nimbus.app` TCC preserved, zero telemetry/upstream endpoints, automated tests + real UI verification planned.

## 3. Where to Look First

- **Product manual (same source as `codync.dev/docs`)**: `web/content/docs/*.mdx` (index & source map in [docs/guides/user-docs.md](../guides/user-docs.md)).
- **Contributor docs index**: [docs/README.md](../README.md) (architecture, 36 feature docs, 26 guides, wire protocol reference).
- **Capability → code lookup**: [REUSE-MAP.md](REUSE-MAP.md).
- **Where Nimbus intentionally diverges from upstream Codync**: [ARCHITECTURE-DELTA.md](ARCHITECTURE-DELTA.md).
