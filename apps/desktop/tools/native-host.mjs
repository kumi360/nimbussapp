// Builds the host the app bundles for the same environment as the app: node tools/native-host.mjs
// dev|main compiles it in as CODYNC_ENV. Built on every package so a host made for another
// environment is never shipped. macOS: build/native/codync-host (universal; Codync Dev: this Mac's
// architecture only, since it runs only on the Mac that built it and the Mac mini, both Apple
// silicon). Windows: build/native/codync-host.exe and codync-hostw.exe (runs it at sign-in), plus the computer-use
// driver the host starts from beside itself. Linux apps use the installed host, so there's
// nothing to do there.
import { copyFileSync, mkdirSync } from 'node:fs'
import { execFileSync } from 'node:child_process'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'

if (!['darwin', 'win32'].includes(process.platform)) process.exit(0)
const env = process.argv[2]
if (!['dev', 'main'].includes(env)) throw new Error(`unknown environment ${env}`)
const root = join(dirname(fileURLToPath(import.meta.url)), '..')
const host = join(root, '../../host')
const out = join(root, 'build/native')
// The pinned toolchain (rust-toolchain.toml) through rustup, even when another cargo (Homebrew's)
// comes first on PATH: only rustup's has the x86_64 target.
const tool = (name) => execFileSync('rustup', ['which', name], { cwd: host, encoding: 'utf8' }).trim()
const [cargo, rustc] = [tool('cargo'), tool('rustc')]
const run = (cmd, args) => execFileSync(cmd, args, { stdio: 'inherit', env: { ...process.env, CODYNC_ENV: env, RUSTC: rustc } })
// Codync Dev builds in the host's `dev-app` profile: seconds to rebuild instead of minutes. Windows CI
// dry runs pick it too through CODYNC_HOST_PROFILE (release-desktop.yml), since nothing they build ships.
const profile = process.env.CODYNC_HOST_PROFILE ?? (env === 'dev' ? 'dev-app' : 'release')
if (!['dev-app', 'release'].includes(profile)) throw new Error(`unknown host profile ${profile}`)
const build = (target) => run(cargo, ['build', '--locked', '--profile', profile, '--manifest-path', join(host, 'Cargo.toml'), '--target', target])
const targetRoot = process.env.CARGO_TARGET_DIR || join(host, 'target')
const built = (target, name) => join(targetRoot, target, profile, name)
mkdirSync(out, { recursive: true })
if (process.platform === 'win32') {
  const target = process.arch === 'arm64' ? 'aarch64-pc-windows-msvc' : 'x86_64-pc-windows-msvc'
  build(target)
  for (const exe of ['codync-host.exe', 'codync-hostw.exe']) copyFileSync(built(target, exe), join(out, env === 'dev' && exe === 'codync-hostw.exe' ? 'codync-dev-hostw.exe' : exe))
  // The pinned driver has no Windows ARM64 build; Windows 11 runs these x64 helpers through Prism.
  run(process.execPath, [join(root, '../../packaging/cua-driver/fetch.mjs'), 'windows-x86_64', out])
} else {
  const native = process.arch === 'arm64' ? 'aarch64-apple-darwin' : 'x86_64-apple-darwin'
  const targets = process.env.CODYNC_UNIVERSAL === '1' ? ['aarch64-apple-darwin', 'x86_64-apple-darwin'] : [native]
  for (const target of targets) build(target)
  if (targets.length === 1) copyFileSync(built(targets[0], 'codync-host'), join(out, 'codync-host'))
  else run('lipo', ['-create', '-output', join(out, 'codync-host'), ...targets.map((t) => built(t, 'codync-host'))])
}
console.log(`host: ${env}`)
