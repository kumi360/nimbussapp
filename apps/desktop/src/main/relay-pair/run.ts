import type { KeyObject } from 'node:crypto'
import { offerId, unb64url } from '../channel/crypto.ts'
import { RelayChannel, type ChannelError, type Socket } from '../channel/relay-channel.ts'
import type { CheckVerdict, RelayPin } from './input'
import type { Outcome, RunResult, Stage } from './request'

// The pairing run itself, with no Electron in it (docs/plans/nimbus-nb006-relay-pair.md): one §4.1 pairing socket that
// waits for both the server's answer and its `4100`, then a fresh normal `RelayChannel` with the same temporary key that
// proves the pinned server with one `hello` and asks it to forget this key. Nothing approves on the server's behalf.

/** What the server's dialog names this Mac: fixed, never this Mac's own name. */
export const DEVICE_NAME = 'Nimbus QA Mac'

export interface Limits {
  /** The whole run. */
  run: number
  /** The server asks for 90 s (`pairing_requests::ASK_FOR`), inside the relay's 120 s pairing socket. */
  pairAnswer: number
  /** `4100` after the answer, `hello` and `forgetDevice` each. */
  step: number
}

export const LIMITS: Limits = { run: 180_000, pairAnswer: 100_000, step: 15_000 }

export interface TempKey {
  key: KeyObject
  /** Raw Ed25519 public key, b64url. */
  publicKey: string
}

export interface PairOnceSetup {
  pin: RelayPin
  /** The offer's one-time code (b64url, 16 bytes), already checked against `pin`. */
  code: string
  device: TempKey
  /** The server's digits compared with this key's own (`compareCheck`); never the digits themselves. */
  check: Promise<CheckVerdict>
  /** A signed relay socket to `url` (`dialRelay`, with its close log off). */
  dial: (url: URL, device: TempKey, computerId: string) => Socket
  onStage?: (stage: Stage) => void
  /**
   * Records this key's PUBLIC key (b64url) for the operator once the digits matched, before the server's answer
   * (`announceAwaitingApproval`). False: it couldn't, and the run withdraws instead of waiting for approval.
   */
  announce: (publicKey: string) => boolean
  /** `--keep`: the key stays on the server (no `forgetDevice`); the caller saves it. */
  keep?: boolean
  limits?: Partial<Limits>
}

const CHECK_FAILED: Record<Exclude<CheckVerdict, 'match'>, Outcome> = {
  mismatch: 'check-mismatch',
  invalid: 'check-invalid',
  missing: 'check-missing',
}

const RELAY_MESSAGES = new Set(['presence', 'welcome', 'reject', 'f'])
const REJECTS = new Set(['unauthorized', 'revoked', 'leaseExpired', 'badSignature', 'unsupportedVersion', 'pairingClosed', 'rateLimited'])

const isRecord = (value: unknown): value is Record<string, unknown> => typeof value === 'object' && value !== null && !Array.isArray(value)

/** Resolves `fallback` if `promise` hasn't settled within `ms`. */
function within<T>(promise: Promise<T>, ms: number, fallback: T): Promise<T> {
  let timer: ReturnType<typeof setTimeout> | undefined
  const late = new Promise<T>((resolve) => (timer = setTimeout(() => resolve(fallback), ms)))
  return Promise.race([promise, late]).finally(() => clearTimeout(timer))
}

/** What the pairing socket's relay said, as fixed words only (never a message or reason text). */
interface Heard {
  /** The last relay message type. */
  last: string | null
  /** A `reject`'s code. */
  reject: string | null
  /** The socket's close code, once it closed. */
  close: number | null
}

function hear(heard: Heard, data: unknown) {
  try {
    const wire = JSON.parse(String(data)) as unknown
    if (!isRecord(wire) || typeof wire.t !== 'string' || !RELAY_MESSAGES.has(wire.t)) return
    heard.last = wire.t
    if (wire.t === 'reject' && typeof wire.code === 'string' && REJECTS.has(wire.code)) heard.reject = wire.code
  } catch {
    // Not JSON: ignored here, as `RelayChannel` ignores it.
    return
  }
}

/** Why the pairing socket gave no success. */
function pairFailure(error: ChannelError, heard: Heard): Outcome {
  if (heard.reject === 'pairingClosed' || heard.close === 4410) return 'pair-expired'
  if (heard.reject === 'unsupportedVersion' || heard.close === 4400 || error.status === 426) return 'version'
  if (heard.reject) return 'pair-refused'
  // The welcome was signed by another key than the pin's: `RelayChannel` refuses it before any request.
  if (error.status === 401 && heard.last === 'welcome') return 'identity-mismatch'
  if (error.status === 401 || error.status === 403) return 'pair-refused'
  return 'pair-unanswered'
}

function relayURL(pin: RelayPin, offer: string | null): URL {
  const url = new URL(`v1/relay/device/${pin.computerId}?v=1`, `${pin.origin}/`)
  if (offer) url.searchParams.set('pair', offer)
  return url
}

/** One pairing run; `result` is its state so far (an uncaught error reports it), `run` its end. */
export class PairOnce {
  readonly result: RunResult
  private readonly s: PairOnceSetup
  private readonly limits: Limits
  private readonly channels: RelayChannel[] = []
  private over = false

  constructor(s: PairOnceSetup) {
    this.s = s
    this.limits = { ...LIMITS, ...s.limits }
    this.result = { outcome: 'failed', forget: 'not-requested', deviceKey: s.device.publicKey }
  }

  async run(): Promise<RunResult> {
    let timer: ReturnType<typeof setTimeout> | undefined
    const late = new Promise<Outcome>((resolve) => (timer = setTimeout(() => resolve('timeout'), this.limits.run)))
    try {
      this.result.outcome = await Promise.race([this.steps(), late])
    } catch {
      this.result.outcome = 'failed'
    } finally {
      clearTimeout(timer)
      this.stop()
    }
    return this.result
  }

  /** Closes every channel for good: nothing redials after the run. */
  stop() {
    this.over = true
    for (const channel of this.channels) channel.close()
  }

  private channel(pair: boolean, dial: () => Socket): RelayChannel {
    const { pin, device } = this.s
    const channel = new RelayChannel({
      computerId: pin.computerId,
      signKey: pin.signKey,
      device: { key: device.key, pub: unb64url(device.publicKey) },
      pair,
      dial,
      onRefused: () => {},
      onPresence: () => {},
    })
    this.channels.push(channel)
    channel.setAttended(true)
    return channel
  }

  private async steps(): Promise<Outcome> {
    const paired = await this.pair()
    if (!paired.paired || this.over) return paired.failure ?? 'failed'
    this.s.onStage?.('paired')
    return this.prove(paired.failure)
  }

  /**
   * The pairing socket: `pair`, the digits compared before the server's user lets this key in, then both the answer and
   * the `4100` close. `paired` once the server answered with success (its row for this key exists).
   */
  private async pair(): Promise<{ paired: boolean; failure: Outcome | null }> {
    const { pin, code, device } = this.s
    const heard: Heard = { last: null, reject: null, close: null }
    let onClose: () => void = () => {}
    const closed = new Promise<void>((resolve) => (onClose = resolve))
    let dials = 0
    this.s.onStage?.('dialing')
    const channel = this.channel(true, () => {
      // One pairing socket: never a second `pair=` dial; the channel ends instead of retrying.
      if (dials++ > 0) {
        queueMicrotask(() => channel.close())
        throw new Error('relay pairing run: one pairing socket')
      }
      const socket = this.s.dial(relayURL(pin, offerId(code)), device, pin.computerId)
      // Added before `RelayChannel`'s own listeners, so each is heard first.
      socket.addEventListener('message', (e) => hear(heard, e.data))
      socket.addEventListener('close', (e) => {
        heard.close = e.code ?? 1006
        onClose()
      })
      return socket
    })

    // Set from the callbacks below (properties, so their types aren't narrowed to their first values).
    const state: { verdict: CheckVerdict | null; ok: { value: unknown } | null; error: ChannelError | null; early: boolean } = {
      verdict: null,
      ok: null,
      error: null,
      early: false,
    }
    const checked = this.s.check.then((verdict) => {
      state.verdict = verdict
    })
    const answered = channel.call('pair', { code, name: DEVICE_NAME, platform: 'macos' }, this.limits.pairAnswer).then(
      (value) => {
        // Approved before this run had a match: the server's user didn't wait for the digits.
        state.early = state.verdict !== 'match'
        state.ok = { value }
      },
      (error: ChannelError) => {
        state.error = error
      },
    )
    // A socket that closes before any answer ends the pairing: nothing redials it.
    void closed.then(() => {
      if (!state.ok && !state.error) channel.close()
    })
    this.s.onStage?.('awaiting-check')
    await Promise.race([checked, answered])

    if (!state.ok && !state.error && state.verdict !== 'match') {
      // Closing withdraws the server's question before anyone lets this key in.
      channel.close()
      return { paired: false, failure: CHECK_FAILED[state.verdict ?? 'missing'] }
    }
    // Matched with approval still pending: the key is recorded first, or the question is withdrawn before anyone lets it in.
    if (state.verdict === 'match' && !state.ok && !state.error && !this.s.announce(device.publicKey)) {
      channel.close()
      return { paired: false, failure: 'failed' }
    }
    await answered
    if (!state.ok) {
      channel.close()
      return { paired: false, failure: pairFailure(state.error ?? { status: 0, message: '' }, heard) }
    }
    let failure: Outcome | null = state.early ? 'approved-before-check' : null
    if (!isRecord(state.ok.value) || state.ok.value.computerId !== pin.computerId) failure ??= 'identity-mismatch'
    // The server closes `4100` right after its answer; anything else leaves the pairing unproven.
    await within(closed, this.limits.step, undefined)
    if (heard.close !== 4100) failure ??= 'pair-unclosed'
    channel.close()
    return { paired: true, failure }
  }

  /** A fresh normal channel, same key, no `pair`: one `hello` must be the pinned server, then `forgetDevice`. */
  private async prove(failure: Outcome | null): Promise<Outcome> {
    const { pin, device } = this.s
    const channel = this.channel(false, () => this.s.dial(relayURL(pin, null), device, pin.computerId))
    let outcome = failure
    if (outcome === null) {
      try {
        const hello = await channel.call('hello', null, this.limits.step)
        if (isRecord(hello) && hello.computerId === pin.computerId && hello.signKey === pin.signKey) this.s.onStage?.('reconnected')
        else outcome = 'identity-mismatch'
      } catch {
        outcome = 'hello-failed'
      }
    }
    if (this.s.keep) return outcome ?? 'verified'
    // A run that ended, or a channel the server already turned away, can't ask for anything.
    if (this.over || channel.state === 'refused') return outcome ?? 'failed'
    // Paired, whatever else failed: ask the server to remove this key (the caller's own, whatever a body names).
    this.s.onStage?.('forgetting')
    this.result.forget = 'requested-no-answer'
    try {
      await channel.call('forgetDevice', {}, this.limits.step)
      this.result.forget = 'requested-ok'
    } catch {
      // The answer was lost: the server may close (`revoked`) before it arrives. Removal stays unconfirmed.
      this.result.forget = 'requested-no-answer'
    }
    return outcome ?? 'verified'
  }
}

/** Runs one pairing; never throws, never exits, never prints. Every channel it opened is closed when it returns. */
export function pairOnce(setup: PairOnceSetup): Promise<RunResult> {
  return new PairOnce(setup).run()
}
