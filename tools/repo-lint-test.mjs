// Self-check for the repository lint: node tools/repo-lint-test.mjs. Runs it on a scratch repository.
import { execFileSync } from 'node:child_process'
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { dirname, join } from 'node:path'
import { lint } from './repo-lint.mjs'

// A git hook runs this with GIT_DIR, GIT_INDEX_FILE and friends pointing at the real repository: without clearing
// them, the scratch repository's init, add and commit would land there (once it committed onto the branch and set
// core.bare in the shared config).
for (const name of Object.keys(process.env)) if (name.startsWith('GIT_')) delete process.env[name]

for (const key of ['NIMBUS_LINT_BASE', 'PONYTAIL_SIZE_OVERRIDE', 'PR_BODY']) delete process.env[key]

let failures = 0
const check = (ok, what) => {
  if (!ok) {
    failures++
    console.error('FAIL', what)
  }
}

const repo = mkdtempSync(join(tmpdir(), 'repo-lint-'))
const git = (...args) => execFileSync('git', args, { cwd: repo, encoding: 'utf8', stdio: 'pipe' })
const write = (path, text) => {
  mkdirSync(dirname(join(repo, path)), { recursive: true })
  writeFileSync(join(repo, path), text)
}
const names = (options) => lint(repo, options).map(([check]) => check.name).sort()

try {
  git('init', '-q')
  write('CLAUDE.md', 'rule\n'.repeat(100))
  const contract = readFileSync(new URL('../AGENTS.md', import.meta.url), 'utf8')
  write('AGENTS.md', contract)
  write('GEMINI.md', 'rule\n')
  write('host/src/a.rs', 'tracing::warn!(error = format!("{e:#}"), "x");\nconn.execute("UPDATE t SET error = ?2", p);\nlet r = a % e;\n')
  write('apps/project.yml', 'CURRENT_PROJECT_VERSION: 24\n')
  write('.github/workflows/ci.yml', 'name: Nimbus CI\n')
  write('docs/nimbus/START-HERE.md', 'Never use cua-driver or POSTHOG_CLI_API_KEY.\n')
  const brands = {
    desktop: ['apps/desktop/src/renderer/components/agent-brands.ts', (gemini) => `  'claude-acp': { color: '#D97757' },\n  gemini: { color: '#9178C7', gradient: 'linear-gradient(to ${gemini}, #4796E3, #9178C7, #C96673)' },\n`],
    ios: ['apps/ios/Kit/Sources/CodyncKit/Design/AgentBrand.swift', () => '"claude-acp": AgentBrand(color: 0xD97757),\n"gemini": AgentBrand(color: 0x9178C7, gradient: [0x4796E3, 0x9178C7, 0xC96673]),\n'],
  }
  for (const [path, text] of Object.values(brands)) write(path, text('top right'))
  git('add', '-A')
  git('-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'base')
  check(names().length === 0, `a clean tree passes (docs explaining bans allowed): ${names()}`)

  write('AGENTS.md', contract.replace('Ponytail Mode: ultra', 'Ponytail Mode: lite'))
  check(names().includes('ponytail-contract'), 'blocks an inactive contract')
  write('AGENTS.md', contract)
  for (const name of ['REUSE-MAP', 'ARCHITECTURE-DELTA', 'FOURTH']) write(`docs/nimbus/${name}.md`, 'text\n')
  check(names().includes('nimbus-overlay'), 'blocks a fourth overlay file')
  rmSync(join(repo, 'docs/nimbus/FOURTH.md'))
  write('host/src/config.rs', 'const KEY: &str = "MINIMA_API_KEY";\n')
  write('cloud/wrangler.toml', 'route = "api.codync.dev/*"\n')
  check(names().join() === 'nimbus-master-secret,nimbus-upstream-leak', 'blocks host keys and active upstream routes')
  rmSync(join(repo, 'cloud/wrangler.toml'))
  write('cloud/package.json', JSON.stringify({ scripts: { deploy: 'wrangler deploy --route api.codync.dev' } }))
  check(names().includes('nimbus-upstream-leak'), 'blocks upstream npm deploys without a Wrangler route')
  write('cloud/package.json', JSON.stringify({ dependencies: { '@clerk/backend': '3.20.1' } }))
  for (const comment of ['// shortcut: one worker', '/* shortcut: one worker, */', 'run();' + '// shortcut: one worker']) {
    write('host/src/config.rs', comment + '\n')
    check(names().includes('ponytail-shortcut'), `shortcut must name an upgrade trigger: ${comment}`)
  }
  write('host/src/config.rs', '// shortcut: one worker, shard at 100 tenants\nstruct Keys { shortcut: bool }\n')
  check(names().length === 0, 'allows a bounded shortcut and ordinary fields')
  rmSync(join(repo, 'host/src/config.rs'))

  const path = 'docs/nimbus/START-HERE.md'
  for (const lines of [600, 601]) {
    write(path, 'added\n'.repeat(lines + 1)) // One original line removed.
    git('add', path)
    check(names({ staged: true }).join() === (lines > 600 ? 'ponytail-size' : ''), `staged cap at ${lines} lines`)
  }
  process.env.PONYTAIL_SIZE_OVERRIDE = 'ponytail-size-override: keep the migration atomic'
  check(names({ staged: true }).length === 0, 'a justified size override permits a large change')
  delete process.env.PONYTAIL_SIZE_OVERRIDE
  process.env.NIMBUS_LINT_BASE = git('rev-parse', 'HEAD').trim()
  process.env.PR_BODY = 'ponytail-size-override:  '
  check(names().includes('ponytail-size'), 'CI blocks a blank size justification')
  process.env.PR_BODY += 'keep the migration atomic'
  check(names().length === 0, 'CI accepts a justified override')
  delete process.env.NIMBUS_LINT_BASE
  delete process.env.PR_BODY
  git('checkout', 'HEAD', '--', path)

  write('host/src/b.rs', 'tracing::warn!(error = %e, "x");\ntracing::warn!(error = ?err, "y");\n')
  for (const shorthand of ['tracing::warn!(%error, "x");', 'tracing::debug!(?e, bot = %id, "x");', 'tracing::warn!(err = %e, "x");']) {
    write('host/src/c.rs', `${shorthand}\n`)
    check(names().includes('tracing-error-format'), `flags ${shorthand}`)
  }
  rmSync(join(repo, 'host/src/c.rs'))
  // The brand tables agree on the gradient's direction, written each platform's way (macOS + iOS).
  write(brands.desktop[0], brands.desktop[1]('bottom'))
  check(names().join() === 'agent-brands,tracing-error-format', `flags a brand that differs: ${names()}`)
  write(brands.desktop[0], brands.desktop[1]('top right'))

  write('.github/workflows/leak.yml', 'run: curl https://discord.codync.dev/mentions\n')
  write('CLAUDE.md', 'rule\n'.repeat(111))
  check(names().join() === 'agent-file-length,nimbus-upstream-leak,tracing-error-format', `working tree catches length, leak, and tracing: ${names()}`)
  check(names({ staged: true }).length === 0, `staged reads the index, not the working tree: ${names({ staged: true })}`)

  // Manual TestFlight build-number bumps in apps/project.yml are allowed in Nimbus.
  write('apps/project.yml', 'CURRENT_PROJECT_VERSION: 25\n')
  git('add', '-A')
  check(names().join() === 'agent-file-length,nimbus-upstream-leak,tracing-error-format', `tracked files: ${names()}`)
  check(names({ staged: true }).join() === 'agent-file-length,nimbus-upstream-leak,tracing-error-format', `staged (CURRENT_PROJECT_VERSION allowed): ${names({ staged: true })}`)

  // A commit is checked on its own files: violations already in the tree don't block unrelated commits.
  git('-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'violations')
  write('docs.md', 'text\n')
  git('add', 'docs.md')
  check(names({ staged: true }).length === 0, `staged checks only the commit's files: ${names({ staged: true })}`)
  check(names().join() === 'agent-file-length,nimbus-upstream-leak,tracing-error-format', `the whole tree still fails: ${names()}`)
  write('AGENTS.md', contract + 'rule\n'.repeat(110))
  git('add', 'AGENTS.md')
  check(names({ staged: true }).join() === 'agent-file-length', `a staged agent file is measured: ${names({ staged: true })}`)

  // A merge brings in files checked when they landed: only one that differs from both sides counts.
  git('-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'long')
  git('checkout', '-qb', 'side', 'HEAD~2')
  write('host/src/d.rs', 'tracing::warn!(%error, "x");\n')
  git('add', '-A')
  git('-c', 'user.email=t@t', '-c', 'user.name=t', 'commit', '-qm', 'side')
  git('checkout', '-q', '-')
  git('-c', 'user.email=t@t', '-c', 'user.name=t', 'merge', '-q', '--no-commit', '--no-ff', 'side')
  check(names({ staged: true }).length === 0, `a clean merge passes: ${names({ staged: true })}`)
} finally {
  rmSync(repo, { recursive: true, force: true })
}

if (failures) {
  console.error(`${failures} check(s) failed`)
  process.exit(1)
}
console.log('repo lint: all checks passed')
