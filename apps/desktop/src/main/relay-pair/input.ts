import { timingSafeEqual } from 'node:crypto'
import { fstatSync } from 'node:fs'
import { Socket as Pipe } from 'node:net'
import { b64url, computerIdRaw, unb64url } from '../channel/crypto.ts'

// What the relay pairing run trusts and reads: the build's pin, and two inherited pipes (never a terminal or a file):
// fd 3 one v4 pairing offer, fd 4 the 6 digits the server shows. Nothing read here is ever logged or kept.

export const OFFER_FD = 3
export const CHECK_FD = 4
export const OFFER_MAX = 4096
/** Six digits and an optional newline. */
const CHECK_MAX = 7

/** The server this build may pair with, over exactly this relay. */
export interface RelayPin {
  /** An exact `https` origin. */
  origin: string
  computerId: string
  signKey: string
}

/** `value` is exactly an `https` origin as `URL` writes it: no user, path, query, fragment or trailing slash. */
function isHttpsOrigin(value: string): boolean {
  try {
    const url = new URL(value)
    return url.protocol === 'https:' && url.origin === value && !url.username && !url.password
  } catch {
    return false
  }
}

/** `signKey` is a canonical b64url 32-byte key and `computerId` is its id (remote-relay.md §1). */
function isPinnedKey(computerId: string, signKey: string): boolean {
  const key = unb64url(signKey)
  return key.length === 32 && b64url(key) === signKey && b64url(computerIdRaw(key)) === computerId
}

/** `account-config.json` `relayPair`, or null: off, or anything not exactly a pin (`computerId` must be `signKey`'s). */
export function parsePin(raw: unknown): RelayPin | null {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const { origin, computerId, signKey, ...rest } = raw as Record<string, unknown>
  if (Object.keys(rest).length > 0 || typeof origin !== 'string' || typeof computerId !== 'string' || typeof signKey !== 'string') return null
  if (!isHttpsOrigin(origin) || !isPinnedKey(computerId, signKey)) return null
  return { origin, computerId, signKey }
}

const SCHEMES = new Set(['nimbus:', 'nimbus-dev:'])
const KEYS = new Set(['v', 'name', 'id', 'sk', 'code', 'urls', 'cloud'])
const PRINTABLE = /^[\x21-\x7e]+$/
const CODE = /^[A-Za-z0-9_-]{22}$/

/**
 * The one-time code of a v4 Nimbus pairing offer (`nimbus://pair?v=4&…`, remote-relay.md §4.1) for exactly `pin`, or
 * null. Its `id`, `sk` and `cloud` must be the pin's; its `urls` and `name` are never used. `raw` is wiped.
 */
export function offerCode(raw: Buffer, pin: RelayPin): string | null {
  const text = raw.toString('latin1').replace(/\n$/, '')
  raw.fill(0)
  if (!PRINTABLE.test(text)) return null
  let url: URL
  try {
    url = new URL(text)
  } catch {
    return null
  }
  if (!SCHEMES.has(url.protocol) || url.host !== 'pair' || url.pathname !== '' || url.hash !== '') return null
  const seen = new Set<string>()
  for (const key of url.searchParams.keys()) {
    if (!KEYS.has(key) || seen.has(key)) return null
    seen.add(key)
  }
  const q = url.searchParams
  if (q.get('v') !== '4' || q.get('id') !== pin.computerId || q.get('sk') !== pin.signKey) return null
  const cloud = q.get('cloud')
  if (cloud !== pin.origin && cloud !== `${pin.origin}/`) return null
  const code = q.get('code')
  if (!code || !CODE.test(code)) return null
  const bytes = unb64url(code)
  return bytes.length === 16 && b64url(bytes) === code ? code : null
}

export type CheckVerdict = 'match' | 'mismatch' | 'invalid' | 'missing'

const DIGITS = /^[0-9]{6}\n?$/

/** The server's digits against this run's own (`pairCheckCode`), in constant time. `input` is wiped. */
export function compareCheck(input: Buffer | null, expected: string): CheckVerdict {
  if (!input) return 'missing'
  const text = input.toString('latin1')
  input.fill(0)
  if (!DIGITS.test(text)) return 'invalid'
  return timingSafeEqual(Buffer.from(text.slice(0, 6), 'latin1'), Buffer.from(expected, 'latin1')) ? 'match' : 'mismatch'
}

/** Whether `fd` is an inherited pipe: not a terminal, file, socket or anything closed. */
export function isPipe(fd: number): boolean {
  try {
    return fstatSync(fd).isFIFO()
  } catch {
    return false
  }
}

/** `fd` read to its end: at most `max` bytes within `ms`. Null for anything else (not a pipe, too long, late, failed). */
export function readPipe(fd: number, max: number, ms: number): Promise<Buffer | null> {
  if (!isPipe(fd)) return Promise.resolve(null)
  let pipe: Pipe
  try {
    pipe = new Pipe({ fd, readable: true, writable: false })
  } catch {
    return Promise.resolve(null)
  }
  return new Promise((resolve) => {
    const parts: Buffer[] = []
    let size = 0
    let settled = false
    const done = (whole: boolean) => {
      if (settled) return
      settled = true
      clearTimeout(timer)
      pipe.destroy()
      const value = whole ? Buffer.concat(parts) : null
      for (const part of parts) part.fill(0)
      resolve(value)
    }
    const timer = setTimeout(() => done(false), ms)
    pipe.on('data', (chunk: Buffer) => {
      parts.push(chunk)
      size += chunk.length
      if (size > max) done(false)
    })
    pipe.on('end', () => done(true))
    pipe.on('error', () => done(false))
    pipe.on('close', () => done(false))
  })
}

/** Reads the digits pipe (fd 4) within `ms`. */
export const readCheck = (ms: number) => readPipe(CHECK_FD, CHECK_MAX, ms)
