import { createHash, randomBytes, timingSafeEqual } from 'node:crypto'
import { BrowserWindow } from 'electron'
import type { SignInFailure } from '../shared/analytics'
import { authenticate, AuthenticationEnded } from './auth'
import { relayServerFor } from './channel/relay-servers'
import { buildConfig } from './environment'
import { parsePin, type RelayPin } from './relay-pair/input'

// The owner's Google sign-in for the kept Tester1 relay server (docs/plans/nimbus-nb007-persistent-tester1.md, phase 2).
// The website holds the browser cookie and Google's state; this app only proves its own transaction and, on a verified
// answer, selects the sealed relay profile it already has. No account, registry, enrollment or grant comes from it.

const WEBSITE = 'https://www.nimbus.fan'
const SCHEME = 'app.nimbus.mac'
const REDIRECT = `${SCHEME}://callback`
const TENANT = 'T0AGEBPJ5QB'
/** `code` is opaque: unpadded base64url, never fixed-length (it lives 120 s, so it is exchanged at once). */
const CODE = /^[A-Za-z0-9_-]{1,4096}$/
const EXCHANGE_MS = 15_000
const BODY_MAX = 4096

export interface OwnerResult {
  failure: SignInFailure | null
  /** Short text for the account notice; null when signed in. */
  error: string | null
}

class Exchange extends Error {
  constructor(readonly result: OwnerResult) {
    super(result.error ?? 'Google sign-in failed.')
  }
}

const b64url = (bytes: Buffer) => bytes.toString('base64url')

export type Callback = { kind: 'code'; code: string } | { kind: 'denied' }

/** The one exact callback: `app.nimbus.mac://callback?state=…&code=…` or `?state=…&error=denied`, each parameter once; else null. */
export function parseCallback(raw: string, state: string): Callback | null {
  const [base, query = '', ...extra] = raw.split('?')
  if (base !== REDIRECT || extra.length > 0 || raw.includes('#') || !query) return null
  const params = new URLSearchParams(query)
  const keys = [...params.keys()]
  if (new Set(keys).size !== keys.length) return null
  const got = Buffer.from(params.get('state') ?? '')
  const want = Buffer.from(state)
  if (got.length !== want.length || !timingSafeEqual(got, want)) return null
  const code = params.get('code')
  const error = params.get('error')
  if (keys.length === 2 && code !== null && CODE.test(code)) return { kind: 'code', code }
  if (keys.length === 2 && error === 'denied') return { kind: 'denied' }
  return null
}

/** The sealed profile for exactly the pinned origin, computer and key, or null. */
async function pinnedProfile(pin: RelayPin) {
  const server = await relayServerFor(pin.computerId, pin.signKey)
  return server && server.origin === pin.origin ? server : null
}

/** One code, one POST: no cookies, no redirects, no retry, nothing logged. */
async function exchange(code: string, state: string, verifier: string): Promise<void> {
  let response: Response
  try {
    response = await fetch(`${WEBSITE}/api/customer/google/callback`, {
      method: 'POST',
      headers: { 'content-type': 'application/json' },
      body: JSON.stringify({ code, state, code_verifier: verifier, redirect_uri: REDIRECT }),
      redirect: 'manual',
      credentials: 'omit',
      signal: AbortSignal.timeout(EXCHANGE_MS),
    })
  } catch {
    throw new Exchange({ failure: 'error', error: "Couldn't reach Google sign-in. Check your connection and try again." })
  }
  let body: unknown = null
  try {
    const text = await response.text()
    body = text.length <= BODY_MAX ? JSON.parse(text) : null
  } catch {
    body = null
  }
  const answer = body as { ok?: unknown; tenantId?: unknown; error?: unknown } | null
  if (response.status === 403 && answer?.ok === false && answer.error === 'google_mfa_required') {
    throw new Exchange({ failure: 'verification', error: 'Google requires MFA, sign in again.' })
  }
  if (response.status !== 200 || answer?.ok !== true || answer.tenantId !== TENANT) {
    throw new Exchange({ failure: 'error', error: "Couldn't sign in with Google. Try again." })
  }
}

/**
 * Google sign-in for the owner. Null when this Mac has no sealed Tester1 profile for the build's pin (the caller then does
 * what it always did). Otherwise the result of one transaction; on success the profile is selected (`onSelected`).
 */
export async function googleOwnerSignIn(window: BrowserWindow | null, onSelected: (computerId: string) => void): Promise<OwnerResult | null> {
  const pin = parsePin(buildConfig.relayPair)
  if (!pin || !(await pinnedProfile(pin))) return null
  const state = b64url(randomBytes(32))
  const verifier = b64url(randomBytes(32))
  const challenge = b64url(createHash('sha256').update(verifier).digest())
  const start = new URL(`${WEBSITE}/api/customer/google/start`)
  start.search = new URLSearchParams({ native: 'mac', redirect_uri: REDIRECT, state, code_challenge: challenge }).toString()
  let used = false
  let denied = false
  const accept = async (url: string, isCurrent: () => boolean) => {
    if (used) return false
    const callback = parseCallback(url, state)
    if (!callback) return false
    used = true
    if (callback.kind === 'denied') {
      denied = true
      return true
    }
    await exchange(callback.code, state, verifier)
    return isCurrent()
  }
  try {
    await authenticate(start.toString(), SCHEME, accept, window)
  } catch (error) {
    if (error instanceof Exchange) return error.result
    if (error instanceof AuthenticationEnded) return { failure: error.reason, error: null }
    return { failure: 'error', error: "Couldn't sign in with Google. Try again." }
  }
  if (denied) return { failure: 'cancelled', error: 'Google sign-in was cancelled.' }
  const server = await pinnedProfile(pin)
  if (!server) return { failure: 'error', error: "Couldn't sign in with Google. Try again." }
  onSelected(server.computerId)
  return { failure: null, error: null }
}
