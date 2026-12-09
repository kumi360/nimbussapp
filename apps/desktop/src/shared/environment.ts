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
