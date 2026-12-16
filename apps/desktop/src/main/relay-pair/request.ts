import { fstatSync, writeSync } from 'node:fs'

// How the one private relay pairing run (docs/plans/nimbus-nb006-relay-pair.md) reports: fixed tokens on stdout and an
// exit code, never an error's text, a link, a code or digits. Importing this does nothing; `guard` installs the handlers.

export type Outcome =
  | 'verified'
  | 'forgotten'
  | 'refused-start'
  | 'refused-profile'
  | 'refused-role'
  | 'refused-config'
  | 'refused-input'
  | 'offer-invalid'
  | 'check-mismatch'
  | 'check-invalid'
  | 'check-missing'
  | 'approved-before-check'
  | 'pair-refused'
  | 'pair-expired'
  | 'pair-unanswered'
  | 'pair-unclosed'
  | 'identity-mismatch'
  | 'hello-failed'
  | 'version'
  | 'timeout'
  | 'failed'

/**
 * Whether this run asked the server to remove its temporary key, and what it heard back. Never proof of removal: the
 * run's `cleanup` stays `unconfirmed` until the server's operator checks the key (`device-key`) is gone.
 */
export type Forget = 'not-requested' | 'requested-ok' | 'requested-no-answer'

export type Stage = 'dialing' | 'awaiting-check' | 'paired' | 'reconnected' | 'forgetting'

export interface RunResult {
  outcome: Outcome
  forget: Forget
  /** The run's fresh temporary device PUBLIC key (b64url), for the operator to check it was removed; null before one. */
  deviceKey: string | null
  /** `--keep` only: the key was saved as a relay server (`relay-servers.bin`) and not asked to be forgotten. */
  kept?: boolean
}

const TAG = 'nimbus-relay-pair'

/**
 * One fixed line on stdout (synchronous: a pipe on macOS is written asynchronously otherwise, and lost at exit). False
 * when there is no stdout to say it on: the exit code still does.
 */
function line(text: string): boolean {
  try {
    writeSync(1, `${TAG} ${text}\n`)
    return true
  } catch {
    return false
  }
}

export const stage = (name: Stage) => line(`stage=${name}`)

/** A canonical b64url raw Ed25519 public key: 43 characters, no padding. */
function isPublicKey(value: string) {
  return /^[A-Za-z0-9_-]{43}$/.test(value) && Buffer.from(value, 'base64url').toString('base64url') === value
}

let announced = false

/**
 * The operator's cleanup safeguard, once per run: `stage=awaiting-approval device-key=<public key>` alone on its line (no
 * tag), after the digits matched and before the server's answer, so a run that dies after Let in still left its key.
 * Only the public key: never digits, the offer or the private key. True only when the whole line went, the first time,
 * to captured output (a pipe, socket or file; never a terminal); otherwise the run must not wait for approval.
 */
export function announceAwaitingApproval(publicKey: string): boolean {
  if (announced || !isPublicKey(publicKey)) return false
  announced = true
  try {
    const out = fstatSync(1)
    if (!out.isFIFO() && !out.isSocket() && !out.isFile()) return false
    const bytes = Buffer.from(`stage=awaiting-approval device-key=${publicKey}\n`, 'latin1')
    return writeSync(1, bytes) === bytes.length
  } catch {
    return false
  }
}

export function exitCode(outcome: Outcome): number {
  if (outcome === 'verified' || outcome === 'forgotten') return 0
  return outcome.startsWith('refused-') || outcome === 'offer-invalid' ? 2 : 1
}

let finished = false

/** Says how the run ended and exits; only the first call counts. Cleanup is always `unconfirmed` (see `Forget`). */
export function finish(result: RunResult) {
  if (finished) return
  finished = true
  line(`outcome=${result.outcome} cleanup=unconfirmed forget=${result.forget} device-key=${result.deviceKey ?? 'none'}${result.kept ? ' kept=yes' : ''}`)
  process.exit(exitCode(result.outcome))
}

/**
 * Replaces every uncaught-error handler (Electron's dialog, `environment.ts`'s early one) with `fatal`, which must end
 * the run with its own state. No error text is ever written.
 */
export function guard(fatal: () => void) {
  for (const event of ['uncaughtException', 'unhandledRejection'] as const) {
    process.removeAllListeners(event)
    process.on(event, () => fatal())
  }
}
