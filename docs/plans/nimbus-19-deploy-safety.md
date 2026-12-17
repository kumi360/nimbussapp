# NIM-19 · Marginal-on-Cody deployment safety

**Status: built**

## Sources of truth and reuse receipt

1. **Docs checked** — docs/nimbus/{START-HERE,REUSE-MAP,ARCHITECTURE-DELTA}.md and web/content/docs/cloud-assistants.mdx.
2. **Existing code surveyed** — host/src/cloud_cli.rs, host/crates/agent/src/backends/catalog.rs, apps/desktop/tools/local-cloud.mjs and both Worker configs.
3. **Disposition** — extend the existing hook, lint and PR scripts and the repository lint workflow.
4. **Scope & proof** — local and CI enforcement only. Independent fixture checks and local Worker suites exercise this change without credentials, UI changes or deployment.

## Ponytail Cody-Reuse Gate

Ponytail Mode: ultra
Cody files inspected: tools/hooks/{bash,edit}-guard.mjs, tools/repo-lint.mjs, tools/pr-validation.py, .githooks/pre-commit
YAGNI cuts: no new framework, upstream mirror, cross-stack harness or production bindings
Diff/dep budget: aim for 300 net lines, maximum 600 without a justified override, zero new dependencies
Shortcuts: none planned

## Decided

| Need | Already there | Gap |
| --- | --- | --- |
| Prevent upstream deployment | Worker bindings, release entry point and shell guard | Upstream domains and databases active, legacy tool deploys |
| Gate changes | Edit guard, pre-commit, repository lint and PR validation | Missing mode, scope, size and review requirements |
| Verify both Workers | Lockfiles, type checks and tests | CI and staged checks omit them, local comparison targets dev |

## Traps and pass criteria

Keep local bindings usable. Verify guards reject the four issue examples, lint catches staged and PR changes, and both Worker suites pass. A review must actually run independently. A PR body alone cannot authenticate a reviewer. No production rollout is part of this change.
