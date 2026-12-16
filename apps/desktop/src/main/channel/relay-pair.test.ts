import assert from 'node:assert/strict'
import * as nodeCrypto from 'node:crypto'
import { closeSync, openSync, readFileSync } from 'node:fs'
import * as path from 'node:path'
import { after, before, test, type TestContext } from 'node:test'
import { fileURLToPath } from 'node:url'
import { ml_kem768_x25519 as xwing } from '@noble/post-quantum/hybrid.js'
import * as channelCrypto from './crypto.ts'
import type { Socket } from './relay-channel.ts'
import * as input from '../relay-pair/input.ts'
import * as pairRun from '../relay-pair/run.ts'
import { deferred, loadMainModule, settle } from '../../shared/test-support/main-module.ts'

// NB-006 relay pairing run (docs/plans/nimbus-nb006-relay-pair.md): the real `relay-pair/index.ts` and `request.ts`,
// loaded by `loadMainModule` behind fail-closed boundaries (Electron, the environment, the OS end of the two pipes,
// stdout, exit and the signed dial), driving the real `PairOnce` and `RelayChannel` against one disposable synthetic
// relay and host. Every key, code, digit and origin is made up here and dies with the test; codes, digits, offer ids and
// keys are compared, never printed. The host follows host/src/remote/channel.rs (the hello's `dk` and `pair` are the
// dial's; pairingClosed before crypto), channel/pairing.rs (one `pair`, its operator asked, 403 on decline, the code
// spent on approval, then `4100`) and api/remote.rs + hub.rs (`forgetDevice` removes the caller's own key whatever the
// body says, then `revoked` 4003). Those stay proven by their own Rust tests (`a_device_forgets_only_itself`): read
// for this fixture, not run.

const { b64url, unb64url, FrameCodec, offerId, pairCheckCode, rawPublic } = channelCrypto
const ORIGIN = 'https://relay.pair.fixture.test'
const APP_DATA = '/synthetic/app-data'
const NORMAL_PROFILE = 'Nimbus Desktop'
const QA_PROFILE = '/synthetic/qa/relay-pair-profile'
const OPEN = 1
const CLOSED = 3

// MARK: independent protocol values (remote-relay.md §1, §4.1), apart from the app's

const bytes = (part: string | Uint8Array) => (typeof part === 'string' ? Buffer.from(part, 'utf8') : Buffer.from(part))
const joined = (...parts: (string | Uint8Array)[]) => Buffer.concat(parts.map(bytes))
const sha256 = (...parts: (string | Uint8Array)[]) => nodeCrypto.createHash('sha256').update(joined(...parts)).digest()
const computerIdOf = (signPub: Uint8Array) => b64url(sha256(signPub).subarray(0, 16))
const offerIdOf = (code: string) => b64url(sha256('codync/offer/v1', unb64url(code)).subarray(0, 16))
/** The 6 digits the host shows its operator. */
const checkDigits = (dk: Uint8Array, hostSignPub: Uint8Array) =>
  String(sha256('codync/pair-check/v1', dk, hostSignPub).readUInt32BE(0) % 1_000_000).padStart(6, '0')
const verifyingKey = (raw: Uint8Array) => nodeCrypto.createPublicKey({ key: { kty: 'OKP', crv: 'Ed25519', x: b64url(raw) }, format: 'jwk' })

function ed25519() {
  const { privateKey, publicKey } = nodeCrypto.generateKeyPairSync('ed25519')
  return { key: privateKey, pub: unb64url((publicKey.export({ format: 'jwk' }) as { x: string }).x) }
}

/** Compares a secret or a key without ever printing either side. */
function sameSecret(actual: unknown, expected: unknown, what: string) {
  assert.ok(actual === expected, `${what}: not the expected value (values not printed)`)
}

function noSecretIn(texts: readonly string[], secrets: readonly string[], where: string) {
  for (const [i, secret] of secrets.entries()) assert.ok(!texts.some((t) => t.includes(secret)), `secret #${i} reached ${where} (not printed)`)
}

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value)

const idle = async () => {
  for (let i = 0; i < 40; i++) await settle()
}

// MARK: no network, no printing

const outbound: string[] = []
const warnings: string[] = []
const real = { fetch: globalThis.fetch, WebSocket: globalThis.WebSocket, warn: console.warn }

before(() => {
  globalThis.fetch = (async () => {
    outbound.push('fetch')
    throw new Error('This test reaches no network.')
  }) as typeof fetch
  globalThis.WebSocket = class {
    static readonly OPEN = OPEN
    constructor() {
      outbound.push('WebSocket')
      throw new Error('This test opens no socket.')
    }
  } as unknown as typeof WebSocket
  console.warn = (...args: unknown[]) => void warnings.push(args.map(String).join(' '))
})
after(() => {
  globalThis.fetch = real.fetch
  globalThis.WebSocket = real.WebSocket
  console.warn = real.warn
})

// MARK: synthetic relay and host

type Listener = (event: { data?: unknown; code?: number }) => void
type DeviceId = { key: nodeCrypto.KeyObject; publicKey: string }

interface HelloSeen {
  socket: number
  pair: boolean
  dk: string
  ek: string
  n: string
  /** hs1 checked out under `dk`. */
  signed: boolean
  /** The handshake transcript hash, once welcomed. */
  transcript: string | null
}

/** A request the host opened. A `pair` body holds the code: compare it with `sameSecret` only. */
interface CallSeen {
  socket: number
  pair: boolean
  method: string
  body: Record<string, unknown>
}

/** On the host's screen. Only its operator answers it (`decide`); nothing the device sends does. */
interface Question {
  dk: string
  name: string
  platform: string
  digits: string
  answer: (approve: boolean) => void
}

class SyntheticHost {
  readonly identity = ed25519()
  readonly computerId = computerIdOf(this.identity.pub)
  readonly signKey = b64url(this.identity.pub)
  /** What signs `welcome`: this host's key unless a test puts an impostor's here. */
  welcomeKey: nodeCrypto.KeyObject = this.identity.key
  pairOk: Record<string, unknown> = { computerId: this.computerId, name: 'Synthetic QA Host' }
  helloOk: Record<string, unknown> = { computerId: this.computerId, signKey: this.signKey, name: 'Synthetic QA Host', minApp: '0.0.0' }
  /** Whether the pairing socket closes `4100` after its answer, as the real host does. */
  closesPaired = true
  /** `forgetDevice`: answer then revoke; revoke alone (the close beat the answer); or the socket lost after removal. */
  forget: 'answer' | 'revokeFirst' | 'lost' = 'answer'
  /** Live one-time codes on the host, and the offer ids the relay's ACL still holds (they can lag). */
  readonly codes = new Set<string>()
  readonly published = new Set<string>()
  /** Device rows: key → name. */
  readonly devices = new Map<string, string>()
  readonly dials: { url: URL; kid: string; computerId: string; signer: boolean; logClose: boolean | undefined }[] = []
  readonly links: Link[] = []
  /** Why the relay turned a dial away (never the URL: it can carry an offer id). */
  readonly refused: string[] = []
  readonly hellos: HelloSeen[] = []
  readonly calls: CallSeen[] = []
  readonly questions: Question[] = []
  readonly decisions: boolean[] = []
  readonly forgotten: string[] = []
  /** Every text that crossed the relay: what its operator could read. */
  readonly wire: string[] = []

  issue() {
    const code = b64url(nodeCrypto.randomBytes(16))
    this.codes.add(code)
    this.published.add(offerIdOf(code))
    return code
  }

  /** The operator answers one question on the host. */
  decide(question: Question, approve: boolean) {
    if (!this.questions.includes(question)) throw new Error('That request is gone.')
    this.decisions.push(approve)
    question.answer(approve)
  }

  withdraw(question: Question | null) {
    const at = question ? this.questions.indexOf(question) : -1
    if (at >= 0) this.questions.splice(at, 1)
  }

  /** `dialRelay(url, device, computerId, logClose)`'s place: the private relay at `ORIGIN`, in front of this host. */
  dial = (url: URL, device: DeviceId, computerId: string, logClose?: boolean): Socket => {
    this.dials.push({ url, kid: device.publicKey, computerId, signer: b64url(rawPublic(device.key)) === device.publicKey, logClose })
    const link = new Link(this, this.dials.length, device.publicKey, url.searchParams.has('pair'))
    this.links.push(link)
    const refusal = this.admit(url, device.publicKey, computerId)
    if (refusal) {
      this.refused.push(refusal)
      link.end(1006)
    } else link.deliver({ t: 'presence', online: true })
    return link
  }

  private admit(url: URL, kid: string, computerId: string): string | null {
    if (url.protocol !== 'https:' || url.origin !== ORIGIN || url.username || url.password || url.hash) return 'origin'
    if (computerId !== this.computerId || url.pathname !== `/v1/relay/device/${this.computerId}`) return 'computer'
    const keys = [...url.searchParams.keys()].sort().join(',')
    if (url.searchParams.get('v') !== '1' || (keys !== 'v' && keys !== 'pair,v')) return 'query'
    const offer = url.searchParams.get('pair')
    if (offer !== null) return this.published.has(offer) ? null : 'offer'
    return this.devices.has(kid) ? null : 'acl'
  }
}

/** One relayed socket: the device's `Socket`, and the host's session on the far end. */
class Link implements Socket {
  readyState = OPEN
  closedWith: number | null = null
  private readonly host: SyntheticHost
  private readonly index: number
  private readonly kid: string
  private readonly pair: boolean
  private readonly listeners = new Map<string, Listener[]>()
  private codec: InstanceType<typeof FrameCodec> | null = null
  private question: Question | null = null
  private asked = false

  constructor(host: SyntheticHost, index: number, kid: string, pair: boolean) {
    this.host = host
    this.index = index
    this.kid = kid
    this.pair = pair
  }

  addEventListener(type: 'open' | 'message' | 'close' | 'error', listener: Listener) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener])
  }

  send(raw: string) {
    if (this.readyState !== OPEN) return
    this.host.wire.push(raw)
    const wire = JSON.parse(raw) as Record<string, unknown>
    if (wire.t === 'hello') this.hello(wire)
    else if (wire.t === 'f') this.frame(wire)
  }

  close(code = 1000) {
    // As the real WebSocket does.
    if (code !== 1000 && (code < 3000 || code > 4999)) throw new Error(`InvalidAccessError: invalid code ${code}`)
    this.end(code)
  }

  deliver(message: unknown) {
    if (this.readyState !== OPEN) return
    const raw = JSON.stringify(message)
    this.host.wire.push(raw)
    setImmediate(() => this.emit('message', { data: raw }))
  }

  /** Either end closes it: its question leaves the host's screen; the device hears after what was sent before. */
  end(code: number) {
    if (this.readyState === CLOSED) return
    this.readyState = CLOSED
    this.closedWith = code
    this.host.withdraw(this.question)
    this.question = null
    setImmediate(() => this.emit('close', { code }))
  }

  private emit(type: string, event: { data?: unknown; code?: number }) {
    for (const listener of this.listeners.get(type) ?? []) listener(event)
  }

  private hello(wire: Record<string, unknown>) {
    const text = (key: string) => (typeof wire[key] === 'string' ? (wire[key] as string) : '')
    const seen: HelloSeen = { socket: this.index, pair: wire.pair === true, dk: text('dk'), ek: text('ek'), n: text('n'), signed: false, transcript: null }
    this.host.hellos.push(seen)
    // channel.rs: the hello's key and pair flag must be the dial's; a pairing hello with no live code ends before crypto.
    if (seen.dk !== this.kid || seen.pair !== this.pair) return this.end(4002)
    if (seen.pair && this.host.codes.size === 0) return this.reject('pairingClosed', 4410)
    if (!seen.pair && !this.host.devices.has(seen.dk)) return this.reject('unauthorized', 4001)
    const [dk, ek, n] = [unb64url(seen.dk), unb64url(seen.ek), unb64url(seen.n)]
    const cid = sha256(this.host.identity.pub).subarray(0, 16)
    try {
      seen.signed = wire.v === 2 && dk.length === 32 && nodeCrypto.verify(null, joined('codync/hs1/v2', cid, dk, ek, n), verifyingKey(dk), unb64url(text('sig')))
    } catch {
      seen.signed = false
    }
    if (!seen.signed) return this.reject('unauthorized', 4001)
    const { cipherText: ct, sharedSecret: ss } = xwing.encapsulate(ek)
    const th = sha256('codync/hs2/v2', cid, dk, ek, n, ct)
    const key = (info: string) => Buffer.from(nodeCrypto.hkdfSync('sha256', ss, th, info, 32))
    // The host seals with h2d and opens with d2h.
    this.codec = new FrameCodec({ d2h: key('codync/h2d/v2'), h2d: key('codync/d2h/v2') })
    seen.transcript = b64url(th)
    this.deliver({ t: 'welcome', v: 2, ct: b64url(ct), sig: b64url(nodeCrypto.sign(null, th, this.host.welcomeKey)) })
  }

  private frame(wire: Record<string, unknown>) {
    if (!this.codec) return this.end(4002)
    let inner: unknown
    try {
      inner = this.codec.open({ c: Number(wire.c), d: String(wire.d) })
    } catch {
      return this.end(4002)
    }
    if (!isRecord(inner) || inner.cancel === true) return
    const id = typeof inner.id === 'number' ? inner.id : -1
    const method = typeof inner.m === 'string' ? inner.m : typeof inner.sub === 'string' ? `sub:${inner.sub}` : '?'
    const body = isRecord(inner.b) ? inner.b : {}
    this.host.calls.push({ socket: this.index, pair: this.pair, method, body })
    if (this.pair) return this.pairCall(id, method, body)
    if (method === 'hello') return this.answer(id, { ok: this.host.helloOk })
    if (method === 'forgetDevice') return this.forget(id)
    this.answer(id, { err: { status: 403, message: 'Not part of this run.' } })
  }

  /** pairing.rs: one `pair`; a live code; the operator is asked; the code is spent only on approval. */
  private pairCall(id: number, method: string, body: Record<string, unknown>) {
    if (method !== 'pair' || this.asked) return this.end(4002)
    this.asked = true
    const code = typeof body.code === 'string' ? body.code : ''
    if (!this.host.codes.has(code)) return this.refuse(id, 'This pairing code expired. Show a new one on the computer.')
    const name = typeof body.name === 'string' ? body.name.trim() : ''
    const platform = typeof body.platform === 'string' ? body.platform : ''
    if (!name || name.length > 100 || !['ios', 'macos', 'android'].includes(platform)) {
      this.answer(id, { err: { status: 400, message: '`name` and `platform` (ios, macos or android) are required' } })
      return this.end(4002)
    }
    const question: Question = {
      dk: this.kid,
      name,
      platform,
      digits: checkDigits(unb64url(this.kid), this.host.identity.pub),
      answer: (approve) => this.answered(id, code, question, approve),
    }
    this.question = question
    this.host.questions.push(question)
  }

  private answered(id: number, code: string, question: Question, approve: boolean) {
    this.host.withdraw(question)
    this.question = null
    if (this.readyState !== OPEN) return
    if (!approve) return this.refuse(id, "The computer didn't let this phone in.")
    this.host.codes.delete(code)
    this.host.published.delete(offerIdOf(code))
    this.host.devices.set(this.kid, question.name)
    this.answer(id, { ok: this.host.pairOk })
    if (this.host.closesPaired) this.end(4100)
  }

  /** api/remote.rs: only the caller's own key goes, whatever the body names; hub.rs then closes it `revoked`. */
  private forget(id: number) {
    if (!this.host.devices.delete(this.kid)) return this.answer(id, { err: { status: 500, message: 'unknown device' } })
    this.host.forgotten.push(this.kid)
    if (this.host.forget === 'lost') return this.end(1006)
    if (this.host.forget === 'answer') this.answer(id, { ok: {} })
    this.reject('revoked', 4003)
  }

  private answer(id: number, reply: Record<string, unknown>) {
    if (!this.codec || this.readyState !== OPEN) return
    for (const frame of this.codec.seal({ id, ...reply })) this.deliver(frame)
  }

  private refuse(id: number, message: string) {
    this.answer(id, { err: { status: 403, message } })
    this.end(4001)
  }

  private reject(code: string, close: number) {
    this.deliver({ t: 'reject', code })
    this.end(close)
  }
}

// MARK: the real entry, behind fail-closed boundaries

/** Fails closed: any member a test did not provide is a violation. */
function strict<T extends object>(name: string, value: T, violations: string[]): T {
  return new Proxy(value, {
    get(target, key, receiver) {
      if (typeof key === 'string' && !(key in target)) {
        violations.push(`${name}.${key}`)
        throw new Error(`Not allowed here: ${name}.${key}`)
      }
      return Reflect.get(target, key, receiver) as unknown
    },
  })
}

/** A one-time synthetic v4 offer, as the host's `pairing_url` builds it; its `urls` (never to be dialed) is TEST-NET. */
function offerFor(host: SyntheticHost, code: string, over: Record<string, string> = {}) {
  const query = new URLSearchParams({ v: '4', name: 'Synthetic QA Host', id: host.computerId, sk: host.signKey, code, urls: 'ws://192.0.2.1:19422', cloud: ORIGIN, ...over })
  return `nimbus://pair?${query.toString()}`
}

interface Launch {
  role?: string
  profile?: string | null
  packaged?: boolean
  /** The build's `relayPair`, from the exact pin. */
  pin?: (pin: input.RelayPin) => unknown
  /** Which of fd 3 and fd 4 are inherited pipes. */
  pipes?: readonly number[]
  offer?: (host: SyntheticHost, code: string) => string
  /** The launcher's stdout: captured (a pipe), a terminal, closed, or a pipe that takes none of a write. */
  stdout?: 'pipe' | 'tty' | 'closed' | 'short'
  /** NB-007 QA: the process argv; the single-instance lock's answer; the saved relay servers. */
  argv?: string[]
  lock?: boolean
  saved?: Saved
}

interface SavedRecord { computerId: string; signKey: string; name: string; origin: string; seed: string }
interface Saved { records: SavedRecord[]; calls: string[]; failAdd?: boolean; failRemove?: boolean; probe?: () => string[]; atAdd: string[][] }
const newSaved = (records: SavedRecord[] = []): Saved => ({ records: records.map((r) => ({ ...r })), calls: [], atAdd: [] })
function savedModule(s: Saved) {
  return {
    RELAY_SERVER_NAME: 'Tester1',
    addRelayServer: async (r: SavedRecord) => {
      s.calls.push('add')
      s.atAdd.push(s.probe?.() ?? [])
      if (s.failAdd) throw new Error('synthetic write failure')
      s.records = [...s.records.filter((x) => x.computerId !== r.computerId), { ...r }]
    },
    removeRelayServer: async (id: string) => {
      s.calls.push(`remove ${id}`)
      if (s.failRemove) throw new Error('synthetic write failure')
      s.records = s.records.filter((x) => x.computerId !== id)
    },
  }
}
const devServers = loadMainModule<{ newSeed: () => string; publicKey: (r: { seed: string }) => string; deviceKey: (r: { seed: string }) => unknown }>('device/servers', {
  'node:crypto': nodeCrypto,
  'node:fs/promises': {},
  'node:path': path,
  electron: { safeStorage: {} },
  '../environment': { deviceDir: '/synthetic/device' },
  '../sealed-file': {},
  '../channel/crypto': channelCrypto,
}, { Buffer })

const OUTCOME_FIELDS = ['outcome', 'cleanup', 'forget', 'device-key']
/** The one untagged line: the run's temporary PUBLIC key, once the digits matched and approval is pending. */
const ANNOUNCEMENT = /^stage=awaiting-approval device-key=([A-Za-z0-9_-]{43})$/
const timed = new WeakSet<TestContext>()

/** A packaged launch with `--relay-pair` on a private device profile: the real entry, one fresh synthetic host. */
function launch(t: TestContext, how: Launch = {}) {
  if (!timed.has(t)) {
    // Fake timers: the run's limits and the channel's heartbeat never hold the process; `tick` moves them.
    t.mock.timers.enable({ apis: ['setTimeout', 'setInterval'] })
    timed.add(t)
  }
  const host = new SyntheticHost()
  const code = host.issue()
  const pipes = new Set(how.pipes ?? [input.OFFER_FD, input.CHECK_FD])
  const digits = deferred<Buffer | null>()
  const ready = deferred()
  const stdout: string[] = []
  const exits: number[] = []
  const reads: number[] = []
  const events: string[] = []
  const handlers = new Map<string, () => void>()
  const logs: string[] = []
  const violations: string[] = []
  const locks: string[] = []
  const saved = how.saved ?? newSaved()
  const record = (...args: unknown[]) => void logs.push(args.map(String).join(' '))
  const proc = {
    platform: 'darwin',
    argv: how.argv ?? ['Nimbus', '--device-only', `--user-data-dir=${QA_PROFILE}`, '--relay-pair'],
    removeAllListeners: (name: string) => void handlers.delete(name),
    on: (name: string, handler: () => void) => void handlers.set(name, handler),
    exit: (exitCode: number) => void exits.push(exitCode),
  }
  const app = strict('electron.app', {
    isPackaged: how.packaged ?? true,
    requestSingleInstanceLock: () => {
      locks.push('lock')
      return how.lock ?? true
    },
    getPath: (name: string) => {
      if (name === 'appData') return APP_DATA
      violations.push(`getPath ${name}`)
      throw new Error('Not allowed here')
    },
    on: (name: string) => void events.push(`app.on ${name}`),
    dock: { hide: () => void events.push('dock.hide') },
    whenReady: () => ready.promise,
    setActivationPolicy: (policy: string) => void events.push(`policy ${policy}`),
  }, violations)
  const out = how.stdout ?? 'pipe'
  const fs = {
    fstatSync: (fd: number) => {
      if (fd !== 1) violations.push(`fstat ${fd}`)
      if (out === 'closed') throw new Error('EBADF')
      return { isFIFO: () => out === 'pipe' || out === 'short', isSocket: () => false, isFile: () => false }
    },
    writeSync: (fd: number, data: string | Uint8Array) => {
      if (out === 'closed') throw new Error('EBADF')
      if (out === 'short' && typeof data !== 'string') return 0
      const text = typeof data === 'string' ? data : Buffer.from(data).toString('latin1')
      stdout.push(`${fd} ${text}`)
      return Buffer.byteLength(text, 'latin1')
    },
  }
  const request = loadMainModule<object>('relay-pair/request', { 'node:fs': fs }, { process: proc, Buffer })
  // Only the OS end of the pipes is stood in for; parsing and comparing are the real `input.ts`.
  const pipe: typeof input = {
    ...input,
    isPipe: (fd: number) => pipes.has(fd),
    readPipe: async (fd: number) => {
      reads.push(fd)
      return fd === input.OFFER_FD && pipes.has(fd) ? Buffer.from((how.offer ?? offerFor)(host, code), 'latin1') : null
    },
    readCheck: async () => {
      reads.push(input.CHECK_FD)
      return digits.promise
    },
  }
  const pin: input.RelayPin = { origin: ORIGIN, computerId: host.computerId, signKey: host.signKey }
  const relayPair = how.pin ?? ((exact: input.RelayPin): unknown => exact)
  loadMainModule('relay-pair/index', {
    electron: { app },
    '../environment': {
      buildConfig: { relayPair: relayPair(pin) },
      deviceProfile: how.profile === undefined ? QA_PROFILE : how.profile,
      identity: { userDataFolder: NORMAL_PROFILE },
      role: how.role ?? 'device',
    },
    'node:crypto': nodeCrypto,
    'node:path': path,
    '../channel/crypto.ts': channelCrypto,
    '../channel/dial.ts': { dialRelay: host.dial },
    './input': pipe,
    './request': request,
    './run': pairRun,
    '../channel/relay-servers': savedModule(saved),
    '../device/servers': devServers,
  }, {
    process: proc,
    console: { log: record, info: record, warn: record, error: record, debug: record },
  })
  const TAG = 'nimbus-relay-pair '
  /** Each write: one whole line on fd 1, either tagged or exactly the announcement (never printed when it isn't). */
  const written = () => stdout.map((entry) => {
    assert.ok(entry.startsWith('1 ') && entry.endsWith('\n') && entry.indexOf('\n') === entry.length - 1, 'one whole line per write, on stdout')
    const text = entry.slice(2, -1)
    if (text.startsWith(TAG)) return { tagged: text.slice(TAG.length), key: null }
    const key = ANNOUNCEMENT.exec(text)?.[1]
    assert.ok(key, 'an untagged line other than the announcement (not printed)')
    return { tagged: null, key }
  })
  const lines = () => written().flatMap((w) => (w.tagged === null ? [] : [w.tagged]))
  const announced = () => written().flatMap((w) => (w.key === null ? [] : [w.key]))
  const flush = async () => {
    await idle()
    t.mock.timers.tick(1_000)
    await idle()
  }
  return {
    saved,
    locks,
    /** The one outcome line's fields (kept=yes allowed), never printed. */
    outcome: () => {
      const found = lines().filter((l) => l.startsWith('outcome='))
      assert.equal(found.length, 1, 'one outcome line')
      return Object.fromEntries(found[0]!.split(' ').map((field) => field.split('=') as [string, string]))
    },
    host,
    code,
    digits,
    reads,
    events,
    handlers,
    violations,
    flush,
    /** Everything the run said or logged, and every warning so far: where no secret may go. */
    said: () => [...stdout, ...logs, ...warnings],
    stdout,
    exits,
    /** Every stage in order; the announcement shows as `awaiting-approval` (its key via `announced`). */
    stages: () => written().flatMap((w) => (w.key !== null ? ['awaiting-approval'] : w.tagged.startsWith('stage=') ? [w.tagged.slice('stage='.length)] : [])),
    announced,
    methods: () => host.calls.map((c) => c.method),
    /** Not ended yet: no outcome line, no exit. */
    running: () => lines().every((l) => !l.startsWith('outcome=')) && exits.length === 0,
    /**
     * The one outcome line is `outcome`, `cleanup` (always `unconfirmed`) and `forget` as `expected`, then exactly the
     * run's own public device key (or `none` before it made one), and the process exits `exit`.
     */
    ended: (expected: string, exit: number, what = expected) => {
      const found = lines().filter((l) => l.startsWith('outcome='))
      assert.equal(found.length, 1, `${what}: one outcome line`)
      const fields = found[0]!.split(' ').map((field) => field.split('=') as [string, string])
      assert.deepEqual(fields.map(([name]) => name), OUTCOME_FIELDS, `${what}: only these fields`)
      const value = Object.fromEntries(fields)
      assert.deepEqual([`${value.outcome} ${value.cleanup} ${value.forget}`, exits], [expected, [exit]], what)
      sameSecret(value['device-key'], host.dials[0]?.kid ?? 'none', `${what}: the reported public device key`)
      assert.ok(announced().every((key) => key === value['device-key']), `${what}: the announced key is the run's final key (not printed)`)
    },
    start: async () => {
      ready.resolve()
      await flush()
    },
  }
}
type Run = ReturnType<typeof launch>

/** The operator reads the host's digits into fd 4, then separately lets this key in on the host. */
async function approve(run: Run) {
  await run.start()
  const [question] = run.host.questions
  assert.ok(question, 'the host asks its operator')
  run.digits.resolve(Buffer.from(`${question.digits}\n`, 'latin1'))
  await run.flush()
  run.host.decide(question, true)
  await run.flush()
  return question
}

// MARK: checks

test("independent digits and offer id agree with the protocol vectors, and so do the app's", () => {
  const v = JSON.parse(readFileSync(new URL('../../../../../docs/reference/fixtures/remote-relay-vectors.json', import.meta.url), 'utf8')) as {
    keys: { hostSignPub: string; deviceSignPub: string; computerId: string }
    pairCheck: { code: string }
    pairing: { code: string; offerId: string }
  }
  const [dk, hostPub] = [unb64url(v.keys.deviceSignPub), unb64url(v.keys.hostSignPub)]
  sameSecret(checkDigits(dk, hostPub), v.pairCheck.code, 'independent digits')
  sameSecret(pairCheckCode(dk, hostPub), v.pairCheck.code, "the app's digits")
  sameSecret(offerIdOf(v.pairing.code), v.pairing.offerId, 'independent offer id')
  sameSecret(offerId(v.pairing.code), v.pairing.offerId, "the app's offer id")
  assert.equal(computerIdOf(hostPub), v.keys.computerId)
})

test("the real pipe reader takes nothing that isn't a pipe", async () => {
  const fd = openSync(fileURLToPath(import.meta.url), 'r')
  try {
    assert.equal(input.isPipe(fd), false)
    assert.equal(await input.readPipe(fd, input.OFFER_MAX, 1_000), null)
  } finally {
    closeSync(fd)
  }
})

test('--relay-pair loads only the pairing run, whatever the role', async () => {
  const loaded: string[] = []
  const modules = new Proxy({}, {
    has: () => true,
    get: (_, name) => {
      if (typeof name !== 'string' || !name.startsWith('.')) return undefined
      loaded.push(name)
      return name === './environment' ? { relayPairRequested: true, role: 'server' } : {}
    },
  })
  loadMainModule('index', modules, { process: { exit: () => assert.fail('the run failed to load') } })
  await idle()
  assert.deepEqual(loaded, ['./environment', './relay-pair/index'])
})

test("the run's signed dial goes to the pinned origin over wss and logs no close", () => {
  const made: { url: URL; headers: Record<string, string>; listeners: string[] }[] = []
  class Recording {
    static readonly OPEN = OPEN
    readonly listeners: string[] = []
    constructor(url: URL, init: { headers: Record<string, string> }) {
      made.push({ url: new URL(String(url)), headers: init.headers, listeners: this.listeners })
    }
    addEventListener(type: string) {
      this.listeners.push(type)
    }
  }
  const signed: string[] = []
  const dial = loadMainModule<{ dialRelay: (url: URL, id: unknown, computerId: string, logClose?: boolean) => unknown }>('channel/dial', {
    electron: { app: { getVersion: () => '0.0.0' } },
    '../../shared/compat': { appHeader: (version: string) => `synthetic/${version}` },
    '../cloud': {
      signatureHeader: (_id: unknown, method: string, url: URL) => {
        signed.push(`${method} ${url.protocol}`)
        return 'synthetic-signature'
      },
    },
  }, { URL, Buffer, WebSocket: Recording })
  const url = new URL('v1/relay/device/synthetic?v=1&pair=synthetic', `${ORIGIN}/`)
  dial.dialRelay(url, {}, 'synthetic', false)
  dial.dialRelay(url, {}, 'synthetic')
  assert.deepEqual(signed, ['GET https:', 'GET https:'], 'it signs the https request')
  assert.ok(made.every((m) => m.url.protocol === 'wss:' && m.url.host === new URL(ORIGIN).host && m.url.pathname + m.url.search === url.pathname + url.search), 'the same origin, path and query over wss')
  assert.deepEqual(made.map((m) => [m.headers['Codync-Sig'], m.listeners]), [['synthetic-signature', []], ['synthetic-signature', ['close']]])
})

test('the entry refuses before dialing: wrong role, profile, pin or pipes, and any offer not exactly for the pin', async (t) => {
  const otherKey = b64url(ed25519().pub)
  const cases: [string, Launch, string, number[]][] = [
    ['server role', { role: 'server' }, 'refused-role', []],
    ['no private profile', { profile: null }, 'refused-profile', []],
    ['private profile inside the normal one', { profile: path.join(APP_DATA, NORMAL_PROFILE, 'qa') }, 'refused-profile', []],
    ['normal profile inside the private one', { profile: APP_DATA }, 'refused-profile', []],
    ['unpackaged', { packaged: false }, 'refused-profile', []],
    ['no pin', { pin: () => undefined }, 'refused-config', []],
    ["a pin whose id isn't its key's", { pin: (p) => ({ ...p, signKey: otherKey }) }, 'refused-config', []],
    ['a plain-http pin', { pin: (p) => ({ ...p, origin: 'http://relay.pair.fixture.test' }) }, 'refused-config', []],
    ['digits not on a pipe', { pipes: [input.OFFER_FD] }, 'refused-input', []],
    ['offer for another key', { offer: (h, c) => offerFor(h, c, { sk: otherKey }) }, 'offer-invalid', [input.OFFER_FD]],
    ['offer for another relay', { offer: (h, c) => offerFor(h, c, { cloud: 'https://other.fixture.test' }) }, 'offer-invalid', [input.OFFER_FD]],
    ['offer v3', { offer: (h, c) => offerFor(h, c, { v: '3' }) }, 'offer-invalid', [input.OFFER_FD]],
    ['offer with a repeated key', { offer: (h, c) => `${offerFor(h, c)}&v=4` }, 'offer-invalid', [input.OFFER_FD]],
  ]
  for (const [what, how, outcome, reads] of cases) {
    const run = launch(t, how)
    await run.start()
    run.ended(`${outcome} unconfirmed not-requested`, 2, what)
    assert.deepEqual([run.reads, run.host.dials.length, run.violations], [reads, 0, []], what)
    noSecretIn(run.said(), [run.code, offerIdOf(run.code)], what)
  }
  assert.deepEqual(outbound, [])
})

test('a matched check, then a separate approval on the host, a 4100, a fresh signed hello and a forget of only this key', async (t) => {
  const run = launch(t)
  const other = b64url(ed25519().pub)
  run.host.devices.set(other, 'Another synthetic device')
  await run.start()
  assert.deepEqual(run.events, ['app.on open-url', 'app.on open-file', 'dock.hide', 'policy prohibited'], 'no window, Dock icon or URL handler')
  assert.deepEqual([...run.handlers.keys()].sort(), ['uncaughtException', 'unhandledRejection'])
  const [first] = run.host.dials
  assert.ok(first, 'it dials')
  assert.ok(first.url.searchParams.has('pair') && first.signer && first.logClose === false, 'a signed pairing dial that logs no close')
  sameSecret(first.url.searchParams.get('pair'), offerIdOf(run.code), "the pairing dial's offer id")
  const dk = first.kid
  assert.ok(dk !== other, 'a fresh key of its own')

  // Asked, not admitted: the host shows its own digits; the app's agree; no row until the operator decides.
  const [question] = run.host.questions
  assert.ok(question, 'the host asks its operator')
  assert.deepEqual([question.dk === dk, question.name, question.platform], [true, 'Nimbus QA Mac', 'macos'])
  sameSecret(pairCheckCode(unb64url(dk), unb64url(run.host.signKey)), question.digits, "the app's digits")
  assert.deepEqual([run.stages(), run.host.devices.has(dk), run.host.decisions, run.host.dials.length], [['dialing', 'awaiting-check'], false, [], 1])
  run.digits.resolve(Buffer.from(`${question.digits}\n`, 'latin1'))
  await run.flush()
  // A match alone authorizes nothing: it only announces this run's public key, once, while approval is pending.
  assert.deepEqual([run.stages(), run.host.devices.has(dk), run.host.decisions, run.host.dials.length, run.running()], [['dialing', 'awaiting-check', 'awaiting-approval'], false, [], 1, true])
  assert.equal(run.announced().length, 1)
  sameSecret(run.announced()[0], dk, 'the announced public key')
  assert.ok(run.host.questions.includes(question), 'the same question still waits for the operator')

  run.host.decide(question, true)
  await run.flush()
  const [pairLink] = run.host.links
  const [, second] = run.host.dials
  assert.equal(pairLink?.closedWith, 4100)
  assert.ok(second, 'it dials again')
  assert.ok(!second.url.searchParams.has('pair') && second.kid === dk && second.signer && second.logClose === false, 'the same key, signed, without pair')
  assert.ok(run.host.dials.every((d) => d.url.origin === ORIGIN && d.computerId === run.host.computerId), 'only the pinned relay and computer')
  assert.deepEqual([run.host.dials.length, run.host.refused], [2, []])
  assert.deepEqual(run.host.hellos.map((h) => [h.socket, h.pair, h.signed, h.dk === dk]), [[1, true, true, true], [2, false, true, true]])
  const [h1, h2] = run.host.hellos
  assert.ok(h1 && h2, 'two hellos')
  assert.ok(h1.ek !== h2.ek && h1.n !== h2.n, 'a new X-Wing key and nonce for the new connection')
  assert.ok(h1.transcript && h2.transcript && h1.transcript !== h2.transcript, 'a distinct authenticated handshake')

  // pair on the pairing socket only; then hello and forgetDevice on the new one; nothing else.
  assert.deepEqual(run.host.calls.map((c) => [c.socket, c.pair, c.method]), [[1, true, 'pair'], [2, false, 'hello'], [2, false, 'forgetDevice']])
  const [pair, hello, forget] = run.host.calls
  assert.deepEqual(Object.keys(pair!.body).sort(), ['code', 'name', 'platform'])
  sameSecret(pair!.body.code, run.code, 'the pair code')
  assert.deepEqual([hello!.body, forget!.body], [{}, {}], 'hello and forgetDevice name nothing, no other key')
  assert.deepEqual([run.host.forgotten.length, run.host.forgotten[0] === dk, run.host.devices.has(other), run.host.devices.size], [1, true, true, 1])

  assert.deepEqual(run.stages(), ['dialing', 'awaiting-check', 'awaiting-approval', 'paired', 'reconnected', 'forgetting'])
  assert.deepEqual(run.host.decisions, [true], 'one approval, by the operator, of this one request')
  run.ended('verified unconfirmed requested-ok', 0)
  noSecretIn(run.said(), [run.code, question.digits, offerIdOf(run.code), run.host.signKey], 'stdout or a log')
  noSecretIn(run.host.wire, [run.code, 'Nimbus QA Mac', '"m":'], "the relay's wire")
  assert.deepEqual([outbound, run.violations], [[], []])
})

test('cleanup stays unconfirmed however the host answers forgetDevice, though it removed the key each time', async (t) => {
  for (const forget of ['revokeFirst', 'lost'] as const) {
    const run = launch(t)
    run.host.forget = forget
    const question = await approve(run)
    run.ended('verified unconfirmed requested-no-answer', 0, forget)
    assert.deepEqual([run.methods(), run.host.forgotten.length, run.host.forgotten[0] === question.dk, run.host.devices.size], [['pair', 'hello', 'forgetDevice'], 1, true, 0], forget)
  }
})

test("digits that don't match, aren't six digits or never come close the pair socket: the question goes, nothing approves", async (t) => {
  const cases = [['mismatch', 'check-mismatch'], ['invalid', 'check-invalid'], ['missing', 'check-missing']] as const
  for (const [kind, outcome] of cases) {
    const run = launch(t)
    await run.start()
    const [question] = run.host.questions
    assert.ok(question, kind)
    const wrong = String((Number(question.digits) + 1) % 1_000_000).padStart(6, '0')
    run.digits.resolve(kind === 'missing' ? null : Buffer.from(kind === 'mismatch' ? wrong : '12a456', 'latin1'))
    await run.flush()
    run.ended(`${outcome} unconfirmed not-requested`, 1, kind)
    assert.deepEqual([run.announced().length, run.host.questions.length, run.host.decisions, run.host.devices.size, run.host.dials.length, run.methods()], [0, 0, [], 0, 1, ['pair']], kind)
    assert.throws(() => run.host.decide(question, true), /gone/, kind)
    assert.ok(run.host.codes.has(run.code), `${kind}: the code stays unspent`)
    noSecretIn(run.said(), [run.code, question.digits, wrong], kind)
  }
})

test('an approval before the digits were checked fails the run, skips hello and still asks to forget the key', async (t) => {
  const run = launch(t)
  await run.start()
  run.host.decide(run.host.questions[0]!, true)
  await run.flush()
  run.ended('approved-before-check unconfirmed requested-ok', 1)
  assert.deepEqual([run.announced().length, run.methods(), run.host.devices.size], [0, ['pair', 'forgetDevice'], 0])
})

test('with no captured stdout to announce on, a match never waits for approval: the question is withdrawn', async (t) => {
  for (const stdout of ['tty', 'closed', 'short'] as const) {
    const run = launch(t, { stdout })
    await run.start()
    const [question] = run.host.questions
    assert.ok(question, stdout)
    run.digits.resolve(Buffer.from(question.digits, 'latin1'))
    await run.flush()
    assert.deepEqual([run.exits, run.announced().length, run.host.questions.length, run.host.decisions, run.host.devices.size, run.host.dials.length, run.methods()], [[1], 0, 0, [], 0, 1, ['pair']], stdout)
    assert.throws(() => run.host.decide(question, true), /gone/, stdout)
    if (stdout === 'closed') assert.deepEqual(run.stdout, [], 'nothing written anywhere')
    else run.ended('failed unconfirmed not-requested', 1, stdout)
    noSecretIn(run.said(), [run.code, question.digits], stdout)
  }
})

test('a decline, a code the host no longer holds and a closed pairing each end with no row, redial or other call', async (t) => {
  const keys = new Set<string>()
  for (const [how, outcome] of [['decline', 'pair-refused'], ['expired', 'pair-refused'], ['closed', 'pair-expired']] as const) {
    const run = launch(t)
    // Lapsed on the host while the relay still admits its offer: with another code live (`expired`) or none (`closed`).
    if (how !== 'decline') run.host.codes.delete(run.code)
    if (how === 'expired') run.host.issue()
    await run.start()
    if (how === 'decline') {
      const [question] = run.host.questions
      run.digits.resolve(Buffer.from(question!.digits, 'latin1'))
      await run.flush()
      run.host.decide(question!, false)
      await run.flush()
      assert.ok(run.host.codes.has(run.code), 'a declined device leaves the code as it was')
    }
    run.ended(`${outcome} unconfirmed not-requested`, 1, how)
    assert.deepEqual([run.host.dials.length, run.host.devices.size, run.host.questions.length], [1, 0, 0], how)
    assert.ok(run.methods().every((m) => m === 'pair'), how)
    keys.add(run.host.dials[0]!.kid)
  }
  assert.equal(keys.size, 3, 'a fresh key every run')
})

test("the pin holds: an impostor's welcome, a pair answer for another computer and a hello with another key each fail", async (t) => {
  const impostor = launch(t)
  impostor.host.welcomeKey = ed25519().key
  await impostor.start()
  impostor.ended('identity-mismatch unconfirmed not-requested', 1, 'impostor')
  assert.deepEqual([impostor.host.calls.length, impostor.host.questions.length], [0, 0])

  const otherHost = ed25519().pub
  for (const [where, methods] of [['pair', ['pair', 'forgetDevice']], ['hello', ['pair', 'hello', 'forgetDevice']]] as const) {
    const run = launch(t)
    if (where === 'pair') run.host.pairOk = { ...run.host.pairOk, computerId: computerIdOf(otherHost) }
    else run.host.helloOk = { ...run.host.helloOk, signKey: b64url(otherHost) }
    await approve(run)
    run.ended('identity-mismatch unconfirmed requested-ok', 1, where)
    assert.deepEqual([run.methods(), run.host.devices.size], [methods, 0], where)
  }
})

test('a pairing needs both the answer and then 4100: no answer, 4100 alone, or an answer never closed all fail', async (t) => {
  for (const how of ['silent', 'closeOnly'] as const) {
    const run = launch(t)
    await run.start()
    const [question] = run.host.questions
    run.digits.resolve(Buffer.from(question!.digits, 'latin1'))
    await run.flush()
    if (how === 'silent') t.mock.timers.tick(pairRun.LIMITS.pairAnswer)
    else run.host.links[0]!.end(4100)
    await run.flush()
    run.ended('pair-unanswered unconfirmed not-requested', 1, how)
    assert.deepEqual([run.host.questions.length, run.host.devices.size, run.methods()], [0, 0, ['pair']], how)
  }

  // Answered but never closed `4100`: unproven, so no hello; the key it got is still asked to go.
  const run = launch(t)
  run.host.closesPaired = false
  await approve(run)
  assert.ok(run.running(), 'it waits for the 4100')
  t.mock.timers.tick(pairRun.LIMITS.step)
  await run.flush()
  run.ended('pair-unclosed unconfirmed requested-ok', 1, 'unclosed')
  assert.deepEqual([run.methods(), run.host.devices.size], [['pair', 'forgetDevice'], 0])
})

// MARK: NB-007 keep and forget (docs/plans/nimbus-nb007-persistent-tester1.md), on the regular profile

const KEEP = ['Nimbus', '--relay-pair', '--keep']
const forgetArgv = (...rest: string[]) => ['Nimbus', '--relay-pair', '--forget', ...rest]
const regular = (how: Launch = {}): Launch => ({ profile: null, argv: KEEP, ...how })
const SAVED_A: SavedRecord = { computerId: 'savedAAAAAAAAAAAAAAAAA', signKey: 'k'.repeat(43), name: 'Tester1', origin: 'https://a.fixture.test', seed: 's'.repeat(43) }
const SAVED_B: SavedRecord = { computerId: 'savedBBBBBBBBBBBBBBBBB', signKey: 'j'.repeat(43), name: 'Tester1', origin: 'https://b.fixture.test', seed: 't'.repeat(43) }

test('QA mode is unchanged: it never takes the lock, never touches the saved servers and prints no kept field', async (t) => {
  const run = launch(t)
  await approve(run)
  run.ended('verified unconfirmed requested-ok', 0)
  assert.deepEqual([run.saved.calls, run.saved.records, run.locks], [[], [], []])
})

test('keep: the record is saved only after the fresh signed hello, with the pin and this key; no forget is asked', async (t) => {
  const run = launch(t, regular())
  run.saved.probe = () => run.methods()
  await run.start()
  const [question] = run.host.questions
  assert.ok(question, 'the host asks its operator')
  assert.deepEqual([question.name, question.platform], ['Nimbus QA Mac', 'macos'])
  run.digits.resolve(Buffer.from(`${question.digits}\n`, 'latin1'))
  await run.flush()
  assert.deepEqual(run.saved.calls, [], 'nothing saved while approval is pending')
  run.host.decide(question, true)
  await run.flush()
  const dk = run.host.dials[0]!.kid
  const out = run.outcome()
  assert.deepEqual([out.outcome, out.cleanup, out.forget, out.kept, run.exits], ['verified', 'unconfirmed', 'not-requested', 'yes', [0]])
  sameSecret(out['device-key'], dk, 'the reported key')
  assert.deepEqual(run.methods(), ['pair', 'hello'], 'no forgetDevice')
  assert.deepEqual(run.saved.atAdd, [['pair', 'hello']], 'saved once, after the hello')
  assert.ok(run.host.devices.has(dk), 'the key stays on the host')
  assert.equal(run.saved.records.length, 1)
  const [rec] = run.saved.records
  assert.deepEqual([rec!.computerId === run.host.computerId, rec!.signKey === run.host.signKey, rec!.origin, rec!.name], [true, true, ORIGIN, 'Tester1'])
  sameSecret(devServers.publicKey(rec!), dk, "the saved seed's public key")
  assert.deepEqual(run.locks, ['lock'])
  noSecretIn(run.said(), [run.code, question.digits, rec!.seed], 'stdout or a log')
  assert.deepEqual([outbound, run.violations], [[], []])
})

test('keep: a pre-existing record for another computer survives; one for the same computer is replaced', async (t) => {
  const run = launch(t, regular({ saved: newSaved([SAVED_A]) }))
  await approve(run)
  assert.equal(run.outcome().kept, 'yes')
  assert.deepEqual(run.saved.records.map((r) => r.computerId === run.host.computerId), [false, true])
  assert.deepEqual(run.saved.records[0], SAVED_A)
})

test('keep: every failure before a verified hello saves nothing (and reports what stays on the host)', async (t) => {
  type Case = [string, (run: Run) => Promise<void>, Launch?]
  const digitsThen = async (run: Run, mutate: (q: Question) => Promise<void>) => {
    await run.start()
    const [q] = run.host.questions
    assert.ok(q)
    await mutate(q)
  }
  const cases: Case[] = [
    ['mismatch', (run) => digitsThen(run, async (q) => {
      run.digits.resolve(Buffer.from(String((Number(q.digits) + 1) % 1_000_000).padStart(6, '0'), 'latin1'))
      await run.flush()
    })],
    ['decline', (run) => digitsThen(run, async (q) => {
      run.digits.resolve(Buffer.from(q.digits, 'latin1'))
      await run.flush()
      run.host.decide(q, false)
      await run.flush()
    })],
    ['approved-before-check', (run) => digitsThen(run, async (q) => {
      run.host.decide(q, true)
      await run.flush()
    })],
    ['impostor', async (run) => {
      run.host.welcomeKey = ed25519().key
      await run.start()
    }],
    ['pair-other-computer', async (run) => {
      run.host.pairOk = { ...run.host.pairOk, computerId: computerIdOf(ed25519().pub) }
      await approve(run)
    }],
    ['hello-other-key', async (run) => {
      run.host.helloOk = { ...run.host.helloOk, signKey: b64url(ed25519().pub) }
      await approve(run)
    }],
    ['no-stdout', (run) => digitsThen(run, async (q) => {
      run.digits.resolve(Buffer.from(q.digits, 'latin1'))
      await run.flush()
    }), { stdout: 'tty' }],
  ]
  const left: string[] = []
  for (const [what, drive, how] of cases) {
    const run = launch(t, regular({ saved: newSaved([SAVED_A]), ...how }))
    await drive(run)
    assert.deepEqual(run.saved.calls, [], `${what}: nothing saved`)
    assert.deepEqual(run.saved.records, [SAVED_A], `${what}: the saved servers untouched`)
    assert.notDeepEqual(run.exits, [0], `${what}: not a success`)
    assert.ok(run.stdout.every((l) => !l.includes('kept=yes')), `${what}: no kept field`)
    if (run.host.devices.size > 0) sameSecret(run.outcome()['device-key'], run.host.dials[0]!.kid, `${what}: the key left on the host is the one reported`)
    left.push(`${what}:methods=${run.methods().join('+') || 'none'}:hostRows=${run.host.devices.size}`)
  }
  t.diagnostic(`keys left on the host after failure (operator revoke needed when hostRows>0): ${left.join(' ')}`)
})

test('keep: a save that fails after verification ends failed, without kept, and the key stays for the operator to revoke', async (t) => {
  const saved = newSaved([SAVED_A])
  saved.failAdd = true
  const run = launch(t, regular({ saved }))
  await approve(run)
  const out = run.outcome()
  assert.deepEqual([out.outcome, out.forget, out.kept, run.exits], ['failed', 'not-requested', undefined, [1]])
  assert.deepEqual([run.saved.records, run.methods()], [[SAVED_A], ['pair', 'hello']])
  t.diagnostic(`host rows after a failed save: ${run.host.devices.size}`)
})

test('keep and forget refuse before reading or dialing: QA profile, lock held, unpackaged, wrong role, pin or offer', async (t) => {
  const otherKey = b64url(ed25519().pub)
  const qaKeep = ['Nimbus', '--device-only', `--user-data-dir=${QA_PROFILE}`, '--relay-pair', '--keep']
  const cases: [string, Launch, string, number[]][] = [
    ['keep on the QA profile', { argv: qaKeep }, 'refused-profile', []],
    ['forget on the QA profile', { argv: [...qaKeep.slice(0, 4), '--forget', SAVED_A.computerId] }, 'refused-profile', []],
    ['keep while the regular app runs', regular({ lock: false }), 'refused-profile', []],
    ['forget while the regular app runs', regular({ lock: false, argv: forgetArgv(SAVED_A.computerId) }), 'refused-profile', []],
    ['keep unpackaged', regular({ packaged: false }), 'refused-profile', []],
    ['keep unprovisioned', regular({ role: 'unprovisioned' }), 'refused-role', []],
    ['keep invalid role', regular({ role: 'invalid' }), 'refused-role', []],
    ['keep no pin', regular({ pin: () => undefined }), 'refused-config', []],
    ["keep pin id isn't its key's", regular({ pin: (p) => ({ ...p, signKey: otherKey }) }), 'refused-config', []],
    ['keep plain-http pin', regular({ pin: (p) => ({ ...p, origin: 'http://relay.pair.fixture.test' }) }), 'refused-config', []],
    ['keep digits not on a pipe', regular({ pipes: [input.OFFER_FD] }), 'refused-input', []],
    ['keep offer for another key', regular({ offer: (h, c) => offerFor(h, c, { sk: otherKey }) }), 'offer-invalid', [input.OFFER_FD]],
    ['keep offer for another relay', regular({ offer: (h, c) => offerFor(h, c, { cloud: 'https://other.fixture.test' }) }), 'offer-invalid', [input.OFFER_FD]],
  ]
  for (const [what, how, outcome, reads] of cases) {
    const run = launch(t, { ...how, saved: newSaved([SAVED_A]) })
    await run.start()
    run.ended(`${outcome} unconfirmed not-requested`, 2, what)
    assert.deepEqual([run.reads, run.host.dials.length, run.saved.calls, run.saved.records, run.violations], [reads, 0, [], [SAVED_A], []], what)
  }
})

test('forget removes only the named server on this Mac: no pipes, no dial, no key; bad ids are refused', async (t) => {
  const run = launch(t, regular({ argv: forgetArgv(SAVED_A.computerId), saved: newSaved([SAVED_A, SAVED_B]) }))
  await run.start()
  run.ended('forgotten unconfirmed not-requested', 0, 'forget')
  assert.deepEqual([run.reads, run.host.dials.length, run.saved.records, run.locks], [[], 0, [SAVED_B], ['lock']])

  const again = launch(t, regular({ argv: forgetArgv('neverSavedXXXXXXXXXXXX'), saved: newSaved([SAVED_B]) }))
  await again.start()
  again.ended('forgotten unconfirmed not-requested', 0, 'forget an unknown id')
  assert.deepEqual(again.saved.records, [SAVED_B])

  for (const [what, argv] of [['empty', forgetArgv('')], ['path', forgetArgv('../x')], ['space', forgetArgv('a b')], ['too long', forgetArgv('a'.repeat(65))], ['missing', forgetArgv()]] as const) {
    const bad = launch(t, regular({ argv: [...argv], saved: newSaved([SAVED_A]) }))
    await bad.start()
    bad.ended('refused-input unconfirmed not-requested', 2, what)
    assert.deepEqual([bad.saved.calls, bad.saved.records, bad.host.dials.length, bad.reads], [[], [SAVED_A], 0, []], what)
  }

  const saved = newSaved([SAVED_A])
  saved.failRemove = true
  const broken = launch(t, regular({ argv: forgetArgv(SAVED_A.computerId), saved }))
  await broken.start()
  broken.ended('failed unconfirmed not-requested', 1, 'forget write fails')
})
