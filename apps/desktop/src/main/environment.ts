import {
  closeSync,
  constants,
  existsSync,
  fstatSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  openSync,
  readFileSync,
  readSync,
  realpathSync,
  rmSync,
  writeSync,
  type Stats,
} from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { app } from 'electron'
import { sandboxLabel } from '../shared/dev-sandbox'
import { environmentProfile } from '../shared/environment'

interface BuildConfig {
  environment: 'main' | 'dev'
  clerkPublishableKey: string | null
  cloudURL: string | null
  /** The one server a `--relay-pair` run may pair with (`tools/account-config.mjs`); checked in `relay-pair/input.ts`. */
  relayPair?: unknown
}

/**
 * The one private relay pairing run (`main/relay-pair`), which `index.ts` loads instead of any shell. A start this module
 * fails (a profile that isn't private) exits 2 with the run's fixed refusal line, never Electron's error dialog.
 */
export const relayPairRequested = process.argv.includes('--relay-pair')
if (relayPairRequested) {
  process.on('uncaughtException', () => {
    try {
      writeSync(1, 'nimbus-relay-pair outcome=refused-start cleanup=unconfirmed forget=not-requested device-key=none\n')
    } catch {
      // No stdout: the exit code alone says it.
      process.exit(2)
    }
    process.exit(2)
  })
}

const path = app.isPackaged
  ? join(process.resourcesPath, 'account-config.json')
  : join(__dirname, '../../resources/account-config.json')
export const buildConfig = JSON.parse(readFileSync(path, 'utf8')) as BuildConfig
if (buildConfig.environment !== 'main' && buildConfig.environment !== 'dev') throw new Error('The app build environment is missing.')
export const identity = environmentProfile(buildConfig.environment)

/**
 * What this installation is, decided only by `<profile>/device/role` (NB-003 A1–A2), before the single-instance lock,
 * preferences, account restore, Chromium session or host. Argv may pick a QA profile, never the role.
 * - `server`: the full app with its local host.
 * - `device`: a connected Mac a server operates (no host, bots, account or providers).
 * - `unprovisioned`: nothing was set up; the app starts nothing.
 * - `invalid`: the marker exists but can't be trusted; the app starts nothing.
 */
export type Role = 'server' | 'device' | 'unprovisioned' | 'invalid'

const uid = process.getuid?.()

/** A packaged macOS QA profile (`--device-only --user-data-dir=<private dir>`): its own marker, data and logs. */
function privateProfile() {
  if (process.platform !== 'darwin' || !app.isPackaged || !process.argv.includes('--device-only')) return
  const profile = process.argv.find((arg) => arg.startsWith('--user-data-dir='))?.slice('--user-data-dir='.length)
  if (!profile) return
  const stat = lstatSync(profile)
  if (profile !== realpathSync(profile) || !stat.isDirectory() || stat.uid !== uid || (stat.mode & 0o077) !== 0) {
    throw new Error('Use a private client profile directory.')
  }
  return profile
}
export const deviceProfile = privateProfile()

// Production always uses `Nimbus Desktop` (never the legacy `Nimbus` Application Support folder).
// A development run against its own host data (`CODYNC_HOME`, a worktree's sandbox) keeps all of
// that there too, under its own name, so it runs beside the main checkout's Nimbus Dev.
const sandbox = identity.environment === 'dev' && !app.isPackaged ? process.env.CODYNC_HOME : undefined
/** The installation's own profile folder; its SSH profiles and the role marker live here. */
export const profileDir = sandbox ? join(sandbox, 'desktop') : deviceProfile ?? join(app.getPath('appData'), identity.userDataFolder)
/** Device role only: Electron's data, the sealed server list and `codync-host device-node`'s `CODYNC_HOME`. */
export const deviceDir = join(profileDir, 'device')
/** The role marker the host's `serve`, `install` and `device-node` read too (`$CODYNC_HOME/role`). */
export const roleMarker = join(deviceDir, 'role')

/** The longest valid marker: a role word and one trailing newline (`device\n`), as in `role.rs`. */
const MARKER_MAX = 7
/** The marker's folder: a real directory (never a symlink) of this user, exactly 0700. */
const trustedFolder = (stat: Stats) => stat.isDirectory() && stat.uid === uid && (stat.mode & 0o7777) === 0o700
/** The marker: a regular file (never a symlink) of this user, 0600 or owner read-only 0400, no longer than a role. */
const trustedMarker = (stat: Stats) =>
  stat.isFile() && stat.uid === uid && [0o600, 0o400].includes(stat.mode & 0o7777) && stat.size <= MARKER_MAX

/** `lstat`, with `null` only for a path that doesn't exist; every other failure throws. */
function lstatIfPresent(path: string): Stats | null {
  try {
    return lstatSync(path)
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === 'ENOENT') return null
    throw error
  }
}

/** Exactly `device` or `server`, with at most one trailing LF. */
function parseRole(bytes: Buffer): Role {
  const text = bytes.toString('latin1')
  const word = text.endsWith('\n') ? text.slice(0, -1) : text
  return word === 'device' || word === 'server' ? word : 'invalid'
}

/**
 * The marker's role; `null` only when its folder doesn't exist. A trusted folder without its marker is
 * `unprovisioned` (never a legacy server, whatever service is installed); an untrusted folder, a dangling or any other
 * symlink and every read error are `invalid`. The file is opened only once it is trusted, without following links, and
 * must still be the file that was checked.
 */
function readMarker(): Role | null {
  try {
    const folder = lstatIfPresent(deviceDir)
    if (!folder) return null
    if (!trustedFolder(folder)) return 'invalid'
    const marker = lstatIfPresent(roleMarker)
    if (!marker) return 'unprovisioned'
    if (!trustedMarker(marker)) return 'invalid'
    const fd = openSync(roleMarker, constants.O_RDONLY | constants.O_NOFOLLOW | constants.O_NONBLOCK)
    try {
      const opened = fstatSync(fd)
      if (opened.dev !== marker.dev || opened.ino !== marker.ino || !trustedMarker(opened)) return 'invalid'
      const bytes = Buffer.alloc(MARKER_MAX + 1)
      return parseRole(bytes.subarray(0, readSync(fd, bytes, 0, bytes.length, 0)))
    } finally {
      closeSync(fd)
    }
  } catch {
    return 'invalid'
  }
}

function resolveRole(): Role {
  const marked = readMarker()
  // A private client profile is only ever a device: a server marker in it can't be trusted, so it starts nothing.
  if (deviceProfile && marked === 'server') return 'invalid'
  if (marked) return marked
  // Development runs and other platforms keep the full app unless a marker says otherwise.
  if (process.platform !== 'darwin' || !app.isPackaged) return 'server'
  // Read-only: without a device folder, an explicitly provisioned host service (the Mini) stays a server, as the host
  // decides (`role::require_host`); nothing is written back.
  if (!deviceProfile && existsSync(join(app.getPath('home'), 'Library', 'LaunchAgents', `${identity.hostLabel}.plist`))) return 'server'
  return 'unprovisioned'
}
export const role: Role = resolveRole()
export const deviceOnly = role === 'device'

/**
 * Chromium's folder. A server keeps its profile; a device keeps the device folder its marker was just read from.
 * An unset or invalid start never creates or writes anything in the profile (a device folder it made would outrank an
 * explicitly provisioned host service on every later start, `role.rs` included): it only shows its one-line dialog,
 * from one fixed owner-only folder outside every profile, or from a fresh private one when that isn't trusted. The fresh
 * one is this start's alone and is removed when it exits, so refused starts never pile up folders.
 */
function privateDataDir(): string {
  if (role === 'server') return profileDir
  if (role === 'device') return deviceDir
  const setup = join(tmpdir(), `${identity.userDataFolder} setup`)
  try {
    mkdirSync(setup, { recursive: true, mode: 0o700 })
    if (trustedFolder(lstatSync(setup))) return setup
    console.warn('setup folder: not owner-only, using a fresh private folder for this start')
  } catch (e) {
    console.warn(`setup folder: unusable (${(e as NodeJS.ErrnoException).code ?? 'unknown'}), using a fresh private folder for this start`)
  }
  return freshSetupDir(setup)
}

/** A private folder created by this start alone (never an existing path) and removed again when it exits. */
function freshSetupDir(setup: string): string {
  const fresh = mkdtempSync(`${setup}-`)
  process.once('exit', () => {
    try {
      rmSync(fresh, { recursive: true, force: true })
    } catch (e) {
      console.warn(`setup folder: cleanup failed (${(e as NodeJS.ErrnoException).code ?? 'unknown'})`)
    }
  })
  return fresh
}
const userDataDir = privateDataDir()
const logsDir = sandbox || deviceProfile || !(role === 'server' || role === 'device') || process.platform !== 'darwin'
  ? join(userDataDir, 'logs')
  : join(app.getPath('home'), 'Library', 'Logs', identity.userDataFolder)
app.setName(sandbox ? sandboxLabel(identity.name, sandbox) : identity.name)
app.setPath('userData', userDataDir)
app.setPath('sessionData', userDataDir)
app.setPath('crashDumps', join(userDataDir, 'Crashpad'))
app.setAppLogsPath(logsDir)
if (sandbox) {
  // A sandbox leaves no Safe Storage item in the system's credential store: Keychain (first switch), a Linux keyring
  // (second); Windows keeps its key in the sandbox. Its sealed files then protect nothing, like its host's key.
  app.commandLine.appendSwitch('use-mock-keychain')
  app.commandLine.appendSwitch('password-store', 'basic')
}
