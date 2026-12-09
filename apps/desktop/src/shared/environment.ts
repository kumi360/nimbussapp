import { realpathSync } from 'node:fs'
import { dirname, join, parse, resolve } from 'node:path'

/** Installed identities for Nimbus production and development builds. */
export function environmentProfile(environment: 'main' | 'dev') {
  const dev = environment === 'dev'
  return {
    environment,
    name: dev ? 'Nimbus Dev' : 'Nimbus',
    userDataFolder: dev ? 'Nimbus Desktop Dev' : 'Nimbus Desktop',
    appId: dev ? 'app.nimbus.mac.dev' : 'app.nimbus.mac',
    scheme: dev ? 'nimbus-dev' : 'nimbus',
    dataFolder: dev ? '.nimbus-host-dev' : '.nimbus-host',
    port: dev ? 19423 : 19422,
    hostLabel: dev ? 'app.nimbus.mac.dev.host' : 'app.nimbus.mac.host',
    systemdUnit: dev ? 'nimbus-dev-host.service' : 'nimbus-host.service',
    windowsService: dev ? 'NimbusDevHost' : 'NimbusHost',
    supervisor: dev ? 'codync-dev-hostw.exe' : 'codync-hostw.exe',
    screenLabel: dev ? 'app.nimbus.mac.dev.screen' : 'app.nimbus.mac.screen',
    screenName: dev ? 'NimbusDevScreen' : 'NimbusScreen',
    releaseUpdates: false,
  }
}

/** Refuse to manage a different environment's daemon, including pre-isolation dev hosts. */
export function hostEnvironmentError(expected: 'main' | 'dev', actual?: string): string | null {
  if (actual === expected || (expected === 'main' && actual === undefined)) return null
  return `This ${expected === 'dev' ? 'Nimbus Dev' : 'Nimbus'} app found a host from ${actual ?? 'an unidentified environment'}. Start the matching host on its own port.`
}

/** Resolve symlinks along the deepest existing ancestor so non-existent leaf paths still canonicalize. */
function canonicalPath(target: string, realpath: (p: string) => string): string {
  const abs = resolve(target)
  const parts: string[] = []
  let current = abs
  while (true) {
    try {
      const real = realpath(current)
      return parts.length ? join(real, ...parts.reverse()) : real
    } catch {
      const parent = dirname(current)
      if (parent === current) return abs
      parts.push(current.slice(parent.length).replace(/^[/\\]+/, ''))
      current = parent
    }
  }
}

const foldPath = (value: string) => value.toLowerCase()

export interface ResetTargetCheck {
  environment: 'main' | 'dev'
  isPackaged: boolean
  userData: string
  hostData: string
  appData: string
  homeDir: string
  realpath?: (p: string) => string
}

/**
 * Verify that "Reset all data" will only ever delete Nimbus's own isolated folders, never legacy
 * Nimbus, OpenBot, Codync, or arbitrary paths (accounting for symlinks and case-insensitive APFS).
 */
export function assertSafeResetTargets(input: ResetTargetCheck): { userData: string; hostData: string } {
  const real = input.realpath ?? realpathSync
  const profile = environmentProfile(input.environment)
  const userData = canonicalPath(input.userData, real)
  const hostData = canonicalPath(input.hostData, real)
  const appData = canonicalPath(input.appData, real)
  const homeDir = canonicalPath(input.homeDir, real)
  const expectedUserData = canonicalPath(join(appData, profile.userDataFolder), real)
  const expectedHostData = canonicalPath(join(homeDir, profile.dataFolder), real)

  const protectedDirs = new Set([
    appData,
    canonicalPath(join(appData, 'Nimbus'), real),
    canonicalPath(join(appData, 'Nimbus Next'), real),
    canonicalPath(join(appData, 'OpenBot'), real),
    canonicalPath(join(appData, 'OpenBot Dev'), real),
    homeDir,
    canonicalPath(join(homeDir, '.nimbus'), real),
    canonicalPath(join(homeDir, '.nimbus-h1-devkey'), real),
    canonicalPath(join(homeDir, '.codync'), real),
  ].map(foldPath))

  const foldedUser = foldPath(userData)
  const foldedHost = foldPath(hostData)
  const isRoot = (p: string) => parse(p).root === p
  if (isRoot(userData) || isRoot(hostData) || protectedDirs.has(foldedUser) || protectedDirs.has(foldedHost)) {
    throw new Error('Refused to delete a protected legacy data directory.')
  }

  const matchesExact = foldedUser === foldPath(expectedUserData) && foldedHost === foldPath(expectedHostData)
  const matchesDevSandbox = !input.isPackaged
    && input.environment === 'dev'
    && foldedUser === foldPath(join(hostData, 'desktop'))
  if (!matchesExact && !matchesDevSandbox) {
    throw new Error('Refused to delete an unexpected data directory.')
  }
  return { userData, hostData }
}
