import { generateKeyPairSync } from 'node:crypto'
import { isAbsolute, join, relative, sep } from 'node:path'
import { app } from 'electron'
import { buildConfig, deviceProfile, identity, role } from '../environment'
import { pairCheckCode, unb64url } from '../channel/crypto.ts'
import { dialRelay } from '../channel/dial.ts'
import { CHECK_FD, compareCheck, isPipe, OFFER_FD, OFFER_MAX, offerCode, parsePin, readCheck, readPipe, type RelayPin } from './input'
import { addRelayServer, RELAY_SERVER_NAME, removeRelayServer } from '../channel/relay-servers'
import { deviceKey, newSeed, publicKey as seedPublicKey } from '../device/servers'
import { announceAwaitingApproval, finish, guard, stage, type Outcome } from './request'
import { LIMITS, PairOnce } from './run'

// The one private relay pairing run (docs/plans/nimbus-nb006-relay-pair.md), loaded by `index.ts` for `--relay-pair` in
// place of every shell: no window, tray, Dock icon, host, device node, account or URL handler. It checks the start,
// reads its two pipes, makes one fresh in-memory key and hands the rest to `PairOnce`.

/** The offer must be in its pipe at launch. */
const OFFER_MS = 10_000

/** `--keep`: the regular device-role profile keeps the server (docs/plans/nimbus-nb007-persistent-tester1.md). */
const keep = process.argv.includes('--keep')
/** `--forget <computerId>`: drops that saved relay server from this Mac; no pairing, no pipes, nothing asked of the server. */
const forgetAt = process.argv.indexOf('--forget')
const forgetId = forgetAt >= 0 ? (process.argv[forgetAt + 1] ?? '') : null

const refusedStart = (outcome: Outcome) => finish({ outcome, forget: 'not-requested', deviceKey: null })

/** Whether `a` and `b` are apart: neither is the other or inside it. */
function apart(a: string, b: string) {
  const outside = (from: string, to: string) => {
    const path = relative(from, to)
    return path === '..' || path.startsWith(`..${sep}`) || isAbsolute(path)
  }
  return outside(a, b) && outside(b, a)
}

/** The start's own checks; the reason it can't run, or null. */
function refusal(pin: RelayPin | null, regular: boolean): Outcome | null {
  if (process.platform !== 'darwin' || !app.isPackaged) return 'refused-profile'
  if (regular) {
    // The regular profile only, and only while the regular app is not running on it.
    if (deviceProfile || !app.requestSingleInstanceLock()) return 'refused-profile'
  } else {
    if (!deviceProfile) return 'refused-profile'
    if (!apart(deviceProfile, join(app.getPath('appData'), identity.userDataFolder))) return 'refused-profile'
  }
  // The regular profile has no marker: it is whatever role it already has (a device, or a server running its node).
  if (regular ? role !== 'device' && role !== 'server' : role !== 'device') return 'refused-role'
  if (forgetId !== null) return /^[A-Za-z0-9_-]{1,64}$/.test(forgetId) ? null : 'refused-input'
  if (!pin) return 'refused-config'
  if (!isPipe(OFFER_FD) || !isPipe(CHECK_FD)) return 'refused-input'
  return null
}

async function run() {
  const pin = parsePin(buildConfig.relayPair)
  const refused = refusal(pin, keep || forgetId !== null)
  if (refused) return refusedStart(refused)
  if (forgetId !== null) {
    try {
      await removeRelayServer(forgetId)
      return finish({ outcome: 'forgotten', forget: 'not-requested', deviceKey: null })
    } catch {
      return refusedStart('failed')
    }
  }
  if (!pin) return refusedStart('refused-config')
  const raw = await readPipe(OFFER_FD, OFFER_MAX, OFFER_MS)
  const code = raw ? offerCode(raw, pin) : null
  if (!code) return refusedStart('offer-invalid')
  // One fresh key: in memory only (never written, never reused), or with `--keep` a new persistent seed saved after the proof.
  const seed = keep ? newSeed() : null
  const key = seed ? deviceKey({ seed }).key : generateKeyPairSync('ed25519').privateKey
  const publicKey = seed ? seedPublicKey({ seed }) : (key.export({ format: 'jwk' }) as { x: string }).x
  const expected = pairCheckCode(unb64url(publicKey), unb64url(pin.signKey))
  const check = readCheck(LIMITS.run).then((input) => compareCheck(input, expected))
  const device = { key, publicKey }
  const pairing = new PairOnce({
    pin,
    code,
    device,
    check,
    dial: (url, id, computerId) => dialRelay(url, id, computerId, false),
    onStage: stage,
    announce: announceAwaitingApproval,
    keep,
  })
  guard(() => {
    pairing.stop()
    finish({ ...pairing.result, outcome: 'failed' })
  })
  const result = await pairing.run()
  if (seed && result.outcome === 'verified') {
    try {
      await addRelayServer({ computerId: pin.computerId, signKey: pin.signKey, name: RELAY_SERVER_NAME, origin: pin.origin, seed })
      result.kept = true
    } catch {
      result.outcome = 'failed'
    }
  }
  finish(result)
}

guard(() => refusedStart('refused-start'))
// Nothing the OS hands this process opens anything: no link, file or reopen.
app.on('open-url', (event) => event.preventDefault())
app.on('open-file', (event) => event.preventDefault())
app.dock?.hide()
void app.whenReady().then(() => {
  if (process.platform === 'darwin') app.setActivationPolicy('prohibited')
  return run()
})
