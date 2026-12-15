# NB-004: startup fix and window-verified relaunch

**Status: built**

On 2026-12-14 the NB-003 rollout reopened the Mini's Nimbus.app, but it ran overnight with no window. In the packaged bundle, `screen.ts` read `host-controller`'s `dataDir` at module load, before the bundle declared it (`const` temporal dead zone). That threw inside `void import('./server-app')`, and the rejection was dropped. The process stayed alive with no window, tray or app logic. The rollout's relaunch check only looked for the process, so it passed.

The device role reads `deviceDir` instead and never touched `dataDir`. On the MacBook, nothing proves the same failure.

## Sources of truth
- The bundled `out/main/server-app-*.js` of the d7ff build: `helperDir` at line 46, `dataDir` declared at line 130.
- RunningBoard history on the Mini: PID 8420 ran from 23:29 to 09:43 with no window.
- Grok's 09:52 hot patch of the installed bundle, which made `helperDir` lazy. That same patch is in this change.

## Decided
- `helperDir` becomes a function that is read when the helper is spawned.
- `index.ts` catches a failed shell import, logs it and exits with code 70. A broken build then becomes a visible exit, not a live process with no window.
- `tools/nimbus-relaunch.sh` (with `tools/nimbus-window-probe.swift`) is the only rollout relaunch.
  - It launches with `open -g --env CODYNC_SHOW_INACTIVE=1` and never takes focus.
  - It passes only when three checks in a row show an on-screen main window of at least 400x300 for that exact `/Applications` bundle, plus a usable connection:
    - server role: `/health` is served from the bundle;
    - device role: `device-node` runs under the app, and the pinned server (`--server-id`) answers `/health` through the app's own management tunnel; the live computer-use link is confirmed in the server's log.
  - It makes at most 3 attempts (default 2). Between attempts it quits with SIGTERM, never SIGKILL.
  - It never quits or reopens an app it did not start, and it never runs on a schedule, so a user's quit stands.

| Need | Already there | Gap |
|---|---|---|
| Lazy helper dir | Grok's hot patch (bundle only) | Source fix |
| Visible import failure | `void import()` | Catch, log, exit 70 |
| Window-verified relaunch | Ad hoc `/tmp` rollout scripts that check only the process | Repo tool with window and connection checks, bounded |

## Traps
- `open -j` launches the app hidden.
- An SSH-started GUI is attributed to Remote Login, so run the tool from a gui-domain launchd job.
- A window closed to the background is intentional, so an already-running app is checked but never touched.

## Reuse Receipt
1. Docs checked: `docs/nimbus/START-HERE.md`, `docs/nimbus/ARCHITECTURE-DELTA.md`, `docs/architecture/overview.md`.
2. Existing code surveyed: `apps/desktop/src/main/{index,screen,server-app,headless,environment}.ts`, `tools/install-dev-mac-mini.sh`.
3. Disposition: extend the existing modules (two-line source fix plus a startup guard); new rollout tool, because there is no in-repo Nimbus rollout relaunch.
4. Scope & proof: both roles. It runs only on `/Applications/Nimbus.app`. No TCC change and no new endpoint. An independent tester runs packaged startup in both roles, the import-failure exit, and a relaunch check that fails for a live app with no window.

## Pass/fail checks (independent tester)
- The packaged server-role and device-role builds each start with an on-screen main window and no `dataDir` ReferenceError.
- Packaged startup in both roles with a forced shell-import failure exits with code 70 and logs `Nimbus failed to start`.
- `nimbus-relaunch.sh` returns 1 for a live process with no usable window, and 0 for a correct launch.
- The relaunch is bounded and leaves an already-running app untouched.
