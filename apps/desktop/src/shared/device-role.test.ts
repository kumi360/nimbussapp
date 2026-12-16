// NB-003 Phase B: the installation role at cold start and restart (plan A1–A2, A4–A6, A8; checks 2–4).
//
// What this file proves, and what it does not:
// - It executes the real `src/main` sources `index.ts`, `environment.ts`, `device/unprovisioned.ts`, `server-app.ts`,
//   `host-controller.ts`, `updates.ts`, `account.ts`, `login-item.ts`, `analytics.ts`, `quit-lifecycle.ts`,
//   `device/runtime.ts`, `device/node-child.ts` and `screen.ts` (through `loadMainModule`) on a real temporary
//   directory tree, with fail-closed fakes for Electron, `process`, `child_process`, timers and the network. Modes and
//   symlinks are the real ones; another user's ownership is simulated (a real `chown` needs root).
// - The shell a device and a server share (`server-app.ts`) is started for real, up to its first chat window. The
//   window, tray, SSH, speech and cloud registration modules it calls are recorded by name, not executed.
// - It is unit and fake-process proof. It does not launch Nimbus, `codync-host`, launchd or a signed bundle: the
//   release path (plan checks 1, 4 and 5 on a disposable Mac) is separate proof.
// - `host/src/service/role.rs` is not executed here. The marker table at the end is the contract (plan A1) the app is
//   run against; one test pins the limits the host's source states, and the host's own tests must run the same table.
import assert from 'node:assert/strict'
import * as nodeCrypto from 'node:crypto'
import { createHash } from 'node:crypto'
import { EventEmitter } from 'node:events'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { after, describe, test } from 'node:test'
import { fileURLToPath } from 'node:url'
import * as devSandbox from './dev-sandbox.ts'
import * as relayPairInput from '../main/relay-pair/input.ts'
import * as sharedEnvironment from './environment.ts'
import { deferred, loadMainModule, settle } from './test-support/main-module.ts'

type Build = 'main' | 'dev'
type Role = 'server' | 'device' | 'unprovisioned' | 'invalid'

interface EnvironmentModule {
  role: Role
  deviceOnly: boolean
  deviceProfile: string | undefined
  profileDir: string
  deviceDir: string
  roleMarker: string
  identity: ReturnType<typeof sharedEnvironment.environmentProfile>
  buildConfig: Record<string, unknown>
}

const realUid = process.getuid?.() ?? -1
const tmpRoot = fs.realpathSync(os.tmpdir())
const mainDir = fileURLToPath(new URL('../main/', import.meta.url))
const hostRoleSource = fileURLToPath(new URL('../../../../host/src/service/role.rs', import.meta.url))
const fixtures: string[] = []
/** When the full install last looked for an update: its own preference, kept in the parent profile. */
const LAST_CHECK = 1_700_000_000_000

/** Directories a test locked are unlocked again before the fixture is deleted. */
function unlock(dir: string) {
  const stat = fs.lstatSync(dir)
  if (!stat.isDirectory()) return
  fs.chmodSync(dir, 0o700)
  for (const name of fs.readdirSync(dir)) unlock(path.join(dir, name))
}
after(() => {
  for (const dir of fixtures) {
    unlock(dir)
    fs.rmSync(dir, { recursive: true, force: true })
  }
})

interface MarkOptions {
  dirMode?: number
  fileMode?: number
  /** The profile whose `device/role` is written; the installed one by default. */
  profile?: string
}

/** One disposable Mac: a home folder with the installed profile, host data, LaunchAgents and the app's resources. */
class Mac {
  readonly root = fs.mkdtempSync(path.join(tmpRoot, 'nimbus-role-'))
  readonly home = path.join(this.root, 'home')
  readonly appData = path.join(this.home, 'Library', 'Application Support')
  readonly launchAgents = path.join(this.home, 'Library', 'LaunchAgents')
  /** `process.resourcesPath` of the packaged app. */
  readonly resources = path.join(this.root, 'Nimbus.app', 'Contents', 'Resources')
  /** `__dirname` of the unpackaged main bundle (`out/main`), whose build config is `../../resources`. */
  readonly outMain = path.join(this.root, 'checkout', 'apps', 'desktop', 'out', 'main')
  /** `os.tmpdir()`: this user's own temporary folder, outside the home folder and every profile. */
  readonly tmp = path.join(this.root, 'tmp')
  readonly identity: ReturnType<typeof sharedEnvironment.environmentProfile>
  readonly build: Build

  constructor(build: Build = 'main') {
    this.build = build
    fixtures.push(this.root)
    this.identity = sharedEnvironment.environmentProfile(build)
    const config = JSON.stringify({ environment: build, clerkPublishableKey: null, cloudURL: null })
    for (const dir of [this.appData, this.launchAgents, this.resources, this.outMain, path.join(this.outMain, '../../resources')]) fs.mkdirSync(dir, { recursive: true })
    fs.mkdirSync(this.tmp, { mode: 0o700 })
    fs.writeFileSync(path.join(this.resources, 'account-config.json'), config)
    fs.writeFileSync(path.join(this.outMain, '../../resources/account-config.json'), config)
  }

  get profile() { return path.join(this.appData, this.identity.userDataFolder) }
  get deviceDir() { return path.join(this.profile, 'device') }
  get marker() { return path.join(this.deviceDir, 'role') }
  get hostData() { return path.join(this.home, this.identity.dataFolder) }
  plist(label = this.identity.hostLabel) { return path.join(this.launchAgents, `${label}.plist`) }

  /** The explicitly provisioned legacy host service (the Mini). */
  provisionService(label = this.identity.hostLabel) {
    fs.writeFileSync(this.plist(label), '<?xml version="1.0"?><plist version="1.0"><dict/></plist>\n')
    return this
  }

  /** What an earlier full install left behind: the host database and keys, and the parent profile's own files. */
  legacyServerData() {
    fs.mkdirSync(this.hostData, { recursive: true, mode: 0o700 })
    fs.writeFileSync(path.join(this.hostData, 'codync.db'), 'SQLite format 3\0legacy bots and pairings')
    fs.writeFileSync(path.join(this.hostData, 'host.key'), 'legacy host key')
    fs.mkdirSync(this.profile, { recursive: true, mode: 0o700 })
    fs.writeFileSync(path.join(this.profile, 'config.json'), '{"hostRestartAfterAppUpdate":true}')
    fs.writeFileSync(path.join(this.profile, 'host-prefs.json'), JSON.stringify({ updatesLastCheck: LAST_CHECK }))
    fs.writeFileSync(path.join(this.profile, 'account-session'), 'sealed account session')
    fs.writeFileSync(path.join(this.profile, 'ssh-profiles.json'), '[]')
    fs.writeFileSync(path.join(this.profile, 'Cookies'), 'chromium session')
    return this
  }

  /** The host binary every packaged Nimbus.app carries, whatever its role. */
  bundleHost() {
    fs.writeFileSync(path.join(this.resources, 'codync-host'), 'bundled host')
    return this
  }

  /** Writes `<profile>/device/role` exactly as given (the installer's job in production). */
  mark(content: string | Buffer, { dirMode = 0o700, fileMode = 0o600, profile = this.profile }: MarkOptions = {}) {
    const dir = path.join(profile, 'device')
    fs.mkdirSync(dir, { recursive: true })
    fs.writeFileSync(path.join(dir, 'role'), content)
    fs.chmodSync(path.join(dir, 'role'), fileMode)
    assert.equal(fs.lstatSync(path.join(dir, 'role')).mode & 0o7777, fileMode, 'the fixture marker has the mode it was asked for')
    fs.chmodSync(dir, dirMode)
    assert.equal(fs.lstatSync(dir).mode & 0o7777, dirMode, 'the fixture folder has the mode it was asked for')
    return this
  }
}

interface Launch {
  packaged?: boolean
  platform?: string
  argv?: string[]
  env?: Record<string, string>
  uid?: number
  /** Paths whose owner the app sees as another user (a real `chown` needs root). */
  foreign?: string[]
}

/** The same file-system entry, reported as another user's. */
function disown(stat: fs.Stats): fs.Stats {
  return new Proxy(stat, {
    get(target, key) {
      if (key === 'uid') return realUid + 1
      const value = Reflect.get(target, key) as unknown
      return typeof value === 'function' ? (value as (...a: unknown[]) => unknown).bind(target) : value
    },
  })
}

interface Run {
  /** Everything observable, in order: module loads, file-system calls and Electron calls. */
  events: string[]
  /** Anything reached that this stage must not reach; each one also threw at the caller. */
  violations: string[]
  fs: { op: string; path: string; write: boolean }[]
  envReads: string[]
  /** What `index.ts` loaded, in order. */
  requires: string[]
  /** Every module a stage was given, as `<stage> ← <module>`, in order. */
  loaded: string[]
  app: { name?: string; paths: Record<string, string>; logs?: string; switches: string[][]; exits: number[]; dialogs: Record<string, unknown>[] }
  environment?: EnvironmentModule
  error?: Error
  ready?: ReturnType<typeof deferred>
  /** What the start asked the process to do when it exits (the only process event it may wait for). */
  atExit: (() => void)[]
  /** What `environment.ts` wrote to the console. */
  warnings: string[]
}

const newRun = (): Run => ({ events: [], violations: [], fs: [], envReads: [], requires: [], loaded: [], app: { paths: {}, switches: [], exits: [], dialogs: [] }, atExit: [], warnings: [] })

/** A call a stage must not make (a network call, a timer, a path it has no business with): recorded, then thrown. */
const refuse = (run: Run, what: string) => (...args: unknown[]): never => {
  run.violations.push(`${what} ${args.map((arg) => String(arg).slice(0, 80)).join(' ')}`.trim())
  throw new Error(`Not allowed here: ${what}`)
}

/** An object whose every other property is a recorded violation that throws. */
function strict<T extends object>(label: string, allowed: T, run: Run): T {
  return new Proxy(allowed, {
    get(target, key) {
      if (typeof key === 'symbol' || key === '__esModule' || key === 'then' || key in target) return Reflect.get(target, key) as unknown
      run.violations.push(`${label}.${key}`)
      throw new Error(`Not allowed here: ${label}.${key}`)
    },
  })
}

/** Modules a stage may load; anything else is a recorded violation and `loadMainModule` refuses it. */
function only(stage: string, modules: Record<string, unknown>, run: Run) {
  return new Proxy(modules, {
    has(target, name) {
      if (name in target) return run.loaded.push(`${stage} ← ${String(name)}`) > 0
      run.violations.push(`${stage} loads ${String(name)}`)
      return false
    },
  })
}

const READS = new Set(['existsSync', 'lstatSync', 'statSync', 'readFileSync', 'realpathSync', 'readdirSync', 'accessSync', 'readlinkSync', 'fstatSync', 'readSync', 'closeSync'])
const WRITE_FLAGS = fs.constants.O_WRONLY | fs.constants.O_RDWR | fs.constants.O_CREAT | fs.constants.O_TRUNC | fs.constants.O_APPEND

/** The real `node:fs`, confined to the fixture and recorded. A call on a descriptor is recorded under the path it was
 *  opened with; an `openSync` counts as a write unless its flags are numeric and read-only. */
function recordedFs(mac: Mac, run: Run, foreign: string[] = []) {
  const open = new Map<number, string>()
  return new Proxy(fs, {
    get(target, key) {
      const value = Reflect.get(target, key) as unknown
      if (typeof key !== 'string' || typeof value !== 'function') {
        if (key === 'promises') {
          run.violations.push('fs.promises')
          throw new Error('Not allowed here: fs.promises')
        }
        return value
      }
      return (...args: unknown[]) => {
        const target_ = typeof args[0] === 'number' ? (open.get(args[0]) ?? `fd ${args[0]}`) : String(args[0])
        const relative = path.relative(mac.root, target_)
        const inside = path.isAbsolute(target_) && !relative.startsWith('..')
        const write = key === 'openSync' ? typeof args[1] !== 'number' || (args[1] & WRITE_FLAGS) !== 0 : !READS.has(key)
        run.fs.push({ op: key, path: target_, write })
        run.events.push(`fs.${key} ${inside ? relative : target_}`)
        if (!inside) {
          run.violations.push(`fs.${key} outside the fixture: ${target_}`)
          throw new Error(`fs.${key} outside the fixture: ${target_}`)
        }
        const result = (value as (...a: unknown[]) => unknown).apply(target, args)
        if (key === 'openSync') open.set(result as number, target_)
        if (key === 'closeSync') open.delete(args[0] as number)
        if (foreign.includes(target_) && ['lstatSync', 'statSync', 'fstatSync'].includes(key)) return disown(result as fs.Stats)
        return result
      }
    },
  })
}

function fakeProcess(mac: Mac, launch: Launch, run: Run) {
  const env = new Proxy({ ...launch.env }, {
    get(target, key) {
      if (typeof key === 'string') run.envReads.push(key)
      return Reflect.get(target, key) as unknown
    },
  })
  return strict('process', {
    platform: launch.platform ?? 'darwin',
    argv: [path.join(mac.root, 'Nimbus.app', 'Contents', 'MacOS', 'Nimbus'), ...(launch.argv ?? [])],
    env,
    resourcesPath: mac.resources,
    getuid: () => launch.uid ?? realUid,
    // Only its own exit: any other process event (signals, uncaught errors, messages) is a violation.
    once: (event: string, listener: () => void) => {
      run.events.push(`process.once ${event}`)
      if (event !== 'exit') {
        run.violations.push(`process.once(${event})`)
        throw new Error(`Not allowed here: process.once(${event})`)
      }
      run.atExit.push(listener)
    },
  }, run)
}

/** Runs the real `environment.ts`: only the file system, paths, the two shared modules and Electron's path setup. */
function loadEnvironment(mac: Mac, launch: Launch, run: Run): EnvironmentModule {
  const app = strict('electron.app', {
    isPackaged: launch.packaged ?? true,
    getPath: (name: string) => {
      if (name === 'appData') return mac.appData
      if (name === 'home') return mac.home
      run.violations.push(`electron.app.getPath(${name})`)
      throw new Error(`Not allowed here: electron.app.getPath(${name})`)
    },
    setName: (name: string) => { run.app.name = name; run.events.push(`app.setName ${name}`) },
    setPath: (name: string, value: string) => { run.app.paths[name] = value; run.events.push(`app.setPath ${name}`) },
    setAppLogsPath: (value: string) => { run.app.logs = value; run.events.push('app.setAppLogsPath') },
    commandLine: strict('electron.app.commandLine', { appendSwitch: (...args: string[]) => { run.app.switches.push(args) } }, run),
  }, run)
  return loadMainModule<EnvironmentModule>('environment', only('environment.ts', {
    'node:fs': recordedFs(mac, run, launch.foreign),
    // Only the temporary folder: the host name, the user and every other `node:os` read is a violation.
    'node:os': strict('node:os', { tmpdir: () => { run.events.push('os.tmpdir'); return mac.tmp } }, run),
    'node:path': path,
    electron: strict('electron', { app }, run),
    '../shared/dev-sandbox': devSandbox,
    '../shared/environment': sharedEnvironment,
  }, run), { process: fakeProcess(mac, launch, run), __dirname: mac.outMain, Buffer, console: strict('console', { warn: (...args: unknown[]) => { run.warnings.push(args.join(' ')) } }, run) })
}

/** Runs the real `device/unprovisioned.ts`: it may wait for the app, show a dialog and leave. */
function loadUnprovisioned(mac: Mac, launch: Launch, run: Run, environment: EnvironmentModule) {
  run.ready = deferred()
  const leave = (how: string) => (code = 0) => { run.app.exits.push(code); run.events.push(`app.${how} ${code}`) }
  const show = (...args: unknown[]) => {
    run.app.dialogs.push(args.at(-1) as Record<string, unknown>)
    run.events.push('dialog')
    return 0
  }
  const electron = strict('electron', {
    app: strict('electron.app', {
      whenReady: () => { run.events.push('app.whenReady'); return run.ready!.promise },
      exit: leave('exit'),
      quit: leave('quit'),
    }, run),
    dialog: strict('electron.dialog', {
      showMessageBoxSync: show,
      showMessageBox: async (...args: unknown[]) => ({ response: show(...args), checkboxChecked: false }),
      showErrorBox: (title: string, content: string) => show({ message: title, detail: content }),
    }, run),
  }, run)
  return loadMainModule('device/unprovisioned', only('device/unprovisioned.ts', { electron, '../environment': environment }, run), { process: fakeProcess(mac, launch, run) })
}

const ROLE_MODULES = ['./server-app', './device/unprovisioned']

/**
 * A cold start: the real `index.ts`, which loads the real `environment.ts` and then exactly one role module.
 * `server-app` (the shell a server and a device share) is recorded here and started for real by `startShell` below.
 */
async function coldStart(mac: Mac, launch: Launch = {}): Promise<Run> {
  const run = newRun()
  const modules = new Proxy({}, {
    has: () => true,
    get(_, name) {
      if (typeof name !== 'string') return undefined
      run.requires.push(name)
      run.events.push(`load ${name}`)
      if (name === './environment') return (run.environment ??= loadEnvironment(mac, launch, run))
      if (name === './device/unprovisioned') return loadUnprovisioned(mac, launch, run, run.environment!)
      if (ROLE_MODULES.includes(name)) return {}
      run.violations.push(`index.ts loads ${name}`)
      throw new Error(`Not allowed here: index.ts loads ${name}`)
    },
  })
  try {
    loadMainModule('index', modules, { process: fakeProcess(mac, launch, run) })
    await settle()
    await settle()
    run.ready?.resolve(undefined)
    await settle()
    await settle()
  } catch (error) {
    run.error = error as Error
  }
  return run
}

/** Type, mode, owner, identity and content of everything under a folder. */
function tree(dir: string, out = new Map<string, string>(), base = dir) {
  for (const name of fs.readdirSync(dir).sort()) {
    const file = path.join(dir, name)
    const stat = fs.lstatSync(file)
    const kind = stat.isDirectory() ? 'dir' : stat.isSymbolicLink() ? `link→${fs.readlinkSync(file)}` : 'file'
    // A fixture its owner cannot read (mode 000) is still told apart by its type, mode, owner, time and identity.
    const open = (stat.mode & 0o400) !== 0
    const body = stat.isFile() && open ? createHash('sha256').update(fs.readFileSync(file)).digest('hex').slice(0, 12) : ''
    const times = stat.isFile() ? ` mtime ${stat.mtimeMs} ino ${stat.ino}` : ''
    out.set(path.relative(base, file), `${kind} ${(stat.mode & 0o7777).toString(8)} uid ${stat.uid} ${body}${times}`)
    if (stat.isDirectory() && open) tree(file, out, base)
  }
  return out
}

function changes(before: Map<string, string>, after: Map<string, string>) {
  const out: string[] = []
  for (const [file, was] of before) if (after.get(file) !== was) out.push(after.has(file) ? `changed ${file}: ${was} → ${after.get(file)}` : `removed ${file}`)
  for (const [file, is] of after) if (!before.has(file)) out.push(`added ${file}: ${is}`)
  return out
}

const writes = (run: Run) => run.fs.filter((call) => call.write).map((call) => `${call.op} ${call.path}`)
/** Writes anywhere but under one folder (the temporary folder an unset start may use). */
const writesOutside = (run: Run, folder: string) => writes(run).filter((write) => !write.split(' ').slice(1).join(' ').startsWith(folder + path.sep))
const touched = (run: Run, under: string) => run.fs.filter((call) => call.path === under || call.path.startsWith(under + path.sep)).map((call) => `${call.op} ${call.path}`)

/** The one module `index.ts` loads per role. A device gets the shell a server uses too, kept off the host at run time by
 *  `deviceOnly` (what that shell then starts is the `startShell` suite's proof). */
const ENTRY: Record<Role, string> = { server: './server-app', device: './server-app', unprovisioned: './device/unprovisioned', invalid: './device/unprovisioned' }

function assertStarted(run: Run, role: Role) {
  assert.equal(run.error, undefined, `cold start threw: ${run.error?.message}`)
  assert.deepEqual(run.violations, [], 'nothing outside the role path is reached')
  assert.equal(run.environment?.role, role)
  assert.equal(run.environment?.deviceOnly, role === 'device')
  assert.deepEqual(run.requires, ['./environment', ENTRY[role]], 'index.ts loads the role, then only that role\'s module')
}

describe('explicit device role on a Mac that was a full install before', () => {
  test('the marker alone makes it a device; the legacy database, profile and host data are never opened', async () => {
    const mac = new Mac().legacyServerData().mark('device\n')
    const before = tree(mac.home)
    const run = await coldStart(mac)
    assertStarted(run, 'device')
    assert.equal(run.environment?.roleMarker, mac.marker)
    assert.equal(run.environment?.deviceDir, mac.deviceDir)
    assert.equal(run.environment?.profileDir, mac.profile)
    assert.deepEqual(touched(run, mac.hostData), [], 'the host data folder (codync.db, keys) is not touched')
    const outsideDevice = touched(run, mac.profile).filter((call) => !call.endsWith(mac.deviceDir) && !call.includes(mac.deviceDir + path.sep))
    assert.deepEqual(outsideDevice, [], 'nothing in the parent profile (prefs, account, Chromium session) is touched')
    assert.equal(run.app.paths.userData, mac.deviceDir, 'Chromium data stays in the device folder')
    assert.equal(run.app.paths.sessionData, mac.deviceDir)
    assert.equal(run.app.paths.crashDumps, path.join(mac.deviceDir, 'Crashpad'))
    assert.deepEqual(changes(before, tree(mac.home)), [], 'the start writes nothing')
    // A leftover legacy service plist does not turn an explicit device back into a server.
    assertStarted(await coldStart(mac.provisionService()), 'device')
  })
})

describe('the role is never inferred', () => {
  test('a legacy database and profile without a marker or service are not a server', async () => {
    const mac = new Mac().legacyServerData()
    const before = tree(mac.home)
    const run = await coldStart(mac)
    assertStarted(run, 'unprovisioned')
    assert.deepEqual(touched(run, mac.hostData), [], 'the database is not consulted')
    assert.deepEqual(changes(before, tree(mac.home)), [], 'nothing is written in the home folder: no marker, no device folder')
  })

  test('removing the database keeps the role', async () => {
    for (const role of ['device', 'server'] as const) {
      const mac = new Mac().legacyServerData().mark(`${role}\n`)
      assertStarted(await coldStart(mac), role)
      fs.rmSync(mac.hostData, { recursive: true })
      assertStarted(await coldStart(mac), role)
    }
  })

  test('a bare fresh Mac starts nothing', async () => {
    const mac = new Mac()
    const run = await coldStart(mac)
    assertStarted(run, 'unprovisioned')
    assert.equal(fs.existsSync(mac.marker), false, 'no marker is written')
    assert.equal(fs.existsSync(mac.profile), false, 'no profile or device folder is made: it would outrank a host service provisioned later')
    assert.deepEqual(writesOutside(run, mac.tmp), [], 'its only writes are its scratch folder in the temporary folder')
    assert.equal(fs.existsSync(mac.hostData), false, 'no host data folder is created')
    assert.deepEqual(fs.readdirSync(mac.launchAgents), [], 'no service is installed')
  })

  test('argv never picks or writes the role', async () => {
    for (const argv of [['--server'], ['--role=server'], ['--device-only'], ['--device'], ['--role=device'], ['--device-only', '--server']]) {
      const bare = new Mac().legacyServerData()
      const bareBefore = tree(bare.home)
      const run = await coldStart(bare, { argv })
      assertStarted(run, 'unprovisioned')
      assert.deepEqual(writesOutside(run, bare.tmp), [], `${argv.join(' ')} writes only its scratch folder`)
      assert.deepEqual(changes(bareBefore, tree(bare.home)), [], `${argv.join(' ')} writes no marker and no device folder`)

      const device = new Mac().mark('device\n')
      const before = tree(device.home)
      assertStarted(await coldStart(device, { argv }), 'device')
      assert.deepEqual(changes(before, tree(device.home)), [])

      const server = new Mac().mark('server\n')
      const serverBefore = tree(server.home)
      assertStarted(await coldStart(server, { argv }), 'server')
      assert.deepEqual(changes(serverBefore, tree(server.home)), [])
    }
  })

  test('the machine name and the environment never pick the role', async () => {
    const env = { HOSTNAME: 'Mac-mini.local', COMPUTERNAME: 'Mac mini', USER: 'server', NIMBUS_ROLE: 'server', CODYNC_ROLE: 'server', CODYNC_HOME: '/nonexistent/server-home', CODYNC_DEVICE_ONLY: '0' }
    const bare = await coldStart(new Mac().legacyServerData(), { env })
    assertStarted(bare, 'unprovisioned')
    const device = await coldStart(new Mac().mark('device\n'), { env })
    assertStarted(device, 'device')
    // Of `node:os`, environment.ts may only ask for the temporary folder: hostname or userInfo would be a violation.
    assert.deepEqual([...bare.violations, ...device.violations], [])
    assert.deepEqual([...bare.envReads, ...device.envReads], [], 'a packaged production start reads no environment variable')
  })
})

describe('the role is settled before anything else', () => {
  test('environment.ts is the first thing index.ts loads and it only reads the role and sets paths', async () => {
    const named = new Set<string>()
    for (const [mac, role] of [
      [new Mac().legacyServerData().mark('device\n'), 'device'],
      [new Mac().legacyServerData().provisionService(), 'server'],
      [new Mac().legacyServerData(), 'unprovisioned'],
      [new Mac().legacyServerData().mark('garbage\n'), 'invalid'],
    ] as const) {
      const run = await coldStart(mac)
      assertStarted(run, role)
      assert.equal(run.events[0], 'load ./environment')
      const entry = run.events.indexOf(`load ${ENTRY[role]}`)
      const lastPath = run.events.lastIndexOf('app.setAppLogsPath')
      assert.ok(entry > lastPath && lastPath > 0, 'the role module loads after the role and Chromium paths are final')
      // No lock, readiness, window, dialog, login item, credential or session API during role resolution: each
      // would be a recorded `electron.*` violation (asserted empty by assertStarted).
      const allowed = new Set(['account-config.json', path.basename(mac.deviceDir), 'role', `${mac.identity.hostLabel}.plist`])
      // An unset or invalid start also makes its own scratch folder in the temporary folder (never in a profile);
      // a server and a device ask for no temporary folder at all.
      const unset = role === 'unprovisioned' || role === 'invalid'
      const strange = run.fs.filter((call) => !allowed.has(path.basename(call.path)) && !(unset && call.path.startsWith(mac.tmp + path.sep)))
      assert.equal(run.events.includes('os.tmpdir'), unset, 'only an unset start asks for the temporary folder')
      assert.deepEqual(strange, [], 'only the build config, the marker, its folder and the legacy service plist are looked at')
      for (const name of run.requires) named.add(name)
    }
    assert.deepEqual([...named].sort(), ['./device/unprovisioned', './environment', './server-app'], 'across every role, index.ts loads the role and two role modules; nothing else')
    assert.deepEqual([...named].filter((name) => !fs.existsSync(path.join(mainDir, `${name}.ts`))), [], 'each of them is in the checkout')
  })

  test('an unset or unreadable start is given only Electron, the file system and the role', async () => {
    for (const mac of [new Mac().legacyServerData(), new Mac().legacyServerData().mark('garbage\n')]) {
      const run = await coldStart(mac)
      // `node:os` is environment.ts asking for the temporary folder; every other `node:os` read is a violation.
      assert.deepEqual([...new Set(run.loaded)].sort(), [
        'device/unprovisioned.ts ← ../environment', 'device/unprovisioned.ts ← electron',
        'environment.ts ← ../shared/dev-sandbox', 'environment.ts ← ../shared/environment', 'environment.ts ← electron',
        'environment.ts ← node:fs', 'environment.ts ← node:os', 'environment.ts ← node:path',
      ], 'no process, network, credential, host, account or update module')
      assert.deepEqual(run.violations, [])
    }
  })
})

describe('an unset or unreadable installation opens and starts nothing', () => {
  test('a bare Mac says so once, on one line, then leaves', async () => {
    const run = await coldStart(new Mac())
    assertStarted(run, 'unprovisioned')
    assert.equal(run.app.dialogs.length, 1)
    assert.equal(run.app.dialogs[0].message, "This Mac hasn't been set up. Ask the owner to install it.")
    assert.equal(run.app.dialogs[0].detail, undefined)
    assert.deepEqual(run.app.exits, [0])
    assert.ok(run.events.indexOf('app.whenReady') < run.events.indexOf('dialog') && run.events.indexOf('dialog') < run.events.findIndex((event) => /^app\.(exit|quit)/.test(event)))
  })

  test('no dialog and no exit happen before the app is ready', async () => {
    const mac = new Mac()
    const run = newRun()
    run.environment = loadEnvironment(mac, {}, run)
    loadUnprovisioned(mac, {}, run, run.environment)
    await settle()
    assert.deepEqual([run.app.dialogs.length, run.app.exits.length], [0, 0])
    run.ready?.resolve(undefined)
    await settle()
    assert.deepEqual([run.app.dialogs.length, run.app.exits.length], [1, 1])
    assert.deepEqual(run.violations, [])
  })

  // Every marker shape that fails closed (bad content, modes, links, owners), beside the legacy service and database,
  // is one table: the marker contract suite at the end of this file.

  test('an unset or untrusted start keeps Chromium in one owner-only folder outside every profile, the same one each time', async () => {
    for (const [mac, role] of [
      [new Mac().legacyServerData().provisionService().mark('server\n', { dirMode: 0o755 }), 'invalid'],
      [new Mac().legacyServerData(), 'unprovisioned'],
    ] as const) {
      const before = tree(mac.home)
      const first = await coldStart(mac)
      assertStarted(first, role)
      const scratch = first.app.paths.userData
      assert.ok(scratch.startsWith(mac.tmp + path.sep), `Chromium data is in the temporary folder: ${scratch}`)
      assert.equal(fs.lstatSync(scratch).mode & 0o7777, 0o700)
      assert.deepEqual([first.app.paths.sessionData, first.app.paths.crashDumps, first.app.logs], [scratch, path.join(scratch, 'Crashpad'), path.join(scratch, 'logs')])
      const second = await coldStart(mac)
      assertStarted(second, role)
      assert.equal(second.app.paths.userData, scratch, 'a restart reuses it: no folder is left behind per start')
      assert.deepEqual(fs.readdirSync(mac.tmp), [path.basename(scratch)])
      assert.deepEqual([first.atExit.length, second.atExit.length, first.warnings, second.warnings], [0, 0, [], []], 'its own folder is kept: nothing is removed at exit and nothing is warned about')
      assert.deepEqual(changes(before, tree(mac.home)), [], 'the profile (and a refused folder in it) is left as it was')
    }
  })

  test('when that scratch folder is not its own, the start makes a fresh private one and never writes into the other', { skip: realUid === 0 && 'root ignores modes' }, async (t) => {
    const untrusted = /^setup folder: not owner-only, /
    // `mkdirSync` itself fails on these two: the production `catch` reaches the same fresh folder.
    const unusable = /^setup folder: unusable \(E[A-Z]+\), /
    const planted: [string, (fallback: string, mac: Mac) => void, boolean, RegExp][] = [
      ['a folder anyone can write', (fallback) => { fs.mkdirSync(fallback); fs.chmodSync(fallback, 0o777) }, false, untrusted],
      ['a link into the server profile', (fallback, mac) => fs.symlinkSync(mac.profile, fallback), false, untrusted],
      ['a file', (fallback) => fs.writeFileSync(fallback, 'not a folder'), false, unusable],
      ['a link to nothing', (fallback, mac) => fs.symlinkSync(path.join(mac.root, 'gone'), fallback), false, unusable],
      ['another user\'s private folder', (fallback) => fs.mkdirSync(fallback, { mode: 0o700 }), true, untrusted],
    ]
    for (const [what, plant, foreign, why] of planted) {
      const mac = new Mac().legacyServerData().provisionService().mark('server\n', { dirMode: 0o755 })
      // Someone else got to the fixed name first.
      const fallback = path.join(mac.tmp, `${mac.identity.userDataFolder} setup`)
      plant(fallback, mac)
      const before = tree(mac.root)
      const run = await coldStart(mac, { foreign: foreign ? [fallback] : [] })
      assertStarted(run, 'invalid')
      const scratch = run.app.paths.userData
      assert.ok(scratch.startsWith(`${fallback}-`) && path.dirname(scratch) === mac.tmp, `${what}: a new folder beside it (${scratch})`)
      const stat = fs.lstatSync(scratch)
      assert.ok(stat.isDirectory() && stat.uid === realUid && (stat.mode & 0o7777) === 0o700, `${what}: the new folder is this user's alone`)
      assert.deepEqual(changes(before, tree(mac.root)), [`added ${path.relative(mac.root, scratch)}: dir 700 uid ${realUid} `], `${what}: nothing else changes, in the planted folder or the profile`)
      assert.equal(run.warnings.length, 1, `${what}: said once why (${run.warnings.join(' | ')})`)
      assert.match(run.warnings[0], why, what)
      assert.ok(!run.warnings[0].includes(mac.root), 'the warning names no path')
      const again = await coldStart(mac, { foreign: foreign ? [fallback] : [] })
      assertStarted(again, 'invalid')
      const other = again.app.paths.userData
      assert.ok(other !== scratch && other.startsWith(`${fallback}-`), 'a second start never reuses or guesses the first one\'s folder')
      // What each start asked for at exit: its own fresh folder is removed, with whatever Chromium left in it.
      assert.deepEqual([run.atExit.length, again.atExit.length], [1, 1], `${what}: one exit step per start`)
      fs.mkdirSync(path.join(scratch, 'Crashpad'))
      fs.writeFileSync(path.join(scratch, 'Preferences'), '{}')
      const cleanup = run.fs.length
      run.atExit[0]()
      assert.deepEqual(run.fs.slice(cleanup).map((call) => `${call.op} ${call.path}`), [`rmSync ${scratch}`], `${what}: exit removes exactly its own folder`)
      assert.deepEqual(changes(before, tree(mac.root)), [`added ${path.relative(mac.root, other)}: dir 700 uid ${realUid} `], `${what}: only the other start's folder is left`)
      again.atExit[0]()
      assert.deepEqual(changes(before, tree(mac.root)), [], `${what}: after both exits the planted folder and the profile are as they were`)
      assert.deepEqual([run.violations, again.violations], [[], []])
    }
    t.diagnostic('unit proof runs the exit step by hand; that Electron fires it on app.exit()/quit and on a crash is release-path proof')
  })

  // P3: the Mini's data with its service plist missing, started (unset), then the legitimate plist is restored.
  for (const [scratch, exitSteps] of [['its own scratch folder', 0], ['a scratch name someone else took', 1]] as const) {
    test(`an unset start (${scratch}) makes no device folder, so the Mini is a server again once its service is restored`, async () => {
      const mac = new Mac().legacyServerData().bundleHost()
      const fixed = path.join(mac.tmp, `${mac.identity.userDataFolder} setup`)
      if (exitSteps) fs.symlinkSync(path.join(mac.root, 'gone'), fixed)
      const before = tree(mac.home)
      const unset = await coldStart(mac)
      assertStarted(unset, 'unprovisioned')
      assert.deepEqual([unset.app.dialogs.length, unset.app.exits], [1, [0]], 'it says so once and leaves')
      assert.deepEqual(writesOutside(unset, mac.tmp), [], 'nothing is written outside the temporary folder')
      assert.deepEqual(touched(unset, mac.hostData), [], 'the host data (database, keys, credentials) is not looked at')
      assert.equal(unset.atExit.length, exitSteps)
      for (const step of unset.atExit) step()
      assert.deepEqual(fs.readdirSync(mac.tmp), [path.basename(fixed)], 'after it exits, only the fixed scratch name is left')
      assert.ok(!fs.existsSync(path.join(mac.root, 'gone')), 'a link planted there is never followed')
      assert.deepEqual(changes(before, tree(mac.home)), [], 'the unset start changes nothing in the home folder')
      mac.provisionService()
      const provisioned = tree(mac.home)
      for (const start of ['cold start', 'restart']) {
        const run = await coldStart(mac)
        assertStarted(run, 'server')
        assert.equal(run.app.paths.userData, mac.profile, `${start}: the server keeps its profile`)
        assert.deepEqual([writes(run), run.atExit.length, run.warnings], [[], 0, []], `${start}: role resolution writes nothing`)
        assert.ok(!fs.existsSync(mac.deviceDir), `${start}: no device folder was manufactured`)
        assert.deepEqual(changes(provisioned, tree(mac.home)), [], `${start}: the home folder is as provisioned`)
      }
    })
  }
})

describe('the provisioned Mini stays a server, unchanged', () => {
  test('the legacy service alone keeps the full app in its own profile and nothing is written', async () => {
    const mac = new Mac().legacyServerData().provisionService()
    const before = tree(mac.home)
    const run = await coldStart(mac)
    assertStarted(run, 'server')
    assert.deepEqual(writes(run), [], 'read-only: no marker, no folder')
    assert.deepEqual(changes(before, tree(mac.home)), [])
    assert.equal(fs.existsSync(mac.deviceDir), false, 'no device folder appears on the Mini')
    // The same paths as before NB-003 (base 3106c732e: userData = <appData>/<userDataFolder>, logs in ~/Library/Logs).
    assert.equal(run.app.paths.userData, path.join(mac.appData, 'Nimbus Desktop'))
    assert.equal(run.app.paths.sessionData, path.join(mac.appData, 'Nimbus Desktop'))
    assert.equal(run.app.paths.crashDumps, path.join(mac.appData, 'Nimbus Desktop', 'Crashpad'))
    assert.equal(run.app.logs, path.join(mac.home, 'Library', 'Logs', 'Nimbus Desktop'))
    assert.equal(run.app.name, 'Nimbus')
    assert.deepEqual(run.app.switches, [], 'the real Keychain stays in use')
    assert.deepEqual(touched(run, mac.hostData), [], 'the role is not read from the database')
  })

  test('an explicit server marker gives the same server', async () => {
    const mac = new Mac().legacyServerData().provisionService().mark('server\n')
    const before = tree(mac.home)
    const run = await coldStart(mac)
    assertStarted(run, 'server')
    assert.equal(run.app.paths.userData, mac.profile)
    assert.deepEqual(changes(before, tree(mac.home)), [])
  })

  test('each build honours only its own service label', async () => {
    const devService = new Mac('main').provisionService('app.nimbus.mac.dev.host')
    assertStarted(await coldStart(devService), 'unprovisioned')
    const mainService = new Mac('dev').provisionService('app.nimbus.mac.host')
    assertStarted(await coldStart(mainService), 'unprovisioned')
    const dev = new Mac('dev').provisionService()
    assert.equal(dev.plist(), path.join(dev.launchAgents, 'app.nimbus.mac.dev.host.plist'))
    const run = await coldStart(dev)
    assertStarted(run, 'server')
    assert.equal(run.app.paths.userData, path.join(dev.appData, 'Nimbus Desktop Dev'))
  })

  test('the upstream and pre-rename folders are never read as this installation', async () => {
    const mac = new Mac().provisionService('dev.codync.host')
    for (const folder of ['Nimbus', 'Codync', 'Codync Desktop']) mac.mark('server\n', { profile: path.join(mac.appData, folder) })
    assertStarted(await coldStart(mac), 'unprovisioned')
  })

  test('development and non-macOS runs keep the full app unless a marker says otherwise', async () => {
    assertStarted(await coldStart(new Mac('dev'), { packaged: false }), 'server')
    assertStarted(await coldStart(new Mac('dev').mark('device\n'), { packaged: false }), 'device')
    assertStarted(await coldStart(new Mac(), { platform: 'linux' }), 'server')
    const sandbox = new Mac('dev')
    const home = path.join(sandbox.root, 'sandbox-home')
    sandbox.mark('device\n', { profile: path.join(home, 'desktop') })
    const run = await coldStart(sandbox, { packaged: false, env: { CODYNC_HOME: home } })
    assertStarted(run, 'device')
    assert.equal(run.environment?.roleMarker, path.join(home, 'desktop', 'device', 'role'))
  })
})

describe('offline restart on the same profile', () => {
  // No network, DNS or socket module is loadable on this path (`only` records any attempt), so every start below is
  // an offline start by construction.
  const cases: [string, () => Mac, Role][] = [
    ['device', () => new Mac().legacyServerData().mark('device\n'), 'device'],
    ['server by marker', () => new Mac().legacyServerData().mark('server\n'), 'server'],
    ['server by legacy service', () => new Mac().legacyServerData().provisionService(), 'server'],
    ['unset', () => new Mac().legacyServerData(), 'unprovisioned'],
    ['invalid', () => new Mac().legacyServerData().provisionService().mark('device\n', { fileMode: 0o666 }), 'invalid'],
  ]
  for (const [name, make, role] of cases) {
    test(`${name}: three starts give the same role and paths and leave the profile as the first start left it`, async () => {
      const mac = make()
      const first = await coldStart(mac)
      assertStarted(first, role)
      const settled = tree(mac.home)
      for (let restart = 0; restart < 2; restart++) {
        const next = await coldStart(mac)
        assertStarted(next, role)
        assert.deepEqual(next.app.paths, first.app.paths)
        assert.equal(next.app.logs, first.app.logs)
        assert.deepEqual(next.requires, first.requires)
        assert.deepEqual(changes(settled, tree(mac.home)), [], 'a restart writes nothing')
      }
    })
  }

  test('a device restart ignores what Chromium and the device node wrote into the device folder', async () => {
    const mac = new Mac().legacyServerData().mark('device\n')
    assertStarted(await coldStart(mac), 'device')
    for (const name of ['Cookies', 'Preferences', 'servers', 'Local State']) fs.writeFileSync(path.join(mac.deviceDir, name), 'runtime data', { mode: 0o600 })
    fs.mkdirSync(path.join(mac.deviceDir, 'logs'), { mode: 0o700 })
    fs.mkdirSync(path.join(mac.deviceDir, 'Crashpad'), { mode: 0o700 })
    const before = tree(mac.home)
    const run = await coldStart(mac)
    assertStarted(run, 'device')
    assert.deepEqual(changes(before, tree(mac.home)), [])
    assert.deepEqual(run.fs.filter((call) => ['Cookies', 'Preferences', 'servers', 'Local State'].includes(path.basename(call.path))), [], 'role resolution reads none of it')
  })

  test('the role changes only when the marker does: an unset Mac that is provisioned later becomes a device', async () => {
    const mac = new Mac().legacyServerData()
    assertStarted(await coldStart(mac), 'unprovisioned')
    assertStarted(await coldStart(mac), 'unprovisioned')
    assert.equal(fs.existsSync(mac.deviceDir), false, 'the unset starts made no device folder')
    // The installer makes the device folder and its marker.
    mac.mark('device\n')
    assertStarted(await coldStart(mac), 'device')
  })
})

describe('the packaged QA profile (`--device-only --user-data-dir=<private dir>`)', () => {
  const qaProfile = (mac: Mac, mode = 0o700) => {
    const dir = path.join(mac.root, 'qa-profile')
    fs.mkdirSync(dir)
    fs.chmodSync(dir, mode)
    return dir
  }
  const qaArgv = (dir: string) => ['--device-only', `--user-data-dir=${dir}`]

  test('it reads its own marker and keeps data and logs inside itself; the installed profile is never touched', async () => {
    // The installed profile says server and has the legacy service: neither may leak into the QA profile.
    const mac = new Mac().legacyServerData().provisionService().mark('server\n')
    const dir = qaProfile(mac)
    mac.mark('device\n', { profile: dir })
    const before = tree(mac.home)
    const run = await coldStart(mac, { argv: qaArgv(dir) })
    assertStarted(run, 'device')
    assert.equal(run.environment?.deviceProfile, dir)
    assert.equal(run.environment?.roleMarker, path.join(dir, 'device', 'role'))
    assert.equal(run.app.paths.userData, path.join(dir, 'device'))
    assert.equal(run.app.paths.sessionData, path.join(dir, 'device'))
    assert.equal(run.app.paths.crashDumps, path.join(dir, 'device', 'Crashpad'))
    assert.equal(run.app.logs, path.join(dir, 'device', 'logs'))
    assert.deepEqual(touched(run, mac.home), [], 'nothing under the real home is read or written')
    assert.deepEqual(changes(before, tree(mac.home)), [])
  })

  test('argv picks the profile, never the role: an unmarked QA profile is unset even beside a provisioned service', async () => {
    const mac = new Mac().legacyServerData().provisionService().mark('server\n')
    const dir = qaProfile(mac)
    const before = tree(mac.home)
    const run = await coldStart(mac, { argv: qaArgv(dir) })
    assertStarted(run, 'unprovisioned')
    assert.deepEqual(fs.readdirSync(dir), [], '--device-only writes no marker and nothing else into the profile')
    assert.ok(run.app.paths.userData.startsWith(mac.tmp + path.sep), 'its scratch data stays in the temporary folder')
    assert.deepEqual(touched(run, mac.home), [])
    assert.deepEqual(changes(before, tree(mac.home)), [])
  })

  test('a garbage marker in the QA profile fails closed', async () => {
    const mac = new Mac().provisionService()
    const dir = qaProfile(mac)
    mac.mark('qa\n', { profile: dir })
    assertStarted(await coldStart(mac, { argv: qaArgv(dir) }), 'invalid')
  })

  test('a server marker in the QA profile is invalid on every start: a private client profile never becomes a server', async () => {
    // The Mini's legacy service and data sit beside it: neither may turn the private profile into a server.
    const mac = new Mac().legacyServerData().provisionService()
    const dir = qaProfile(mac)
    mac.mark('server\n', { profile: dir })
    const before = { home: tree(mac.home), profile: tree(dir) }
    for (const start of ['cold start', 'restart']) {
      const run = await coldStart(mac, { argv: qaArgv(dir) })
      assertStarted(run, 'invalid')
      assert.equal(run.environment?.roleMarker, path.join(dir, 'device', 'role'), `${start}: it judged its own marker`)
      assert.deepEqual([touched(run, mac.home), writesOutside(run, mac.tmp)], [[], []], `${start}: the installed profile, service and host data are never looked at; only scratch is written`)
      assert.deepEqual([changes(before.home, tree(mac.home)), changes(before.profile, tree(dir))], [[], []], `${start}: nothing is installed or changed, in the home folder or the profile`)
    }
    // Without the QA flags the same Mac is still the ordinary Mini, by its legacy service or by its own server marker.
    assertStarted(await coldStart(mac), 'server')
    assertStarted(await coldStart(new Mac().legacyServerData().provisionService().mark('server\n')), 'server')
  })

  test('a QA restart keeps its role and profile', async () => {
    const mac = new Mac()
    const dir = qaProfile(mac)
    mac.mark('device\n', { profile: dir })
    const first = await coldStart(mac, { argv: qaArgv(dir) })
    const settled = tree(mac.root)
    const second = await coldStart(mac, { argv: qaArgv(dir) })
    assertStarted(second, 'device')
    assert.deepEqual(second.app.paths, first.app.paths)
    assert.deepEqual(changes(settled, tree(mac.root)), [])
  })

  const refused: [string, (mac: Mac) => string][] = [
    ['a group-readable profile folder', (mac) => qaProfile(mac, 0o750)],
    ['a world-readable profile folder', (mac) => qaProfile(mac, 0o755)],
    ['a profile reached through a symlink', (mac) => {
      const link = path.join(mac.root, 'qa-link')
      fs.symlinkSync(qaProfile(mac), link)
      return link
    }],
    ['a profile that does not exist', (mac) => path.join(mac.root, 'missing-profile')],
    ['a profile that is a file', (mac) => {
      const file = path.join(mac.root, 'qa-file')
      fs.writeFileSync(file, '', { mode: 0o600 })
      return file
    }],
  ]
  for (const [name, make] of refused) {
    test(`${name} is refused before anything starts`, async () => {
      const mac = new Mac().legacyServerData().provisionService().mark('server\n')
      const dir = make(mac)
      if (fs.existsSync(dir) && fs.statSync(dir).isDirectory()) mac.mark('device\n', { profile: fs.realpathSync(dir), dirMode: 0o700 })
      const before = tree(mac.home)
      const run = await coldStart(mac, { argv: qaArgv(dir) })
      assert.ok(run.error, 'the start is refused')
      assert.deepEqual(run.requires, ['./environment'], 'no role module is loaded')
      assert.deepEqual(run.app.paths, {}, 'no Chromium path is set')
      assert.deepEqual(writes(run), [])
      assert.deepEqual(changes(before, tree(mac.home)), [], 'the installed profile is untouched')
    })
  }

  test('the flags are a pair, packaged macOS only: one without the other uses the installed profile', async () => {
    const mac = new Mac().mark('device\n')
    const dir = qaProfile(mac)
    mac.mark('server\n', { profile: dir })
    for (const argv of [['--device-only'], [`--user-data-dir=${dir}`], ['--device-only', '--user-data-dir=']]) {
      const run = await coldStart(mac, { argv })
      assertStarted(run, 'device')
      assert.equal(run.environment?.deviceProfile, undefined)
      assert.equal(run.environment?.roleMarker, mac.marker)
    }
    const unpackaged = await coldStart(new Mac('dev'), { packaged: false, argv: qaArgv(dir) })
    assert.equal(unpackaged.environment?.deviceProfile, undefined)
  })
})

/** A value built inside the vm realm, copied into this one so strict equality compares its structure. */
const plain = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T

interface Spawned { file: string; args: string[]; options: { env?: Record<string, string>; stdio?: unknown; detached?: boolean }; child: FakeChild }
interface Timer { fn: () => void; ms: number; cleared: boolean }

class FakeChild extends EventEmitter {
  stdin = { destroyed: false, ended: false, written: [] as string[], write(line: string) { this.written.push(line) }, end() { this.ended = true } }
  stdout = Object.assign(new EventEmitter(), { setEncoding() {} })
  killed = false
  kill() { this.killed = true }
}

/** The secrets and server paths the app's own process holds; no child may inherit them. */
const APP_ENV = { CODYNC_HOME: '/server/home', ANTHROPIC_API_KEY: 'secret', OPENAI_API_KEY: 'secret', SSH_AUTH_SOCK: '/agent.sock' }

/** Runs the real `device/node-child.ts` with a fake `child_process` and fake timers. */
function loadNode(deviceDir: string, packaged = true, mac = new Mac(), run = newRun()) {
  const spawned: Spawned[] = []
  const timers: Timer[] = []
  const module = loadMainModule<typeof import('../main/device/node-child.ts')>('device/node-child', only('device/node-child.ts', {
    'node:child_process': strict('node:child_process', {
      spawn: (file: string, args: string[], options: Spawned['options']) => {
        const child = new FakeChild()
        spawned.push({ file, args: plain(args), options: plain(options), child })
        run.events.push(`spawn ${path.basename(file)} ${args.join(' ')}`)
        return child
      },
    }, run),
    'node:events': { EventEmitter },
    'node:os': strict('node:os', { homedir: () => mac.home }, run),
    'node:path': path,
    electron: strict('electron', { app: strict('electron.app', { isPackaged: packaged }, run) }, run),
    '../environment': strict('../environment', { deviceDir }, run),
  }, run), {
    process: strict('process', { resourcesPath: mac.resources, env: { ...APP_ENV } }, run),
    __dirname: mac.outMain,
    setTimeout: (fn: () => void, ms: number) => { const timer = { fn, ms, cleared: false }; timers.push(timer); return timer },
    clearTimeout: (timer?: { cleared: boolean }) => { if (timer) timer.cleared = true },
    console: { error() {}, warn() {}, log() {} },
  })
  return { module, spawned, timers, run, mac }
}

describe('the device node child (real `device/node-child.ts`, fake process)', () => {
  test('it spawns only the bundled `codync-host device-node`, with the device folder as its home and no inherited secrets', () => {
    const { module, spawned, run, mac } = loadNode('/profile/device')
    const node = new module.DeviceNode()
    assert.equal(spawned.length, 0, 'nothing is spawned until the device role starts it')
    node.start()
    node.start()
    assert.equal(spawned.length, 1, 'one child')
    assert.equal(spawned[0].file, path.join(mac.resources, 'codync-host'))
    assert.deepEqual(spawned[0].args, ['device-node'], 'never `serve`, `install` or the default subcommand')
    assert.deepEqual(spawned[0].options.env, { PATH: '/usr/bin:/bin', HOME: mac.home, CODYNC_HOME: '/profile/device' }, 'no provider key, agent socket or server home is inherited')
    assert.deepEqual(spawned[0].options.stdio, ['pipe', 'pipe', 'inherit'], 'a private pipe pair')
    assert.notEqual(spawned[0].options.detached, true, 'the child cannot outlive the app as a daemon')
    assert.deepEqual(run.violations, [])
  })

  test('a crashed node comes back as device-node again, never as anything else, and is not ready meanwhile', () => {
    const { module, spawned, timers } = loadNode('/profile/device')
    const node = new module.DeviceNode()
    const seen: boolean[] = []
    node.on('ready', (ready) => seen.push(ready.ready))
    node.start()
    spawned[0].child.stdout.emit('data', `${JSON.stringify({ type: 'nodeReady', ready: true, build: '1', generation: 'g1' })}\n`)
    assert.deepEqual([node.ready.ready, node.ready.generation], [true, 'g1'])
    spawned[0].child.emit('close', 1)
    assert.deepEqual([node.ready.ready, node.ready.generation], [false, ''], 'a dead node offers no generation a server could reuse')
    assert.equal(node.send({ type: 'nodeCancel', server: 's', turn: 't' }), false, 'nothing is queued for a dead node')
    assert.equal(spawned.length, 1, 'no immediate respawn loop')
    assert.equal(timers.length, 1)
    timers[0].fn()
    assert.equal(spawned.length, 2)
    assert.deepEqual(spawned[1].args, ['device-node'])
    assert.deepEqual(spawned[1].options.env, spawned[0].options.env)
    assert.deepEqual(seen, [true, false])
  })

  test('stop ends the child by closing its stdin and it is not restarted', () => {
    const { module, spawned, timers } = loadNode('/profile/device')
    const node = new module.DeviceNode()
    node.start()
    node.stop()
    assert.equal(spawned[0].child.stdin.ended, true, 'stdin EOF ends device-node')
    spawned[0].child.emit('close', 0)
    assert.deepEqual(timers.filter((timer) => !timer.cleared), [], 'no restart is scheduled after stop')
    assert.equal(spawned.length, 1)
  })

  test('stop during the restart delay cancels the restart', () => {
    const { module, spawned, timers } = loadNode('/profile/device')
    const node = new module.DeviceNode()
    node.start()
    spawned[0].child.emit('close', 1)
    node.stop()
    assert.deepEqual(timers.map((timer) => timer.cleared), [true])
    assert.equal(spawned.length, 1)
  })
})

interface Enrolled { computerId: string; name: string; seed: string }
/** A management server pinned in this Mac's SSH profiles. */
interface Pinned { id: string; computerId: string; name: string }
interface MenuItem { label?: string; enabled?: boolean; click?: () => void; submenu?: MenuItem[] }
interface Prompt { kind: string; token: string; computerId?: string; title?: string; message?: string }
/** One SSH tunnel to a pinned server, with what its loopback `/health` said (`SSHAttachment.nodeProtocol`). The runtime
 *  tells one attachment from the next by identity. */
interface Tunnel { computer: { id: string }; nodeProtocol?: number | null }

/** The channel protocol this app speaks, from the real `device/link.ts` (loading it runs nothing). */
const { PROTOCOL } = loadMainModule<typeof import('../main/device/link.ts')>('device/link', { 'node:net': {}, '../channel/crypto': {}, './servers': {} })

/** What `server-app.ts` uses of the device role's runtime. */
interface RuntimeModule {
  DeviceRuntime: new (profiles: unknown, changed: () => void, showPrompt: () => void) => {
    start(): Promise<void>
    stop(): void
    sshChanged(state: unknown): void
    items(): MenuItem[]
    prompt(): Prompt | null
    answer(token: string, yes: boolean): void
  }
}

interface DeviceStart {
  /** What the sealed list of connected servers holds. */
  servers?: Enrolled[]
  /** The sealed list cannot be read (keychain locked, file damaged). */
  serversError?: Error
  /** The screen helper refuses to start. */
  screenError?: Error
  /** Pinned management servers that are attached over SSH now. */
  attached?: Pinned[]
  /** The `nodeProtocol` each attached server's loopback `/health` gave, by computer ID, as `main/ssh.ts` keeps it on the
   *  attachment: `null` for a server in an account, no entry for a host that names none (an older one). */
  health?: Record<string, number | null>
  /** `deviceOffer` refuses this Mac: the host is older than this app (`outdated`) or newer (`newer`). */
  offerFails?: 'outdated' | 'newer'
}

/**
 * Starts the real `device/runtime.ts` on the real `device/node-child.ts`, the way `server-app.ts` does for a device.
 * Electron, the server links, the management profiles, the sealed server list, the screen helper and the child process
 * are strict fakes: anything else it reaches (a dialog, a notification, the login item, the keychain, an account, a
 * listener, a file outside the device folder) is a recorded violation.
 */
async function deviceRuntime(mac: Mac, start: DeviceStart = {}) {
  const run = newRun()
  const node = loadNode(mac.deviceDir, true, mac, run)
  const note = (event: string) => { run.events.push(event) }
  const links: { record: Enrolled; state: { kind: string }; closed: boolean }[] = []
  const powerOn = new Map<string, (() => void)[]>()
  const screen: boolean[] = []
  const logged: string[] = []
  /** Each write of the sealed list: the server IDs it held. */
  const saved: string[][] = []
  const offered: string[] = []
  const log = (...args: unknown[]) => { logged.push(args.map(String).join(' ')) }
  let shown = 0
  let tokens = 0
  const attached = start.attached ?? []
  const health: Record<string, number | null> = { ...start.health }
  const tunnels = new Map<string, Tunnel>()
  /** The profile's tunnel drops and attaches again (as when its server restarts on an update): a new attachment, with
   *  what its host's health says now. */
  const reattach = (profile: Pinned) => {
    const id = profile.computerId
    tunnels.set(profile.id, { computer: { id }, ...(id in health ? { nodeProtocol: health[id] } : {}) })
  }
  for (const profile of attached) reattach(profile)
  /** The real `device/enroll.ts`: its health gate (`support`) and its errors. It has one way to a server, `fetch`, and
   *  nothing here may use it: the management profiles the runtime is given are the fake below. */
  const enroll = loadMainModule<typeof import('../main/device/enroll.ts')>('device/enroll', only('device/enroll.ts', {
    'node:os': strict('node:os', {}, run),
    './link': strict('./link', { PROTOCOL }, run),
    './servers': strict('./servers', {}, run),
  }, run), { fetch: (url: unknown) => { note(`enroll.fetch ${String(url)}`); return refuse(run, 'enroll fetch')(url) } })

  /** The runtime's own files live in the device folder and nowhere else. */
  const own = (op: string, file: string, write: boolean) => {
    run.fs.push({ op, path: file, write })
    note(`fs.${op} ${path.relative(mac.root, file)}`)
    if (path.dirname(file) === mac.deviceDir) return
    run.violations.push(`device/runtime.ts ${op} ${file}`)
    throw new Error(`Not allowed here: ${op} ${file}`)
  }

  class Link {
    state = { kind: 'offline' }
    closed = false
    record: Enrolled
    constructor(record: Enrolled) {
      this.record = record
      links.push(this)
    }
    start() { note(`link.start ${this.record.computerId}`) }
    close() { this.closed = true; note(`link.close ${this.record.computerId}`) }
    redial() { note(`link.redial ${this.record.computerId}`) }
    buildKnown() { note(`link.buildKnown ${this.record.computerId}`) }
    sendReady(ready: { ready: boolean }) { note(`link.sendReady ${this.record.computerId} ${ready.ready}`) }
    sendReply() {}
    async forget() { note(`link.forget ${this.record.computerId}`) }
  }

  const profiles = strict('profiles', {
    pinned: attached,
    changed: () => note('profiles.changed'),
    connected: () => attached.map((profile) => ({ profile, attachment: tunnels.get(profile.id) })),
    bound: () => true,
    offer: async (binding: { computerId: string; name: string }): Promise<Enrolled> => {
      offered.push(binding.computerId)
      note(`profiles.offer ${binding.computerId}`)
      if (start.offerFails) throw start.offerFails === 'newer' ? new enroll.AppOutdated() : new enroll.ServerOutdated()
      return { computerId: binding.computerId, name: binding.name, seed: `seed-${binding.computerId}` }
    },
  }, run)

  const module = loadMainModule<RuntimeModule>('device/runtime', only('device/runtime.ts', {
    'node:crypto': strict('node:crypto', { randomUUID: () => `token-${++tokens}` }, run),
    'node:fs': strict('node:fs', {
      readFileSync: (file: string, encoding: BufferEncoding) => { own('readFileSync', file, false); return fs.readFileSync(file, encoding) },
      writeFileSync: (file: string, data: string, options: fs.WriteFileOptions) => { own('writeFileSync', file, true); fs.writeFileSync(file, data, options) },
    }, run),
    'node:path': path,
    electron: strict('electron', {
      powerMonitor: strict('electron.powerMonitor', {
        on: (event: string, fn: () => void) => { note(`powerMonitor.on ${event}`); powerOn.set(event, [...(powerOn.get(event) ?? []), fn]) },
      }, run),
    }, run),
    '../environment': strict('../environment', { deviceDir: mac.deviceDir }, run),
    '../screen': strict('../screen', {
      setNodeScreen: (on: boolean) => {
        screen.push(on)
        note(`screen.setNodeScreen ${on}`)
        if (on && start.screenError) throw start.screenError
      },
      stopScreenAgent: () => note('screen.stop'),
    }, run),
    './enroll': strict('./enroll', enroll, run),
    './link': strict('./link', { ServerLink: Link }, run),
    './node-child': node.module,
    './servers': strict('./servers', {
      loadServers: async () => {
        note('servers.load')
        if (start.serversError) throw start.serversError
        return [...(start.servers ?? [])]
      },
      saveServers: async (records: Enrolled[]) => { saved.push(Array.from(records, (record) => record.computerId)); note('servers.save') },
      markRevoked: async (record: Enrolled) => { note(`servers.markRevoked ${record.computerId}`) },
    }, run),
  }, run), { console: { error: log, warn: log, log } })

  const device = new module.DeviceRuntime(profiles, () => undefined, () => { shown++; note('prompt shown') })
  try {
    await device.start()
    await settle()
  } catch (error) {
    run.error = error as Error
  }
  return {
    run, device, spawned: node.spawned, timers: node.timers, links, powerOn, screen, logged, saved, offered, health, reattach,
    shown: () => shown,
    /** How many distinct questions (Allow, Disconnect, notice) the runtime ever created. */
    questions: () => tokens,
    menu: () => plain(device.items()),
  }
}

describe('the device role inside the shared shell (real `device/runtime.ts` and `device/node-child.ts`; fake Electron, links and child)', () => {
  const mini: Enrolled = { computerId: 'mini-1', name: 'Mini', seed: 'seed-1' }
  const pin: Pinned = { id: 'profile-1', computerId: 'mini-1', name: 'Mini' }
  /** A Mac that ran the full app before: database, keys, profile and the legacy service are all still there. */
  const wasFullInstall = () => new Mac().legacyServerData().provisionService().mark('device\n')
  const clean = (run: Run) => {
    assert.equal(run.error, undefined, `the device start threw: ${run.error?.message}`)
    assert.deepEqual(run.violations, [], 'nothing outside the device role is reached')
  }
  const nodeReady = `${JSON.stringify({ type: 'nodeReady', ready: true, build: '1', generation: 'g1' })}\n`
  /** The Mini's health names this app's own protocol: the only answer that gets a server its one automatic Allow. */
  const canEnroll = { 'mini-1': PROTOCOL }
  /** What the runtime sent a server or asked of its offer, in order. Before an Allow is answered: nothing. */
  const asksOfServer = (run: Run) => run.events.filter((event) => /^(enroll\.|profiles\.offer)/.test(event))
  const turns = async () => { for (let turn = 0; turn < 4; turn++) await settle() }

  test('a device that no server uses yet starts no process, no link, no screen helper and asks nothing', async () => {
    const mac = wasFullInstall()
    const before = tree(mac.home)
    const { run, spawned, links, screen, saved, shown, menu } = await deviceRuntime(mac)
    clean(run)
    assert.equal(spawned.length, 0, 'no host process of any kind')
    assert.equal(links.length, 0)
    assert.deepEqual(screen, [false])
    assert.equal(shown(), 0, 'a start asks nothing')
    assert.equal(saved.length, 0)
    assert.deepEqual(menu().map((item) => item.label), ['Let a server use this Mac'])
    assert.doesNotMatch(JSON.stringify(menu()), /host\.local/)
    assert.deepEqual(changes(before, tree(mac.home)), [], 'the legacy database, keys, profile and service are left as they were')
  })

  test('an enrolled device starts exactly one `codync-host device-node` in its own folder and nothing of the local server', async () => {
    const mac = wasFullInstall()
    const before = tree(mac.home)
    const { run, spawned, links, screen, saved, shown, menu } = await deviceRuntime(mac, { servers: [mini] })
    clean(run)
    assert.equal(spawned.length, 1, 'one child')
    assert.equal(spawned[0].file, path.join(mac.resources, 'codync-host'))
    assert.deepEqual(spawned[0].args, ['device-node'], 'never `serve`, `install` or the default subcommand')
    assert.deepEqual(spawned[0].options.env, { PATH: '/usr/bin:/bin', HOME: mac.home, CODYNC_HOME: mac.deviceDir }, 'its home is the device folder that holds the marker; no secret or server home is inherited')
    assert.deepEqual(links.map((link) => link.record.computerId), ['mini-1'], 'one link, to the connected server')
    assert.deepEqual(screen, [true])
    assert.equal(shown(), 0, 'a start asks nothing')
    assert.equal(saved.length, 0, 'a start rewrites nothing')
    const at = (event: string) => run.events.indexOf(event)
    assert.ok(at('servers.load') >= 0 && at('servers.load') < at('link.start mini-1'), 'no link before the connected servers are known')
    assert.ok(at('servers.load') < at('spawn codync-host device-node'), 'no node before the connected servers are known')
    assert.notEqual(menu()[0].label, 'Ready for servers', 'not ready until the node says so')
    assert.deepEqual(menu().slice(1).map((item) => item.label), ['Mini is using this Mac', 'Let a server use this Mac'])
    assert.deepEqual(menu()[1].submenu?.map((item) => item.label), ['Offline, trying again', 'Server ID mini-1', undefined, 'Disconnect…'])
    spawned[0].child.stdout.emit('data', nodeReady)
    assert.ok(run.events.includes('link.sendReady mini-1 true'), 'the server learns the node is ready')
    assert.equal(menu()[0].label, 'Ready for servers')
    assert.doesNotMatch(JSON.stringify(menu()), /host\.local/, 'the menu never offers this Mac\'s own host')
    assert.deepEqual(run.violations, [])
    assert.deepEqual(changes(before, tree(mac.home)), [], 'the legacy database, keys, profile and service are left as they were')
  })

  test('offline restart: every start on the same profile repeats the same steps and the same single node child', async () => {
    const mac = wasFullInstall()
    const first = await deviceRuntime(mac, { servers: [mini] })
    clean(first.run)
    const settled = tree(mac.home)
    const children = (start: typeof first) => start.spawned.map(({ file, args, options }) => ({ file, args, options }))
    for (let restart = 0; restart < 3; restart++) {
      const next = await deviceRuntime(mac, { servers: [mini] })
      clean(next.run)
      assert.deepEqual(next.run.events, first.run.events, 'the same steps in the same order')
      assert.deepEqual(children(next), children(first))
      assert.equal(next.spawned.length, 1)
      assert.deepEqual(next.links.map((link) => link.state.kind), ['offline'], 'the server is unreachable')
      assert.equal(next.shown(), 0, 'being offline asks nothing of the person')
      assert.equal(next.saved.length, 0, 'the saved servers are not rewritten')
      assert.deepEqual(changes(settled, tree(mac.home)), [], 'a restart writes nothing')
    }
  })

  test('waking from sleep redials the server and starts no second node; unlocking leaves a working link alone', async () => {
    const { run, spawned, links, powerOn } = await deviceRuntime(wasFullInstall(), { servers: [mini] })
    const redials = () => run.events.filter((event) => event === 'link.redial mini-1').length
    assert.equal(powerOn.get('resume')?.length, 1)
    powerOn.get('resume')?.[0]()
    assert.equal(redials(), 1)
    powerOn.get('unlock-screen')?.[0]()
    assert.equal(redials(), 2, 'a link that is down is hurried')
    links[0].state = { kind: 'connected' }
    powerOn.get('unlock-screen')?.[0]()
    powerOn.get('user-did-become-active')?.[0]()
    assert.equal(redials(), 2, 'a working link (and the step it runs) is not cut')
    assert.equal(spawned.length, 1)
    clean(run)
  })

  test('stopping ends the node child, the link and the screen helper, and nothing restarts', async () => {
    const { run, device, spawned, links, timers } = await deviceRuntime(wasFullInstall(), { servers: [mini] })
    device.stop()
    assert.equal(spawned[0].child.stdin.ended, true, 'stdin EOF ends device-node')
    spawned[0].child.emit('close', 0)
    assert.equal(timers.filter((timer) => !timer.cleared).length, 0, 'no restart is scheduled')
    assert.equal(spawned.length, 1)
    assert.deepEqual(links.map((link) => link.closed), [true])
    assert.ok(run.events.includes('screen.stop'))
    clean(run)
  })

  test('a list of connected servers that cannot be read starts nothing, is logged, is never overwritten and asks no Allow: the menu only says why', async () => {
    const mac = wasFullInstall()
    const askedFile = path.join(mac.deviceDir, 'device-asked.json')
    const { run, device, spawned, links, screen, logged, saved, offered, reattach, shown, questions, menu } = await deviceRuntime(mac, { serversError: new Error('keychain locked'), attached: [pin], health: canEnroll })
    clean(run)
    assert.ok(logged.some((line) => line.includes('keychain locked')), 'the error is logged, not swallowed')
    /** No server is called, offered, saved, dialled or started, and nothing is written (the one offer is not used up). */
    const untouched = (when: string) => {
      assert.deepEqual({ offered, saved, spawned: spawned.length, links: links.length, screen }, { offered: [], saved: [], spawned: 0, links: 0, screen: [false] }, when)
      assert.deepEqual(run.events.filter((event) => /^(enroll\.|profiles\.offer|servers\.(save|markRevoked)|link\.|spawn )/.test(event)), [], when)
      assert.deepEqual(writes(run), [], `${when}: nothing is written`)
      assert.equal(fs.existsSync(askedFile), false, `${when}: the one offer is not used up`)
      assert.deepEqual(run.violations, [], when)
    }
    untouched('at the start')

    // Its server attaches, and attaches again: no Allow, however often.
    device.sshChanged({})
    await turns()
    reattach(pin)
    device.sshChanged({})
    await turns()
    assert.equal(device.prompt(), null, 'no Allow is asked')
    assert.deepEqual([shown(), questions()], [0, 0], 'the chat window is not brought up')
    untouched('after the server attached twice')
    assert.match(menu()[0].label ?? '', /Couldn't read the servers/, 'the menu says so')
    assert.equal(menu()[0].enabled, false)

    // The person's own click in the menu: told why, asked nothing, and a Yes on that notice grants nothing.
    for (const click of ['the first menu click', 'the second menu click']) {
      const item = device.items().at(-1)?.submenu?.[0]
      assert.equal(item?.label, 'Mini (mini-1)…')
      assert.equal(typeof item?.click, 'function')
      item?.click?.()
      await turns()
      const notice = device.prompt()
      assert.equal(notice?.kind, 'notice', `${click} is answered with a notice, never an Allow`)
      assert.match(notice?.title ?? '', /couldn't connect Mini/)
      assert.match(notice?.message ?? '', /couldn't read the servers/)
      untouched(`after ${click}`)
      assert.deepEqual(menu().at(-1)?.submenu, [{ label: 'Mini (mini-1)…', enabled: true }], 'nothing is connecting')
      device.answer(notice?.token ?? '', true)
      await turns()
      assert.equal(device.prompt(), null)
      untouched(`after the notice of ${click} was read`)
    }
    assert.equal(questions(), 2, 'two notices, and no other question')

    // Only a start that reads the list offers: once, and it still grants nothing until answered.
    const readable = await deviceRuntime(mac, { attached: [pin], health: canEnroll })
    readable.device.sshChanged({})
    await turns()
    assert.equal(readable.device.prompt()?.kind, 'allow', 'the server is offered once its list can be read')
    assert.equal(readable.questions(), 1)
    assert.deepEqual([readable.offered.length, readable.saved.length, readable.spawned.length, readable.links.length], [0, 0, 0, 0])
    clean(readable.run)
  })

  test('a screen helper that cannot start is said in the menu and the device keeps running', async () => {
    const problem = 'Cannot confirm the old Nimbus Screen service has stopped. Computer access is paused.'
    const { run, spawned, menu } = await deviceRuntime(wasFullInstall(), { servers: [mini], screenError: new Error(problem) })
    clean(run)
    assert.ok(menu().some((item) => item.label === problem), 'the menu says why computer access is paused')
    assert.equal(spawned.length, 1)
  })

  test('a pinned server that attaches is offered once, grants nothing until answered, and is not offered again after a restart', async () => {
    const mac = wasFullInstall()
    const first = await deviceRuntime(mac, { attached: [pin], health: canEnroll })
    first.device.sshChanged({})
    await settle()
    const allow = first.device.prompt()
    assert.equal(allow?.kind, 'allow')
    assert.equal(allow?.computerId, 'mini-1')
    assert.deepEqual(asksOfServer(first.run), [], 'its host is sent nothing before the answer: the health its tunnel already carried said it can enroll this Mac')
    assert.equal(first.shown(), 1, 'asked in the chat window (a dialog or a notification would be a violation here)')
    const asked = path.join(mac.deviceDir, 'device-asked.json')
    assert.equal(fs.statSync(asked).mode & 0o777, 0o600, 'what was offered is remembered in the device folder, owner-only')
    const nothingGranted = () => [first.offered.length, first.saved.length, first.spawned.length, first.links.length]
    assert.deepEqual(nothingGranted(), [0, 0, 0, 0], 'nothing is granted before the answer')
    first.device.answer('not-the-token', true)
    await settle()
    assert.deepEqual(nothingGranted(), [0, 0, 0, 0], 'an answer to some other question grants nothing')
    first.device.answer(allow?.token ?? '', false)
    await settle()
    assert.deepEqual(nothingGranted(), [0, 0, 0, 0], 'No grants nothing')
    assert.equal(first.device.prompt(), null)
    first.reattach(pin)
    first.device.sshChanged({})
    await turns()
    assert.deepEqual([first.questions(), first.device.prompt()], [1, null], 'a No is not asked again when its tunnel re-attaches')
    assert.deepEqual(nothingGranted(), [0, 0, 0, 0])
    clean(first.run)

    const again = await deviceRuntime(mac, { attached: [pin], health: canEnroll })
    again.device.sshChanged({})
    await settle()
    again.reattach(pin)
    again.device.sshChanged({})
    await turns()
    assert.equal(again.shown(), 0, 'the same server is not offered a second time')
    assert.equal(again.device.prompt(), null)
    assert.deepEqual(again.menu().at(-1)?.submenu?.map((item) => item.label), ['Mini (mini-1)…'], 'it stays available from the menu')
    assert.equal(again.spawned.length, 0)
    clean(again.run)
  })

  test('Allow saves the server before it is dialled, and only then starts the one node child', async () => {
    const { run, device, spawned, links, saved, offered } = await deviceRuntime(wasFullInstall(), { attached: [pin], health: canEnroll })
    device.sshChanged({})
    await settle()
    assert.equal(device.prompt()?.kind, 'allow')
    device.answer(device.prompt()?.token ?? '', true)
    for (let turn = 0; turn < 4; turn++) await settle()
    clean(run)
    assert.deepEqual(offered, ['mini-1'])
    assert.deepEqual(saved, [['mini-1']])
    const at = (event: string) => run.events.indexOf(event)
    assert.ok(at('servers.save') >= 0 && at('servers.save') < at('link.start mini-1'), 'saved before it dials')
    assert.ok(at('link.start mini-1') < at('spawn codync-host device-node'))
    assert.equal(spawned.length, 1)
    assert.deepEqual(spawned[0].args, ['device-node'])
    assert.equal(links.length, 1)
  })

  test('a tunnel that re-attaches (as when its server restarts on an update) never asks a second Allow or grants twice', async () => {
    const { run, device, spawned, links, saved, offered, reattach, questions } = await deviceRuntime(wasFullInstall(), { attached: [pin], health: canEnroll })
    const attachAgain = async () => {
      reattach(pin)
      device.sshChanged({})
      await turns()
    }
    const granted = () => ({ offered, saved, links: links.map((link) => link.record.computerId), children: spawned.map((child) => child.args) })

    // The attachment the start found, the same state told twice and two more attachments, each one able to enroll.
    device.sshChanged({})
    await attachAgain()
    device.sshChanged({})
    await attachAgain()
    const allow = device.prompt()
    assert.deepEqual([questions(), allow?.kind, allow?.computerId], [1, 'allow', 'mini-1'], 'three attachments: one Allow')
    assert.deepEqual(asksOfServer(run), [], 'and its host was sent nothing to decide that')

    // While that Allow is open: the tunnel re-attaches, and the person also picks the server in the menu.
    await attachAgain()
    device.items().at(-1)?.submenu?.[0].click?.()
    await turns()
    assert.deepEqual([questions(), device.prompt()?.token], [1, allow?.token], 'still the one question')
    assert.deepEqual(granted(), { offered: [], saved: [], links: [], children: [] }, 'and nothing is granted before its answer')

    // One Yes is one offer, one saved grant, one link and one node child, however many paths asked.
    device.answer(allow?.token ?? '', true)
    await turns()
    const once = { offered: ['mini-1'], saved: [['mini-1']], links: ['mini-1'], children: [['device-node']] }
    assert.deepEqual(granted(), once)
    assert.equal(device.prompt(), null)

    // Re-attaching once it is granted asks and grants nothing more.
    await attachAgain()
    assert.deepEqual([questions(), device.prompt()], [1, null], 'no second Allow')
    assert.deepEqual(granted(), once, 'no second offer, save, link or node child')
    assert.deepEqual(links.map((link) => link.closed), [false], 'and the working link is left alone')
    clean(run)
  })

  test('a No given from the menu before the host says it can enroll this Mac is not asked again once it does', async () => {
    const { run, device, health, reattach, questions, offered, saved, spawned, links } = await deviceRuntime(wasFullInstall(), { attached: [pin] })
    device.sshChanged({})
    await turns()
    assert.deepEqual([questions(), device.prompt()], [0, null], 'its health names no protocol: nothing is asked by itself')
    device.items().at(-1)?.submenu?.[0].click?.()
    await turns()
    const allow = device.prompt()
    assert.deepEqual([questions(), allow?.kind, allow?.computerId], [1, 'allow', 'mini-1'], 'the menu asks at once')
    device.answer(allow?.token ?? '', false)
    await turns()
    health['mini-1'] = PROTOCOL
    reattach(pin)
    device.sshChanged({})
    await turns()
    assert.deepEqual([questions(), device.prompt()], [1, null], 'the host that now can enroll this Mac asks nothing more')
    assert.deepEqual([offered.length, saved.length, spawned.length, links.length], [0, 0, 0, 0], 'No grants nothing')
    clean(run)
  })

  test('only a server whose health says it can enroll this Mac is asked about; until then it keeps its one offer and the menu names the side to update', async () => {
    const mac = wasFullInstall()
    const askedFile = path.join(mac.deviceDir, 'device-asked.json')
    const { run, device, health, reattach, questions, offered, saved, spawned, links, menu } = await deviceRuntime(mac, { attached: [pin], health: { 'mini-1': PROTOCOL - 1 } })
    const candidates = () => menu().at(-1)?.submenu?.map((item) => item.label)
    const nothingGranted = (when: string) => assert.deepEqual([offered.length, saved.length, spawned.length, links.length], [0, 0, 0, 0], when)
    /** Its tunnel attaches again with this in its health (`undefined`: no `nodeProtocol` at all). */
    const attachWith = async (nodeProtocol: number | null | undefined) => {
      if (nodeProtocol === undefined) delete health['mini-1']
      else health['mini-1'] = nodeProtocol
      reattach(pin)
      device.sshChanged({})
      await turns()
    }
    const notAsked = (when: string, label: string) => {
      assert.deepEqual([questions(), device.prompt()], [0, null], `${when} is not asked about`)
      assert.deepEqual(candidates(), [label], `${when}: what the menu says it needs`)
      assert.equal(fs.existsSync(askedFile), false, `${when}: its one offer is not used up`)
      assert.deepEqual(asksOfServer(run), [], `${when} is sent nothing`)
      nothingGranted(when)
    }
    device.sshChanged({})
    await turns()
    notAsked('an older host', 'Mini (mini-1), update Nimbus there first…')
    await attachWith(undefined)
    notAsked('a host that names no protocol', 'Mini (mini-1), update Nimbus there first…')
    await attachWith(PROTOCOL + 1)
    notAsked('a host newer than this app', 'Mini (mini-1), update Nimbus on this Mac first…')
    await attachWith(null)
    notAsked('a server in an account', 'Mini (mini-1)…')

    // Updated and re-attached, twice: asked once, and nothing is granted by asking.
    for (let attachment = 0; attachment < 2; attachment++) await attachWith(PROTOCOL)
    assert.deepEqual([questions(), device.prompt()?.kind, device.prompt()?.computerId], [1, 'allow', 'mini-1'], 'the updated server is asked about once')
    assert.deepEqual(candidates(), ['Mini (mini-1)…'])
    assert.deepEqual(JSON.parse(fs.readFileSync(askedFile, 'utf8')), ['mini-1'], 'that was its one offer')
    assert.deepEqual(asksOfServer(run), [], 'asking sends its host nothing')
    nothingGranted('asking grants nothing')
    clean(run)
  })

  for (const [offerFails, needs] of [['outdated', 'update Nimbus there first'], ['newer', 'update Nimbus on this Mac first']] as const) {
    test(`an Allow the server cannot honour (its host is ${offerFails}) grants nothing, says so and keeps its one offer`, async () => {
      const mac = wasFullInstall()
      const { run, device, offered, saved, spawned, links, screen, menu } = await deviceRuntime(mac, { attached: [pin], health: canEnroll, offerFails })
      device.sshChanged({})
      await turns()
      device.answer(device.prompt()?.token ?? '', true)
      await turns()
      assert.deepEqual(offered, ['mini-1'], 'the server was asked')
      assert.deepEqual([saved.length, spawned.length, links.length], [0, 0, 0], 'no grant is saved, dialled or started')
      assert.deepEqual(screen, [false], 'the screen helper stays off')
      assert.equal(device.prompt()?.kind, 'notice', 'the person is told')
      assert.match(device.prompt()?.title ?? '', /couldn't connect Mini/)
      assert.deepEqual(menu().at(-1)?.submenu, [{ label: `Mini (mini-1), ${needs}…`, enabled: true }], 'the menu says what it needs and is not left connecting')
      assert.deepEqual(JSON.parse(fs.readFileSync(path.join(mac.deviceDir, 'device-asked.json'), 'utf8')), [], 'a version refusal is not its one offer')
      clean(run)
    })
  }
})

/**
 * Runs the real `host-controller.ts` on the role a real `environment.ts` settled. Every way to reach a local host is a
 * recorded violation: a process, a network call, a timer, a preference, the service definition, the host's token.
 */
function loadHostController(mac: Mac, launch: Launch = {}) {
  const run = newRun()
  const environment = loadEnvironment(mac, launch, run)
  const from = run.fs.length
  const module = loadMainModule<typeof import('../main/host-controller.ts')>('host-controller', only('host-controller.ts', {
    'node:child_process': strict('node:child_process', {}, run),
    'node:crypto': strict('node:crypto', {}, run),
    'node:events': { EventEmitter },
    'node:fs': strict('node:fs', {
      existsSync: (file: string) => { run.fs.push({ op: 'existsSync', path: file, write: false }); return fs.existsSync(file) },
    }, run),
    'node:os': strict('node:os', { homedir: () => mac.home, platform: () => launch.platform ?? 'darwin' }, run),
    'node:path': path,
    electron: strict('electron', { app: strict('electron.app', { isPackaged: launch.packaged ?? true }, run) }, run),
    './screen': strict('./screen', {
      suspendScreenAgent: () => { run.events.push('screen.suspend'); return () => { run.events.push('screen.resume') } },
    }, run),
    './environment': environment,
    '../shared/environment': sharedEnvironment,
  }, run), {
    process: strict('process', { resourcesPath: mac.resources, env: { ...APP_ENV } }, run),
    __dirname: mac.outMain,
    fetch: refuse(run, 'fetch'),
    setTimeout: refuse(run, 'setTimeout'),
    clearTimeout: refuse(run, 'clearTimeout'),
    console: { error() {}, warn() {}, log() {} },
  })
  return { run, module, environment, from }
}

/** A Mac that ran the full app before (database, keys, preferences, legacy service, bundled host): only the role keeps the host off. */
const upgraded = () => new Mac().legacyServerData().provisionService().bundleHost()

describe('the local host controller in the device role (real `environment.ts` and `host-controller.ts`, fake process)', () => {
  test('every way to start, install, restart, stop or remove the local host does nothing on a device', async (t) => {
    const mac = upgraded().mark('device\n')
    const before = tree(mac.home)
    const { run, module, environment, from } = loadHostController(mac)
    assert.equal(environment.role, 'device')
    const host = new module.HostController()
    const seen: string[] = []
    host.on('change', () => { seen.push(host.state.kind) })
    host.start()
    await host.refresh()
    await host.install()
    host.restart()
    assert.equal(await host.uninstall(), false)
    await settle()
    assert.deepEqual(plain(host.state), { kind: 'device' })
    assert.deepEqual(seen, ['device'], 'it never passes through starting, running or failed')
    assert.equal(host.local, null, 'there is no local host to show (`host.local`)')
    await assert.rejects(host.call('bots.list'), /isn.t running/, 'no loopback call is made')
    assert.equal(await host.isIdleForUpdate(), true, 'an app update never waits for a host')
    await host.prepareForUpdate()
    assert.equal(await host.isIdleForUpdate(), false)
    host.resumeAfterCancelledUpdate()
    assert.equal(await host.isIdleForUpdate(), true)
    await settle()
    assert.deepEqual(run.violations, [], 'no process, network call, timer, preference, service definition or token')
    assert.deepEqual(run.events.filter((event) => event.startsWith('screen.')), ['screen.suspend', 'screen.resume'], 'an update only pauses the screen helper')
    const reads = [...new Set(run.fs.slice(from).map((call) => `${call.op} ${path.relative(mac.root, call.path)}`))]
    assert.deepEqual(reads, [`existsSync ${path.relative(mac.root, path.join(mac.resources, 'codync-host'))}`], 'it only looks whether the bundled host exists')
    assert.deepEqual(changes(before, tree(mac.home)), [], 'the legacy database, keys, preferences and service are left as they were')
    t.diagnostic(`on a device the controller still names the host data folder (never opened here): dataDir ${path.relative(mac.home, module.dataDir)}, logPath ${path.relative(mac.home, host.logPath)}`)
  })

  test('the same call on a server does reach its preferences and service (the device result is the gate, not the fakes)', async () => {
    const { run, module, environment } = loadHostController(upgraded())
    assert.equal(environment.role, 'server')
    const host = new module.HostController()
    await host.refresh().catch(() => undefined)
    await settle()
    assert.notEqual(host.state.kind, 'device')
    assert.ok(run.violations.some((violation) => /electron\.app\.getPath|node:fs\.readFileSync|node:child_process/.test(violation)), `a server start reads its preferences or service: ${run.violations.join(', ')}`)
  })
})

const OWNER_SIGN_KEY = nodeCrypto.randomBytes(32)
/** A synthetic relay pin (`relay-pair/input.ts` `parsePin`): made up here, never dialled. */
const OWNER_PIN = {
  origin: 'https://relay.owner.fixture.test',
  computerId: createHash('sha256').update(OWNER_SIGN_KEY).digest().subarray(0, 16).toString('base64url'),
  signKey: OWNER_SIGN_KEY.toString('base64url'),
}

/** A stand-in for something the shell only wires up: each call and construction is recorded by name, never executed. */
function recorded(name: string, run: Run): unknown {
  return new Proxy(function () {}, {
    get: (_, key) => (typeof key === 'symbol' || key === 'then' ? undefined : key === 'toString' ? () => name : recorded(`${name}.${key}`, run)),
    apply: (_, __, args: unknown[]) => {
      run.events.push(`${name}(${args.filter((arg) => typeof arg === 'string').join(', ')})`)
      return recorded(`${name}()`, run)
    },
    construct: () => { run.events.push(`new ${name}`); return recorded(name, run) as object },
  })
}

type Handler = (...args: unknown[]) => unknown

/**
 * Starts the shell a server and a device share, on the role a real `environment.ts` settled: the real `server-app.ts`
 * up to its first chat window, on the real `host-controller.ts`, `updates.ts`, `account.ts`, `login-item.ts`,
 * `analytics.ts` and `quit-lifecycle.ts`. Electron, the process and the file system are fakes. A process, a network
 * call, a timer, the updater, a credential module or a file outside the fixture is a recorded violation; the modules
 * the shell only wires up (windows, tray, SSH, speech, cloud registration) and the device runtime are recorded by name.
 */
async function startShell(mac: Mac, launch: Launch = {}) {
  const run = newRun()
  const environment = loadEnvironment(mac, launch, run)
  const from = run.fs.length
  const note = (event: string) => { run.events.push(event) }
  const handlers = new Map<string, Handler>()
  const listen = (channel: string, handler: Handler) => { handlers.set(channel, handler) }
  const ready: (() => unknown)[] = []
  const wired: { tray?: { device?: { items(): unknown[] } } } = {}
  const logged: string[] = []
  const log = (...args: unknown[]) => { logged.push(args.map(String).join(' ')) }
  const app = strict('electron.app', {
    isPackaged: launch.packaged ?? true,
    commandLine: { appendSwitch: (...args: string[]) => { run.app.switches.push(args) } },
    getPath: (name: string) => (name === 'home' ? mac.home : name === 'appData' ? mac.appData : run.app.paths[name] ?? refuse(run, 'electron.app.getPath')(name)),
    getName: () => run.app.name ?? '',
    getVersion: () => '1.0.0',
    getLocale: () => 'en-US',
    requestSingleInstanceLock: () => { note('app.requestSingleInstanceLock'); return true },
    on: (event: string) => note(`app.on ${event}`),
    whenReady: () => ({ then: (start: () => unknown) => { ready.push(start) } }),
    exit: (code = 0) => { run.app.exits.push(code) },
    quit: () => { run.app.exits.push(0) },
  }, run)
  const electron = strict('electron', {
    app,
    // The quit sequence listens for the updater's own quit; asking it for anything else is a violation.
    autoUpdater: strict('electron.autoUpdater', { on: (event: string) => note(`autoUpdater.on ${event}`) }, run),
    BrowserWindow: Object.assign(function () { note('new BrowserWindow'); return recorded('window', run) }, { getAllWindows: () => [], fromWebContents: () => null }),
    ipcMain: strict('electron.ipcMain', { handle: listen, on: listen }, run),
    nativeTheme: strict('electron.nativeTheme', { shouldUseDarkColors: false, on: () => undefined }, run),
    session: { defaultSession: strict('electron.session', { setPermissionRequestHandler: () => undefined }, run) },
    clipboard: strict('electron.clipboard', {}, run),
    dialog: strict('electron.dialog', {}, run),
    shell: strict('electron.shell', {}, run),
    powerMonitor: strict('electron.powerMonitor', {}, run),
  }, run)
  const globals = {
    process: fakeProcess(mac, launch, run), __dirname: mac.outMain, Buffer, URL, console: { error: log, warn: log, log },
    fetch: refuse(run, 'fetch'), setTimeout: refuse(run, 'setTimeout'), setInterval: refuse(run, 'setInterval'), clearTimeout: refuse(run, 'clearTimeout'), clearInterval: refuse(run, 'clearInterval'),
  }
  const given: Record<string, unknown> = {
    'node:path': path, 'node:events': { EventEmitter }, 'node:fs': recordedFs(mac, run), electron,
    'node:os': strict('node:os', { homedir: () => mac.home, platform: () => launch.platform ?? 'darwin' }, run),
    './environment': environment, '../shared/environment': sharedEnvironment,
  }
  /** Runs a real main-process source; what it imports beyond `given` is, unless said otherwise, nothing it may use. */
  const real = <T>(file: string, own: Record<string, unknown> = {}, rest = (name: string): unknown => strict(`${name} (from ${file}.ts)`, {}, run)) => {
    const modules: Record<string, unknown> = { ...given, ...own }
    return loadMainModule<T>(file, new Proxy(modules, { has: () => true, get: (target, name) => (typeof name === 'string' ? (target[name] ??= rest(name)) : undefined) }), globals)
  }
  try {
    const host = real('host-controller')
    const account = real('account')
    const analytics = real('analytics')
    const cloud = real('cloud')
    real('server-app', {
      './host-controller': host,
      './account': account,
      './analytics': analytics,
      './cloud': cloud,
      './cloud-access': real('cloud-access', { './cloud': cloud }),
      './host-proxy': real('host-proxy', { './analytics': analytics, './host-controller': host }),
      './updates': real('updates', { './account': account, './host-controller': host }),
      './login-item': real('login-item'),
      './quit-lifecycle': real('quit-lifecycle'),
      // The real owner Google sign-in (NB-007), pinned to a synthetic relay with no sealed Tester1 profile on this Mac.
      './google-owner': real('google-owner', {
        'node:crypto': nodeCrypto,
        './environment': { ...environment, buildConfig: { ...environment.buildConfig, relayPair: OWNER_PIN } },
        './relay-pair/input': relayPairInput,
        './channel/relay-servers': { relayServerFor: async (computerId: string) => { note(`relayServerFor(${computerId === OWNER_PIN.computerId ? 'pin' : 'other'})`); return null } },
      }),
      './tray': { Tray: function (options: typeof wired.tray) { wired.tray = options; return recorded('tray', run) } },
      './device/enroll': { ManagementProfiles: function () { return {} } },
      './device/runtime': {
        DeviceRuntime: function () {
          note('new DeviceRuntime')
          return { start: async () => note('device.start'), stop: () => note('device.stop'), items: () => [], sshChanged: () => undefined, prompt: () => null }
        },
      },
    }, (name) => (name.startsWith('.') ? recorded(name, run) : strict(`${name} (from server-app.ts)`, {}, run)))
    for (const start of ready.splice(0)) await start()
    for (let turn = 0; turn < 4; turn++) await settle()
  } catch (error) {
    run.error = error as Error
  }
  const call = (channel: string, ...args: unknown[]) => {
    const handler = handlers.get(channel)
    assert.ok(handler, `the shell answers ${channel}`)
    return handler({}, ...args)
  }
  return { run, role: environment.role, from, call, wired, logged, count: (event: string) => run.events.filter((seen) => seen === event).length }
}

/**
 * The shell comes up on a device and nothing of a full install runs, whatever its window then asks for: no local host,
 * no process, no network call, no timer, no updater, no account or provider credential, no file of the full install.
 */
async function assertClient(mac: Mac, when: string) {
  const before = tree(mac.home)
  const { run, role, from, call, wired, count } = await startShell(mac)
  assert.equal(run.error, undefined, `${when}: the shell start threw: ${run.error?.message}`)
  assert.equal(role, 'device', when)
  const host = async () => {
    const { state, local, dev } = plain(await call('host:snapshot')) as Record<string, unknown>
    return { state, local, dev }
  }
  const off = { state: { kind: 'device' }, local: null, dev: false }
  assert.deepEqual(await host(), off, `${when}: there is no local host`)
  for (const channel of ['host:install', 'host:restart', 'updates:check', 'updates:install']) call(channel)
  // Clerk providers stay refused; Google runs the owner sign-in, which finds no sealed Tester1 profile for the pin and refuses.
  for (const provider of ['apple', 'github']) assert.equal(await call('account:signIn', provider), 'error', `${provider} (Clerk) is refused before any request`)
  const consulted = count('relayServerFor(pin)')
  assert.equal(await call('account:signIn', 'google'), 'error', 'Google with no matching sealed profile is refused before any request')
  assert.equal(count('relayServerFor(pin)'), consulted + 1, 'Google consulted the sealed profile for exactly the pin')
  for (const channel of ['cloud:request', 'cloud:requestAccess']) assert.equal((plain(await call(channel, 'GET', 'v1/computers')) as { ok: boolean }).ok, false, `${channel} is refused before any request`)
  await assert.rejects(async () => call('app:resetAllData'), /Reset isn.t available/)
  for (let turn = 0; turn < 4; turn++) await settle()
  assert.deepEqual(await host(), off, `${when}: asking to install or restart the host changes nothing`)
  assert.deepEqual(run.violations, [], `${when}: no process, network call, timer, updater, credential module or file outside the fixture`)
  const updates = plain(await call('updates:state')) as { supported: boolean; checking: boolean; lastCheck: number | null }
  assert.deepEqual([updates.supported, updates.checking, updates.lastCheck], [false, false, null], 'updates are off, and the full install\'s preferences (its last check) were never read')
  const account = plain(await call('account:state')) as { configured: boolean; user: unknown }
  assert.deepEqual([account.configured, account.user], [false, null], 'no account')
  const own = [mac.deviceDir, mac.resources]
  const elsewhere = run.fs.slice(from).filter((file) => file.write || !own.includes(path.dirname(file.path))).map((file) => `${file.op} ${file.path}`)
  assert.deepEqual(elsewhere, [], `${when}: the shell only reads, and only its device folder and whether the app bundles a host`)
  assert.deepEqual(touched(run, mac.hostData), [], `${when}: the host data (database, keys, credentials) is never looked at`)
  assert.deepEqual([count('new DeviceRuntime'), count('device.start'), count('new BrowserWindow')], [1, 1, 1], `${when}: one device runtime, started once, and the chat window`)
  assert.ok(wired.tray?.device && run.events.some((event) => /^window\.loadURL\(.*window=chat\)$/.test(event)), 'the device menu and the chat window are up')
  assert.deepEqual([run.app.exits, run.atExit.length], [[], 0], 'it stays open')
  assert.deepEqual(changes(before, tree(mac.home)), [], `${when}: the home folder is left as it was`)
}

describe('the shared shell, started for real (real `server-app.ts`, `host-controller.ts`, `updates.ts`, `account.ts`, `cloud.ts`, `host-proxy.ts`; fake Electron and process)', () => {
  test('a device starts the shell with no host, agent, provider, account or update work', async (t) => {
    await assertClient(upgraded().mark('device\n'), 'a device')
    await assertClient(new Mac().bundleHost().mark('device\n'), 'a device that never was a full install')
    t.diagnostic('the device runtime is a stand-in here; the one child it may start (`device-node`) is the runtime suite\'s proof')
    t.diagnostic('unit and fake-process proof: that the packaged app does the same after a real install or upgrade is release-path proof')
  })

  test('the same start on a server reaches for its host, preferences and account (the device result is the gate, not the fakes)', async () => {
    const { run, role, call, wired, count } = await startShell(upgraded())
    assert.equal(role, 'server')
    assert.ok(run.violations.some((violation) => /^node:child_process \(from host-controller\.ts\)/.test(violation)), `a server start runs its host service: ${run.violations.join(', ')}`)
    assert.deepEqual([count('new DeviceRuntime'), wired.tray?.device], [0, undefined], 'and it is no device')
    assert.equal((plain(await call('updates:state')) as { lastCheck: number }).lastCheck, LAST_CHECK, 'it reads its own preferences')
  })
})

describe('a full install upgraded to a client (plan A4): no cold restart starts its host or agents again', () => {
  const skip = realUid === 0 && 'root ignores modes'
  /** Two cold starts in a row that load no shell at all: one line is shown, nothing of the full install is touched. */
  async function startsNothing(mac: Mac, role: 'unprovisioned' | 'invalid') {
    for (const start of ['the cold restart', 'the one after it']) {
      const run = await coldStart(mac)
      // `index.ts` loads the role and the unset entry only: no shell, so no host, device runtime, account or updater.
      assertStarted(run, role)
      assert.deepEqual([run.app.dialogs.length, run.app.exits], [1, [0]], `${start} says so once and leaves`)
      assert.deepEqual([writesOutside(run, mac.tmp), touched(run, mac.hostData)], [[], []], `${start} writes nothing outside the temporary folder and never looks at the host data`)
    }
  }

  test('a client marker over the stale service, then the service is removed: every cold start is a client', async (t) => {
    const mac = upgraded()
    assertStarted(await coldStart(mac), 'server')
    mac.mark('device\n')
    for (const when of ['with the stale service still installed', 'once the service is removed', 'on the cold restart after that']) {
      if (when === 'once the service is removed') fs.rmSync(mac.plist())
      assertStarted(await coldStart(mac), 'device')
      await assertClient(mac, when)
    }
    t.diagnostic('unit and fake-process proof: the real A4 upgrade (bootout, marker written by the installer) is release-path proof')
  })

  const lost: [string, (mac: Mac) => void, 'unprovisioned' | 'invalid'][] = [
    ['the marker is gone (its folder is left)', (mac) => fs.rmSync(mac.marker), 'unprovisioned'],
    ['the marker cannot be read (mode 000)', (mac) => fs.chmodSync(mac.marker, 0o000), 'invalid'],
    ['the marker is cut short', (mac) => fs.writeFileSync(mac.marker, 'devi'), 'invalid'],
    ['the marker names no role', (mac) => fs.writeFileSync(mac.marker, 'client\n'), 'invalid'],
    ['the marker is replaced by a link to a server marker', (mac) => {
      fs.writeFileSync(path.join(mac.root, 'role'), 'server\n', { mode: 0o600 })
      fs.rmSync(mac.marker)
      fs.symlinkSync(path.join(mac.root, 'role'), mac.marker)
    }, 'invalid'],
    ['the device folder cannot be read (mode 000)', (mac) => fs.chmodSync(mac.deviceDir, 0o000), 'invalid'],
    ['the device folder is open to others (mode 755)', (mac) => fs.chmodSync(mac.deviceDir, 0o755), 'invalid'],
  ]
  for (const [what, lose, role] of lost) {
    for (const service of ['the stale service still installed', 'the service removed']) {
      test(`${what}, ${service}: the cold restart starts nothing`, { skip }, async () => {
        const mac = upgraded().mark('device\n')
        if (service === 'the service removed') fs.rmSync(mac.plist())
        assertStarted(await coldStart(mac), 'device')
        lose(mac)
        await startsNothing(mac, role)
      })
    }
  }

  test('the device folder and the service are both gone: the cold restart starts nothing and makes no device folder', async () => {
    const mac = upgraded().mark('device\n')
    fs.rmSync(mac.plist())
    assertStarted(await coldStart(mac), 'device')
    fs.rmSync(mac.deviceDir, { recursive: true })
    const before = tree(mac.home)
    await startsNothing(mac, 'unprovisioned')
    assert.deepEqual(changes(before, tree(mac.home)), [], 'nothing is put back')
  })

  test('the one state a marker cannot cover: the whole device folder gone with the service plist still installed is the Mini\'s own state (plan A2)', async (t) => {
    const client = upgraded().mark('device\n')
    fs.rmSync(client.deviceDir, { recursive: true })
    const names = (mac: Mac) => [...tree(mac.home).keys()]
    assert.deepEqual(names(client), names(upgraded()), 'on disk it is a provisioned Mini: nothing is left that says it was a client')
    assert.equal((await coldStart(client)).environment?.role, 'server')
    t.diagnostic('boundary: only removing or disabling the plist at upgrade (A4.2) keeps such a Mac from starting its host again; release-path proof')
  })
})

describe('the screen helper in the device role (real `screen.ts`, fake process)', () => {
  interface ScreenModule { setNodeScreen(on: boolean): void; stopScreenAgent(): void }
  const label = 'app.nimbus.mac.screen'

  /** `legacyJob` is what `launchctl print` exits with for the old standalone screen service: 113 means it is absent. */
  function loadScreen(role: Role, legacyJob: number | null) {
    const run = newRun()
    const mac = new Mac()
    const spawned: Spawned[] = []
    const launchctl: string[][] = []
    const module = loadMainModule<ScreenModule>('screen', only('screen.ts', {
      'node:child_process': strict('node:child_process', {
        spawnSync: (file: string, args: string[]) => { launchctl.push([file, ...args]); return { status: legacyJob } },
        spawn: (file: string, args: string[], options: Spawned['options']) => {
          const child = new FakeChild()
          spawned.push({ file, args: plain(args), options: plain(options), child })
          return child
        },
      }, run),
      'node:fs': strict('node:fs', { existsSync: () => true }, run),
      'node:path': path,
      electron: strict('electron', { app: strict('electron.app', { isPackaged: true }, run), ipcMain: strict('electron.ipcMain', {}, run) }, run),
      // Any read of the server's data folder or saved preferences is a violation.
      './host-controller': strict('./host-controller', {}, run),
      './environment': strict('./environment', { deviceDir: '/profile/device', identity: { screenLabel: label }, role }, run),
      '../shared/computer-access': strict('../shared/computer-access', {}, run),
    }, run), {
      process: strict('process', { platform: 'darwin', resourcesPath: mac.resources, getuid: () => 501 }, run),
      setTimeout: () => ({}),
      clearTimeout: () => {},
      console: { error() {}, warn() {}, log() {} },
    })
    return { module, spawned, launchctl, run, mac }
  }

  test('it runs the bundled helper in the device folder and reads neither the server data folder nor saved preferences', () => {
    const { module, spawned, launchctl, run, mac } = loadScreen('device', 113)
    assert.equal(spawned.length, 0, 'nothing runs until a server uses this Mac')
    module.setNodeScreen(true)
    module.setNodeScreen(true)
    assert.deepEqual(launchctl, [['/bin/launchctl', 'print', `gui/501/${label}`]], 'the old service is only looked at, never unloaded')
    assert.equal(spawned.length, 1, 'one helper')
    assert.equal(spawned[0].file, path.join(mac.resources, '..', 'Helpers', 'nimbus-screen'), 'the helper inside Nimbus.app, so there is one app in Privacy & Security')
    assert.deepEqual(spawned[0].args, ['--data-dir', '/profile/device'])
    assert.deepEqual(spawned[0].options.env, { PATH: '/usr/bin:/bin' })
    assert.notEqual(spawned[0].options.detached, true)
    module.stopScreenAgent()
    assert.equal(spawned[0].child.stdin.ended, true)
    assert.deepEqual(run.violations, [])
  })

  for (const [name, status] of [['still loaded', 0], ['unknown (launchctl timed out)', null]] as const) {
    test(`an old standalone screen service that is ${name} is left alone and the helper is not started`, () => {
      const { module, spawned, launchctl, run } = loadScreen('device', status)
      assert.throws(() => module.setNodeScreen(true), /Computer access is paused/)
      assert.deepEqual(spawned, [])
      assert.deepEqual(launchctl.map((call) => call[1]), ['print'], 'no bootout, unload or remove')
      assert.deepEqual(run.violations, [])
    })
  }
})

describe('the marker contract the app and the host share (plan A1; the host\'s side is `role/tests.rs`)', () => {
  const dangling = (mac: Mac) => {
    fs.mkdirSync(mac.deviceDir, { recursive: true, mode: 0o700 })
    fs.symlinkSync(path.join(mac.root, 'gone'), mac.marker)
  }
  const markers: [string, (mac: Mac) => void][] = [
    ['0700/0600 "device"', (mac) => mac.mark('device')],
    ['0700/0600 "device\\n"', (mac) => mac.mark('device\n')],
    ['0700/0600 "server\\n"', (mac) => mac.mark('server\n')],
    ['0700/0400 "device\\n" (read-only)', (mac) => mac.mark('device\n', { fileMode: 0o400 })],
    ['mode: 0700/0640 "device\\n"', (mac) => mac.mark('device\n', { fileMode: 0o640 })],
    ['mode: 0700/0644 "server\\n"', (mac) => mac.mark('server\n', { fileMode: 0o644 })],
    ['mode: 0700/0660 "device\\n"', (mac) => mac.mark('device\n', { fileMode: 0o660 })],
    ['mode: 0700/0602 "server\\n"', (mac) => mac.mark('server\n', { fileMode: 0o602 })],
    ['folder mode: 0750/0600 "device\\n"', (mac) => mac.mark('device\n', { dirMode: 0o750 })],
    ['folder mode: 0755/0600 "server\\n"', (mac) => mac.mark('server\n', { dirMode: 0o755 })],
    ['folder mode: 0777/0600 "server\\n" (anyone can replace the marker)', (mac) => mac.mark('server\n', { dirMode: 0o777 })],
    ['content: "device\\r\\n"', (mac) => mac.mark('device\r\n')],
    ['content: " device\\n"', (mac) => mac.mark(' device\n')],
    ['content: "device\\n\\n"', (mac) => mac.mark('device\n\n')],
    ['content: "\\tserver \\n"', (mac) => mac.mark('\tserver \n')],
    ['content: "DEVICE\\n"', (mac) => mac.mark('DEVICE\n')],
    ['content: empty', (mac) => mac.mark('')],
    ['content: BOM + "device"', (mac) => mac.mark(Buffer.from([0xef, 0xbb, 0xbf, 0x64, 0x65, 0x76, 0x69, 0x63, 0x65]))],
    ['content: invalid UTF-8', (mac) => mac.mark(Buffer.from([0x64, 0x65, 0x76, 0x69, 0x63, 0x65, 0xff]))],
    ['size: "device" + 100 newlines', (mac) => mac.mark(`device${'\n'.repeat(100)}`)],
    ['size: 58 spaces + "device" (64 bytes)', (mac) => mac.mark(`${' '.repeat(58)}device`)],
    ['read: 0700/0000 "device\\n" (unreadable file)', (mac) => mac.mark('device\n', { fileMode: 0o000 })],
    ['symlink: marker → valid marker file', (mac) => {
      mac.mark('device\n')
      fs.renameSync(mac.marker, path.join(mac.profile, 'real-role'))
      fs.symlinkSync(path.join(mac.profile, 'real-role'), mac.marker)
    }],
    ['symlink: marker is a dangling symlink', dangling],
    ['symlink: device folder → private folder with a valid marker', (mac) => {
      const elsewhere = path.join(mac.root, 'elsewhere')
      mac.mark('device\n', { profile: elsewhere })
      fs.mkdirSync(mac.profile, { recursive: true })
      fs.symlinkSync(path.join(elsewhere, 'device'), mac.deviceDir)
    }],
    ['type: marker is a folder', (mac) => fs.mkdirSync(mac.marker, { recursive: true, mode: 0o700 })],
    ['type: device folder is a file', (mac) => {
      fs.mkdirSync(mac.profile, { recursive: true })
      fs.writeFileSync(mac.deviceDir, 'device\n', { mode: 0o600 })
    }],
    ['read: device folder 0000 (marker cannot be reached)', (mac) => mac.mark('device\n', { dirMode: 0o000 })],
    ['mode: 0700/0700 "device\\n" (executable)', (mac) => mac.mark('device\n', { fileMode: 0o700 })],
    ['mode: 0700/4600 "device\\n" (setuid)', (mac) => mac.mark('device\n', { fileMode: 0o4600 })],
    ['folder mode: 0500/0600 "device\\n"', (mac) => mac.mark('device\n', { dirMode: 0o500 })],
    ['folder mode: 1700/0600 "device\\n" (sticky)', (mac) => mac.mark('device\n', { dirMode: 0o1700 })],
    ['content: "device " (7 bytes)', (mac) => mac.mark('device ')],
    ['content: "server\\0"', (mac) => mac.mark('server\0')],
    ['content: "\\nserver"', (mac) => mac.mark('\nserver')],
    ['content: "client\\n" (unknown word)', (mac) => mac.mark('client\n')],
    ['content: "Device\\n"', (mac) => mac.mark('Device\n')],
    ['content: "device\\nserver\\n" (two roles)', (mac) => mac.mark('device\nserver\n')],
    ['content: "server # the Mini\\n"', (mac) => mac.mark('server # the Mini\n')],
    ['content: binary', (mac) => mac.mark(Buffer.from([0xff, 0xfe, 0x00, 0x64]))],
    ['size: "device" + 4096 spaces', (mac) => mac.mark(`device${' '.repeat(4096)}\n`)],
    ['mode: 0700/0666 "server\\n"', (mac) => mac.mark('server\n', { fileMode: 0o666 })],
    ['absent: a trusted device folder without a marker', (mac) => fs.mkdirSync(mac.deviceDir, { recursive: true, mode: 0o700 })],
    ['absent: a 0755 device folder without a marker', (mac) => {
      fs.mkdirSync(mac.deviceDir, { recursive: true })
      fs.chmodSync(mac.deviceDir, 0o755)
    }],
    ['absent: a profile without a device folder', (mac) => fs.mkdirSync(mac.profile, { recursive: true, mode: 0o700 })],
    ['absent: no profile', () => {}],
  ]

  /** A refused start beside the legacy service and database: one one-line dialog, then it leaves; nothing is opened, repaired or replaced. */
  const refusedCleanly = (run: Run, mac: Mac, before: Map<string, string>) => {
    assertStarted(run, 'invalid')
    assert.deepEqual([run.app.dialogs.length, run.app.exits], [1, [0]])
    const message = String(run.app.dialogs[0].message)
    assert.ok(message.length > 0 && !message.includes('\n') && run.app.dialogs[0].detail === undefined, 'a one-line dialog')
    assert.notEqual(message, "This Mac hasn't been set up. Ask the owner to install it.", 'an unreadable setup is not reported as a missing one')
    assert.deepEqual([touched(run, mac.hostData), writesOutside(run, mac.tmp), changes(before, tree(mac.home))], [[], [], []], 'the bad marker is neither repaired nor replaced')
  }

  /**
   * What the app made of the same path, in the host's terms. Each shape is started on two Macs, without and with the
   * legacy service and database: only a Mac the app sees as having no device folder at all lets that service make it a
   * server, and a shape it refuses there fails closed.
   */
  const appOutcome = async (plant: (mac: Mac) => void, foreign: (mac: Mac) => string[] = () => []) => {
    const [bare, mini] = [new Mac(), new Mac().legacyServerData().provisionService()]
    for (const mac of [bare, mini]) plant(mac)
    const before = tree(mini.home)
    const [alone, served] = [await coldStart(bare, { foreign: foreign(bare) }), await coldStart(mini, { foreign: foreign(mini) })]
    const threw = alone.error ?? served.error
    if (threw) return `threw (${threw.message})`
    const [role, withService] = [alone.environment?.role, served.environment?.role]
    if (withService === 'invalid') refusedCleanly(served, mini, before)
    if (role === 'unprovisioned') return withService === 'server' ? 'none' : withService === 'unprovisioned' ? 'unset' : `unset alone, ${withService} beside the legacy service`
    if (role !== withService) return `${role} alone, ${withService} beside the legacy service`
    return role === 'invalid' ? 'refused' : role
  }

  /**
   * What the contract gives each shape: a folder of exactly 0700 and a marker of 0600 or 0400, both this user's and
   * neither a link, holding `device` or `server` and at most one newline. Every shape not named here is refused.
   * `none`: no device folder (a legacy service may decide). `unset`: a trusted folder without its marker.
   */
  const accepted: Record<string, string> = {
    '0700/0600 "device"': 'device', '0700/0600 "device\\n"': 'device', '0700/0400 "device\\n" (read-only)': 'device', '0700/0600 "server\\n"': 'server',
    'absent: a trusted device folder without a marker': 'unset', 'absent: a profile without a device folder': 'none', 'absent: no profile': 'none',
  }

  test('every marker shape means what the contract says, and nothing else is accepted', { skip: realUid === 0 && 'root ignores modes' }, async (t) => {
    assert.deepEqual(Object.keys(accepted).filter((name) => !markers.some(([shape]) => shape === name)), [], 'each accepted shape is in the table')
    const wrong: string[] = []
    for (const [name, plant] of markers) {
      const [expected, actual] = [accepted[name] ?? 'refused', await appOutcome(plant).catch((error: Error) => error.message)]
      if (actual !== expected) wrong.push(`${name}: the contract says ${expected}, environment.ts → ${actual}`)
    }
    assert.deepEqual(wrong, [], 'the same marker must mean the same thing to Nimbus.app and to codync-host')
    t.diagnostic(`${markers.length} marker shapes; role.rs is not executed here: its side of this table is host/src/service/role/tests.rs (cargo test)`)
  })

  test('a foreign-owned marker or device folder is refused', async () => {
    for (const foreign of [(mac: Mac) => [mac.marker], (mac: Mac) => [mac.deviceDir]]) {
      assert.equal(await appOutcome((planted) => planted.mark('device\n'), foreign), 'refused')
    }
  })

  test('the app decides whether a marker is trusted before it opens it', async () => {
    for (const size of [8, 1024 * 1024]) {
      const mac = new Mac().mark(Buffer.alloc(size, 0x20))
      const run = await coldStart(mac)
      assert.equal(run.environment?.role, 'invalid')
      const opened = run.fs.filter((call) => call.path === mac.marker && ['readFileSync', 'openSync', 'readSync'].includes(call.op)).map((call) => call.op)
      assert.deepEqual(opened, [], `a marker over 7 bytes is refused unopened; environment.ts must not open a ${size}-byte one`)
    }
    const mac = new Mac().mark('device\n')
    const run = await coldStart(mac)
    const ops = run.fs.filter((call) => call.path === mac.marker).map((call) => call.op)
    assert.deepEqual(ops, ['lstatSync', 'openSync', 'fstatSync', 'readSync', 'closeSync'], 'checked, opened once read-only, checked again as the same file, read once, closed')
    assert.deepEqual(run.fs.filter((call) => call.path === mac.marker && call.write), [], 'the marker is never opened for writing')
  })

  test('role.rs still states the limits this table was written from, and names the same marker file', async () => {
    // node-child.ts passes `deviceDir` as CODYNC_HOME; role.rs `require_device_home` reads `$CODYNC_HOME/role`.
    const source = fs.readFileSync(hostRoleSource, 'utf8')
    const stated = [
      /std::fs::symlink_metadata\(path\)/, /ErrorKind::NotFound\s*=>\s*Ok\(None\)/, /let Some\(dir\) = lstat\(folder\)\? else \{ return Ok\(None\) \}/,
      /dir\.file_type\(\)\.is_dir\(\)\s*&&\s*dir\.uid\(\) == me/, /dir\.mode\(\)\s*&\s*0o7777\s*==\s*0o700\b/, /let meta = lstat\(path\)\?\.context\(/,
      /meta\.file_type\(\)\.is_file\(\)/, /meta\.uid\(\) == me/, /matches!\(meta\.mode\(\)\s*&\s*0o7777,\s*0o600\s*\|\s*0o400\)/, /const MAX_LEN: u64 = 7;/,
      /meta\.len\(\) <= MAX_LEN/, /bytes\.strip_suffix\(b"\\n"\)\.unwrap_or\(bytes\)/, /b"device" => Ok\(Role::Device\)/, /b"server" => Ok\(Role::Server\)/,
      /home\.join\("role"\)/, /\.join\("device\/role"\)/, /join\("Library\/Application Support"\)/,
    ]
    assert.deepEqual(stated.filter((line) => !line.test(source)).map(String), [], 'role.rs changed: re-derive the marker table from host/src/service/role.rs')
    assert.doesNotMatch(source, /\.trim\(\)/, 'the host trims nothing')
    const mac = new Mac().mark('device\n')
    const run = await coldStart(mac)
    assert.equal(run.environment?.roleMarker, path.join(run.environment!.deviceDir, 'role'))
    assert.equal(run.environment?.roleMarker, path.join(mac.home, 'Library/Application Support', mac.identity.userDataFolder, 'device/role'))
  })
})
