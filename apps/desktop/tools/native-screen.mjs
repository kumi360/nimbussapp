// Builds Nimbus Screen (Remote screen capture and input) into build/native/NimbusScreen.app for the
// Mac app to bundle, unsigned (Dax signs it with Developer ID; the cua-driver the Xcode target embeds
// keeps its own signature).
import { execFileSync } from 'node:child_process'
import { cpSync, mkdirSync, rmSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

if (process.platform !== 'darwin') process.exit(0)
const env = process.argv[2] ?? 'main'
if (!['main', 'dev'].includes(env)) throw new Error(`unknown environment ${env}`)
const dev = env === 'dev'
const name = dev ? 'NimbusDevScreen' : 'NimbusScreen'
const appName = dev ? 'Nimbus Dev' : 'Nimbus'
const bundleId = dev ? 'app.nimbus.mac.dev.screen' : 'app.nimbus.mac.screen'
const dataFolder = dev ? '.nimbus-host-dev' : '.nimbus-host'
const configuration = dev ? 'DevRelease' : 'Release'
const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const repo = join(root, '../..')
const derived = join(repo, 'build/dd')
const xcodebuild = dev ? join(repo, 'tools/xcodebuild.sh') : 'xcodebuild'
execFileSync(xcodebuild, [
  'build', '-project', join(repo, 'apps/Codync.xcodeproj'), '-scheme', dev ? 'Screen Dev' : 'Screen', '-configuration', configuration,
  '-destination', 'platform=macOS,arch=arm64', '-derivedDataPath', derived, '-quiet',
  'DEVELOPMENT_TEAM=J4BRDG56S5',
  `CODYNC_APP_NAME=${appName}`,
  `CODYNC_SCREEN_NAME=${name}`,
  `CODYNC_SCREEN_BUNDLE_ID=${bundleId}`,
  `CODYNC_DATA_FOLDER=${dataFolder}`,
  'ARCHS=arm64',
  'CODE_SIGN_IDENTITY=-', 'CODE_SIGNING_REQUIRED=NO', 'CODE_SIGNING_ALLOWED=NO',
], { stdio: 'inherit' })
const out = join(root, `build/native/${name}.app`)
mkdirSync(dirname(out), { recursive: true })
rmSync(out, { recursive: true, force: true })
cpSync(join(derived, `Build/Products/${configuration}/${name}.app`), out, { recursive: true, verbatimSymlinks: true })
console.log('screen: built')
