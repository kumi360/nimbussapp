# NB-004b: device-role Computer access reads the device, not a local host

**Status: built**

On 2026-12-15 the MacBook (device role) opened on "Computer access → Screen recording 1/2 — Waiting for your computer. Start or restart the host…". This happened after 298897b47 had passed a window-plus-tunnel check.

- `snapshot()` (`main/server-app.ts`) gives the renderer `local: null` in the device role. That is by design: this Mac runs no host.
- `ComputerAccess.step` asked only that absent local host, so `computerAccessStep` returned `'host'` forever.
- The device role has its own fresh profile (userData = `device/`), so `computerAccessSetup` was unset, and `ChatWindow` showed that page.
- The Mac's real state is `device-node`'s `nodeReady` (`host/src/screen/node.rs` `readiness`): the screen helper is linked, and Screen Recording and Accessibility are granted. The window never read it.

## Sources of truth
- `host/src/screen/node.rs` `readiness()`: `ready`, plus a `reason` (the helper isn't running, or Screen Recording and Accessibility are missing).
- `main/device/runtime.ts`: `node.ready`, the saved servers, and `screenProblem`. This is the same data the menu's "Ready for servers" row uses.

## Decided
- In the device role, the main process answers a new `device:access` → `{ ready, reason }`. Every other role gets `null`.
- `computerAccessStep` takes that state. A device Mac is `ready` only when `device-node` says so; otherwise its step is `device`, and the node's own reason is shown.
- On a device Mac, the setup page and Settings → Computer access show that state, with System Settings links for the user to open. They never show the local-host steps.
  - No request is made and nothing is granted or written.
  - "Set up later" stays available, so chat is always reachable.
- `ChatWindow` passes the gate when the user chose before (the pref is set) or when the device is ready now. The pref is never written for them.

| Need | Already there | Gap |
|---|---|---|
| Device readiness | `DeviceNode.ready` shown in the menu | Read it into the window |
| Step for a host-less Mac | `computerAccessStep` (local host only) | `device` input and step |
| Honest setup and Settings | Local-host pages and notices | Device notice in both views |

## Traps
- Never derive grants from the reason text. Show it as the node words it.
- Before the first check finishes, the role isn't known in the window: render nothing then, never the host notice.
- `snapshot().local` must stay null on a device Mac. That is Hard Rule #1: no local host.

## Reuse Receipt
1. Docs checked: `docs/nimbus/START-HERE.md`, `docs/nimbus/ARCHITECTURE-DELTA.md`, `docs/plans/nimbus-nb004-verified-relaunch.md`.
2. Existing code surveyed: `host/src/screen/node.rs`, `apps/desktop/src/main/{server-app,screen}.ts`, `main/device/{runtime,node-child}.ts`, `renderer/store/computer-access.ts`, `renderer/views/{ChatWindow,computer-access/*}.tsx`, `shared/computer-access.ts`.
3. Disposition: extend the existing modules. This is a desktop-only change; host and server are unchanged.
4. Scope & proof: device-role client only. No TCC change, no new endpoint, no local host. An independent tester runs the packaged device role with an unset pref in a clean profile, with the node ready and with grants missing, then verifies the rendered route on the MacBook content-free.

## Pass/fail checks (independent tester)
- A packaged device role in a clean profile with an unset pref, with the node not ready (grants missing), renders the device notice with the node's reason and "Set up later". It never renders "Waiting for your computer" or "restart the host". "Set up later" reaches the chat route.
- With the node ready and the pref unset, it reaches the chat route without any click, and the pref stays unset.
- A server-role start with an unset pref still shows the local-host onboarding unchanged.
- Settings → Computer access on a device Mac shows the same device state.
