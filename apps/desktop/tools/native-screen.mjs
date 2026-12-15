import { stage } from '../../../packaging/agent-desktop/stage.mjs'
import { execFileSync } from 'node:child_process'
import { cpSync, mkdirSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

if (process.platform !== 'darwin') process.exit(0)
const env = process.argv[2] ?? 'main'
if (!['main', 'dev'].includes(env)) throw new Error(`unknown environment ${env}`)
const dev = env === 'dev'
const configuration = dev ? 'DevRelease' : 'Release'
const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const repo = join(root, '../..')
const derived = join(repo, 'build/dd')
const xcodebuild = join(repo, 'tools/xcodebuild.sh')
const out = join(root, 'build/native')
mkdirSync(out, { recursive: true })
stage(process.env.NIMBUS_AGENT_DESKTOP_DIR, out)
execFileSync(xcodebuild, [
  'build', '-project', join(repo, 'apps/Codync.xcodeproj'), '-scheme', dev ? 'Screen Dev' : 'Screen', '-configuration', configuration,
  '-destination', 'platform=macOS,arch=arm64', '-derivedDataPath', derived, '-quiet',
  'DEVELOPMENT_TEAM=J4BRDG56S5',
  'ARCHS=arm64',
  'CODE_SIGN_IDENTITY=-', 'CODE_SIGNING_REQUIRED=NO', 'CODE_SIGNING_ALLOWED=NO',
], { stdio: 'inherit' })
const products = join(derived, 'Build/Products', configuration)
cpSync(join(products, 'nimbus-screen'), join(out, 'nimbus-screen'))
// Preserve the versioned framework's relative symlinks on both clean and incremental builds.
execFileSync('/usr/bin/ditto', [join(products, 'WebRTC.framework'), join(out, 'WebRTC.framework')])
