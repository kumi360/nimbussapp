import { isIP } from 'node:net'
import { deviceHello, FrameCodec, unb64url } from '../channel/crypto'
import type { NodeCommand, NodeReady, NodeReply } from './node-child'
import { deviceKey, type ServerRecord } from './servers'

// One server's direct `/channel` v2 link from this Mac (NB-003 B9–B13): dialled out with that server's own key,
// paired once with its key-bound code, then a single `nodeComputer` subscription carries steps and cancels in and
// `nodeResult`, `nodeStopped` and `nodeReady` out. A new socket is a new subscription; nothing from the last one
// (turns, approvals, queued steps) carries over.

export type LinkState =
  | { kind: 'connecting' }
  | { kind: 'connected' }
  | { kind: 'offline' }
  /** This Mac was removed or its enrollment is no longer valid: it stops dialling. */
  | { kind: 'removed'; message: string }
  /** The server is older than this app: it stops dialling until the server is updated. */
  | { kind: 'updateServer' }
  /** The server is newer than this app: it stops dialling until this Mac's Nimbus is updated. */
  | { kind: 'updateApp' }
  /** The server refused this app's protocol (426) without naming its own: it stops dialling until one is updated. */
  | { kind: 'mismatch' }

/** `host/src/remote/nodes.rs` `PROTOCOL`. 2: `connected` names the subscription's `stepSession`. */
export const PROTOCOL = 2
const PING = '{"t":"ping"}'
const HEARTBEAT = 30_000
const SILENCE = 75_000
const HANDSHAKE = 10_000
const BROKEN = 4000
/** The host's `close::PAIRED` and `close::PAIRING_EXPIRED` (`host/src/remote/channel.rs`). */
const PAIRED = 4100
const PAIRING_EXPIRED = 4410
const MAX_QUEUED_STOPS = 64

type Inner = { id: number; ok?: unknown; err?: { status?: number; message?: string; protocol?: unknown }; ev?: unknown; end?: boolean }

/** A server on another `protocol` than `PROTOCOL`: newer asks for this app's update, older (or none, as protocol 1
 *  sent none) for the server's. */
const updateFor = (protocol: unknown): LinkState =>
  typeof protocol === 'number' && protocol > PROTOCOL ? { kind: 'updateApp' } : { kind: 'updateServer' }

/** States in which the server turned this Mac away: it doesn't dial again by itself. */
const TURNED_AWAY = new Set<LinkState['kind']>(['removed', 'updateServer', 'updateApp', 'mismatch'])

/** A 426 names the side to update only when the server says its own protocol; otherwise nothing is inferred. */
const refusedVersion = (protocol: unknown): LinkState =>
  typeof protocol === 'number' && protocol !== PROTOCOL ? updateFor(protocol) : { kind: 'mismatch' }

export interface LinkHooks {
  /** Steps and cancels go to `DeviceNode`; false when it isn't running. */
  toNode: (command: NodeCommand) => boolean
  /** The pairing finished: saves `record` (its spent code cleared). True only once that is durably on disk and the
   *  grant is still held; false (never a rejection) when it wasn't saved, Nimbus is stopping or it was disconnected. */
  paired: (record: ServerRecord) => Promise<boolean>
  changed: () => void
  /** `device-node`'s latest readiness; its `build` (the host binary hash) goes into the subscription. */
  ready: () => NodeReady
}

/** RFC 1918, CGNAT `100.64/10` (Tailscale) and `*.ts.net` may be dialled in the clear; anything else needs `wss://`. */
function privateAddress(host: string) {
  if (host.endsWith('.ts.net')) return true
  if (isIP(host) !== 4) return false
  const [a, b] = host.split('.').map(Number) as [number, number]
  return a === 10 || (a === 172 && b >= 16 && b <= 31) || (a === 192 && b === 168) || (a === 100 && b >= 64 && b <= 127)
}

const loopback = (host: string) => host === 'localhost' || host === '[::1]' || host === '::1' || host.startsWith('127.')

/** The `/channel` URL for one offered address, or null when it may not be dialled (B13). */
export function channelURL(address: string): URL | null {
  let url: URL
  try {
    url = new URL(address)
  } catch {
    return null
  }
  if (url.protocol === 'http:') url.protocol = 'ws:'
  else if (url.protocol === 'https:') url.protocol = 'wss:'
  const host = url.hostname.toLowerCase()
  if (loopback(host)) return null
  if (url.protocol === 'ws:' && !privateAddress(host)) return null
  if (url.protocol !== 'wss:' && url.protocol !== 'ws:') return null
  if (url.pathname === '' || url.pathname === '/') url.pathname = '/channel'
  url.search = '?v=1'
  return url
}

/** A `connected.stepSession`: 12 random bytes, base64url without padding. */
const STEP_SESSION = /^[A-Za-z0-9_-]{16}$/

/** A step id's number on the subscription whose `stepSession` is `session` (`host/src/remote/nodes.rs`:
 *  `<n>.<session>`, n from 1), or null when the id carries none or belongs to another subscription. */
export function stepNumber(id: string, session: string): number | null {
  const match = /^([1-9]\d{0,14})\.([A-Za-z0-9_-]+)$/.exec(id)
  return match && match[2] === session ? Number(match[1]) : null
}

export class ServerLink {
  state: LinkState = { kind: 'connecting' }
  private socket: WebSocket | null = null
  private codec: FrameCodec | null = null
  private hello: ReturnType<typeof deviceHello> | null = null
  private nextId = 0
  private subId: number | null = null
  private connected = false
  /** Turns this socket's subscription delivered steps for: cancelled in `DeviceNode` when it goes. */
  private turns = new Set<string>()
  /** The highest step number this socket's subscription ran (`stepNumber`): a step at or below it is a repeat and
   *  never reaches `DeviceNode`. A new socket is a new session, so it starts at 0 again. */
  private lastStep = 0
  /** The `stepSession` this socket's `connected` pinned: only step ids ending with it run, and only results of them go
   *  up. A new socket pins a new one, so no step or result of an earlier socket passes for one of this socket's. */
  private stepSession: string | null = null
  /** `nodeStopped` while the link was down: sent first after the next `connected`. */
  private queuedStops: Record<string, unknown>[] = []
  private heard = 0
  private heartbeat: NodeJS.Timeout | null = null
  private handshakeTimer: NodeJS.Timeout | null = null
  private retry: NodeJS.Timeout | null = null
  private backoff = 0
  private address = 0
  private closed = false
  private pairCall: number | null = null
  /** Paired, and the record with its spent code cleared is still being saved: nothing dials, subscribes or shows
   *  Connected until it is on disk, so a restart never reads the spent code back (`pairSaved` goes on). */
  private savingPair = false

  constructor(public record: ServerRecord, private hooks: LinkHooks) {}

  get id() {
    return this.record.computerId
  }

  start() {
    this.closed = false
    if (!this.socket && !this.retry) this.open()
  }

  /** Dial again now (wake from sleep, network change), unless the server turned this Mac away. */
  redial() {
    if (this.closed || TURNED_AWAY.has(this.state.kind)) return
    if (this.retry) clearTimeout(this.retry)
    this.retry = null
    this.backoff = 0
    if (this.socket) this.socket.close(BROKEN)
    else this.open()
  }

  close() {
    this.closed = true
    if (this.retry) clearTimeout(this.retry)
    this.retry = null
    const socket = this.socket
    this.lost()
    socket?.close(1000)
  }

  /** Asks the server to forget this Mac (Disconnect); resolves either way within `timeoutMs`. */
  forget(timeoutMs = 3000): Promise<void> {
    if (!this.connected) return Promise.resolve()
    return new Promise((resolve) => {
      const id = this.call('forgetDevice', {})
      const timer = setTimeout(resolve, timeoutMs)
      this.onReply = (reply) => {
        if (reply.id !== id) return
        clearTimeout(timer)
        resolve()
      }
    })
  }

  /** `DeviceNode`'s readiness changed: every connected server hears it. */
  sendReady(ready: NodeReady) {
    if (this.connected) this.call('nodeReady', ready)
  }

  /** A reply from `DeviceNode` for this server: sent now, or (a stop) queued until the link is back. */
  sendReply(reply: NodeReply) {
    if (reply.method === 'nodeResult') {
      // Only a result of a step this socket delivered: one of an earlier socket is already "outcome unknown" there.
      if (!this.connected || !this.deliveredHere(reply.body.id)) {
        console.warn(`node link ${this.id}: result of an earlier connection dropped`)
        return
      }
      this.call(reply.method, reply.body)
      return
    }
    if (this.connected) {
      this.call(reply.method, reply.body)
      return
    }
    // A result whose link died is already "outcome unknown" on the server; a stop must still arrive first.
    if (reply.method === 'nodeStopped') {
      this.queuedStops.push(reply.body)
      if (this.queuedStops.length > MAX_QUEUED_STOPS) this.queuedStops.shift()
    }
  }

  /** Whether `id` is a step this socket's subscription ran: its session and a number it already reached. */
  private deliveredHere(id: unknown) {
    if (typeof id !== 'string' || this.stepSession === null) return false
    const step = stepNumber(id, this.stepSession)
    return step !== null && step <= this.lastStep
  }

  private onReply: ((reply: Inner) => void) | null = null

  // MARK: socket

  private open() {
    if (this.closed || this.savingPair) return
    const urls = this.record.urls.map(channelURL).filter((u): u is URL => u !== null)
    if (urls.length === 0) return this.setState({ kind: 'removed', message: 'The server offered no address this Mac may dial.' })
    const url = urls[this.address++ % urls.length]!
    let socket: WebSocket
    try {
      socket = new WebSocket(url)
    } catch {
      return this.again()
    }
    this.socket = socket
    this.heard = Date.now()
    if (this.state.kind !== 'connected') this.setState({ kind: 'connecting' })
    socket.addEventListener('open', () => this.socket === socket && this.startHandshake())
    socket.addEventListener('message', (e) => {
      if (this.socket !== socket) return
      try {
        this.receive(String(e.data))
      } catch (error) {
        console.warn('node link:', error)
        socket.close(BROKEN)
      }
    })
    socket.addEventListener('close', (e) => this.socket === socket && this.socketClosed(e.code))
    socket.addEventListener('error', () => this.socket === socket && socket.close(BROKEN))
    this.heartbeat = setInterval(() => {
      if (Date.now() - this.heard > SILENCE) socket.close(BROKEN)
      else if (socket.readyState === WebSocket.OPEN) socket.send(PING)
    }, HEARTBEAT)
  }

  private startHandshake() {
    const socket = this.socket
    this.hello = deviceHello(deviceKey(this.record), unb64url(this.record.signKey))
    socket?.send(JSON.stringify({ ...this.hello.hello, pair: this.record.code !== null }))
    this.handshakeTimer = setTimeout(() => this.hello && this.socket === socket && socket?.close(BROKEN), HANDSHAKE)
  }

  private receive(text: string) {
    this.heard = Date.now()
    let wire: Record<string, unknown>
    try {
      wire = JSON.parse(text) as Record<string, unknown>
    } catch {
      return
    }
    if (wire.t === 'welcome') return this.welcome(wire as { ct: string; sig: string })
    if (wire.t === 'reject') return this.rejected(wire)
    if (wire.t === 'f') return this.frame(wire as { c: number; d: string })
  }

  private welcome(wire: { ct: string; sig: string }) {
    const hello = this.hello
    if (!hello) return
    this.hello = null
    if (this.handshakeTimer) clearTimeout(this.handshakeTimer)
    this.handshakeTimer = null
    try {
      this.codec = new FrameCodec(hello.finish(wire))
    } catch {
      return this.refuse({ kind: 'removed', message: "The server's identity changed. Connect this Mac to it again." })
    }
    // An enrollment code (`deviceOffer`): the server reads `node`, `code` and this socket's key, nothing else.
    if (this.record.code !== null) this.pairCall = this.call('pair', { code: this.record.code, node: true })
    else this.subscribe()
  }

  /** The subscription carries `device-node`'s real binary hash; until its first `ready` names one, it waits
   *  (`buildKnown` subscribes then). */
  private subscribe() {
    const build = this.hooks.ready().build
    if (!build) return
    this.subId = this.nextCall()
    this.sendInner({ id: this.subId, sub: 'nodeComputer', b: { protocol: PROTOCOL, build } })
  }

  /** `device-node` reported its build: a socket that is waiting to subscribe does so now. */
  buildKnown() {
    if (this.codec && this.socket && this.subId === null && this.pairCall === null && this.record.code === null) this.subscribe()
  }

  private rejected(wire: Record<string, unknown>) {
    const message = typeof wire.message === 'string' ? wire.message : null
    if (wire.code === 'unsupportedVersion') return this.refuse({ kind: 'updateServer' })
    if (wire.code === 'unauthorized' || wire.code === 'revoked') return this.refuse({ kind: 'removed', message: message ?? 'The server removed this Mac.' })
    this.socket?.close(BROKEN)
  }

  private frame(wire: { c: number; d: string }) {
    let inner: Inner | undefined
    try {
      inner = this.codec?.open(wire) as Inner | undefined
    } catch {
      this.socket?.close(4002)
      return
    }
    if (!inner || typeof inner.id !== 'number') return
    if (inner.id === this.pairCall) return this.pairAnswered(inner)
    if (inner.id === this.subId) return this.subEvent(inner)
    this.onReply?.(inner)
    if (inner.err) console.warn(`node link ${this.id}: ${inner.err.status ?? 500} ${inner.err.message ?? ''}`)
  }

  private pairAnswered(inner: Inner) {
    this.pairCall = null
    if (inner.err) return this.refuse({ kind: 'removed', message: inner.err.message ?? 'The server refused this Mac. Connect it again.' })
    // The code stays on `record` until the cleared record is saved: until then nothing subscribes (`buildKnown`) or
    // dials (`open`), and the server's 4100 close only waits (`socketClosed`).
    this.savingPair = true
    void this.hooks.paired({ ...this.record, code: null }).then(
      (saved) => this.pairSaved(saved),
      () => this.pairSaved(false),
    )
  }

  /** The cleared record's save ended. Saved: the enrolled key dials (now, or on the paired socket's 4100 close).
   *  Not saved: this link stops; the saved list still holds the spent code and every other grant as it was. */
  private pairSaved(saved: boolean) {
    this.savingPair = false
    if (this.closed || TURNED_AWAY.has(this.state.kind)) return
    if (!saved) return this.refuse({ kind: 'removed', message: "Nimbus couldn't save this connection. Disconnect it and connect this Mac again." })
    this.record = { ...this.record, code: null }
    if (this.socket) return
    this.backoff = 0
    this.open()
  }

  private subEvent(inner: Inner) {
    if (inner.err || inner.end) {
      if (inner.err?.status === 426) return this.refuse(refusedVersion(inner.err.protocol))
      if (inner.err?.status === 401 || inner.err?.status === 403) return this.refuse({ kind: 'removed', message: inner.err.message ?? 'The server removed this Mac.' })
      this.socket?.close(BROKEN)
      return
    }
    const event = inner.ev as Record<string, unknown> | undefined
    if (!event) return
    switch (event.type) {
      case 'connected':
        return this.onConnected(event)
      case 'step':
        return this.onStep(event)
      case 'nodeCancel':
        return this.onCancel(event)
    }
  }

  private onConnected(event: Record<string, unknown>) {
    // Only the server this record pinned: anything else is not who this Mac enrolled with.
    if (event.server !== this.id) return this.refuse({ kind: 'removed', message: "The server's identity changed. Connect this Mac to it again." })
    if (event.protocol !== PROTOCOL) return this.refuse(updateFor(event.protocol))
    const session = event.stepSession
    if (typeof session !== 'string' || !STEP_SESSION.test(session)) return this.refuse({ kind: 'updateServer' })
    if (this.connected) {
      // A repeated `connected` never re-pins: the same session changes nothing, another one ends this socket.
      if (session !== this.stepSession) {
        console.warn(`node link ${this.id}: step session changed mid-connection; reconnecting`)
        this.socket?.close(BROKEN)
      }
      return
    }
    this.stepSession = session
    this.connected = true
    this.backoff = 0
    this.setState({ kind: 'connected' })
    const stops = this.queuedStops
    this.queuedStops = []
    for (const stop of stops) this.call('nodeStopped', stop)
    this.call('nodeReady', this.hooks.ready())
  }

  private onStep(event: Record<string, unknown>) {
    if (!this.connected || this.stepSession === null) return
    const { id, turn, tool, args, timeoutMs } = event
    if (typeof id !== 'string' || typeof turn !== 'string' || typeof tool !== 'string' || typeof timeoutMs !== 'number') return
    const step = stepNumber(id, this.stepSession)
    // Not this socket's session (an earlier link's step, or no number): never runs, and stays silent like a repeat.
    if (step === null) {
      console.warn(`node link ${this.id}: step of another connection; not run`)
      return
    }
    // A repeat stays silent: an answer would settle the original, still running, as failed.
    if (step <= this.lastStep) {
      console.warn(`node link ${this.id}: step ${step} repeated; not run again`)
      return
    }
    this.lastStep = step
    this.turns.add(turn)
    if (!this.hooks.toNode({ type: 'step', server: this.id, id, turn, tool, args: args ?? {}, timeoutMs })) {
      this.call('nodeResult', { id, turn, ok: false, error: 'Nimbus on this Mac is restarting. Try again in a moment.' })
    }
  }

  private onCancel(event: Record<string, unknown>) {
    if (!this.connected || typeof event.turn !== 'string') return
    this.turns.delete(event.turn)
    this.hooks.toNode({ type: 'nodeCancel', server: this.id, turn: event.turn })
  }

  private socketClosed(code: number) {
    this.lost()
    if (code === 4001 || code === 4003) return this.refuse({ kind: 'removed', message: 'The server removed this Mac.' })
    if (code === 4400) return this.refuse({ kind: 'updateServer' })
    if (code === PAIRING_EXPIRED) return this.refuse({ kind: 'removed', message: 'The connection code expired. Connect this Mac again.' })
    if (this.closed) return
    // Paired but not yet saved (any close, 4100 included): no redial until `pairSaved` says it is on disk.
    if (this.savingPair) return this.setState({ kind: 'connecting' })
    if (code === PAIRED && this.record.code === null) {
      // Enrolled: the same key subscribes on a new socket right away.
      this.backoff = 0
      return this.open()
    }
    this.setState({ kind: 'offline' })
    this.again()
  }

  /** The socket is gone: its turns end in `DeviceNode` (the badge clears), and nothing of it is reused. */
  private lost() {
    this.socket = null
    this.codec = null
    this.hello = null
    this.subId = null
    this.pairCall = null
    this.connected = false
    this.lastStep = 0
    this.stepSession = null
    this.onReply = null
    if (this.heartbeat) clearInterval(this.heartbeat)
    if (this.handshakeTimer) clearTimeout(this.handshakeTimer)
    this.heartbeat = this.handshakeTimer = null
    for (const turn of this.turns) this.hooks.toNode({ type: 'nodeCancel', server: this.id, turn })
    this.turns.clear()
  }

  private refuse(state: LinkState) {
    const socket = this.socket
    this.lost()
    socket?.close(1000)
    if (this.retry) clearTimeout(this.retry)
    this.retry = null
    this.setState(state)
  }

  /** 1 s doubling to 30 s, full jitter. */
  private again() {
    if (this.closed || this.retry) return
    const delay = Math.random() * Math.min(30_000, 1000 * 2 ** this.backoff++)
    this.retry = setTimeout(() => {
      this.retry = null
      if (!this.socket) this.open()
    }, delay)
  }

  private setState(state: LinkState) {
    this.state = state
    this.hooks.changed()
  }

  // MARK: inner messages

  private call(method: string, body: unknown): number {
    const id = this.nextCall()
    this.sendInner({ id, m: method, b: body })
    return id
  }

  private nextCall() {
    this.nextId = this.nextId >= 0xffff_ffff ? 1 : this.nextId + 1
    return this.nextId
  }

  private sendInner(message: unknown) {
    if (!this.codec || !this.socket) return
    for (const frame of this.codec.seal(message)) this.socket.send(JSON.stringify(frame))
  }
}
