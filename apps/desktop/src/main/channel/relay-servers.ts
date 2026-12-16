import { join } from 'node:path'
import type { Identity } from '../cloud'
import { deviceKey, publicKey } from '../device/servers'
import { profileDir } from '../environment'
import { readSealedStrict, writeSealedStrict } from '../sealed-file'

// The relay servers this Mac keeps (docs/plans/nimbus-nb007-persistent-tester1.md): paired once by `--relay-pair --keep`,
// then dialled by `channelFor` over their pinned relay with their own key and no account. Sealed in `relay-servers.bin`,
// apart from `device-servers.bin` (those grants are for computer use and can't chat). Never synced.

export const RELAY_SERVER_NAME = 'Tester1'

export interface RelayServer {
  computerId: string
  signKey: string
  name: string
  /** The exact `https` origin of the relay it was paired over. */
  origin: string
  /** This Mac's private key for this server only: the raw 32-byte Ed25519 seed, b64url. */
  seed: string
}

// In the profile folder itself, never `device/`: that folder's existence makes a profile a device (`environment.ts`).
const file = join(profileDir, 'relay-servers.bin')

const isRecord = (value: unknown): value is RelayServer => {
  const r = value as Partial<RelayServer> | null
  return !!r && typeof r.computerId === 'string' && typeof r.signKey === 'string' && typeof r.name === 'string'
    && typeof r.origin === 'string' && r.origin.startsWith('https://') && typeof r.seed === 'string'
}

/** The saved servers; a missing file is an empty list, anything unreadable or damaged throws (never written over). */
export async function loadRelayServers(): Promise<RelayServer[]> {
  const text = await readSealedStrict(file)
  if (text === null) return []
  const parsed: unknown = JSON.parse(text)
  const records: unknown[] = Array.isArray(parsed) ? parsed : []
  if (!Array.isArray(parsed) || !records.every(isRecord)) throw new Error('The relay servers file is damaged.')
  return records
}

/** Saves `server`, replacing any earlier one for the same computer. */
export async function addRelayServer(server: RelayServer) {
  const others = (await loadRelayServers()).filter((s) => s.computerId !== server.computerId)
  await writeSealedStrict(file, JSON.stringify([...others, server]))
}

/** Forgets one saved server on this Mac only (nothing is asked of the server: its operator removes the key). */
export async function removeRelayServer(computerId: string) {
  const others = (await loadRelayServers()).filter((s) => s.computerId !== computerId)
  await writeSealedStrict(file, JSON.stringify(others))
}

/** The saved server for this computer and sign key, or null (also when the file can't be used). */
export async function relayServerFor(computerId: string, signKey: string): Promise<RelayServer | null> {
  try {
    return (await loadRelayServers()).find((s) => s.computerId === computerId && s.signKey === signKey) ?? null
  } catch (error) {
    console.error('relay servers: could not read the saved servers', error)
    return null
  }
}

/** What the window may know of each saved server: never its key. */
export async function listRelayServers(): Promise<Pick<RelayServer, 'computerId' | 'signKey' | 'name'>[]> {
  try {
    return (await loadRelayServers()).map(({ computerId, signKey, name }) => ({ computerId, signKey, name }))
  } catch (error) {
    console.error('relay servers: could not read the saved servers', error)
    return []
  }
}

/** The key this Mac signs that server's relay handshakes with. */
export const relayIdentity = (server: Pick<RelayServer, 'seed'>): Identity => ({ key: deviceKey(server).key, publicKey: publicKey(server) })
