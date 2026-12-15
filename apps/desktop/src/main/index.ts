import { relayPairRequested, role } from './environment'

// The role is settled before anything else loads (NB-003 A2). A server and a device-role Mac share the one shell (chat
// window, tray, SSH computers); in the device role it starts no host, account or provider, and adds computer use.
// An unset Mac starts nothing at all. `--relay-pair` loads no shell: only the one private pairing run, which refuses
// any start but a packaged device-role private profile (docs/plans/nimbus-nb006-relay-pair.md).
const shell = relayPairRequested
  ? import('./relay-pair/index')
  : role === 'server' || role === 'device'
    ? import('./server-app')
    : import('./device/unprovisioned')

// A shell that fails to load would leave a live process with no window or tray. Say why and exit non-zero so
// the failure shows in the system log and to whatever launched it.
shell.catch((error: unknown) => {
  console.error('Nimbus failed to start', error)
  process.exit(70)
})
