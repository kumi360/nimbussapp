## Summary

<!-- What changes for the user, and why. -->

## Reuse Receipt

1. **Docs checked**:
2. **Existing code surveyed**:
3. **Disposition**: `Reuse as-is` | `Flip default/config` | `Extend existing module` | `New code (reason)`
4. **Scope & proof**:

## Ponytail Cody-Reuse Gate

<!--
Required, and checked by CI. Fill in each label once, on its own line, with real file paths and real values.
Then have an independent reviewer actually run the /ponytail-review skill on this diff. Below the labels, put its slash
command alone on a line, followed by its actual Verdict: Ship. line. Resolve every finding first.
Never write a verdict for a review that did not run. Text in comments or code fences does not count.
-->

Ponytail Mode:
Cody files inspected:
YAGNI cuts:
Diff/dep budget:
Shortcuts:

## Validation

<!--
Required, and checked by CI (the "PR validation" check fails until this is filled in, for human and bot authors alike).
Keep every item and tick its box. When one doesn't apply, tick it anyway and add "N/A: <why>" after it.
Screenshots and logs: mask every token, key, recovery code, OAuth code and email (at most a prefix like cdy_mcp_••••).
CI fails a PR that commits images or videos outside the asset folders, or carries a secret here or in its added lines.
-->

- [ ] Recorded the 4-line Reuse Receipt above (and linked `docs/plans/nimbus-*.md` for non-trivial changes)
- [ ] Ran stack checks for all touched areas (`host`: fmt/clippy/test; `apps/desktop`: typecheck/lint/test; `apps/ios`: swiftlint + CodyncKit-Package tests; `private-relay`: typecheck/test; `node tools/repo-lint.mjs`)
- [ ] Verified real end-to-end behavior on affected Nimbus apps (macOS headless Playwright / brass-cursor `agent-desktop`, iOS Simulator) — or marked N/A for non-app changes
- [ ] Preserved Nimbus hard invariants: remote/server agents ONLY (zero local client bots), single-app `Nimbus` macOS TCC, zero PostHog/Clerk/`codync.dev` leakage
- [ ] Ran Nimbus's `after-change` loop (`--base origin/main`) with independent review + verifier and updated affected docs (`docs/`, `docs/nimbus/`, `web/content/docs/`)
- [ ] Targets `main`

### Notes

<!-- Paste the after-change report or anything else the reviewer should know. -->
