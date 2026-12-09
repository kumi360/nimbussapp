# Nimbus Architecture Delta (Where Nimbus Diverges From Upstream Codync)

This document overrides upstream `docs/` wherever Nimbus has intentionally different architecture or rules. Synthesized from Neon codebase research and Carbon master planning (`2026-12-09`).

## 1. Unified `Nimbus.app` With `standalone | server | node` Modes (`NB-003`)

Upstream Codync runs an independent host brain on every Mac (`HostController` + `lead::ensure`), which produces duplicate computers and split bot rosters in the sidebar. Nimbus keeps **one unified `Nimbus.app` binary** (never split into separate client/server apps) and adds a runtime mode to `codync-host`:

- **`server` mode (Mac Mini now → Fly.io later)**: Owns all bots, chats, memories, routines, workflows, and AI logins. Connects as an authorized `Scope::Node` client to each paired Mac over the existing E2EE WebSocket channel (`host/src/remote/{channel.rs,relay.rs,crypto.rs}` + `private-relay/`) and injects `codync-host mcp device` (`list_devices`, `device_shell`, `device_read_file`, `device_write_file`, `device_list_dir`, `device_browser`, `device_computer`) into every bot (`host/src/mcp.rs`, `host/src/agent/bot/session.rs`).
- **`node` mode (client Macs, e.g., MacBook Pro)**: Runs the bundled `codync-host` locally **without** `lead::ensure`, routines, workflows, usage polls, or local bots (`host/src/background.rs`, `host/src/hub.rs`). Omits `host.local` from `AppModel.computers` so `BotRoster.tsx:274` renders a single flat team roster from the central server, while keeping the local host running for macOS permissions and remote tool execution (`api/node.rs`).
- **`standalone` mode**: Preserved for single-Mac development or offline local use.
- **Mini → Fly.io migration**: Because `codync-host`, `private-relay/`, and Electron `RelayChannel` all dial **outbound** over E2EE WebSockets (direct LAN when on the same Wi-Fi, `private-relay/` off-LAN), moving the central brain from Mac Mini to Linux `codync-host` + `private-relay/` on Fly.io requires zero SSH keys, zero Tailscale for customers, and zero desktop app rewrite — only updating the server/relay URL.

## 2. Single-Bundle macOS TCC & Brass-Cursor `agent-desktop` (`NB-002` + `NB-001`)

- Upstream Codync embeds a nested `Library/LoginItems/NimbusScreen.app` (`app.nimbus.mac.screen`) registered via `SMAppService`, causing macOS Privacy & Security to show two separate apps (`Nimbus` and `NimbusScreen`).
- Nimbus replaces nested `NimbusScreen.app` with plain unbundled executables in `Nimbus.app/Contents/Helpers/` (`nimbus-screen` for iPhone WebRTC screen view + `agent-desktop` replacing `cua-driver`), spawned directly via `child_process.spawn` by `Nimbus.app` so macOS attributes all Screen Recording and Accessibility grants solely to **`Nimbus` (`app.nimbus.mac`)**.
- Onboarding drops the 3rd `"Enable Nimbus Screen"` step and launches `Helpers/agent-desktop permissions --guide` (or a small borderless `alwaysOnTop` Electron guide window with `webContents.startDrag` for `/Applications/Nimbus.app`) beside macOS System Settings.

## 3. Always-Visible Subagents (`NB-004`)

- Upstream Codync defaults `botThreadStatus = false` and `showThinkingDetails = false` and folds subagent traces. Nimbus defaults both to `true`, auto-unfolds running subagents, and surfaces active child threads/subagents visibly under their parent bot in both desktop and iOS.

## 4. Recommended Phased Execution Order

1. **Phase 0 (Complete)**: Clean `kumi360/nimbussapp` repo baseline (`v2.59.1` + C1), `docs/nimbus/` overlay, and Reuse-First Gate in `AGENTS.md` / `CLAUDE.md`.
2. **Phase 1 (`NB-004`)**: Default-visible subagents & active worker thread rows (Mac + iOS).
3. **Phase 2 (`NB-002`)**: Collapse `NimbusScreen.app` into `Nimbus.app/Contents/Helpers/{nimbus-screen,agent-desktop}` spawned by `Nimbus.app`; remove `cua-driver`. *(Prerequisite for `NB-001` and `NB-003` client CU.)*
4. **Phase 3 (`NB-001`)**: Floating drag-and-drop permission helper modal next to macOS System Settings.
5. **Phase 4 (`NB-003`)**: `node` mode + `Scope::Node` + `device` MCP + clerk-free `ChannelTransport` against Mac Mini + `private-relay/` (4A), then lift central `codync-host` + `private-relay/` to Fly.io (4B).

## 5. Key Engineering Guardrails

1. **Sleep/wake zombie sockets**: `host/src/remote/relay.rs` uses monotonic `Instant` (`SILENT = 90s`), which freezes across macOS sleep. Hook Electron `powerMonitor.on('resume')` to force immediate reconnect and fail fast with `device_asleep`/`device_offline` rather than hanging tool calls.
2. **`Scope::Node` privilege boundary**: `Scope::Node` grants remote shell/file/GUI access on paired Macs. Keep it strictly separate from phone `Scope::Control`, require explicit local pairing approval + pinned server Ed25519 key, add a 1-click `"Pause remote access"` toggle in `tray.ts`, log every remote call locally in `~/.nimbus-host`, and preserve `screen/lock.rs` human takeover veto.
3. **Server vs. client paths & WS frame caps**: Require explicit `device` target on every `device_*` MCP tool (`list_devices` returns `hostname`/`os`/`home`). Chunk file transfers at `384 KiB` and compress/downscale screenshots to stay under `MAX_WS_MESSAGE = 1 MiB` (`host/src/remote/channel.rs`) and `private-relay/src/room.ts` `8 MiB / 10s` limits.
