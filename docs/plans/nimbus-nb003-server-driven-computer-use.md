# NB-003 Server-driven computer use on a connected Mac

**Status: built**. Live MacBook Pro acceptance remains unverified.

## Sources of truth

[START-HERE](../nimbus/START-HERE.md) · [REUSE-MAP](../nimbus/REUSE-MAP.md) · [ARCHITECTURE-DELTA](../nimbus/ARCHITECTURE-DELTA.md) · [overview](../architecture/overview.md) · [computer use](../features/computer-use.md) · [remote screen](../features/remote-screen.md) · [manual](../../web/content/docs/computer-use.mdx) · [clean code](../guides/clean-code.md). Also the owner design and role mandate, review 1b rulings 1–14, gate 1 rulings A–H, gate 2 findings 1–7, and R3 `main/environment.ts` plus `host/src/main.rs:407-527`.

## Reuse receipt

1. **Docs checked**: the pages above, plus `nimbus-nb002-native-computer-use.md` and `nimbus-nb003-device-actions.md`.
2. **Code surveyed**:
   - host: `screen/{computer,helper,lock,mod,agent_desktop,mac_peer}.rs`, `mcp.rs`, `chat/{own_action,calls/tools}.rs`, `agent/bot/{cmd,updates}.rs`, `hub.rs`, `ceilings.rs`, `remote/channel{,/pairing,/subscriptions}.rs`, `api/{remote,devices,host,http,bots}.rs`, `store/devices.rs`, `service/{mod,addresses}.rs`, `remote/owner.rs`, `main.rs`.
   - desktop: `main/{environment,screen,host-controller,ssh}.ts`, `main/channel/*`, `PermissionCard.tsx`.
   - also `apps/screen-macos/*.swift`, and agent-desktop `d7be71f9`.
3. **Disposition**: Extend existing modules. The R3 role marker, `DeviceNode` and local IPC are reused. New code is limited to the server's remote target and the device-role step forwarder; nothing existing dispatches across machines.
4. **Scope & proof**:
   - Action: a server bot (Mini now, Fly later) operates an enrolled client Mac.
   - Role: the client runs in explicit `device` role. The Mini's server role is unchanged.
   - Privacy: single-app `Nimbus` TCC, and nothing to `*.codync.dev`, PostHog or Clerk.
   - Proof: unit tests, Playwright, the authorized MacBook upgrade, and `agent-desktop` E2E, all by the independent tester.

## Decided

### A. Installation role

1. **Marker.** The role is the enum `device | server` in R3's `<appData>/<userDataFolder>/device/role` (directory 0700, file 0600, owned by the user).
   - It is never inferred from `codync.db`, names, argv or connection state.
   - `environment.ts` drops the db fallback (`:44`) and the argv writes (`:39-42`), and only reads the marker.
   - The QA `--device-only --user-data-dir` profile reads its own marker. Argv picks the profile, never the role.
2. **Resolution**, before the single-instance lock, preferences, account, Chromium or host:
   - `device` or `server` → that role.
   - Other content → fail closed with a one-line dialog.
   - No marker → server **only** if the explicitly provisioned legacy service plist `~/Library/LaunchAgents/app.nimbus.mac.host.plist` (Dev: `.dev`) exists. It is read-only, never written back, and protects the Mini unchanged.
   - Neither → open and start nothing, with "This Mac hasn't been set up. Ask the owner to install it."
3. **Host guard.** `serve` (including when launchd starts it) and `install` read the same marker before `agent::init_runtime` (`main.rs:420-425`) and `open_store`.
   - On `device`, `serve` exits 0 untouched and `install` refuses.
   - `device-node` requires `device`.
   - The `userDataFolder` constant comes from `environment::Environment`.
4. **Authorized client upgrade**, run by the authorized installer before the new app starts, on that client only:
   1. Write `device`.
   2. Only then `launchctl bootout gui/<uid>/app.nimbus.mac.host` and preserve its plist offline for rollback.
   3. Swap the bundle.
   4. Launch.

   Keep the old app stopped during the exchange and back up its bundle and role. Preserve all existing data including `~/.nimbus-host` (db, keys, phone pairings), the parent profile and Keychain items. The Mini needs no role change.
5. **Login and restart.** No launchd job remains, so nothing starts before the GUI. The login item reads the marker and spawns `DeviceNode` as its child. A stale job exits under guard 3. Until then the server shows the Mac offline.
6. **Device runtime.** Electron opens no agent state, never installs or starts `serve`, and omits `host.local`.
   - It has zero credential reads, `lead::ensure`, bots, routines and usage polls.
   - It spawns the existing `codync-host device-node` (`lock_host`, `Screen::new(Some(true))`, `serve_helpers(screen, None)`, exit on stdin EOF).
   - There is no Hub, no TCP/HTTP listener, no `/channel` server and no general API.
7. **Signed parent only.**
   - Use a private duplex pipe inherited at spawn for child IPC. This replaces R3’s per-operation desktop socket.
   - `DeviceNode` exits unless its parent is signed `app.nimbus.mac`, team `J4BRDG56S5` (use the existing macOS signing checks in the parent direction).
   - The helper socket admits only `app.nimbus.mac.capture` (`mac_peer.rs`).
   - No socket, port, file or env var grants step execution or helper access to any other process.
8. **Management connection.** R3's `…/device` userData hides `ssh-profiles.json`.
   - In device role only `ssh.ts` resolves its store at the parent `<profileDir>/ssh-profiles.json` and trust pins, in place. It is never copied.
   - Prefs, account, Chromium session and provider data are never read or restored.
   - A changed host key fails closed.

### B. Transport, enrollment, scope (gate 1, unchanged)

9. **Transport.** `/channel` stays `v:2`. Device-role Electron dials **out** directly with a per-server key enrolled as `Scope::Node`. Nodes skip `analytics::phone_connected`.
10. **Enrollment over SSH only.** SSH carries only `deviceOffer(deviceKey)`, never steps.
    - The offer gives a one-time, key-bound, 5-min code.
    - Pairing records `Scope::Node` + `SignedOut`, with no prompt or account path.
    - Reused, expired or other-key codes fail.
    - Upsert resets `auto_approve`.
    - The signed-out private server scopes enrollment to its own pinned identity. No online account is required. Require local Allow naming the server first, and revoke immediately on Disconnect even when offline.
11. **Scope.** `devices::permit` allows Node only `nodeComputer`, `nodeResult`, `nodeStopped`, `nodeReady` and `forgetDevice` (self). Node replies from non-Node devices are refused. `events` and `term` require `Scope::Control`.
12. **Keepalive.** `serve_direct` answers `{"t":"ping"}` with `pong` before `Null` mapping, never reaching `in_tx`. `SILENCE` stays at 75 s.
13. **Dial addresses.** `urls` come from `service::addresses`.
    - Loopback is never dialled.
    - `ws://` is allowed only to RFC 1918, `100.64/10` and `*.ts.net`.
    - `wss://` is allowed anywhere.

### C. Steps and seam

14. **Steps.** One step per target: `{id, turn, tool, args, timeoutMs}`.
    - `timeoutMs` is a duration, and the Mac computes its own expiry.
    - Budgets are 10 s, and 12 s for `open_app`. A holder's first step gets +2.1 s for the warning.
    - The Driver cap rises to 15 s.
    - Results over 4 MiB are refused on the server.
15. **Seam.** Electron pipes `step`/`nodeCancel` to `DeviceNode`.
    - `DeviceNode` runs `agent_desktop::request` validation, then `lock::take_node(holder = node:<server>:<turn>)` (never waits: "<Mac> is in use by <name>."), then the helper link.
    - It pushes `nodeResult`, `nodeStopped` and `nodeReady{ready, reason, generation}` up the pipe (Neon 3a: no SSE, no host API).
    - Server-role Macs are never targets, and `api/host.rs` gains nothing.
16. **Lock liveness (Neon 3b).** `lock::live()` keeps a node holder while it is uncancelled and its last step was under 30 s ago, matching the badge. `take_node` needs no Hub or `BotConfig`.

### D. One badge per holder, dual helper use

17. **Badge gate.** The helper refuses every `computer` call, local or node, without the current holder's visible badge. The frontmost guard is dropped.
18. **Holder-long badge (Neon 3c).**
    - `deviceBegin{holder, name}` is sent on `Claim::Fresh` for local bots too. The 2 s warning plays once.
    - Each step refreshes a 30 s idle timer, and the ≤15 s TTL refusal (`ScreenHelper.swift:130`) goes.
    - `deviceEnd{holder}` is sent on release, `drop_if_dead`, turn end, cancel, Stop, disconnect and idle.
    - A new holder replaces the badge. There are never two.
    - `ViewingBadge` splits `onUserStop`/`onOccluded` and falls back to `NSScreen.screens.first`.
19. **Dual helper (Neon 5).** `screen.ts` tracks `localWanted` (phone Remote screen, server role) and `nodeWanted` (enrollment, device role).
    - The helper runs while either is true, and neither switch stops the other's helper.
    - `nodeWanted` never flips `screen_enabled`.
    - The Allow dialog names Accessibility.
20. **Driver.** It spawns with `POSIX_SPAWN_SETPGROUP`, and Stop kills the group. `open_app` is in both allowlists.

### E. Tool surface (no extra tools)

21. **Tools.** The NB-002 five, plus `open_app{app}` (non-activating `desktop_launch`) and read-only `list_computers` (`{id, name, online, ready, build, autoApprove}`).
    - Each action and observation takes an optional `target`, the server-scoped hash of its enrolled device key. Resolve it within that owner’s device registry only. An explicit target must never fall back to the server, a name or a different key. Untargeted calls keep local behavior. Remote calls still require bot computer access and a running authorized turn. Plan threads remain read-only. Bypass only the server’s local screen prerequisites for remote dispatch. Only installed app names or bundle IDs are eligible for launch. Reject paths, URLs, flags and arbitrary arguments.
    - `get_window_state` gains optional `surface:"menubar"`.
    - There is nothing else: no press, type, select, key, `close_app`, Where pop-up or general menu tool.
    - The schemas move cross-platform, for Linux/Fly.
22. **Menu limited to the proven need.** A menubar read returns at most two items, matched by exact direct path and roles after excluding the first system menu. Permit only the enabled File > New item and the application menu’s exact Quit <App> item. The tester observed opaque `_NS:345` and `_NS:523` identifiers, which cannot be used as semantic selectors.
    - Everything else, including the whole system menu, is dropped first.
    - `structuredContent` **and** `content[0].text` are rebuilt from that projection, and raw driver text is never forwarded (Neon 1).
    - No match gives an empty list.
    - Missing, nested, ambiguous and unrecognized paths fail closed. Only click may use a menu ref.
23. **Quit and New.** Pressing Quit is refused while the target pid is frontmost. Each menu press reports the frontmost app before and after.
24. **Refs: positive, current, per holder.** `Screen` keeps only the refs emitted in each holder's **latest** snapshot per surface (window id or menubar projection), keyed by `(holder, driver session, generation)`.
    - `click`/`set_value` accept nothing else. Older, foreign, guessed or stripped refs get "Re-read the window first."
    - `generation` is random per `Screen` and bumps on each helper-link or Driver restart, so any restart voids all refs.
    - At most 16 surfaces per holder, with eviction failing closed. The set is cleared at holder end.
    - This applies locally and remotely.
25. **Delivery (Neon 4).** Check `error.disposition.delivery` (`delivery_uncertain` or `delivered_unverified`) **before** the `isError`/`ok` bail, and return a non-error result with `delivery` and a re-read hint.
26. **Recipes in tool descriptions.**
    - Windowless app: use menubar File > New.
    - `set_value` may not mark a document edited, but a control click does.
    - Re-read after uncertain delivery.
    - In save sheets, collapse the disclosure before Save, and pick folders by rows, never paths.
27. **Cut (Neon 7):** the `AGENT_DESKTOP_STOP_SIGNAL_FILE` idea.

### F. Consent

28. **Order of checks.**
    1. The turn runs.
    2. No ceiling holds the bot.
    3. `(turn, install id)` is not stopped.
    4. A valid decision exists (30), or auto-approve applies in a `Person` turn.
    5. Otherwise a card.

    Out-of-turn calls are refused.
29. **Positive author origin (Neon 2).** `start_turn` records `TurnOrigin`. It is `Person` only when the entry was written by the person's own chat-send RPC (`api/bots.rs`, desktop or Control phone), which stamps `author: person` at write time.
    - Voice relays, MCP-app threads, app- or bot-answered decisions, routines, rooms, bots, host turns and resumed turns are never `Person`.
    - Never trust origin supplied in a tool, entry payload or request parameter. Infer nothing from `message` or null fields.
    - Auto-approve requires `Person`.
30. **Bound decisions.** Approval is keyed by `(bot, turn id, install id, target session = enrollment key + link session + generation)`.
    - Recheck all conditions before dispatch after any wait. A new session invalidates the current turn.
    - A late answer for a changed turn or target is discarded.
    - Auto-approve is keyed by device key and reset by upsert, Remove, Disconnect or the toggle.
31. **Card.** `approve_computer` sends `Cmd::Approve` and never `ceilings.own_action`, so bypass still asks.
    - `Approval{Once, Always, Deny}` is sent back.
    - The card offers "Always allow on <Mac>".
    - Voice `pick` never returns Always.
    - Decline sends nothing.
    - The per-target slot is taken only after approval.

| Layer | State | Stored | Changed by |
| --- | --- | --- | --- |
| Enrollment | offered → `Scope::Node`/`SignedOut` | server `devices`; Mac sealed `device-servers.bin` | Allow; Mac Disconnect (`forgetDevice`, then delete key); server Remove |
| Per request | ask / approved / stopped | `Hub` memory (30), cleared in `end_turn` | card, Stop |
| Auto-approve | off / on | `devices.auto_approve` default 0 | card Always; LOCAL_ONLY `setDeviceAutoApprove`; node-row toggle; Remove/Disconnect |

### G. Stop, restart, disconnect

32. **Badge Stop, during or between steps, blocks the next step on both ends.**
    - The helper sends `computerStopped{holder, reason:"user"}`.
    - `DeviceNode` adds the turn to its stopped set (64, LRU), fails the in-flight step, refuses later steps (even ones already sent), ends the holder and pushes `nodeStopped`.
    - The server marks `(turn, install id)` stopped and replies "The user stopped computer use on <Mac>."
    - If the link is down, Electron sends `nodeStopped` first after reconnect.
33. **Chat Stop.** `end_turn` sends `nodeCancel{turn}` to every target the turn touched. `DeviceNode` stores it as stopped, and the badge clears within 2 s.
    - `hidden` fails one step.
    - Cancels are per turn.
34. **Restart.** A new `DeviceNode` `generation` makes the server resolve in-flight steps on that target as "outcome unknown" and void its decisions.
    - A server restart ends turns, and resumed turns are not `Person`.
    - If the target disconnects, restarts or changes generation, invalidate the active turn on that target at the server. Require a fresh request, even with auto-approve.
35. **Disconnect.** A socket drop resolves the step within 1 s: "Disconnected from <Mac>; the outcome is unknown. Re-read the window before acting."
    - Electron cancels that server's turns in `DeviceNode`, and the badge clears.
    - `cancelComputer` waits at most 3 s.
    - The `computerCall` timeout becomes `APPROVAL_TIMEOUT + 2 min`.

### H. Compat and signing

36. **Compat.** `nodeComputer{protocol:2, build}` carries the `binary_identity()` hash, and nothing gates on it.
    - An R3 app on an NB-003 server gets `426` "Update Nimbus on this Mac".
    - An NB-003 app on an old server gets "Update the Nimbus server" and stops redialling.
    - Refusals always carry a status.
37. **Signing.** The helper stays `app.nimbus.mac.capture` (`.dev.capture`).

## Wire

| Direction | Message | Fields |
| --- | --- | --- |
| Mac → server (SSH) | `deviceOffer` | `{computerId, deviceKey, name}` → `{computerId, protocol: 2, signKey, name, urls[], code \| enrolled}`; before any save or pair the Mac refuses `protocol` ≠ `link.ts` `PROTOCOL`: missing, 1 or older → "Update the Nimbus server" (like `404`), newer → "Update Nimbus on this Mac" |
| Mac → server | `pair`, `sub nodeComputer` | key-bound code; `{protocol: 2, build}` → ok or `426`; `connected` `{server, protocol: 2, stepSession}` (16-char base64url, fresh per subscription) is pinned once per socket: v1 (other `protocol` or no `stepSession`) refuses as "Update the Nimbus server", a changed `stepSession` mid-socket reconnects |
| server → Mac | `step`, `nodeCancel` | `{id, turn, tool, args, timeoutMs}` (`id` = `<n>.<stepSession>`, `n` counting the subscription's steps from 1; the Mac drops another session's id and any `n` not above the last it ran on that socket, so a duplicate or replay never runs twice), `{turn}` |
| Mac → server | `nodeResult`, `nodeStopped`, `nodeReady` | `{id, turn, ok, content?, error?, delivery?}` (sent only on the socket whose `stepSession` and reached `n` match `id`; the server answers a result on another channel or for an unknown or settled `id` with the "no longer current" conflict), `{turn, reason}`, `{ready, reason?, build, generation}` |
| Electron ↔ `DeviceNode` pipe | same four | — |
| helper → host/`DeviceNode` | `computerStopped`, `deviceBegin`/`deviceEnd` | `{holder, reason}`, `{holder, name}` |

## Need | Already there | Gap

| Need | Already there | Gap |
| --- | --- | --- |
| Explicit role | R3 marker, `DeviceNode` | no inference, host guard, upgrade order, legacy-service rule, parent SSH store |
| Safe actions | NB-002 subset, headless lock, `screen::lock`, menubar surface | `open_app`, New/Quit projection, positive refs, delivery parse, `take_node`, pgid |
| Transport | `/channel` direct, `addresses` | `Scope::Node`, offer, pong, `nodeComputer` |
| Consent | `Cmd::Approve`, `allow_always` | `Approval`, `TurnOrigin`, bound decisions, `auto_approve` |
| Stop | badge kills agent-desktop | stopped sets on both ends, pipe push, generation |

## KEEP / DROP (R3)

| Part | Verdict |
| --- | --- |
| Single-app helper, `mac_peer.rs`, `agent_desktop.rs`, Swift helper/badge/driver, packaging | KEEP |
| Role marker, `Sub::DeviceNode`, `serve_helpers(screen, None)` | **KEEP** (owner mandate reverses gate 1); db and argv inference are DROPPED |
| `deviceBegin`/`deviceEnd`, server list, Allow dialog, powerMonitor | KEEP-SIMPLIFIED |
| Full-host LOCAL_ONLY `nodeStep`/`nodeCancel` | DROP (the pipe replaces them) |
| SSH-address dialling, 4 s loop, `remote/actions/*`, `Cmd::Approve.origin`, owner refusal, frontmost guard, menu denylist | DROP |

## Traps

- **Role:** only the marker decides, plus the read-only legacy-service rule. A client must upgrade through A4, or its old plist keeps it a server. Guard before `init_runtime`. Never copy the parent profile.
- **Menu and refs:** a denylist fails open on eviction. Unrebuilt text leaks.
- **Consent:** `turn_runs()` and `message` admit voice, MCP-app and decision turns, so use `Person` only. Never use `own_action::approve`, which returns `Approved::Mode` in bypass.
- **Stop:** a node step never waits on `WAIT`, and only `user` poisons a turn.
- **Compat and probe:** R3 stops redialling only on `error.status`. Rerun the probe on pinned `0c2d9617`.

## Pass/fail checks (independent tester only)

1. **MacBook upgrade.** The marker reads `device` before launch, and the old job is absent from `launchctl print`.
   - `~/.nimbus-host`, the parent profile and Keychain are preserved with no loss of existing data.
   - The managed SSH connection works with its original pins.
   - No provider data appears under `…/device`.
2. **Mini unchanged.** No marker is written; its bots, job, pairings and phone viewing behave as before.
3. **No inference.**
   - On a disposable fixture only, removing its database or renaming the Mac keeps the role.
   - `--server`/`--device-only` writes nothing.
   - Garbage content opens nothing.
   - A bare fresh Mac starts nothing.
4. **Cold start and restart.** Exercise pre-login behavior on a disposable fixture only. No `serve` runs before login, and a planted stale job exits before opening the db.
   - After login only `DeviceNode` runs: no Hub, no listening port, zero credential reads, no `host.local`.
5. **Signed parent.** An unsigned or foreign parent makes `DeviceNode` exit. Foreign processes can't reach its pipe or socket. A wrongly signed helper is refused.
6. **Untargeted calls.** An untargeted macOS call is unchanged and lists `open_app`. Linux lists and calls the targeted Mac schemas.
7. **Enrollment.** It works with no prompt on a server with paired phones. Reused, expired or other-key codes fail. Upsert resets auto-approve. No step travels over SSH.
8. **Scope.** A Node gets 403 on `events`, `term`, `screenCandidates` and Control RPCs. Control gets 403 sending node replies.
9. **Keepalive.** A node socket idle 5 min survives, and the ping never reaches `in_tx`.
10. **Consent.**
    - Nothing reaches the Mac before Allow, and Decline gives zero steps.
    - Bypass still asks.
    - Always applies to one install ID, and a same-name Mac still asks.
    - It survives restart and is cleared by Remove, Disconnect or the toggle.
    - Voice approves once.
11. **Origin with auto-approve.** A person-typed turn runs. Voice relay, MCP-app, decision-answered, routine, bot and resumed turns show the card. Out-of-turn calls and held ceilings are refused.
12. **Bound decisions.** Approval does not carry to the next turn, another target, or across a reconnect, re-enroll or `DeviceNode` restart. A late answer is discarded.
13. **Stop.**
    - A mid-step Stop fails the step, and step N+1 already sent is refused by `DeviceNode` and the server.
    - A between-steps Stop delivers `nodeStopped` before any next step. With the link cut, it is sent first on reconnect while `DeviceNode` keeps refusing.
    - The next turn asks again, and hiding fails one step.
14. **Chat Stop.** The badge clears within 2 s, and A's cancel never touches B.
15. **Network loss.** A cut mid-step resolves within 1 s as "outcome unknown", and the Mac's badge clears.
16. **Size.** Over 4 MiB is refused, and a 3 MiB tree passes.
17. **Compat and addresses.** Both compat messages appear and redialling stops. Loopback is never dialled, and `wss://` is.
18. **Signing.** `codesign -d` on `Helpers/nimbus-screen` shows `app.nimbus.mac.capture`.
19. **MacBook E2E.** Calculator, TextEdit, System Settings and Clock: save to a disposable folder and quit one app. Cursor and frontmost stay unchanged, and Privacy & Security lists only `Nimbus`.
20. **Routing.** Same-name Macs route by install ID. Unenrolled, disconnected, removed and offline targets are refused clearly. A second bot gets "in use by <name>".
21. **One badge.** One badge and one 2 s warning for a whole multi-step holder (also for a Mini local bot).
    - A 16 s gap keeps it.
    - 30 s idle clears it and frees the lock, and no local bot steals the lock sooner.
22. **Dual helper.** On the MacBook, disabling Remote screen leaves the enrolled helper available. Enrollment never enables phone viewing.
23. **Timing.** A 12 s `open_app` plus margin passes, and ±5 min clock skew never expires steps.
24. **Menubar.**
    - Only File > New and/or Quit <App> are returned.
    - Neither `structuredContent` nor `content[0].text` contains "Apple", "About This Mac", Sleep, Restart, Shut Down, Lock Screen, Log Out, Force Quit or `_aboutThisMacRequested`, also after 9+ snapshots.
25. **Refs.** `click` and `set_value` refuse guessed, older, foreign-holder and post-restart refs, locally and remotely.
26. **Quit and New.** Quit on a frontmost app is refused. After `open_app` TextEdit, `list_windows` is empty, File > New makes a window, and the frontmost app is unchanged.
27. **Delivery.** The real `070-desktop_click.json` payload gives a non-error result with `delivery`. Not delivered, denied and timeout stay errors.
28. **Pinned binary.** All probe findings rerun through the product path on pinned `0c2d9617`.
29. **Unreadable grants and idempotent enrollment.** With an unreadable saved list, Allow shows only the read notice; nothing is written and no offer is sent. A `deviceOffer` without `protocol: 2` saves and pairs nothing. A retained menu click, or a second pinned profile, for a computer enrolling or enrolled shows no Allow and no error; after No, a fresh click asks again.
