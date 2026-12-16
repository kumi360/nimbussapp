# NB-007: a persistent Tester1 connection in the regular Nimbus app

**Status: built**

The one NB-006 pairing run (`--relay-pair`) proved Tester1 over the pinned relay, then asked the server to forget its temporary key. The regular MacBook Pro app could not keep or use it: `channelFor()` (`main/channel/index.ts`) only dials with an account's `cloudURL` and Clerk user, and both are null in Nimbus.

## Reuse receipt
1. **Docs checked**: `AGENTS.md` 11-18, `docs/nimbus/START-HERE.md`, `REUSE-MAP.md`, `ARCHITECTURE-DELTA.md`, `docs/plans/nimbus-nb006-relay-pair.md`, `nimbus-nb004b-device-access-state.md`.
2. **Existing code surveyed**: `main/channel/index.ts` `channelFor` 22-47, `main/relay-pair/{index,run,request,input}.ts` `PairOnce`, `main/sealed-file.ts`, `main/device/servers.ts` (`newSeed`, `deviceKey`), `renderer/store/cloud-attachments.ts` + `ChannelTransport` + `AppModel.attach`, `tools/nimbus-relaunch.sh`.
3. **Disposition**: Extend existing modules.
4. **Scope & proof**: one approved persistent device in the regular device-role MacBook app, relay `https://nimbus-team-bpj5qb.fly.dev` only, no Clerk or codync.dev, no host, schema, relay or Mini change. An independent tester checks the exact build, a live relaunch, and a real chat on the existing idle Tester1 bot: one new unpinned thread, original server and bot settings restored afterwards.

## Decided
- Same run, one explicit extra flag: `--relay-pair --keep`. It uses a new persistent seed (`newSeed`), the same fd 3 offer, fd 4 digits, awaiting-approval line and host consent. QA mode (no `--keep`) is unchanged.
- After the verified pair, 4100 and a fresh pinned `hello`, it does not call `forgetDevice` and saves `{computerId, signKey, name: 'Tester1', origin, seed}` sealed in `<profile>/relay-servers.bin` (never inside `device/`: that folder's existence changes role resolution).
- `channelFor` dials a saved relay server with its own key and the pinned origin; the cloud path is untouched.
- The renderer asks main for the saved servers (no seed) and attaches each as `ChannelTransport` + `AppModel.attach`, as the cloud attachment does.

| Need | Already there | Gap |
|---|---|---|
| Pair, digits, pins, hello | `PairOnce` | skip `forgetDevice` when keeping |
| Sealed per-server key | `sealed-file.ts`, `newSeed` | a file for relay servers |
| Dial without an account | `dialRelay`, `RelayChannel` | `channelFor` needs `cloudURL` + user |
| Sidebar entry | `AppModel.attach`, `ChannelTransport` | attach the saved servers |
| Relaunch check | `tools/nimbus-relaunch.sh` (SSH tunnel only) | accept a relay server |

## Traps
- The regular app must not run during the pairing (`requestSingleInstanceLock`), and the profile keeps its existing role source (no marker is written): role `device` or `server`. QA mode still requires the `device` marker.
- `--relay-pair --forget <computerId>` drops that saved server from this Mac only (no pipes, no relay call; outcome `forgotten`, exit 0). The server operator removes the device key.
- `--keep` never works on a `--device-only` QA profile.
- A failed save after pairing leaves the key on the server: the final line still prints `device-key=` so the operator can remove it.
- A new key, never the revoked temporary one.

## Pass/fail checks (the independent tester writes and runs them)
- Without `--keep` the run and its output are unchanged and it still forgets the key.
- With `--keep`: exit 0, `outcome=verified forget=not-requested kept=yes`, and `relay-servers.bin` exists sealed.
- After relaunch the regular app lists Tester1 beside the Mini and a chat on a test bot works.

## Phase 2: owner Google sign-in (separate change, same branch)

Reuse receipt. 1. **Docs checked**: this plan, `docs/nimbus/ARCHITECTURE-DELTA.md`. 2. **Existing code surveyed**: `main/auth.ts` `authenticate`, `main/browser-authentication.ts` (one pending transaction, in-order `accept`), `AccountService.signIn`, the welcome and account-menu "Continue with Google" items, `channel/relay-servers.ts`, `relay-pair/input.ts` `parsePin`. 3. **Disposition**: Extend existing module (`signIn` hands `google` to the new `main/google-owner.ts` only when this build has no Clerk and a sealed profile matches the pin; otherwise nothing changes). 4. **Scope & proof**: no host, relay, registry, enrollment or grant; tester checks long, oversized, padded, duplicate and replayed codes, a denied callback, 403 MFA and a wrong tenant.

- Open `https://www.nimbus.fan/api/customer/google/start?native=mac&redirect_uri=app.nimbus.mac://callback&state=<32 random bytes>&code_challenge=<S256 of an independent 32-byte verifier>`.
- Accepted callback: exactly `app.nimbus.mac://callback?state=<ours>&code=<opaque>` or `…&error=denied`; no fragment, every parameter once, no extra parameter. `code` is unpadded base64url, 1 to 4096 characters.
- The one pending transaction is used at most once (`used` flag, then the browser wait is finished): a replayed or second callback is rejected client-side. A malformed callback is ignored and leaves the wait intact.
- One POST `{code,state,code_verifier,redirect_uri}` to `/api/customer/google/callback`: no cookies, `redirect: manual`, no retry, nothing logged, 15 s limit.
- Success only on HTTP 200 `{ok:true,tenantId:"T0AGEBPJ5QB"}` (exact, case-sensitive) while the transaction is still current; then the sealed profile is re-matched to the pinned origin, computerId and signKey and selected: `channel:relaySelected` attaches it if the window had not and opens its lead (else first) bot with the existing `AppModel.select`. Tester1 still attaches on launch with no sign-in.
- 403 `{ok:false,error:"google_mfa_required"}`: existing connections untouched, Tester1 not opened, transaction cleared, notice "Google requires MFA, sign in again.", no retry.
- Entry points: the existing account-menu item. The welcome button only exists in builds with accounts (`configured`), which this build is not.

### Proof, kept apart
- **Staged-code evidence (synthetic or independent checks, not live):** callback parsing (exact URL, state, duplicate, long, oversized, padded and replayed codes), the exchange against a stand-in website (200, wrong tenant, 403 `google_mfa_required`, redirect, non-JSON), single use of the transaction, and the selection logic. These show the code behaves as written. They are not proof that the permanent connection works.
- **Live permanent-connection proof (real Mac, real relay, real website):** the signed package on the MacBook Pro keeps Tester1 attached across a relaunch with no sign-in, a real Google sign-in selects Tester1, and a chat on the existing idle Tester1 bot adds one new unpinned thread, after which the original server and bot settings are restored.
