import assert from 'node:assert/strict'
import { test } from 'node:test'
import { assertSafeResetTargets, environmentProfile, hostEnvironmentError } from './environment.ts'

test('development installations cannot share production resources and self-updates are disabled', () => {
  const prod = environmentProfile('main')
  const dev = environmentProfile('dev')
  assert.equal(prod.name, 'Nimbus')
  assert.equal(prod.userDataFolder, 'Nimbus Desktop')
  assert.equal(prod.appId, 'app.nimbus.mac')
  assert.equal(prod.scheme, 'nimbus')
  assert.equal(prod.port, 19422)
  assert.equal(prod.dataFolder, '.nimbus-host')
  assert.equal(prod.hostLabel, 'app.nimbus.mac.host')
  assert.equal(prod.screenLabel, 'app.nimbus.mac.screen')
  // Single-app TCC: no separately named screen app; the label only identifies the old login item's launchd job.
  for (const profile of [prod, dev]) {
    assert.equal('screenName' in profile, false)
    for (const value of Object.values(profile)) assert.doesNotMatch(String(value), /Nimbus(Dev)?Screen/)
  }
  assert.equal(dev.screenLabel, 'app.nimbus.mac.dev.screen')
  assert.equal(prod.supervisor, 'codync-hostw.exe')
  assert.equal(prod.releaseUpdates, false)
  assert.equal(dev.releaseUpdates, false)
  for (const key of (Object.keys(prod) as (keyof typeof prod)[]).filter((k) => k !== 'releaseUpdates')) {
    assert.notEqual(dev[key], prod[key], key)
  }
})

test('a development app rejects production and old unidentified hosts', () => {
  assert.equal(hostEnvironmentError('main', undefined), null)
  assert.equal(hostEnvironmentError('main', 'main'), null)
  assert.equal(hostEnvironmentError('dev', 'dev'), null)
  assert.ok(hostEnvironmentError('dev', undefined))
  assert.ok(hostEnvironmentError('dev', 'main'))
  assert.ok(hostEnvironmentError('main', 'dev'))
})

test('reset targets allow only exact Nimbus folders and reject legacy, case-folded, symlinked or arbitrary dirs', () => {
  const identityReal = (p: string) => p
  const base = {
    environment: 'main' as const,
    isPackaged: true,
    appData: '/Users/test/Library/Application Support',
    homeDir: '/Users/test',
    userData: '/Users/test/Library/Application Support/Nimbus Desktop',
    hostData: '/Users/test/.nimbus-host',
    realpath: identityReal,
  }
  assert.deepEqual(assertSafeResetTargets(base), {
    userData: '/Users/test/Library/Application Support/Nimbus Desktop',
    hostData: '/Users/test/.nimbus-host',
  })
  assert.deepEqual(
    assertSafeResetTargets({
      ...base,
      environment: 'dev',
      userData: '/Users/test/Library/Application Support/Nimbus Desktop Dev',
      hostData: '/Users/test/.nimbus-host-dev',
    }),
    {
      userData: '/Users/test/Library/Application Support/Nimbus Desktop Dev',
      hostData: '/Users/test/.nimbus-host-dev',
    },
  )
  // Unpackaged dev sandbox is allowed when both paths live under the sandbox and avoid protected dirs.
  assert.deepEqual(
    assertSafeResetTargets({
      ...base,
      environment: 'dev',
      isPackaged: false,
      userData: '/tmp/worktree-sandbox/desktop',
      hostData: '/tmp/worktree-sandbox',
    }),
    {
      userData: '/tmp/worktree-sandbox/desktop',
      hostData: '/tmp/worktree-sandbox',
    },
  )
  // Case-folded legacy folders on APFS must be rejected.
  for (const badUserData of [
    '/Users/test/Library/Application Support/nimbus',
    '/Users/test/Library/Application Support/OPENBOT',
    '/Users/test/Library/Application Support/Nimbus Next',
    '/Users/test/Library/Application Support',
    '/tmp/arbitrary-user-data',
  ]) {
    assert.throws(() => assertSafeResetTargets({ ...base, userData: badUserData }))
  }
  for (const badHostData of [
    '/Users/test/.NIMBUS',
    '/Users/test/.nimbus-h1-devkey',
    '/Users/test/.codync',
    '/Users/test',
    '/tmp/arbitrary-host-data',
  ]) {
    assert.throws(() => assertSafeResetTargets({ ...base, hostData: badHostData }))
  }
  // Symlink masquerading as the isolated folder must be rejected once resolved.
  assert.throws(() =>
    assertSafeResetTargets({
      ...base,
      realpath: (p) => (p === '/Users/test/.nimbus-host' ? '/Users/test/.nimbus' : p),
    }),
  )
  assert.throws(() =>
    assertSafeResetTargets({
      ...base,
      realpath: (p) => (p === '/Users/test/Library/Application Support/Nimbus Desktop' ? '/Users/test/Library/Application Support/Nimbus' : p),
    }),
  )
})
