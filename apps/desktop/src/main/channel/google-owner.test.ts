import assert from 'node:assert/strict'
import * as events from 'node:events'
import * as nodeCrypto from 'node:crypto'
import * as path from 'node:path'
import { test } from 'node:test'
import { b64url, computerIdRaw } from './crypto.ts'
import * as input from '../relay-pair/input.ts'
import { deferred, loadMainModule, settle } from '../../shared/test-support/main-module.ts'

// NB-007 phase 2 (docs/plans/nimbus-nb007-persistent-tester1.md): the owner's Google sign-in, `google-owner.ts`, run for
// real behind the real `BrowserAuthentication`, with a synthetic pin, a synthetic sealed profile and a mocked `fetch`.
// Nothing reaches the network; every key, state, verifier and code is made up here and compared, never printed.

const WEBSITE = 'https://www.nimbus.fan'
const REDIRECT = 'app.nimbus.mac://callback'
const TENANT = 'T0AGEBPJ5QB'
const SIGN_KEY = b64url(nodeCrypto.randomBytes(32))
const PIN = { origin: 'https://relay.owner.fixture.test', computerId: b64url(computerIdRaw(Buffer.from(SIGN_KEY, 'base64url'))), signKey: SIGN_KEY }
const PROFILE = { ...PIN, name: 'Tester1', seed: b64url(nodeCrypto.randomBytes(32)) }

type Result = { failure: string | null; error: string | null }
interface OwnerModule {
  googleOwnerSignIn: (window: null, onSelected: (computerId: string) => void) => Promise<Result | null>
}
interface Browser {
  authenticate: (url: string, scheme: string, accept?: (url: string, isCurrent: () => boolean) => Promise<boolean>) => Promise<string>
  handleURL: (url: string) => boolean
}
interface Post { url: string; init: RequestInit }

const ok = (body: unknown, status = 200) => new Response(JSON.stringify(body), { status, headers: { 'content-type': 'application/json' } })

function harness(respond: () => Response | Promise<Response> = () => ok({ ok: true, tenantId: TENANT })) {
  const opened: string[] = []
  const posts: Post[] = []
  const logs: string[] = []
  const randoms: { size: number; bytes: Buffer }[] = []
  const selected: string[] = []
  const record = (...args: unknown[]) => { logs.push(args.map(String).join(' ')) }
  const { BrowserAuthentication, AuthenticationEnded } = loadMainModule<{
    BrowserAuthentication: new (open: (url: string) => Promise<void>, timeoutMs?: number) => Browser
    AuthenticationEnded: unknown
  }>('browser-authentication', {}, { setTimeout: (fn: () => void, ms: number) => setTimeout(fn, ms).unref(), clearTimeout })
  const browser = new BrowserAuthentication(async (url) => { opened.push(url) }, 60_000)
  const auth = {
    authenticate: (url: string, scheme: string, accept?: (url: string, isCurrent: () => boolean) => Promise<boolean>) => browser.authenticate(url, scheme, accept),
    AuthenticationEnded,
  }
  const owner = loadMainModule<OwnerModule>('google-owner', {
    'node:crypto': {
      ...nodeCrypto,
      randomBytes: (size: number) => {
        const bytes = nodeCrypto.randomBytes(size)
        randoms.push({ size, bytes: Buffer.from(bytes) })
        return bytes
      },
    },
    electron: { BrowserWindow: class {} },
    './auth': auth,
    './channel/relay-servers': {
      relayServerFor: async (computerId: string, signKey: string) => (computerId === PIN.computerId && signKey === PIN.signKey ? PROFILE : null),
    },
    './environment': { buildConfig: { relayPair: PIN } },
    './relay-pair/input': { parsePin: input.parsePin },
  }, {
    Buffer, URL, URLSearchParams,
    fetch: async (url: unknown, init: RequestInit) => {
      posts.push({ url: String(url), init })
      return respond()
    },
    console: { log: record, info: record, warn: record, error: record, debug: record },
  })
  /** Starts one sign-in and waits until its browser URL was opened. */
  const start = async () => {
    const before = opened.length
    const result = owner.googleOwnerSignIn(null, (id) => { selected.push(id) })
    for (let i = 0; i < 20 && opened.length === before; i++) await settle()
    assert.equal(opened.length, before + 1, 'the sign-in opened its start URL')
    const url = new URL(opened[opened.length - 1] as string)
    return { result, url, state: url.searchParams.get('state') as string }
  }
  const callback = (query: string) => browser.handleURL(`${REDIRECT}?${query}`)
  return { owner, browser, auth, opened, posts, logs, randoms, selected, start, callback }
}

/** Values made inside the loaded module's own realm: compare their structure. */
const same = (actual: unknown, expected: unknown) => assert.deepEqual(JSON.parse(JSON.stringify(actual)), expected)
const bodyOf = (post: Post) => JSON.parse(String(post.init.body)) as Record<string, string>
const validCode = (length = 43) => b64url(nodeCrypto.randomBytes(Math.ceil(length * 3 / 4) + 3)).slice(0, length)

test('1: the start URL carries exactly the contract params; state and verifier are independent 32-byte values; S256 challenge', async () => {
  const h = harness()
  const { result, url, state } = await h.start()
  assert.equal(`${url.origin}${url.pathname}`, `${WEBSITE}/api/customer/google/start`)
  assert.deepEqual([...url.searchParams.keys()].sort(), ['code_challenge', 'native', 'redirect_uri', 'state'])
  assert.equal(url.searchParams.get('native'), 'mac')
  assert.equal(url.searchParams.get('redirect_uri'), REDIRECT)
  assert.ok(url.search.includes(`redirect_uri=${encodeURIComponent(REDIRECT)}`), 'redirect_uri is percent-encoded')
  assert.deepEqual(h.randoms.map((r) => r.size), [32, 32], 'two separate 32-byte draws')
  assert.equal(state, (h.randoms[0] as { bytes: Buffer }).bytes.toString('base64url'))
  assert.match(state, /^[A-Za-z0-9_-]{43}$/)
  assert.ok(h.callback(`state=${state}&code=${validCode()}`))
  same(await result, { failure: null, error: null })
  const verifier = bodyOf(h.posts[0] as Post).code_verifier as string
  assert.equal(verifier, (h.randoms[1] as { bytes: Buffer }).bytes.toString('base64url'))
  assert.equal(Buffer.from(verifier, 'base64url').length, 32)
  assert.notEqual(verifier, state)
  const challenge = nodeCrypto.createHash('sha256').update(verifier, 'ascii').digest('base64url')
  assert.equal(url.searchParams.get('code_challenge'), challenge)
  assert.notEqual(url.searchParams.get('code_challenge'), verifier, 'the verifier itself never leaves in the start URL')
  assert.ok(!url.toString().includes(verifier))
})

test('2: a mismatched or unknown state is rejected with no POST', async () => {
  const h = harness()
  const { result, state } = await h.start()
  const other = b64url(nodeCrypto.randomBytes(32))
  for (const query of [`state=${other}&code=${validCode()}`, `state=${state.slice(0, -1)}&code=${validCode()}`, `state=${state}x&code=${validCode()}`, `code=${validCode()}`, `state=&code=${validCode()}`]) {
    h.callback(query)
  }
  // Wrong redirect hosts / paths with the right state are not this callback either.
  h.browser.handleURL(`app.nimbus.mac://other?state=${state}&code=${validCode()}`)
  h.browser.handleURL(`app.nimbus.mac://callback/x?state=${state}&code=${validCode()}`)
  await settle()
  assert.equal(h.posts.length, 0)
  assert.deepEqual(h.selected, [])
  assert.ok(h.callback(`state=${state}&error=denied`))
  assert.equal((await result)?.failure, 'cancelled')
  assert.equal(h.posts.length, 0)
})

test('3: error=denied (incl. the website\'s missing/duplicated-code answer) sends no POST and selects nothing', async () => {
  const h = harness()
  const { result, state } = await h.start()
  assert.ok(h.callback(`state=${state}&error=denied`))
  const owner = await result
  assert.equal(owner?.failure, 'cancelled')
  assert.equal(h.posts.length, 0)
  assert.deepEqual(h.selected, [])
  // A later code for the same transaction is spent: still no POST.
  h.callback(`state=${state}&code=${validCode()}`)
  await settle()
  assert.equal(h.posts.length, 0)
  assert.deepEqual(h.selected, [])
})

test('4: code length 1 and 4096 are exchanged; 0, 4097, padded, non-base64url and missing are rejected with no POST', async () => {
  for (const length of [1, 4096]) {
    const h = harness()
    const { result, state } = await h.start()
    const code = validCode(length)
    h.callback(`state=${state}&code=${code}`)
    same(await result, { failure: null, error: null })
    assert.equal(h.posts.length, 1)
    assert.equal(bodyOf(h.posts[0] as Post).code, code)
  }
  const h = harness()
  const { result, state } = await h.start()
  for (const code of ['', validCode(4097), `${validCode(42)}=`, `${validCode(41)}==`, 'abc+def', 'abc/def', 'abc%20def', 'ab.cd', 'abc%3D']) {
    h.callback(`state=${state}&code=${code}`)
  }
  h.callback(`state=${state}`)
  h.callback(`state=${state}&code=${validCode()}&code=${validCode()}`)
  h.callback(`state=${state}&code=${validCode()}&error=denied`)
  await settle()
  assert.equal(h.posts.length, 0)
  assert.deepEqual(h.selected, [])
  h.callback(`state=${state}&error=denied`)
  assert.equal((await result)?.failure, 'cancelled')
  assert.equal(h.posts.length, 0)
})

test('5: a duplicated or replayed callback makes at most one POST', async () => {
  const gate = deferred()
  const h = harness(async () => {
    await gate.promise
    return ok({ ok: true, tenantId: TENANT })
  })
  const first = await h.start()
  const url = `state=${first.state}&code=${validCode()}`
  assert.ok(h.callback(url))
  assert.ok(h.callback(url))
  h.callback(`state=${first.state}&code=${validCode()}`)
  await settle()
  gate.resolve()
  same(await first.result, { failure: null, error: null })
  assert.equal(h.posts.length, 1)
  assert.equal(h.callback(url), false, 'after completion nothing waits')
  // Replayed into the next transaction: a stale state is not it.
  const second = await h.start()
  h.callback(url)
  await settle()
  assert.equal(h.posts.length, 1)
  h.callback(`state=${second.state}&error=denied`)
  assert.equal((await second.result)?.failure, 'cancelled')
  assert.equal(h.posts.length, 1)
  assert.equal(h.selected.length, 1)
})

test('6: exactly one POST with the exact JSON body, no cookies, no redirect following, nothing secret logged', async () => {
  for (const respond of [
    () => ok({ ok: true, tenantId: TENANT }),
    () => new Response('', { status: 302, headers: { location: `${WEBSITE}/elsewhere` } }),
    () => ok({ ok: false, error: 'server' }, 500),
    () => { throw new TypeError('fetch failed') },
  ]) {
    const h = harness(respond)
    const { result, state } = await h.start()
    const code = validCode()
    h.callback(`state=${state}&code=${code}`)
    const owner = await result
    assert.equal(h.posts.length, 1, 'one POST, no retry')
    const post = h.posts[0] as Post
    assert.equal(post.url, `${WEBSITE}/api/customer/google/callback`)
    assert.equal(post.init.method, 'POST')
    assert.equal(post.init.redirect, 'manual')
    assert.equal(post.init.credentials, 'omit')
    same(post.init.headers, { 'content-type': 'application/json' })
    const body = bodyOf(post)
    assert.deepEqual(Object.keys(body).sort(), ['code', 'code_verifier', 'redirect_uri', 'state'])
    assert.equal(body.code, code)
    assert.equal(body.state, state)
    assert.equal(body.redirect_uri, REDIRECT)
    const secrets = [code, state, body.code_verifier as string]
    const visible = [...h.logs, JSON.stringify(owner)]
    for (const secret of secrets) assert.ok(!visible.some((line) => line.includes(secret)), 'no code, state or verifier in logs or results')
    if (owner?.failure !== null) assert.deepEqual(h.selected, [])
  }
})

test('7: only 200 {ok:true, tenantId:"T0AGEBPJ5QB"} exactly selects Tester1', async () => {
  const bad: [unknown, number][] = [
    [{ ok: true, tenantId: 't0agebpj5qb' }, 200],
    [{ ok: true, tenantId: 'T0AGEBPJ5QC' }, 200],
    [{ ok: true, tenantId: ` ${TENANT}` }, 200],
    [{ ok: true }, 200],
    [{ ok: 'true', tenantId: TENANT }, 200],
    [{ ok: 1, tenantId: TENANT }, 200],
    [{ ok: false, tenantId: TENANT }, 200],
    [{ ok: true, tenantId: TENANT }, 201],
    [{ ok: true, tenantId: TENANT }, 204 as number],
    [[{ ok: true, tenantId: TENANT }], 200],
  ]
  for (const [body, status] of bad) {
    const h = harness(() => (status === 204 ? new Response(null, { status }) : ok(body, status)))
    const { result, state } = await h.start()
    h.callback(`state=${state}&code=${validCode()}`)
    const owner = await result
    assert.equal(owner?.failure, 'error', `${JSON.stringify(body)} ${status}`)
    assert.deepEqual(h.selected, [], `${JSON.stringify(body)} ${status}`)
    assert.equal(h.posts.length, 1)
  }
  const h = harness()
  const { result, state } = await h.start()
  h.callback(`state=${state}&code=${validCode()}`)
  same(await result, { failure: null, error: null })
  assert.deepEqual(h.selected, [PIN.computerId])
})

test('8: MFA 403 keeps connections, selects nothing, clears the transaction; a new start works (also after an unanswered one)', async () => {
  let mfa = true
  const h = harness(() => (mfa ? ok({ ok: false, error: 'google_mfa_required' }, 403) : ok({ ok: true, tenantId: TENANT })))
  const first = await h.start()
  const url = `state=${first.state}&code=${validCode()}`
  h.callback(url)
  const owner = await first.result
  assert.equal(owner?.failure, 'verification')
  assert.match(owner?.error ?? '', /MFA/)
  assert.deepEqual(h.selected, [])
  assert.equal(h.posts.length, 1, 'no auto retry')
  assert.equal(h.callback(url), false, 'the transaction is cleared')
  await settle()
  assert.equal(h.posts.length, 1)

  // No binding on the website: nothing comes back. The next normal start must still work.
  const unanswered = await h.start()
  mfa = false
  const next = await h.start()
  assert.notEqual(next.state, first.state)
  assert.notEqual(next.state, unanswered.state)
  assert.equal((await unanswered.result)?.failure, 'cancelled')
  h.callback(`state=${unanswered.state}&code=${validCode()}`)
  await settle()
  assert.equal(h.posts.length, 1, 'the abandoned transaction cannot be exchanged')
  h.callback(`state=${next.state}&code=${validCode()}`)
  same(await next.result, { failure: null, error: null })
  assert.equal(h.posts.length, 2)
  assert.deepEqual(h.selected, [PIN.computerId])
})

/** The real AccountService (`account.ts`) with no Clerk configured and the real owner sign-in wired as `server-app.ts` does. */
function accountWith(h: ReturnType<typeof harness>) {
  const touched: string[] = []
  const { AccountService } = loadMainModule<{ AccountService: new () => {
    ownerSignIn: unknown
    state: { busy: boolean; error: string | null; user: unknown }
    signIn: (provider: string, window?: null) => Promise<string | null>
  } }>('account', {
    'node:events': events,
    'node:fs': { promises: {} },
    'node:path': path,
    electron: { app: { getPath: () => '/synthetic' }, BrowserWindow: class {}, ipcMain: { handle: () => {} } },
    './auth': h.auth,
    './cloud': { dropDeviceKey: () => touched.push('dropDeviceKey'), revokeThisDevice: () => touched.push('revokeThisDevice') },
    './environment': { buildConfig: {}, deviceOnly: false, identity: { appId: 'app.nimbus.mac', environment: 'main' } },
    './sealed-file': { readSealed: () => touched.push('readSealed'), writeSealed: () => touched.push('writeSealed') },
  }, { process: { env: {} }, Buffer, URL })
  const account = new AccountService()
  account.ownerSignIn = () => h.owner.googleOwnerSignIn(null, (id) => { h.selected.push(id) })
  return { account, touched }
}

test('8 (account wiring): after MFA the account keeps its state and a new Google start opens a new transaction', async () => {
  let mfa = true
  const h = harness(() => (mfa ? ok({ ok: false, error: 'google_mfa_required' }, 403) : ok({ ok: true, tenantId: TENANT })))
  const { account, touched } = accountWith(h)
  const first = account.signIn('google')
  for (let i = 0; i < 20 && h.opened.length === 0; i++) await settle()
  const state = new URL(h.opened[0] as string).searchParams.get('state')
  h.callback(`state=${state}&code=${validCode()}`)
  assert.equal(await first, 'verification')
  assert.equal(account.state.busy, false)
  assert.match(account.state.error ?? '', /MFA/)
  assert.deepEqual(touched, [], 'no sign-out, revoke or stored-state change')
  assert.deepEqual(h.selected, [])
  mfa = false
  const second = account.signIn('google')
  for (let i = 0; i < 20 && h.opened.length === 1; i++) await settle()
  assert.equal(h.opened.length, 2, 'a normal restart opens a new transaction')
  h.callback(`state=${new URL(h.opened[1] as string).searchParams.get('state')}&code=${validCode()}`)
  assert.equal(await second, null)
  assert.deepEqual(h.selected, [PIN.computerId])
})

test('8 (account wiring): a transaction that never gets a callback does not block a later normal start', async () => {
  const h = harness()
  const { account } = accountWith(h)
  const first = account.signIn('google')
  for (let i = 0; i < 20 && h.opened.length === 0; i++) await settle()
  assert.equal(h.opened.length, 1)
  assert.equal(account.state.busy, false, 'the browser wait does not hold busy')
  // The website had no binding: nothing ever comes back. The owner clicks Google again.
  const again = account.signIn('google')
  for (let i = 0; i < 20 && h.opened.length === 1; i++) await settle()
  assert.equal(h.opened.length, 2, 'the second click must start a new transaction (busy must not stay on during the browser wait)')
  assert.equal(await first, 'cancelled', 'the replaced transaction ends cancelled')
  h.callback(`state=${new URL(h.opened[0] as string).searchParams.get('state')}&code=${validCode()}`)
  await settle()
  assert.equal(h.posts.length, 0, 'its late callback is ignored')
  h.callback(`state=${new URL(h.opened[1] as string).searchParams.get('state')}&code=${validCode()}`)
  assert.equal(await again, null)
  assert.equal(h.posts.length, 1)
  assert.deepEqual(h.selected, [PIN.computerId])
})
