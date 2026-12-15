# NB-002 Native computer use on macOS

**Status: built**. The R3 draft (MacBook build) never passed independent verification. Its single-app Mac foundation is carried into [NB-003](nimbus-nb003-server-driven-computer-use.md), which owns the remaining fixes and checks (badge gate, process group, signing identifier, unverified delivery).

## Sources of truth

[Scope](../nimbus/START-HERE.md) · [Reuse](../nimbus/REUSE-MAP.md) · [Delta](../nimbus/ARCHITECTURE-DELTA.md) · [Computer use](../features/computer-use.md) · [Phone](../features/remote-screen.md) · [Manual](../../web/content/docs/computer-use.mdx)

## Reuse receipt

- **Docs checked** — the six pages above, docs/guides/clean-code.md, prior nimbus-nb002-single-app-tcc.md and its plan audit.
- **Existing code surveyed** — host/src/screen/{computer,helper,cua,mod}.rs, apps/screen-macos/{ScreenHelper,Permissions,HostLink,Driver}.swift, apps/desktop/src/main/{screen,host-controller,updates}.ts, renderer/views/{ChatWindow,NavRail}.tsx, screen:setAgent, screen:syncAgent, computerCall, requestScreenPermission.
- **Disposition** — Extend existing module. Keep Cody's MCP, lock, local setup, WebRTC and page navigation. Reuse OpenBot's pinned pair and strict headless per-session policy.
- **Scope & proof** — Mac device only. No change to agent roles, approvals, upstream services or phone protocol. Require signed attribution, negative tests and real background navigation.

## Decided

1. Probe the production signing identity without requesting access before integrating. Deny safely without both grants. Keep old grants and jobs untouched on live machines.
2. Only the signed Nimbus application starts screen control. Verify both ends of the existing local connection before dispatch. No third-party caller, arbitrary argument list, foreground input, credentials or blind retries.
3. Test the actual Computers destination and Add SSH computer affordance in an isolated Electron window. Use existing navigation. No account, installer or settings redesign.

| Need | Already there | Gap |
| --- | --- | --- |
| Single identity | Swift permission checks and WebRTC | Replace LoginItem and legacy driver in both Mac variants, check signatures and system attribution |
| Safe agent actions | Host computerTools, computerCall, screen lock | Restrict verbs, isolate refs, reject ambiguous delivery |
| Background navigation | ChatWindow page state, NavRail | Verify target state and unchanged pointer and focus |

## Traps and pass/fail checks

A signed bundle alone cannot pass. Check macOS responsibility for capture and AX, denial, grant and relaunch on fresh and upgrade fixtures. Reject old screen services, missing or modified payloads, untrusted socket peers, plan mutations, takeover and unverified success. Check WebRTC load and phone viewing. Run repository gates and independent review. Keep the Mini running until a verified signed rollback, idle host and independent recovery are available. Use only a reachable authorized Codync peer for the MacBook.
