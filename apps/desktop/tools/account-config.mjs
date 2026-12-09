// Writes resources/account-config.json for Nimbus C1: no Codync Cloud or Clerk account configured.
// Usage: node tools/account-config.mjs dev|main (the `npm run dev` / `dist:*:<env>` scripts run it).
import { writeFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

const env = process.argv[2]
if (!['dev', 'main'].includes(env)) throw new Error(`unknown environment ${env}`)
const root = join(dirname(fileURLToPath(import.meta.url)), '..')
writeFileSync(
  join(root, 'resources/account-config.json'),
  `${JSON.stringify({ environment: env, clerkPublishableKey: null, cloudURL: null }, null, 2)}\n`,
)
console.log(`account config: ${env}`)
