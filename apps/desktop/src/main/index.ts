import { role } from './environment'

// The role is settled before anything else loads (NB-003 A2). A server and a device-role Mac share the one shell (chat
// window, tray, SSH computers); in the device role it starts no host, account or provider, and adds computer use.
// An unset Mac starts nothing at all.
if (role === 'server' || role === 'device') void import('./server-app')
else void import('./device/unprovisioned')
