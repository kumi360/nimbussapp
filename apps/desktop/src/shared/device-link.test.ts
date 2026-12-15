import assert from 'node:assert/strict'
import { createHash, hkdfSync, sign } from 'node:crypto'
import { isIP } from 'node:net'
import { test } from 'node:test'
import { ml_kem768_x25519 as xwing } from '@noble/post-quantum/hybrid.js'
import * as crypto from '../main/channel/crypto.ts'
import type { NodeCommand, NodeReply } from '../main/device/node-child.ts'
import { loadMainModule } from './test-support/main-module.ts'

// NB-003 step replay (a step's `id` is `<n>.<stepSession>`, the session named once by `connected`): the real
// `ServerLink`, handshake and frames included, against a fake server socket and a fake `DeviceNode`. Unit proof of
// the Mac's link alone: the host's numbering (`remote/nodes.rs`) and the packaged release path are proven elsewhere.

const { b64url, computerIdRaw, FrameCodec, privateKey, rawPublic, unb64url } = crypto
const hostKey = privateKey(Buffer.alloc(32, 1))
const hostPub = rawPublic(hostKey)
const macKey = privateKey(Buffer.alloc(32, 3))
const SERVER = 'server-1'
const record = { computerId: SERVER, signKey: b64url(hostPub), name: 'Mini', profileId: 'p-1', seed: '', urls: ['ws://10.0.0.5:19422'], code: null }
const click = { turn: 't1', tool: 'click', args: { ref_id: '@s1zqvtjk9yzbsv:e4' }, timeoutMs: 10_000 }
const result = (id: string): NodeReply => ({ method: 'nodeResult', server: SERVER, body: { id, turn: 't1', ok: true } })

type Message = { id: number; sub?: string; m?: string; b?: Record<string, unknown> }
type Listener = (event: { data?: unknown; code?: number }) => void

/** The server's end of one socket: it answers the hello, opens what the Mac seals and seals what a test sends. */
class FakeServer {
  static readonly OPEN = 1
  static made = 0
  readyState = FakeServer.OPEN
  /** As the host makes it: 12 bytes, base64url. Another one for every socket. */
  session = b64url(Buffer.alloc(12, ++FakeServer.made))
  /** Every inner message the Mac sent, opened. */
  sent: Message[] = []
  sub = 0
  private codec: InstanceType<typeof FrameCodec> | null = null
  private listeners = new Map<string, Listener[]>()

  addEventListener(type: string, listener: Listener) {
    this.listeners.set(type, [...(this.listeners.get(type) ?? []), listener])
  }
  emit(type: string, event: { data?: unknown; code?: number } = {}) {
    for (const listener of this.listeners.get(type) ?? []) listener(event)
  }
  close = (code = 1000) => this.emit('close', { code })
  send(text: string) {
    const wire = JSON.parse(text) as { t: string; dk: string; ek: string; n: string; c: number; d: string }
    if (wire.t === 'f') this.sent.push(this.codec!.open(wire) as Message)
    if (wire.t !== 'hello') return
    const { cipherText: ct, sharedSecret: ss } = xwing.encapsulate(unb64url(wire.ek))
    const th = createHash('sha256').update(Buffer.concat([Buffer.from('codync/hs2/v2'), computerIdRaw(hostPub), unb64url(wire.dk), unb64url(wire.ek), unb64url(wire.n), ct])).digest()
    const key = (info: string) => Buffer.from(hkdfSync('sha256', ss, th, info, 32))
    this.codec = new FrameCodec({ d2h: key('codync/h2d/v2'), h2d: key('codync/d2h/v2') })
    this.emit('message', { data: JSON.stringify({ t: 'welcome', v: 2, ct: b64url(ct), sig: b64url(sign(null, th, hostKey)) }) })
  }
  /** The handshake and the Mac's `nodeComputer` subscription, not yet `connected`. */
  open() {
    this.emit('open')
    this.sub = this.sent.find((m) => m.sub === 'nodeComputer')!.id
    return this
  }
  /** `connected`, in the protocol the Mac subscribed with, but for `over` (an `undefined` leaves the field out). */
  connect(over: Record<string, unknown> = {}) {
    this.event({ type: 'connected', server: SERVER, protocol: this.sent[0]!.b!.protocol, stepSession: this.session, ...over })
    return this
  }
  event(ev: Record<string, unknown>, sub = this.sub) {
    for (const frame of this.codec!.seal({ id: sub, ev })) this.emit('message', { data: JSON.stringify(frame) })
  }
  /** This socket's id for its `n`th step. */
  n = (n: number | string) => `${n}.${this.session}`
  step = (id: unknown, sub = this.sub) => this.event({ type: 'step', id, ...click }, sub)
  results = () => this.sent.filter((m) => m.m === 'nodeResult').map((m) => m.b!)
}

function harness() {
  const sockets: FakeServer[] = []
  const timers = new Set<() => void>()
  /** Every command `DeviceNode` was handed. */
  const node: NodeCommand[] = []
  class Socket extends FakeServer { constructor() { super(); sockets.push(this) } }
  const { ServerLink } = loadMainModule<typeof import('../main/device/link.ts')>('device/link', {
    'node:net': { isIP }, '../channel/crypto': crypto, './servers': { deviceKey: () => ({ key: macKey, pub: rawPublic(macKey) }) },
  }, {
    WebSocket: Socket, URL, console: { warn: () => {} }, setInterval: () => null, clearInterval: () => {},
    setTimeout: (fn: () => void) => { timers.add(fn); return fn }, clearTimeout: (fn: () => void) => { timers.delete(fn) },
  })
  const h = {
    sockets, node,
    /** Whether `DeviceNode` is running to take a command. */
    up: true,
    steps: () => node.flatMap((c) => (c.type === 'step' ? [c.id] : [])),
    cancels: () => node.flatMap((c) => (c.type === 'nodeCancel' ? [c.turn] : [])),
    /** Runs the pending timeouts: after a drop, the redial. */
    fire: () => { for (const fn of [...timers]) { timers.delete(fn); fn() } },
  }
  const link = new ServerLink(record, {
    toNode: (command) => { node.push(structuredClone(command)); return h.up },
    // The record carries no code, so nothing pairs here; the hook still answers as a completed save does.
    paired: () => Promise.resolve(true), changed: () => {}, ready: () => ({ ready: true, build: 'build-1', generation: 'g-1' }),
  })
  link.start()
  return Object.assign(h, { link })
}

test('a repeated step id never reaches DeviceNode twice and is never answered twice', () => {
  const h = harness()
  const server = h.sockets[0]!.open().connect()
  const [one, two, three] = [server.n(1), server.n(2), server.n(3)]
  server.step(one)
  server.step(one) // in flight
  server.connect() // a repeated `connected` starts no new count
  server.step(one)
  assert.deepEqual([h.steps(), server.results()], [[one], []], 'silent: an answer would settle the running original')
  h.link.sendReply(result(one))
  server.step(one) // after its result
  server.event({ type: 'nodeCancel', turn: 't1' })
  server.step(one) // after its turn's cancel
  assert.deepEqual([h.steps(), h.cancels()], [[one], ['t1']])
  server.step(two) // the identical operation under a fresh id runs
  server.step(one) // an older number after a newer one
  server.step(two)
  assert.deepEqual(h.node.filter((c) => c.type === 'step'), [one, two].map((id) => ({ type: 'step', server: SERVER, id, ...click })))
  h.link.sendReply(result(two))
  h.link.sendReply(result(three)) // a result of a step this socket never delivered
  assert.deepEqual(server.results(), [result(one).body, result(two).body], 'one answer per step that ran')
  h.up = false // `DeviceNode` is restarting: the step is refused once, and its repeat stays silent
  server.step(three)
  server.step(three)
  assert.deepEqual([h.steps().length, server.results().slice(2).map((r) => [r.id, r.ok])], [3, [[three, false]]])
})

test('a step id that is not <n>.<its socket\'s session> runs nothing and is answered at most once', () => {
  const h = harness()
  const server = h.sockets[0]!.open().connect()
  const s = server.session
  const invalid = ['6f1c2a9e-0b7d-4c1e-9a53-2d8e4f7a1b3c', 'step-1', '1', '1.', '1.aaaa', s, `.${s}`, `1${s}`, `1.${s}x`, `1.${s.slice(1)}`, `1.${s.toLowerCase()}`,
    `1.${b64url(Buffer.alloc(12, 250))}`, `1.x.${s}`, `1.${s}.${s}`, '', ...['0', '01', '-1', '+1', '1e3', '1.5', ' 1', '1 ', '1234567890123456'].map(server.n), `1.${s}\n`, `1.${s}/..`]
  for (const id of [...invalid, ...invalid, 1, 1.5, null, [server.n(1)], { n: 1 }]) server.step(id)
  assert.deepEqual(h.node, [], 'none reached DeviceNode')
  const answers = server.results()
  assert.deepEqual([new Set(answers.map((r) => r.id)).size, answers.filter((r) => r.ok !== false)], [answers.length, []], 'no id twice, none as run')
  server.step(server.n(1)) // none of them spent a number
  assert.deepEqual(h.steps(), [server.n(1)])
})

test('a server of another protocol, or one that names no valid step session, never gets a step run', () => {
  const sessions = [undefined, null, 7, '', 'short', 's'.repeat(15), 's'.repeat(17), `${'s'.repeat(15)}=`, `${'s'.repeat(15)}.`]
  for (const over of [...sessions.map((stepSession) => ({ stepSession })), { protocol: 1 }, { protocol: 1, stepSession: undefined }]) {
    const h = harness()
    const server = h.sockets[0]!.open().connect(over)
    for (const id of [`1.${String(over.stepSession)}`, '1.', '1', 'step-1', server.n(1)]) server.step(id)
    assert.deepEqual([h.link.state.kind, h.node, server.sent.length], ['updateServer', [], 1], JSON.stringify(over))
  }
})

test('after a reconnect nothing of the old socket reaches DeviceNode or the new subscription', () => {
  const h = harness()
  const old = h.sockets[0]!.open().connect()
  old.step(old.n(1))
  old.connect({ stepSession: b64url(Buffer.alloc(12, 251)) }) // another session mid-connection ends the socket; it is never re-pinned
  assert.deepEqual([h.cancels(), h.link.state.kind], [['t1'], 'offline'], 'its turn ends in DeviceNode, once')
  h.link.sendReply(result(old.n(1))) // a result with no link goes nowhere
  h.link.sendReply({ method: 'nodeStopped', server: SERVER, body: { turn: 't1', reason: 'user' } })
  h.fire()
  const fresh = h.sockets[1]!.open()
  fresh.step(fresh.n(1)) // before `connected`
  fresh.connect()
  assert.deepEqual(fresh.sent.slice(1).map((m) => m.m), ['nodeStopped', 'nodeReady'], 'the stop it could not send goes first')
  old.step(old.n(2)) // a late frame, close and error of the dead socket
  old.close(4001)
  old.emit('error')
  fresh.step(fresh.n(1), old.sub) // the dead subscription's id on the new socket
  for (const id of [old.n(1), old.n(2), old.n(9)]) fresh.step(id) // the old socket's ids, ran or not, replayed on the new one
  h.link.sendReply(result(old.n(1))) // the old step's late result
  assert.notEqual(fresh.sub, old.sub)
  assert.deepEqual([h.steps(), h.cancels(), h.link.state.kind, h.sockets.length, fresh.results()], [[old.n(1)], ['t1'], 'connected', 2, []])
  fresh.step(fresh.n(1)) // the new subscription counts from 1 again
  fresh.step(fresh.n(1))
  h.link.sendReply(result(fresh.n(1)))
  assert.deepEqual([h.steps(), fresh.results()], [[old.n(1), fresh.n(1)], [result(fresh.n(1)).body]])
})
