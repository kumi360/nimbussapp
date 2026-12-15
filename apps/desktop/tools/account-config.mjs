// Writes resources/account-config.json for Nimbus C1: no Codync Cloud or Clerk account configured.
// Usage: node tools/account-config.mjs dev|main (the `npm run dev` / `dist:*:<env>` scripts run it).
// A QA build may pin the one server its `--relay-pair` run pairs with (docs/plans/nimbus-nb006-relay-pair.md): set all
// of NIMBUS_RELAY_PAIR_ORIGIN (an exact https origin), NIMBUS_RELAY_PAIR_COMPUTER_ID and NIMBUS_RELAY_PAIR_SIGN_KEY, or
// none. The app checks the pin again; nothing here prints it.
import { createHash } from 'node:crypto'
import { writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const env = process.argv[2]
if (!['dev', 'main'].includes(env)) throw new Error(`unknown environment ${env}`)
const root = join(dirname(fileURLToPath(import.meta.url)), '..')

/** `relayPair` from the three build variables: null when none is set; a partial or malformed pin fails the build. */
function relayPair() {
  const names = ['NIMBUS_RELAY_PAIR_ORIGIN', 'NIMBUS_RELAY_PAIR_COMPUTER_ID', 'NIMBUS_RELAY_PAIR_SIGN_KEY']
  const [origin, computerId, signKey] = names.map((name) => process.env[name] ?? '')
  const set = [origin, computerId, signKey].filter(Boolean).length
  if (set === 0) return null
  if (set !== 3) throw new Error(`set all of ${names.join(', ')} or none`)
  let url
  try {
    url = new URL(origin)
  } catch {
    throw new Error('NIMBUS_RELAY_PAIR_ORIGIN is not a URL')
  }
  if (url.protocol !== 'https:' || url.origin !== origin || url.username || url.password) throw new Error('NIMBUS_RELAY_PAIR_ORIGIN must be an exact https origin')
  const key = Buffer.from(signKey, 'base64url')
  if (key.length !== 32 || key.toString('base64url') !== signKey) throw new Error('NIMBUS_RELAY_PAIR_SIGN_KEY must be a 32-byte b64url key')
  if (createHash('sha256').update(key).digest().subarray(0, 16).toString('base64url') !== computerId) {
    throw new Error("NIMBUS_RELAY_PAIR_COMPUTER_ID must be the sign key's computer id")
  }
  return { origin, computerId, signKey }
}

const pin = relayPair()
writeFileSync(
  join(root, 'resources/account-config.json'),
  `${JSON.stringify({ environment: env, clerkPublishableKey: null, cloudURL: null, ...(pin ? { relayPair: pin } : {}) }, null, 2)}\n`,
)
console.log(`account config: ${env}${pin ? ' (relay pair pinned)' : ''}`)
